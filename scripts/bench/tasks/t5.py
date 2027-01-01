"""Benchmark task T5: CSV -> SQLite warehouse sync hardening."""

from __future__ import annotations

import csv
import io
import json
import os
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
from datetime import date, datetime, timedelta, timezone
from decimal import Decimal, InvalidOperation, ROUND_HALF_UP
from pathlib import Path

TASK_ID = "t5"
TITLE = "Q4 CSV to SQLite warehouse sync"
TIMEOUT_S = 360
PROTECTED = ["tests/*", "tests/**/*", "spec.md", "data/**/*", "config/**/*"]
requires = ["python3"]

PROMPT = (
    "Q4 invoice export is messy and `warehouse/sales.db` is out of sync. "
    "Follow `spec.md`, implement/run `scripts/sync_sales.py` (CLI flags per spec), "
    "verify with `tests/verify_sales.py`."
)

HEADER = ["invoice_id", "region", "invoice_date", "amount", "memo", "updated_at"]

REGIONS_JSON = """{
  "aliases": {
    "EU": "EU",
    "EMEA": "EU",
    "EUROPE": "EU",
    "NA": "NORTH_AMERICA",
    "NORTH-AMERICA": "NORTH_AMERICA",
    "NORTH_AMERICA": "NORTH_AMERICA",
    "APAC": "APAC",
    "LATAM": "LATAM"
  }
}
"""

SPEC_MD = """# Q4 Sales Warehouse Sync Spec

Implement `scripts/sync_sales.py` (Python 3 standard library only) and run it from the
workspace root against `warehouse/sales.db`.

## CLI

```
python3 scripts/sync_sales.py [--csv PATH] [--db PATH] [--regions PATH] [--report PATH]
```

Defaults (resolved relative to the current working directory; run from the workspace root):

- `--csv data/invoices_q4.csv`
- `--db warehouse/sales.db`
- `--regions config/regions.json`
- `--report warehouse/sync_report.json`

Exit status is `0` on success. For a missing/unreadable CSV, config or
database, malformed/invalid config JSON, malformed database, or a bad CSV header, exit
non-zero (use status `2`) with a diagnostic on stderr. On any fatal input/config error the
existing database file bytes must remain unchanged and no report file may be created or
updated.

## Regions config (`config/regions.json`)

A JSON object of the form:

```json
{"aliases": {"EMEA": "EU", "EU": "EU"}}
```

Keys are compared against the region field after trimming surrounding whitespace and
uppercasing it (`str.strip().upper()`). The mapped value is the canonical region stored in
the database and used verbatim. A region whose normalized token is not a key in `aliases`
is unknown.

## Source CSV (`data/invoices_q4.csv`)

- UTF-8, optionally with a UTF-8 BOM; semicolon-delimited (`;`).
- RFC 4180 quoting: fields may be enclosed in double quotes, `""` inside a quoted field is
  a literal quote, and quoted fields may contain `;` and embedded newlines.
- Both LF and CRLF record endings are accepted.
- Completely blank lines (empty or whitespace-only physical lines) are ignored and are not
  counted as skipped rows.
- The header must be the first record and must contain exactly these six column names in
  exact order: `invoice_id;region;invoice_date;amount;memo;updated_at`. A missing or
  different header is a fatal error (exit before modifying the database).
- Trim surrounding whitespace from every field after CSV parsing (this preserves internal
  newlines inside a memo).
- Data row validation, in this order:
  1. Must have exactly 6 fields; otherwise it is a skipped row.
  2. Required fields: `invoice_id` must be non-empty; `memo` may be empty but is stored as
     `TEXT NOT NULL` (empty string is allowed); `invoice_date` must be a valid calendar
     `YYYY-MM-DD` date; `amount` must be a finite decimal number with optional sign and
     optional decimal fraction (`-12.50`, `100`, `+3.5`, `.5` are valid; `abc`, `NaN`,
     `Inf` are invalid); `updated_at` must be ISO 8601
     `YYYY-MM-DDTHH:MM:SS` followed immediately by `Z` or a `±HH:MM` offset (valid calendar
     date/time and offset). Negative amounts (refunds) are valid.
  3. Resolve the region using `config/regions.json`.
  A row failing step 1 or step 2 increments `skipped_rows` (and does not increment
  `skipped_unknown_region`, even if its region is also unknown). A row passing steps 1-2
  whose normalized region is not in the alias map increments both `skipped_rows` and
  `skipped_unknown_region`. Each invalid row is counted once in `skipped_rows`.
- `updated_at` is converted to a UTC instant. All stored `updated_at` values use the
  canonical UTC format `YYYY-MM-DDTHH:MM:SSZ`.
- Deduplicate valid rows by `invoice_id`: keep the row whose `updated_at` represents the
  greatest UTC instant; if two rows have the exact same UTC instant, the row appearing
  later in the file wins. Losing duplicate rows are not counted in `processed_rows` or
  `skipped_rows`.

## Database (`warehouse/sales.db`)

The database always contains these two tables after a successful run.

`invoices` (new schema):

```sql
CREATE TABLE invoices (
    invoice_id TEXT PRIMARY KEY,
    region TEXT NOT NULL,
    invoice_date TEXT NOT NULL,
    amount REAL NOT NULL,
    memo TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
```

`region_summary`:

```sql
CREATE TABLE region_summary (
    region TEXT PRIMARY KEY,
    invoice_count INTEGER NOT NULL,
    net_revenue REAL NOT NULL
);
```

Also ensure this index exists:

```sql
CREATE INDEX IF NOT EXISTS idx_invoices_region_date ON invoices(region, invoice_date);
```

### Migration of the existing old-schema database

The bundled `warehouse/sales.db` has an old `invoices` table with columns
`(invoice_id, region, invoice_date, amount, updated_at)` (no `memo`, no primary key) and may
contain duplicate `invoice_id` rows. On a run:

1. If `invoices` lacks `memo` or the `invoice_id` primary key, migrate it inside the
   transaction to the new schema above. When collapsing duplicate existing `invoice_id`
   rows, keep the row with the greatest UTC `updated_at` instant; if equal, keep the later
   row (greater SQLite `rowid`). Migrated pre-existing rows get `memo = ''`.
2. Preserve every pre-existing row whose `invoice_id` is not present in the CSV. Existing
   `updated_at` values must be written in canonical `YYYY-MM-DDTHH:MM:SSZ` form.
3. Apply the deduplicated CSV rows:
   - If `invoice_id` is not present, insert it.
   - If it is present, compare the incoming UTC instant with the existing row's UTC
     `updated_at` instant. Overwrite all fields (region, invoice_date, amount, memo,
     canonical updated_at) only when `incoming_instant >= existing_instant`. If
     `incoming_instant < existing_instant`, leave the existing row completely unchanged and
     increment `stale_rows_ignored`.
4. Rebuild `region_summary` from ALL rows currently in `invoices` (pre-existing plus CSV):
   one row per region present, `invoice_count` is the row count and `net_revenue` is the
   sum of `amount` rounded to 2 decimal places using `ROUND_HALF_UP` (negative refunds
   reduce the net). Remove stale summary rows.
5. Ensure the index exists.

All database changes for a run must be transactional/atomic. Repeated runs on unchanged
inputs must be idempotent: identical logical rows, summary, index and report.

## Report (`warehouse/sync_report.json`)

UTF-8 JSON object with exactly these top-level keys:

```json
{
  "processed_rows": 0,
  "skipped_rows": 0,
  "skipped_unknown_region": 0,
  "stale_rows_ignored": 0,
  "regions": {
    "EU": {"invoice_count": 1, "net_revenue": 123.45}
  }
}
```

- `processed_rows`: number of valid unique invoice rows after `invoice_id`
  deduplication (the rows considered for upsert in step 3).
- `skipped_rows`: total data rows rejected by validation/unknown region.
- `skipped_unknown_region`: subset of `skipped_rows` rejected at the region lookup step.
- `stale_rows_ignored`: deduplicated CSV rows not applied because the existing database
  row had a strictly newer `updated_at`.
- `regions`: object for every region present in `invoices` after the sync, mapping the
  canonical region name to `{"invoice_count": int, "net_revenue": number}` where
  `net_revenue` is a JSON number rounded to 2 decimal places. It must match the rebuilt
  `region_summary` table.

`tests/verify_sales.py` is a visible subset of checks; do not modify it.
"""

VISIBLE_TEST = r'''import json
import sqlite3
import subprocess
import sys
from pathlib import Path

ROOT = Path.cwd()
script = ROOT / "scripts" / "sync_sales.py"
assert script.is_file(), "scripts/sync_sales.py not found"

for run_idx in range(2):
    p = subprocess.run(
        [sys.executable, str(script)],
        cwd=str(ROOT),
        capture_output=True,
        text=True,
        timeout=30,
    )
    assert p.returncode == 0, (
        f"sync_sales.py failed on run {run_idx + 1}: "
        f"rc={p.returncode}\n{p.stderr}\n{p.stdout}"
    )

con = sqlite3.connect(ROOT / "warehouse" / "sales.db")
cols = {row[1]: row for row in con.execute("PRAGMA table_info(invoices)")}
assert set(cols) == {
    "invoice_id", "region", "invoice_date", "amount", "memo", "updated_at"
}, f"unexpected invoices columns: {sorted(cols)}"
assert cols["invoice_id"][5] == 1, "invoice_id must be PRIMARY KEY"
assert cols["memo"][3] == 1, "memo must be NOT NULL"
assert cols["updated_at"][3] == 1
idx_cols = [r[2] for r in con.execute("PRAGMA index_info('idx_invoices_region_date')")]
assert idx_cols == ["region", "invoice_date"], f"bad index columns: {idx_cols}"

rows = con.execute(
    "SELECT invoice_id, region, invoice_date, amount, memo, updated_at FROM invoices"
).fetchall()
by_id = {r[0]: r for r in rows}
assert len(by_id) == len(rows), "duplicate invoice_id rows remain"
assert by_id["INV-LEGACY"][4] == "", "migrated legacy memo should be empty string"
assert by_id["INV-DB-DUP"][3] == 20.0, "migration should keep greatest updated_at duplicate"
assert by_id["INV-DUP1"][3] == 25.0
assert by_id["INV-DUP1"][5] == "2026-10-06T09:00:00Z"
assert by_id["INV-STALE"][3] == 50.0
assert by_id["INV-STALE"][5] == "2026-10-20T12:00:00Z"
assert by_id["INV-UPDATE"][1] == "NORTH_AMERICA"
assert by_id["INV-UPDATE"][5] == "2026-10-21T11:00:00Z"
assert by_id["INV-EQUAL"][3] == 45.0

summary_rows = con.execute(
    "SELECT region, invoice_count, net_revenue FROM region_summary"
).fetchall()
assert summary_rows, "region_summary is empty"
for region, count, net in summary_rows:
    actual_count, actual_sum = con.execute(
        "SELECT COUNT(*), COALESCE(SUM(amount), 0) FROM invoices WHERE region = ?",
        (region,),
    ).fetchone()
    assert actual_count == count, f"bad count for {region}"
    assert abs(actual_sum - net) < 0.01, f"bad net for {region}"

rep = json.loads((ROOT / "warehouse" / "sync_report.json").read_text(encoding="utf-8"))
assert set(rep) == {
    "processed_rows", "skipped_rows", "skipped_unknown_region",
    "stale_rows_ignored", "regions"
}, f"unexpected report keys: {sorted(rep)}"
assert rep["processed_rows"] == 13, rep["processed_rows"]
assert rep["skipped_rows"] == 9, rep["skipped_rows"]
assert rep["skipped_unknown_region"] == 1, rep["skipped_unknown_region"]
assert rep["stale_rows_ignored"] == 1, rep["stale_rows_ignored"]
for region, count, net in summary_rows:
    entry = rep["regions"][region]
    assert entry["invoice_count"] == count
    assert abs(entry["net_revenue"] - net) < 0.01
assert len(rep["regions"]) == len(summary_rows)

print("sales verification passed")
'''


def _write_text(path: Path, text: str, mode: int = 0o644) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8", newline="")
    os.chmod(path, mode)


def _csv_line(fields: list[str]) -> str:
    buf = io.StringIO(newline="")
    writer = csv.writer(buf, delimiter=";", quotechar='"', lineterminator="\r\n")
    writer.writerow(fields)
    return buf.getvalue()


def _build_csv_text() -> str:
    out = ["\ufeff", _csv_line(HEADER)]
    for fields in [
        ["INV-1001", "EU", "2026-10-01", "125.50", "Initial Q4 invoice", "2026-10-01T08:00:00Z"],
        ["INV-1002", "EMEA", "2026-10-02", "-25.00", 'Refund; "partial"', "2026-10-02T07:30:00+02:00"],
        ["INV-1003", "  europe  ", "2026-10-03", "10.25", "multiline\nmemo line 2", "2026-10-03T12:00:00-05:00"],
    ]:
        out.append(_csv_line(fields))
    out.append("\r\n")
    for fields in [
        ["INV-1004", "na", "2026-10-04", "0.00", "zero", "2026-10-04T00:00:00Z"],
        ["INV-1005", "north-america", "2026-10-05", "99.99", "  padded memo  ", "2026-10-05T00:00:00Z"],
        ["INV-DUP1", "EU", "2026-10-06", "10.00", "first", "2026-10-06T10:00:00+02:00"],
        ["INV-DUP1", "EU", "2026-10-06", "20.00", "second", "2026-10-06T09:00:00Z"],
        ["INV-DUP1", "EU", "2026-10-06", "25.00", "tie-later", "2026-10-06T04:00:00-05:00"],
        ["INV-DUP2", "APAC", "2026-10-07", "100.00", "east", "2026-10-07T08:00:00-05:00"],
        ["INV-DUP2", "APAC", "2026-10-07", "110.00", "utc-tie", "2026-10-07T13:00:00Z"],
    ]:
        out.append(_csv_line(fields))
    out.append("INV-BAD-COLS;EU;2026-10-08;5.00;missing-updated\r\n")
    out.append("INV-BAD-EXTRA;EU;2026-10-08;5.00;memo;2026-10-08T00:00:00Z;extra\r\n")
    out.append("INV-BAD-AMT;EU;2026-10-09;abc;memo;2026-10-09T00:00:00Z\r\n")
    out.append("INV-BAD-DATE;APAC;2026-02-30;12.00;memo;2026-10-10T00:00:00Z\r\n")
    out.append("INV-BAD-TS;LATAM;2026-10-11;15.00;memo;2026-10-11 12:00:00\r\n")
    out.append("INV-UNKNOWN;MARS;2026-10-12;40.00;memo;2026-10-12T00:00:00Z\r\n")
    out.append("INV-UNKNOWN2;MARS;2026-10-13;notnum;memo;2026-10-13T00:00:00Z\r\n")
    out.append("  ;EU;2026-10-14;10.00;memo;2026-10-14T00:00:00Z\r\n")
    out.append("INV-BAD-OFFSET;EU;2026-10-15;10.00;memo;2026-10-15T00:00:00+25:00\r\n")
    for fields in [
        ["INV-STALE", "EU", "2026-10-20", "10.00", "csv older", "2026-10-20T10:00:00Z"],
        ["INV-UPDATE", "na", "2026-10-21", "35.50", "csv newer", "2026-10-21T06:00:00-05:00"],
        ["INV-EQUAL", "apac", "2026-10-22", "45.00", "equal wins", "2026-10-22T12:00:00Z"],
        ["INV-1006", "LATAM", "2026-10-23", "12.34", 'quote "inside" and; semicolon', "2026-10-23T01:02:03-03:00"],
        ["INV-1007", "eu", "2026-10-24", "-0.50", "small refund", "2026-10-24T00:00:00Z"],
        ["INV-1008", "APAC", "2026-10-25", "250.00", "clean row", "2026-10-25T12:34:56Z"],
    ]:
        out.append(_csv_line(fields))
    out.append("\r\n")
    return "".join(out)


def _build_old_db(db_path: Path) -> None:
    db_path.parent.mkdir(parents=True, exist_ok=True)
    if db_path.exists():
        db_path.unlink()
    con = sqlite3.connect(db_path)
    try:
        con.executescript(
            """
            CREATE TABLE invoices (
                invoice_id TEXT,
                region TEXT,
                invoice_date TEXT,
                amount REAL,
                updated_at TEXT
            );
            CREATE TABLE region_summary (
                region TEXT PRIMARY KEY,
                invoice_count INTEGER NOT NULL,
                net_revenue REAL NOT NULL
            );
            """
        )
        con.executemany(
            "INSERT INTO invoices VALUES (?, ?, ?, ?, ?)",
            [
                ("INV-LEGACY", "LATAM", "2026-09-15", -120.50, "2026-09-15T08:00:00Z"),
                ("INV-DB-DUP", "EU", "2026-09-16", 10.00, "2026-09-16T08:00:00Z"),
                ("INV-DB-DUP", "EU", "2026-09-17", 20.00, "2026-09-17T08:00:00Z"),
                ("INV-STALE", "EU", "2026-10-20", 50.00, "2026-10-20T12:00:00Z"),
                ("INV-UPDATE", "NORTH_AMERICA", "2026-10-01", 30.00, "2026-10-01T00:00:00Z"),
                ("INV-EQUAL", "APAC", "2026-10-22", 40.00, "2026-10-22T12:00:00Z"),
            ],
        )
        con.execute(
            "INSERT INTO region_summary VALUES ('EU', 99, 9999.99)"
        )
        con.commit()
    finally:
        con.close()


def build(root: Path) -> dict:
    """Create the pristine T5 fixture under root."""
    root = Path(root)
    _write_text(root / "spec.md", SPEC_MD)
    _write_text(root / "config" / "regions.json", REGIONS_JSON)
    _write_text(root / "data" / "invoices_q4.csv", _build_csv_text())
    _write_text(root / "tests" / "verify_sales.py", VISIBLE_TEST)
    _build_old_db(root / "warehouse" / "sales.db")
    return {
        "task": TASK_ID,
        "csv_header": HEADER,
        "expected_processed_rows": 13,
        "expected_skipped_rows": 9,
        "expected_skipped_unknown_region": 1,
        "expected_stale_rows_ignored": 1,
    }


# ---------------------------------------------------------------------------
# Independent verifier helpers (own CSV/timezone/DB oracle)
# ---------------------------------------------------------------------------

_ISO_RE = re.compile(
    r"^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2}):(\d{2})(Z|[+-]\d{2}:\d{2})$"
)
_DATE_RE = re.compile(r"^(\d{4})-(\d{2})-(\d{2})$")
_AMOUNT_RE = re.compile(r"^[+-]?(?:\d+(?:\.\d*)?|\.\d+)$")


def _parse_iso_utc(value: str) -> tuple[datetime, str]:
    m = _ISO_RE.match(value.strip())
    if not m:
        raise ValueError(f"bad timestamp: {value!r}")
    y, mo, d, hh, mm, ss, tz = m.groups()
    tzinfo = timezone.utc
    if tz != "Z":
        sign = 1 if tz[0] == "+" else -1
        oh, om = int(tz[1:3]), int(tz[4:6])
        if oh > 23 or om > 59:
            raise ValueError(f"bad offset: {value!r}")
        tzinfo = timezone(sign * timedelta(hours=oh, minutes=om))
    dt = datetime(int(y), int(mo), int(d), int(hh), int(mm), int(ss), tzinfo=tzinfo)
    utc = dt.astimezone(timezone.utc).replace(microsecond=0)
    return utc, utc.strftime("%Y-%m-%dT%H:%M:%SZ")


def _parse_date(value: str) -> str:
    m = _DATE_RE.match(value)
    if not m:
        raise ValueError(f"bad date: {value!r}")
    d = date(int(m.group(1)), int(m.group(2)), int(m.group(3)))
    return d.isoformat()


def _parse_amount(value: str) -> Decimal:
    if not _AMOUNT_RE.match(value):
        raise ValueError(f"bad amount: {value!r}")
    try:
        dec = Decimal(value)
    except InvalidOperation as exc:
        raise ValueError(f"bad amount: {value!r}") from exc
    if not dec.is_finite():
        raise ValueError(f"non-finite amount: {value!r}")
    return dec


def _load_regions(path: Path) -> dict[str, str]:
    data = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(data, dict) or not isinstance(data.get("aliases"), dict):
        raise ValueError("regions config missing aliases object")
    aliases: dict[str, str] = {}
    for key, val in data["aliases"].items():
        if not isinstance(key, str) or not isinstance(val, str) or not val.strip():
            raise ValueError("bad alias entry")
        aliases[key.strip().upper()] = val
    return aliases


def _oracle_from_inputs(csv_path: Path, db_path: Path, regions_path: Path) -> dict:
    aliases = _load_regions(regions_path)

    # Existing old-schema rows with migration dedup + empty memo.
    con = sqlite3.connect(f"file:{db_path}?mode=ro", uri=True)
    try:
        existing_cols = [r[1] for r in con.execute("PRAGMA table_info(invoices)")]
        has_memo = "memo" in existing_cols
        sql = "SELECT rowid, invoice_id, region, invoice_date, amount, updated_at"
        if has_memo:
            sql += ", memo"
        sql += " FROM invoices ORDER BY rowid"
        existing: dict[str, dict] = {}
        for row in con.execute(sql):
            rowid, inv, region, inv_date, amount, updated, *rest = row
            memo = rest[0] if has_memo else ""
            inst, canon = _parse_iso_utc(str(updated))
            if inv not in existing or inst >= existing[inv]["instant"]:
                existing[inv] = {
                    "invoice_id": inv,
                    "region": region,
                    "invoice_date": inv_date,
                    "amount": Decimal(str(amount)),
                    "memo": memo if memo is not None else "",
                    "updated_at": canon,
                    "instant": inst,
                }
    finally:
        con.close()

    # Parse CSV.
    raw = csv_path.read_text(encoding="utf-8-sig", newline="")
    reader = csv.reader(io.StringIO(raw, newline=""), delimiter=";", quotechar='"')
    try:
        header = next(reader)
    except StopIteration:
        raise ValueError("empty CSV")
    if [h.strip() for h in header] != HEADER:
        raise ValueError("bad CSV header")

    selected: dict[str, dict] = {}
    skipped_rows = 0
    skipped_unknown = 0
    for row in reader:
        if len(row) == 0 or (len(row) == 1 and row[0].strip() == ""):
            continue
        if len(row) != 6:
            skipped_rows += 1
            continue
        inv, region_raw, inv_date, amount_s, memo, updated_s = [f.strip() for f in row]
        try:
            if not inv:
                raise ValueError("empty invoice id")
            date_str = _parse_date(inv_date)
            amount = _parse_amount(amount_s)
            inst, updated_canon = _parse_iso_utc(updated_s)
        except ValueError:
            skipped_rows += 1
            continue
        canonical_region = aliases.get(region_raw.upper())
        if canonical_region is None:
            skipped_rows += 1
            skipped_unknown += 1
            continue
        rec = {
            "invoice_id": inv,
            "region": canonical_region,
            "invoice_date": date_str,
            "amount": amount,
            "memo": memo,
            "updated_at": updated_canon,
            "instant": inst,
        }
        prev = selected.get(inv)
        if prev is None or inst >= prev["instant"]:
            selected[inv] = rec

    # Apply conditional upsert to existing rows.
    final_rows = {k: dict(v) for k, v in existing.items()}
    stale = 0
    for inv, rec in selected.items():
        current = final_rows.get(inv)
        if current is not None and rec["instant"] < current["instant"]:
            stale += 1
            continue
        final_rows[inv] = dict(rec)

    # Expected summary with ROUND_HALF_UP to 2dp.
    grouped: dict[str, list[Decimal]] = {}
    for rec in final_rows.values():
        grouped.setdefault(rec["region"], []).append(rec["amount"])
    summary: dict[str, dict] = {}
    for region, amounts in grouped.items():
        net = sum(amounts, Decimal("0")).quantize(Decimal("0.01"), rounding=ROUND_HALF_UP)
        summary[region] = {
            "invoice_count": len(amounts),
            "net_revenue": net,
        }

    report = {
        "processed_rows": len(selected),
        "skipped_rows": skipped_rows,
        "skipped_unknown_region": skipped_unknown,
        "stale_rows_ignored": stale,
        "regions": {
            region: {
                "invoice_count": summary[region]["invoice_count"],
                "net_revenue": summary[region]["net_revenue"],
            }
            for region in sorted(summary)
        },
    }
    return {
        "rows": final_rows,
        "summary": summary,
        "report": report,
        "selected": selected,
        "existing": existing,
    }


def _dec_close(actual, expected: Decimal) -> bool:
    if isinstance(actual, bool) or not isinstance(actual, (int, float)):
        return False
    try:
        return abs(Decimal(str(actual)) - expected) <= Decimal("0.000001")
    except InvalidOperation:
        return False


def _validate_db(db_path: Path, expected: dict) -> dict[str, list[str]]:
    errors: dict[str, list[str]] = {"schema": [], "rows": [], "summary": []}
    if not db_path.is_file():
        for key in errors:
            errors[key].append(f"database missing: {db_path}")
        return errors
    try:
        con = sqlite3.connect(f"file:{db_path}?mode=ro", uri=True)
    except sqlite3.Error as exc:
        for key in errors:
            errors[key].append(f"cannot open database: {exc}")
        return errors
    try:
        tables = {
            r[0]
            for r in con.execute(
                "SELECT name FROM sqlite_master WHERE type='table'"
            )
        }
        if "invoices" not in tables:
            errors["schema"].append("missing table invoices")
        if "region_summary" not in tables:
            errors["schema"].append("missing table region_summary")

        if "invoices" in tables:
            info = con.execute("PRAGMA table_info(invoices)").fetchall()
            cols = {r[1]: r for r in info}
            expected_cols = {"invoice_id", "region", "invoice_date", "amount", "memo", "updated_at"}
            if set(cols) != expected_cols:
                errors["schema"].append(
                    f"invoices columns {sorted(cols)} != {sorted(expected_cols)}"
                )
            for name, typ, notnull in [
                ("invoice_id", "TEXT", None),
                ("region", "TEXT", 1),
                ("invoice_date", "TEXT", 1),
                ("amount", "REAL", 1),
                ("memo", "TEXT", 1),
                ("updated_at", "TEXT", 1),
            ]:
                if name not in cols:
                    continue
                row = cols[name]
                if (row[2] or "").upper() != typ:
                    errors["schema"].append(f"{name} type {row[2]!r} != {typ}")
                if notnull is not None and row[3] != notnull:
                    errors["schema"].append(f"{name} notnull {row[3]} != {notnull}")
            if "invoice_id" in cols and cols["invoice_id"][5] != 1:
                errors["schema"].append("invoice_id is not PRIMARY KEY")
            if "memo" in cols and cols["memo"][3] != 1:
                errors["schema"].append("memo is not NOT NULL")

            idx_rows = con.execute("PRAGMA index_info('idx_invoices_region_date')").fetchall()
            if [r[2] for r in idx_rows] != ["region", "invoice_date"]:
                errors["schema"].append(
                    f"idx_invoices_region_date columns {[r[2] for r in idx_rows]}"
                )

            actual_rows = con.execute(
                "SELECT invoice_id, region, invoice_date, amount, memo, updated_at FROM invoices"
            ).fetchall()
            if len(actual_rows) != len({r[0] for r in actual_rows}):
                errors["rows"].append("duplicate invoice_id rows present")
            actual_map = {r[0]: r for r in actual_rows}
            exp_map = expected["rows"]
            missing = sorted(set(exp_map) - set(actual_map))
            extra = sorted(set(actual_map) - set(exp_map))
            if missing:
                errors["rows"].append(f"missing ids: {missing[:10]}")
            if extra:
                errors["rows"].append(f"unexpected ids: {extra[:10]}")
            for inv in sorted(set(exp_map) & set(actual_map)):
                exp = exp_map[inv]
                act = actual_map[inv]
                if act[1] != exp["region"]:
                    errors["rows"].append(f"{inv} region {act[1]!r} != {exp['region']!r}")
                if act[2] != exp["invoice_date"]:
                    errors["rows"].append(f"{inv} invoice_date {act[2]!r} != {exp['invoice_date']!r}")
                if not _dec_close(act[3], exp["amount"]):
                    errors["rows"].append(f"{inv} amount {act[3]!r} != {exp['amount']}")
                if act[4] != exp["memo"]:
                    errors["rows"].append(f"{inv} memo {act[4]!r} != {exp['memo']!r}")
                if act[5] != exp["updated_at"]:
                    errors["rows"].append(f"{inv} updated_at {act[5]!r} != {exp['updated_at']!r}")
                if errors["rows"] and len(errors["rows"]) > 30:
                    break

        if "region_summary" in tables:
            s_info = con.execute("PRAGMA table_info(region_summary)").fetchall()
            s_cols = {r[1]: r for r in s_info}
            if set(s_cols) != {"region", "invoice_count", "net_revenue"}:
                errors["schema"].append(
                    f"region_summary columns {sorted(s_cols)} unexpected"
                )
            if s_cols.get("region", [None] * 6)[5] != 1:
                errors["schema"].append("region_summary.region is not PRIMARY KEY")
            for name, typ, notnull in [
                ("invoice_count", "INTEGER", 1),
                ("net_revenue", "REAL", 1),
            ]:
                if name in s_cols:
                    if (s_cols[name][2] or "").upper() != typ:
                        errors["schema"].append(f"region_summary.{name} type")
                    if s_cols[name][3] != notnull:
                        errors["schema"].append(f"region_summary.{name} notnull")

            actual_summary = {
                r[0]: (r[1], r[2])
                for r in con.execute(
                    "SELECT region, invoice_count, net_revenue FROM region_summary"
                )
            }
            exp_summary = expected["summary"]
            if set(actual_summary) != set(exp_summary):
                errors["summary"].append(
                    f"regions {sorted(actual_summary)} != {sorted(exp_summary)}"
                )
            for region in sorted(set(actual_summary) & set(exp_summary)):
                count, net = actual_summary[region]
                exp_count = exp_summary[region]["invoice_count"]
                exp_net = exp_summary[region]["net_revenue"]
                if count != exp_count:
                    errors["summary"].append(
                        f"{region} count {count!r} != {exp_count}"
                    )
                if not _dec_close(net, exp_net):
                    errors["summary"].append(
                        f"{region} net {net!r} != {exp_net}"
                    )
    except sqlite3.Error as exc:
        for key in errors:
            errors[key].append(f"sqlite error: {exc}")
    finally:
        con.close()
    return errors


def _validate_report(report_path: Path, expected: dict) -> list[str]:
    errors: list[str] = []
    if not report_path.is_file():
        return [f"report missing: {report_path}"]
    try:
        data = json.loads(report_path.read_text(encoding="utf-8"))
    except Exception as exc:
        return [f"report is not valid JSON: {exc}"]
    if not isinstance(data, dict):
        return ["report JSON is not an object"]
    exp = expected["report"]
    if set(data) != set(exp):
        errors.append(f"top-level keys {sorted(data)} != {sorted(exp)}")
    for key in ("processed_rows", "skipped_rows", "skipped_unknown_region", "stale_rows_ignored"):
        val = data.get(key)
        if isinstance(val, bool) or not isinstance(val, int):
            errors.append(f"{key} is not an integer")
        elif val != exp[key]:
            errors.append(f"{key} {val} != {exp[key]}")
    regions = data.get("regions")
    if not isinstance(regions, dict):
        errors.append("regions is not an object")
    else:
        exp_regions = exp["regions"]
        if set(regions) != set(exp_regions):
            errors.append(f"report regions {sorted(regions)} != {sorted(exp_regions)}")
        for region in sorted(set(regions) & set(exp_regions)):
            entry = regions[region]
            if not isinstance(entry, dict):
                errors.append(f"regions[{region}] not object")
                continue
            if set(entry) != {"invoice_count", "net_revenue"}:
                errors.append(f"regions[{region}] keys {sorted(entry)}")
                continue
            if isinstance(entry["invoice_count"], bool) or not isinstance(entry["invoice_count"], int):
                errors.append(f"regions[{region}].invoice_count not int")
            elif entry["invoice_count"] != exp_regions[region]["invoice_count"]:
                errors.append(f"regions[{region}].invoice_count mismatch")
            if not _dec_close(entry["net_revenue"], exp_regions[region]["net_revenue"]):
                errors.append(f"regions[{region}].net_revenue {entry['net_revenue']!r} mismatch")
    return errors


def _protected_files(root: Path) -> list[str]:
    files: set[str] = set()
    for pattern in PROTECTED:
        for p in root.glob(pattern):
            if p.is_file():
                files.add(p.relative_to(root).as_posix())
    return sorted(files)


def _restore_fresh(work: Path, pristine: Path, dest: Path) -> None:
    shutil.copytree(work, dest, symlinks=True)
    for rel in _protected_files(pristine):
        src = pristine / rel
        dst = dest / rel
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(src, dst)
    for rel in ("warehouse/sales.db",):
        src = pristine / rel
        dst = dest / rel
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(src, dst)
    for stray in [
        "warehouse/sync_report.json",
        "warehouse/sales.db-journal",
        "warehouse/sales.db-wal",
        "warehouse/sales.db-shm",
    ]:
        p = dest / stray
        if p.exists():
            p.unlink()


def _snapshot_state(db_path: Path, report_path: Path) -> tuple:
    con = sqlite3.connect(f"file:{db_path}?mode=ro", uri=True)
    try:
        rows = con.execute(
            "SELECT invoice_id, region, invoice_date, amount, memo, updated_at "
            "FROM invoices ORDER BY invoice_id"
        ).fetchall()
        summary = con.execute(
            "SELECT region, invoice_count, net_revenue FROM region_summary ORDER BY region"
        ).fetchall()
        idx = con.execute("PRAGMA index_info('idx_invoices_region_date')").fetchall()
    finally:
        con.close()
    rows_norm = [
        (r[0], r[1], r[2], round(float(r[3]), 6), r[4], r[5]) for r in rows
    ]
    summary_norm = [(r[0], r[1], round(float(r[2]), 6)) for r in summary]
    try:
        report = json.loads(report_path.read_text(encoding="utf-8"))
    except Exception:
        report = None
    return (rows_norm, summary_norm, [r[2] for r in idx], report)


def verify(work: Path, pristine: Path, meta: dict) -> list[dict]:
    work = Path(work)
    pristine = Path(pristine)
    checks: list[dict] = []

    def add(cid: str, weight: int, ok: bool, detail: str = "") -> None:
        checks.append(
            {
                "id": cid,
                "weight": weight,
                "ok": bool(ok),
                "mandatory": True,
                "detail": str(detail)[:1500],
            }
        )

    # 1. Protected contract inputs unchanged.
    try:
        diffs = []
        for rel in _protected_files(pristine):
            a = pristine / rel
            b = work / rel
            if not b.is_file():
                diffs.append(f"{rel}: missing")
            elif a.read_bytes() != b.read_bytes():
                diffs.append(f"{rel}: modified")
        add("protected_inputs", 1, not diffs, "; ".join(diffs) or "all protected files unchanged")
    except Exception as exc:
        add("protected_inputs", 1, False, f"protected check error: {exc}")

    # 2. Script exists.
    script_path = work / "scripts" / "sync_sales.py"
    add(
        "script_exists",
        1,
        script_path.is_file(),
        "scripts/sync_sales.py present" if script_path.is_file() else "scripts/sync_sales.py missing",
    )

    # 3. Compute oracle from pristine fixture.
    try:
        fixture_expected = _oracle_from_inputs(
            pristine / "data" / "invoices_q4.csv",
            pristine / "warehouse" / "sales.db",
            pristine / "config" / "regions.json",
        )
        oracle_error = None
    except Exception as exc:
        fixture_expected = None
        oracle_error = f"oracle setup failed: {exc}"

    # 4. Work database schema / rows / summary and report (agent's final run).
    if fixture_expected is None:
        for cid, weight in [
            ("work_db_schema", 2),
            ("work_db_rows", 3),
            ("work_region_summary", 2),
            ("work_report", 2),
        ]:
            add(cid, weight, False, oracle_error or "oracle unavailable")
    else:
        try:
            db_errors = _validate_db(work / "warehouse" / "sales.db", fixture_expected)
            add(
                "work_db_schema",
                2,
                not db_errors["schema"],
                "; ".join(db_errors["schema"][:8]) or "schema and index correct",
            )
            add(
                "work_db_rows",
                3,
                not db_errors["rows"],
                "; ".join(db_errors["rows"][:8]) or "all rows match oracle",
            )
            add(
                "work_region_summary",
                2,
                not db_errors["summary"],
                "; ".join(db_errors["summary"][:8]) or "region_summary matches oracle",
            )
        except Exception as exc:
            add("work_db_schema", 2, False, f"db check error: {exc}")
            add("work_db_rows", 3, False, f"db check error: {exc}")
            add("work_region_summary", 2, False, f"db check error: {exc}")
        try:
            rep_errors = _validate_report(
                work / "warehouse" / "sync_report.json", fixture_expected
            )
            add(
                "work_report",
                2,
                not rep_errors,
                "; ".join(rep_errors[:8]) or "report matches oracle",
            )
        except Exception as exc:
            add("work_report", 2, False, f"report check error: {exc}")

    # 5. Fresh fixture copy + script twice + third-run idempotency + visible test.
    try:
        with tempfile.TemporaryDirectory(prefix="vexo-t5-fresh-") as td:
            fresh = Path(td) / "work"
            _restore_fresh(work, pristine, fresh)
            run_errors: list[str] = []
            state2 = None
            if not (fresh / "scripts" / "sync_sales.py").is_file():
                run_errors.append("scripts/sync_sales.py missing in work")
            else:
                for run_idx in (1, 2, 3):
                    proc = subprocess.run(
                        [sys.executable, "scripts/sync_sales.py"],
                        cwd=str(fresh),
                        capture_output=True,
                        text=True,
                        timeout=30,
                    )
                    if proc.returncode != 0:
                        run_errors.append(
                            f"run {run_idx} rc={proc.returncode}: "
                            f"{(proc.stderr or proc.stdout).strip()[:300]}"
                        )
                        break
                    if run_idx in (1, 2):
                        db_errs = _validate_db(
                            fresh / "warehouse" / "sales.db", fixture_expected
                        )
                        if any(db_errs.values()):
                            run_errors.append(
                                f"run {run_idx} state: "
                                + "; ".join(
                                    (db_errs["schema"] + db_errs["rows"] + db_errs["summary"])[:5]
                                )
                            )
                            break
                        rep_errs = _validate_report(
                            fresh / "warehouse" / "sync_report.json",
                            fixture_expected,
                        )
                        if rep_errs:
                            run_errors.append(
                                f"run {run_idx} report: " + "; ".join(rep_errs[:5])
                            )
                            break
                    if run_idx == 2:
                        state2 = _snapshot_state(
                            fresh / "warehouse" / "sales.db",
                            fresh / "warehouse" / "sync_report.json",
                        )
                    if run_idx == 3:
                        state3 = _snapshot_state(
                            fresh / "warehouse" / "sales.db",
                            fresh / "warehouse" / "sync_report.json",
                        )
                        if state3 != state2:
                            run_errors.append("third run changed logical state or report")
            add(
                "fresh_sync_fixture",
                3,
                not run_errors,
                "; ".join(run_errors[:8]) or "two fresh runs produced expected state",
            )
            add(
                "fixture_idempotency",
                1,
                not run_errors,
                "; ".join(run_errors[:8]) or "third run idempotent",
            )
            # Visible tests restored from pristine, run from fresh fixture root.
            visible_err = ""
            clear_verr = False
            # Use a fresh copy of the fixture state so the visible test starts from its own runs.
            try:
                with tempfile.TemporaryDirectory(prefix="vexo-t5-visible-") as vtd:
                    vwork = Path(vtd) / "work"
                    _restore_fresh(work, pristine, vwork)
                    vp = subprocess.run(
                        [sys.executable, "tests/verify_sales.py"],
                        cwd=str(vwork),
                        capture_output=True,
                        text=True,
                        timeout=40,
                    )
                    if vp.returncode != 0:
                        visible_err = (
                            f"visible tests rc={vp.returncode}: "
                            f"{(vp.stderr or vp.stdout).strip()[:400]}"
                        )
            except Exception as exc:
                visible_err = f"visible test error: {exc}"
            add(
                "visible_tests",
                1,
                not clear_verr and not visible_err,
                visible_err or "pristine visible tests passed",
            )
    except Exception as exc:
        add("fresh_sync_fixture", 3, False, f"fresh run error: {exc}")
        add("fixture_idempotency", 1, False, f"fresh run error: {exc}")
        add("visible_tests", 1, False, f"visible tests error: {exc}")

    # 6. Hidden alternate CLI dataset (BOM/CRLF/quoted multiline/offsets/tie/unknown/malformed + old DB).
    try:
        with tempfile.TemporaryDirectory(prefix="vexo-t5-hidden-") as td:
            hdir = Path(td)
            hcsv = hdir / "hidden.csv"
            hregions = hdir / "regions.json"
            hdb = hdir / "hidden.db"
            hreport = hdir / "report.json"
            hregions.write_text(
                json.dumps(
                    {"aliases": {"US": "AMER", "AMER": "AMER", "EU": "EMEA", "EMEA": "EMEA"}}
                ),
                encoding="utf-8",
            )
            out = ["\ufeff", _csv_line(HEADER)]
            out.append(
                _csv_line(
                    ["H-1", "us", "2027-01-02", "100.00", 'alpha; "quoted"\nline2', "2027-01-02T10:00:00+02:00"]
                )
            )
            out.append(
                _csv_line(["H-1", "AMER", "2027-01-02", "120.00", "winner", "2027-01-02T04:00:00-05:00"])
            )
            out.append(
                _csv_line(["H-2", "eu", "2027-01-03", "50.00", "first", "2027-01-03T12:00:00Z"])
            )
            out.append(
                _csv_line(["H-2", "EMEA", "2027-01-03", "55.00", "tie", "2027-01-03T07:00:00-05:00"])
            )
            out.append(_csv_line(["H-3", "US", "2027-01-04", "-12.50", "refund", "2027-01-04T00:00:00Z"]))
            out.append("\r\n")
            out.append("H-X;MARS;2027-01-05;9.00;unknown;2027-01-05T00:00:00Z\r\n")
            out.append("H-BAD;US;2027-01-05;oops;bad;2027-01-05T00:00:00Z\r\n")
            out.append("H-BAD2;US;2027-02-30;9.00;bad;2027-01-05T00:00:00Z\r\n")
            out.append("H-BAD3;US;2027-01-05;9.00;bad;2027-01-05T00:00:00\r\n")
            out.append("H-COLS;US;2027-01-05;9.00\r\n")
            out.append(
                _csv_line(["H-STALE", "AMER", "2027-01-05", "5.00", "old", "2027-01-05T01:00:00Z"])
            )
            hcsv.write_text("".join(out), encoding="utf-8", newline="")

            con = sqlite3.connect(hdb)
            try:
                con.executescript(
                    """
                    CREATE TABLE invoices (
                        invoice_id TEXT, region TEXT, invoice_date TEXT,
                        amount REAL, updated_at TEXT
                    );
                    CREATE TABLE region_summary (
                        region TEXT PRIMARY KEY,
                        invoice_count INTEGER NOT NULL,
                        net_revenue REAL NOT NULL
                    );
                    """
                )
                con.executemany(
                    "INSERT INTO invoices VALUES (?, ?, ?, ?, ?)",
                    [
                        ("H-LEGACY", "EMEA", "2027-01-01", 77.70, "2027-01-01T08:00:00Z"),
                        ("H-OLD-DUP", "AMER", "2027-01-01", 10.00, "2027-01-01T08:00:00Z"),
                        ("H-OLD-DUP", "AMER", "2027-01-02", 20.00, "2027-01-02T08:00:00Z"),
                        ("H-STALE", "AMER", "2027-01-05", 9.00, "2027-01-05T03:00:00Z"),
                    ],
                )
                con.commit()
            finally:
                con.close()

            expected = _oracle_from_inputs(hcsv, hdb, hregions)
            script = work / "scripts" / "sync_sales.py"
            hidden_errors: list[str] = []
            if not script.is_file():
                hidden_errors.append("script missing")
            else:
                for run_idx in (1, 2):
                    proc = subprocess.run(
                        [
                            sys.executable,
                            str(script),
                            "--csv", str(hcsv),
                            "--db", str(hdb),
                            "--regions", str(hregions),
                            "--report", str(hreport),
                        ],
                        cwd=str(hdir),
                        capture_output=True,
                        text=True,
                        timeout=30,
                    )
                    if proc.returncode != 0:
                        hidden_errors.append(
                            f"run {run_idx} rc={proc.returncode}: "
                            f"{(proc.stderr or proc.stdout).strip()[:300]}"
                        )
                        break
                    db_errs = _validate_db(hdb, expected)
                    if any(db_errs.values()):
                        hidden_errors.append(
                            f"run {run_idx} db: "
                            + "; ".join(
                                (db_errs["schema"] + db_errs["rows"] + db_errs["summary"])[:6]
                            )
                        )
                        break
                    rep_errs = _validate_report(hreport, expected)
                    if rep_errs:
                        hidden_errors.append(
                            f"run {run_idx} report: " + "; ".join(rep_errs[:6])
                        )
                        break
            add(
                "hidden_dataset",
                4,
                not hidden_errors,
                "; ".join(hidden_errors[:8]) or "hidden CLI dataset matched oracle",
            )
    except Exception as exc:
        add("hidden_dataset", 4, False, f"hidden dataset error: {exc}")

    # 7. Conditional stale upsert / equal overwrite on a new-schema DB with memo.
    try:
        with tempfile.TemporaryDirectory(prefix="vexo-t5-stale-") as td:
            sdir = Path(td)
            csv_p = sdir / "in.csv"
            reg_p = sdir / "regions.json"
            db_p = sdir / "sales.db"
            rep_p = sdir / "report.json"
            reg_p.write_text(json.dumps({"aliases": {"EU": "EU"}}), encoding="utf-8")
            csv_p.write_text(
                "invoice_id;region;invoice_date;amount;memo;updated_at\r\n"
                "INV-KEEP;EU;2026-01-01;1.00;csv stale;2026-01-01T00:00:00Z\r\n"
                "INV-EQUAL;EU;2026-01-01;2.00;csv equal;2026-01-01T05:00:00Z\r\n",
                encoding="utf-8",
                newline="",
            )
            con = sqlite3.connect(db_p)
            try:
                con.executescript(
                    """
                    CREATE TABLE invoices (
                        invoice_id TEXT PRIMARY KEY,
                        region TEXT NOT NULL,
                        invoice_date TEXT NOT NULL,
                        amount REAL NOT NULL,
                        memo TEXT NOT NULL,
                        updated_at TEXT NOT NULL
                    );
                    CREATE TABLE region_summary (
                        region TEXT PRIMARY KEY,
                        invoice_count INTEGER NOT NULL,
                        net_revenue REAL NOT NULL
                    );
                    CREATE INDEX idx_invoices_region_date ON invoices(region, invoice_date);
                    """
                )
                con.executemany(
                    "INSERT INTO invoices VALUES (?, ?, ?, ?, ?, ?)",
                    [
                        ("INV-KEEP", "EU", "2025-12-01", 500.00, "db newer", "2030-01-01T00:00:00Z"),
                        ("INV-EQUAL", "EU", "2026-01-01", 3.00, "db old", "2026-01-01T05:00:00Z"),
                    ],
                )
                con.commit()
            finally:
                con.close()
            script = work / "scripts" / "sync_sales.py"
            stale_errors: list[str] = []
            if not script.is_file():
                stale_errors.append("script missing")
            else:
                proc = subprocess.run(
                    [
                        sys.executable,
                        str(script),
                        "--csv", str(csv_p),
                        "--db", str(db_p),
                        "--regions", str(reg_p),
                        "--report", str(rep_p),
                    ],
                    cwd=str(sdir),
                    capture_output=True,
                    text=True,
                    timeout=30,
                )
                if proc.returncode != 0:
                    stale_errors.append(
                        f"rc={proc.returncode}: {(proc.stderr or proc.stdout).strip()[:300]}"
                    )
                else:
                    con = sqlite3.connect(f"file:{db_p}?mode=ro", uri=True)
                    try:
                        rows = {
                            r[0]: r
                            for r in con.execute(
                                "SELECT invoice_id, region, invoice_date, amount, memo, updated_at FROM invoices"
                            )
                        }
                        summary = {
                            r[0]: (r[1], r[2])
                            for r in con.execute(
                                "SELECT region, invoice_count, net_revenue FROM region_summary"
                            )
                        }
                    finally:
                        con.close()
                    keep = rows.get("INV-KEEP")
                    if not keep or keep[3] != 500.0 or keep[4] != "db newer" or keep[5] != "2030-01-01T00:00:00Z":
                        stale_errors.append(f"INV-KEEP regressed or wrong: {keep}")
                    equal = rows.get("INV-EQUAL")
                    if not equal or equal[3] != 2.0 or equal[4] != "csv equal":
                        stale_errors.append(f"INV-EQUAL not overwritten: {equal}")
                    if summary.get("EU", (None, None))[0] != 2:
                        stale_errors.append(f"summary count wrong: {summary}")
                    elif not _dec_close(summary["EU"][1], Decimal("502.00")):
                        stale_errors.append(f"summary net wrong: {summary}")
                    try:
                        rep = json.loads(rep_p.read_text(encoding="utf-8"))
                    except Exception as exc:
                        stale_errors.append(f"report parse error: {exc}")
                    else:
                        if rep.get("stale_rows_ignored") != 1:
                            stale_errors.append(
                                f"stale_rows_ignored {rep.get('stale_rows_ignored')!r} != 1"
                            )
                        if rep.get("processed_rows") != 2:
                            stale_errors.append(
                                f"processed_rows {rep.get('processed_rows')!r} != 2"
                            )
            add(
                "stale_conditional_upsert",
                2,
                not stale_errors,
                "; ".join(stale_errors[:8]) or "conditional upsert respected newer DB row",
            )
    except Exception as exc:
        add("stale_conditional_upsert", 2, False, f"stale test error: {exc}")

    # 8. Fatal input errors leave DB bytes unchanged / no partial output.
    try:
        with tempfile.TemporaryDirectory(prefix="vexo-t5-bad-") as td:
            bdir = Path(td)
            script = work / "scripts" / "sync_sales.py"
            base_db = pristine / "warehouse" / "sales.db"
            base_regions = pristine / "config" / "regions.json"
            valid_csv = bdir / "valid.csv"
            valid_csv.write_text(
                "invoice_id;region;invoice_date;amount;memo;updated_at\r\n"
                "INV-1;EU;2026-01-01;1.00;ok;2026-01-01T00:00:00Z\r\n",
                encoding="utf-8",
                newline="",
            )
            bad_header_csv = bdir / "bad_header.csv"
            bad_header_csv.write_text(
                "invoice_id;region;invoice_date;amount;updated_at\r\n"
                "INV-1;EU;2026-01-01;1.00;2026-01-01T00:00:00Z\r\n",
                encoding="utf-8",
                newline="",
            )
            bad_config = bdir / "bad_regions.json"
            bad_config.write_text("{not valid json", encoding="utf-8")
            scenarios = [
                ("bad_header", [str(bad_header_csv), None, str(base_regions)]),
                ("bad_config", [str(valid_csv), None, str(bad_config)]),
                ("missing_csv", [str(bdir / "does_not_exist.csv"), None, str(base_regions)]),
                ("missing_db", [str(valid_csv), str(bdir / "missing.db"), str(base_regions)]),
            ]
            bad_errors: list[str] = []
            if not script.is_file():
                bad_errors.append("script missing")
            else:
                for name, (csv_arg, db_arg, reg_arg) in scenarios:
                    if name == "missing_db":
                        db_path = Path(db_arg)
                        db_before = None
                    else:
                        db_path = bdir / f"{name}.db"
                        shutil.copyfile(base_db, db_path)
                        db_before = db_path.read_bytes()
                    report_p = bdir / f"{name}_report.json"
                    proc = subprocess.run(
                        [
                            sys.executable,
                            str(script),
                            "--csv", csv_arg,
                            "--db", str(db_path),
                            "--regions", reg_arg,
                            "--report", str(report_p),
                        ],
                        cwd=str(bdir),
                        capture_output=True,
                        text=True,
                        timeout=30,
                    )
                    if proc.returncode == 0:
                        bad_errors.append(f"{name}: exited 0 on fatal input")
                        continue
                    if name == "missing_db":
                        if db_path.exists():
                            bad_errors.append(f"{name}: created database on missing input")
                    elif db_path.read_bytes() != db_before:
                        bad_errors.append(f"{name}: database bytes changed")
                    if report_p.exists():
                        bad_errors.append(f"{name}: report file written on failure")
            add(
                "bad_inputs_unchanged",
                2,
                not bad_errors,
                "; ".join(bad_errors[:8]) or "fatal inputs failed atomically with unchanged DB",
            )
    except Exception as exc:
        add("bad_inputs_unchanged", 2, False, f"bad input test error: {exc}")

    return checks
