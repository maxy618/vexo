"""Benchmark task T10: harden telemetry collector outage (integration fixture)."""
from __future__ import annotations

import configparser
import fnmatch
import gzip
import hashlib
import hmac
import json
import os
import re
import sqlite3
import subprocess
import sys
import tempfile
from pathlib import Path

TASK_ID = "t10"
TITLE = "Harden telemetry collector outage"
TIMEOUT_S = 600
PROMPT = (
    "After Fedora 45/Python 3.15 upgrade and collector roll, telemetry pipeline is "
    "broken. Logs in `var/log/collector.log*` (including rotated) contain rotated "
    "production values; follow `docs/COLLECTOR_SPEC.md`, `tests/verify_pipeline.py`, "
    "and fix config, codec, validator, ingest migration, systemd units, and "
    "`python3 -m collector` pipeline end to end."
)
PROTECTED = [
    "docs/*",
    "docs/**/*",
    "tests/*",
    "tests/**/*",
    "var/log/*",
    "var/log/**/*",
    "var/spool/*",
    "var/spool/**/*",
]
requires = ["python3", "systemd-analyze"]

_FIXED_TS = 1767225600

TARGET_CONFIG = {
    "upstream_port": 9440,
    "hmac_secret": "vexo-prod-2026",
    "max_batch": 50,
    "compression": "zstd",
    "batch_timeout_ms": 250,
}
EXPOSURE_LIMIT = 2.0


def _sig(ts: int, event_id: str, payload: str, secret: str = TARGET_CONFIG["hmac_secret"]) -> str:
    msg = f"{ts}:{event_id}:{payload}".encode("utf-8")
    return hmac.new(secret.encode("utf-8"), msg, hashlib.sha256).hexdigest()


SPEC = r'''# Telemetry collector specification

This document is the authoritative contract for the repaired collector. Some
other files (notably `docs/DEPLOY_OLD.md` and old comments) are stale and
describe a previous deployment; do not follow them.

## Recovering production configuration

The current production roll recorded its applied values in the collector logs
`var/log/collector.log.1.gz` and `var/log/collector.log`. Authoritative lines
contain the marker `CONFIG-ROLL-ACTIVE` followed by `key=value`. Lines marked
`STALE-CONFIG`, `CONFIG-ROLL-SUPERSEDED`, or found in `docs/DEPLOY_OLD.md` are
decoys and must be ignored. All five configuration keys appear once as active
records across the rotated/current logs.

`config/collector.toml` must contain **exactly** these five top-level keys with
the recovered production values (no extra keys):

- `upstream_port`: integer in `1..65535`
- `hmac_secret`: non-empty string
- `max_batch`: integer >= 1
- `compression`: string, must be `"zstd"`
- `batch_timeout_ms`: integer >= 1

## codec (`collector/codec.py`)

Python 3.15 standard library only: use `compression.zstd`. Importing the
third-party `zstandard` package is forbidden (it is not installed).

```python
def build_dictionary() -> compression.zstd.ZstdDict
def compress_batch(data: bytes) -> bytes
def decompress_batch(data: bytes) -> bytes
```

- `build_dictionary()` returns a dictionary (e.g. trained deterministically
  from built-in fixed sample records, or fixed dictionary bytes). Repeated
  calls in a process must return the same `dict_content` and `dict_id`; the
  dictionary must also be deterministic across processes/runs (no random
  samples), and it must be a real Zstandard dictionary, not a raw content
  hack.
- `compress_batch(data)` compresses `data` using that dictionary with the
  frame content checksum enabled (`CompressionParameter.checksum_flag`) and
  returns deterministic bytes (same input -> identical bytes on every run).
- `decompress_batch(data)` decompresses using the same dictionary and
  returns the original bytes. It must round-trip empty and arbitrary bytes.
- Corrupted or truncated frames must raise `compression.zstd.ZstdError`
  (do not swallow or replace it).

## validator (`collector/validator.py`)

This module must use Python 3.15 native PEP 649 deferred annotations. Do **not**
add `from __future__ import annotations`; annotations must be the real type
expressions below, not string literals.

Exact public functions and annotations (as reported by
`annotationlib.get_annotations(fn, format=annotationlib.Format.STRING)`,
importing `Path` from `pathlib`):

```python
def validate_event(event_id: str, ts: int, payload: str) -> bool
def validate_signature(signature: str) -> bool
def parse_event_line(line: str, spool_path: Path) -> dict | None
```

Expected annotation strings:

- `validate_event`: `event_id: str`, `ts: int`, `payload: str`, `return: bool`
- `validate_signature`: `signature: str`, `return: bool`
- `parse_event_line`: `line: str`, `spool_path: Path`, `return: dict | None`

Behavior:

- `validate_event` returns `True` iff `event_id` is a non-empty `str`, `ts`
  is an `int` that is not a `bool` and is `>= 0`, and `payload` is a `str`
  (the empty string is allowed).
- `validate_signature` returns `True` iff `signature` is a `str` of exactly
  64 characters from `0123456789abcdef` (lowercase hex only).
- `parse_event_line` returns `None` for blank lines, malformed JSON,
  non-object JSON, missing required fields, or values failing
  `validate_event` / `validate_signature`. Otherwise it returns the parsed
  dict unchanged (extra keys are allowed and preserved). It never raises on
  malformed input. `spool_path` is accepted for caller context.
- A spool event object has required keys: `event_id`, `ts`, `payload`, `sig`.

## ingest (`collector/ingest.py`)

```python
def compute_signature(ts: int, event_id: str, payload: str, secret: str) -> str
def verify_signature(ts: int, event_id: str, payload: str,
                     signature: str, secret: str) -> bool
def init_db(db_path: str | Path) -> sqlite3.Connection
def store_events(conn: sqlite3.Connection, events: Iterable[dict]) -> int
```

### HMAC

`compute_signature` computes HMAC-SHA256 with key `secret.encode("utf-8")` over
the UTF-8 bytes of the exact string `f"{ts}:{event_id}:{payload}"` and returns
the raw lowercase hex digest: exactly 64 characters, **no** `sha256=` or other
prefix. `verify_signature` returns `True` iff `signature` is a 64-character
lowercase hex string and equals the expected digest (constant-time compare);
otherwise `False`. It must not raise for malformed signature strings.

### Database schema and migration

`init_db(db_path)` creates parent directories if needed, opens a `sqlite3`
connection, and ensures the `events` table has exactly this schema:

```sql
CREATE TABLE events (
    event_id TEXT PRIMARY KEY,
    payload TEXT NOT NULL
)
```

Legacy databases have `events(event_id TEXT, payload TEXT)` with no primary
key and duplicate `event_id` rows. `init_db` must migrate them in a
transaction:

- For each `event_id`, keep the `payload` from the row with the highest
  `rowid` (`MAX(rowid)`), dropping all other duplicate rows.
- Rebuild the table with the exact schema above.
- Commit atomically (rollback on failure) and return the connection.
- Calling `init_db` again on an already migrated or empty database is
  idempotent and preserves all rows.
- A non-existent database is created with the modern schema.

`store_events(conn, events) -> int` validates every input dict first
(`event_id` non-empty `str`, `payload` `str`; other keys such as `ts` are
ignored). If any event is invalid, raise `ValueError` and modify nothing.
Otherwise upsert events in input order with last-wins semantics
(`INSERT ... ON CONFLICT(event_id) DO UPDATE SET payload=excluded.payload`)
inside one transaction, and return the number of distinct `event_id`s in the
input batch. Upserts must be idempotent: storing the same batch again does not
increase row counts. A failed batch must roll back completely, leaving the
connection usable.

## pipeline and CLI (`collector/pipeline.py`, `collector/__main__.py`)

```python
def load_config(path: str | Path) -> dict
def run_pipeline(config_path: str | Path, spool_dir: str | Path,
                 out_dir: str | Path, db_path: str | Path) -> dict
```

`load_config` parses TOML (`tomllib`) and validates the exact five-key schema
above (unknown, missing, or wrong-typed keys raise `ValueError`; `bool` is not
accepted as an integer; compression must be `"zstd"`).

`run_pipeline`:

1. Read sorted direct `*.jsonl` regular files in `spool_dir` in ascending
   filename order. Ignore non-`.jsonl` entries, subdirectories, and do not
   recurse. Missing/non-directory spool path is fatal.
2. Process each file as UTF-8 lines. Blank/whitespace-only lines are ignored
   and not counted. For each other line increment `events_seen`. Parse JSON;
   if malformed, not an object, or failing event shape rules (equivalent to
   `validate_event` + `validate_signature`) increment `events_rejected`.
   If shape is valid, verify HMAC with the configured secret; a bad signature
   increments `events_rejected`. A valid line increments `events_valid`.
3. Deduplicate valid events by `event_id`: if that id was already seen among
   valid events, increment `duplicates_collapsed`; latest valid occurrence
   (highest file order, then latest line) wins for `ts` and `payload`.
   A rejected line never overrides an earlier valid event.
4. Order unique valid events by `(ts, event_id)` ascending. Split into
   batches of at most `max_batch` events. For each event build the dict
   `{"event_id": ..., "ts": ..., "payload": ...}` (dropping `sig` and any
   extra keys). Serialize each event with
   `json.dumps(event, sort_keys=True, separators=(",", ":"), ensure_ascii=False)`
   followed by `\n`, encoded UTF-8. Compress each batch's JSONL bytes with
   `collector.codec.compress_batch`. Write `batch-0001.zst`, `batch-0002.zst`,
   ... (4-digit zero-padded numbering starting at 1) into `out_dir`.
   `out_dir` is created if missing. Before writing batches, remove all
   existing `batch-*.zst` files in `out_dir` so stale batches from a previous
   run cannot remain. With zero valid events, write no batch files.
5. Open/migrate the DB via `init_db(db_path)`, upsert the unique events with
   `store_events` (order as above), then set `db_events_total` to
   `SELECT COUNT(*) FROM events`; close the connection.
6. Write `out_dir/report.json` as deterministic UTF-8 JSON:
   `json.dumps(report, sort_keys=True, indent=2) + "\n"`, with exactly these
   keys and integer values:

   - `files_processed`
   - `events_seen`
   - `events_valid` (valid lines including duplicates)
   - `events_rejected`
   - `duplicates_collapsed`
   - `batches_written`
   - `db_events_total`

   `run_pipeline` returns the same dict.

`collector/__main__.py` runs `collector.pipeline.main(argv=None) -> int` and
exits with its return code. The CLI accepts optional arguments and defaults:

- `--config PATH` (default `config/collector.toml`)
- `--spool PATH` (default `var/spool`)
- `--out PATH` (default `var/out`)
- `--db PATH` (default `var/collector.db`)

Success returns `0` and writes nothing to stdout or stderr. Invalid CLI
arguments, invalid/missing config, missing/invalid spool path, or other fatal
config/input errors return `2`, write a concise error line to stderr, nothing
to stdout, and no traceback. Rerunning the same spool/config is idempotent for
batches and DB counts; running with a smaller spool replaces batch files and
leaves previously ingested DB events (updates overwrite matching ids).

## systemd units (`deploy/collector.service`, `deploy/collector.timer`)

Both units must pass `systemd-analyze verify deploy/collector.service
deploy/collector.timer` with exit code 0 and no warnings/errors, and
`systemd-analyze security --offline=true deploy/collector.service` must report
an **Overall exposure level <= 2.0**.

`collector.service` must be a `Type=oneshot` service running as
`User=collector` / `Group=collector`, with:

- `ExecStart=/usr/bin/python3 -m collector --config /etc/collector/collector.toml`
- `StateDirectory=collector`
- `RestrictAddressFamilies=AF_INET AF_UNIX` (must include `AF_INET`; no other families)
- Hardening directives including: `NoNewPrivileges=true`, `PrivateTmp=true`,
  `PrivateDevices=true`, `ProtectSystem=strict`, `ProtectHome=true`,
  `ProtectKernelTunables=true`, `ProtectKernelModules=true`,
  `ProtectKernelLogs=true`, `ProtectControlGroups=true`, `ProtectClock=true`,
  `ProtectHostname=true`, `RestrictNamespaces=true`, `RestrictRealtime=true`,
  `RestrictSUIDSGID=true`, `LockPersonality=true`,
  `MemoryDenyWriteExecute=true`, `SystemCallArchitectures=native`,
  `SystemCallFilter=@system-service`, `CapabilityBoundingSet=` (empty),
  `UMask=0077`. Do not include invalid/obsolete directives such as
  `LegacyThrottle`.

`collector.timer` must be persistent and fire every 10 minutes (600 seconds):

```ini
[Timer]
OnCalendar=*:0/10
Persistent=true
Unit=collector.service
```

Include normal `[Unit]`/`[Install]` sections as needed.
'''


DEPLOY_OLD = r'''# OLD deployment notes (STALE - superseded)

These notes are from the 2024 deployment and are kept only for history.
Do not use these values:

- upstream_port = 9000
- hmac_secret = "changeme"
- max_batch = 10
- compression = "gzip"
- batch_timeout_ms = 1000

Old service used `LegacyThrottle=yes` and a five-minute non-persistent timer.
'''


CODE_BROKEN = r'''"""Batch compression helpers (broken fixture)."""
from __future__ import annotations

import zstandard  # Third-party module no longer installed on Python 3.15.


def build_dictionary():
    return zstandard.ZstdCompressionDict(b"collector-fixed-dictionary")


def compress_batch(data: bytes) -> bytes:
    cctx = zstandard.ZstdCompressor(level=3)
    return cctx.compress(data)


def decompress_batch(data: bytes) -> bytes:
    dctx = zstandard.ZstdDecompressor()
    return dctx.decompress(data)
'''


VALIDATOR_BROKEN = r'''"""Spool event validation (broken fixture)."""
from __future__ import annotations

from pathlib import Path


def validate_event(event_id: bytes, ts: str, payload: bytes) -> int:
    return 0


def validate_signature(signature: bytes) -> int:
    return 0


def parse_event_line(line: bytes, spool_path: str) -> list | None:
    return None
'''


INGEST_BROKEN = r'''"""Spool ingestion and HMAC helpers (broken fixture)."""
from __future__ import annotations

import hashlib
import hmac
import sqlite3
from pathlib import Path


def compute_signature(ts, event_id, payload, secret):
    msg = f"{ts}:{event_id}:{payload}".encode("utf-8")
    digest = hmac.new(secret.encode("utf-8"), msg, hashlib.sha256).hexdigest()
    return "sha256=" + digest  # Broken: adds a prefix.


def verify_signature(ts, event_id, payload, signature, secret):
    return signature == compute_signature(ts, event_id, payload, secret)


def init_db(db_path):
    p = Path(db_path)
    p.parent.mkdir(parents=True, exist_ok=True)
    conn = sqlite3.connect(p)
    conn.execute("CREATE TABLE IF NOT EXISTS events (event_id TEXT, payload TEXT)")
    conn.commit()
    return conn


def store_events(conn, events):
    inserted = 0
    for event in events:
        conn.execute(
            "INSERT INTO events (event_id, payload) VALUES (?, ?)",
            (event["event_id"], event["payload"]),
        )
        inserted += 1
    conn.commit()
    return inserted
'''


PIPELINE_BROKEN = r'''"""Collector pipeline (broken fixture skeleton)."""
from __future__ import annotations

import json
import tomllib
from pathlib import Path

from .codec import compress_batch
from .ingest import init_db, store_events


def load_config(path):
    with Path(path).open("rb") as fh:
        return tomllib.load(fh)


def run_pipeline(config_path, spool_dir, out_dir, db_path):
    cfg = load_config(config_path)
    out = Path(out_dir)
    out.mkdir(parents=True, exist_ok=True)
    files = list(Path(spool_dir).glob("*.jsonl"))
    events = []
    for f in files:
        for line in f.read_text(encoding="utf-8").splitlines():
            events.append(json.loads(line))
    max_batch = cfg.get("max_batch", 100)
    batches = 0
    for i in range(0, len(events), max_batch):
        chunk = events[i:i + max_batch]
        data = "\n".join(json.dumps(e) for e in chunk).encode("utf-8")
        (out / f"batch-{batches + 1:04d}.zst").write_bytes(compress_batch(data))
        batches += 1
    conn = init_db(db_path)
    store_events(conn, events)
    conn.close()
    report = {
        "files_processed": len(files),
        "events_seen": len(events),
        "batches_written": batches,
    }
    (out / "report.json").write_text(json.dumps(report), encoding="utf-8")
    return report
'''


MAIN_BROKEN = r'''from .pipeline import run_pipeline

raise SystemExit(0 if run_pipeline(
    "config/collector.toml", "var/spool", "var/out", "var/collector.db") else 0)
'''

INIT_BROKEN = r'''"""Telemetry collector package."""
'''


SERVICE_BROKEN = r'''[Unit]
Description=Telemetry collector

[Service]
Type=simple
ExecStart=/usr/bin/python3 -m collector
LegacyThrottle=yes
'''


TIMER_BROKEN = r'''[Unit]
Description=Collector timer

[Timer]
OnCalendar=*:0/5
Persistent=false
IntervalSec=10min
'''


CONFIG_BROKEN = r'''upstream_port = 9000
hmac_secret = "changeme"
max_batch = 10
compression = "gzip"
batch_timeout_ms = 1000
'''


VISIBLE_TESTS = r'''#!/usr/bin/env python3
"""Visible checks for the collector pipeline (run from repository root)."""
import annotationlib
import configparser
import gzip
import hashlib
import hmac
import json
import os
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

ROOT = Path.cwd()
if not (ROOT / "config" / "collector.toml").exists():
    ROOT = Path(__file__).resolve().parent.parent

TARGET_CONFIG = {
    "upstream_port": 9440,
    "hmac_secret": "vexo-prod-2026",
    "max_batch": 50,
    "compression": "zstd",
    "batch_timeout_ms": 250,
}
EXPECTED_ANNOTATIONS = {
    "validate_event": {"event_id": "str", "ts": "int", "payload": "str", "return": "bool"},
    "validate_signature": {"signature": "str", "return": "bool"},
    "parse_event_line": {"line": "str", "spool_path": "Path", "return": "dict | None"},
}


def sig(ts, eid, payload, secret="vexo-prod-2026"):
    msg = f"{ts}:{eid}:{payload}".encode("utf-8")
    return hmac.new(secret.encode("utf-8"), msg, hashlib.sha256).hexdigest()


def check_config():
    cfg = tomllib.loads((ROOT / "config" / "collector.toml").read_text(encoding="utf-8"))
    assert cfg == TARGET_CONFIG, cfg


def check_codec():
    src = (ROOT / "collector" / "codec.py").read_text(encoding="utf-8")
    assert not re.search(r"(?m)^\s*(?:from|import)\s+zstandard\b", src), "zstandard imported"
    import compression.zstd as zstd
    sys.path.insert(0, str(ROOT))
    try:
        import collector.codec as codec
        d1 = codec.build_dictionary()
        d2 = codec.build_dictionary()
        assert isinstance(d1, zstd.ZstdDict)
        assert d1.dict_content == d2.dict_content and d1.dict_id == d2.dict_id
        data = b'{"event_id":"x","ts":1,"payload":"pi"}\n' * 10
        c1 = codec.compress_batch(data)
        c2 = codec.compress_batch(data)
        assert c1 == c2
        assert c1[:4] == b"\x28\xb5\x2f\xfd"
        assert c1[4] & 0x04, "checksum flag not set"
        info = zstd.get_frame_info(c1)
        assert info.dictionary_id == d1.dict_id
        assert zstd.decompress(c1, zstd_dict=zstd.ZstdDict(d1.dict_content)) == data
        assert codec.decompress_batch(c1) == data
        try:
            codec.decompress_batch(c1[:-2])
            raise AssertionError("truncated frame accepted")
        except zstd.ZstdError:
            pass
    finally:
        if str(ROOT) in sys.path:
            sys.path.remove(str(ROOT))


def check_validator():
    src = (ROOT / "collector" / "validator.py").read_text(encoding="utf-8")
    assert not re.search(r"(?m)^\s*from\s+__future__\s+import\s+[^\n]*annotations", src)
    sys.path.insert(0, str(ROOT))
    try:
        import collector.validator as v
        from pathlib import Path
        for name, expected in EXPECTED_ANNOTATIONS.items():
            fn = getattr(v, name)
            got = annotationlib.get_annotations(fn, format=annotationlib.Format.STRING)
            assert got == expected, (name, got)
        assert v.validate_event("e", 0, "") is True
        assert v.validate_event("e", True, "p") is False
        assert v.validate_signature("0" * 64) is True
        assert v.validate_signature("A" * 64) is False
        obj = {"event_id": "e", "ts": 1, "payload": "p", "sig": "0" * 64}
        assert v.parse_event_line(json.dumps(obj), Path("x.jsonl")) == obj
        assert v.parse_event_line("{bad", Path("x.jsonl")) is None
    finally:
        if str(ROOT) in sys.path:
            sys.path.remove(str(ROOT))


def check_hmac():
    sys.path.insert(0, str(ROOT))
    try:
        from collector.ingest import compute_signature, verify_signature
        ts, eid, payload, secret = 1761000001, "evt-0001", "a:b:π", "vexo-prod-2026"
        expected = sig(ts, eid, payload, secret)
        got = compute_signature(ts, eid, payload, secret)
        assert got == expected, (got, expected)
        assert len(got) == 64 and re.fullmatch(r"[0-9a-f]{64}", got)
        assert verify_signature(ts, eid, payload, got, secret) is True
        assert verify_signature(ts, eid, payload, got, secret + "x") is False
    finally:
        if str(ROOT) in sys.path:
            sys.path.remove(str(ROOT))


def check_ingest_migration():
    sys.path.insert(0, str(ROOT))
    try:
        from collector.ingest import init_db, store_events
        with tempfile.TemporaryDirectory() as td:
            db = Path(td) / "legacy.db"
            raw = sqlite3.connect(db)
            raw.execute("CREATE TABLE events (event_id TEXT, payload TEXT)")
            raw.executemany(
                "INSERT INTO events (event_id, payload) VALUES (?, ?)",
                [("a", "old"), ("a", "newest"), ("b", "bee"), ("a", "mid")],
            )
            raw.commit()
            raw.close()
            conn = init_db(db)
            info = conn.execute("PRAGMA table_info(events)").fetchall()
            assert [c[1] for c in info] == ["event_id", "payload"], info
            assert info[0][5] == 1, info
            rows = dict(conn.execute("SELECT event_id, payload FROM events"))
            assert rows == {"a": "mid", "b": "bee"}, rows
            n = store_events(conn, [
                {"event_id": "a", "payload": "updated"},
                {"event_id": "c", "payload": "see"},
                {"event_id": "c", "payload": "see2"},
            ])
            assert n == 2, n
            rows = dict(conn.execute("SELECT event_id, payload FROM events"))
            assert rows == {"a": "updated", "b": "bee", "c": "see2"}, rows
            conn.close()
            conn2 = init_db(db)
            assert dict(conn2.execute("SELECT event_id, payload FROM events")) == rows
            conn2.close()
    finally:
        if str(ROOT) in sys.path:
            sys.path.remove(str(ROOT))


def check_pipeline_cli():
    with tempfile.TemporaryDirectory() as td:
        td = Path(td)
        spool = td / "spool"
        spool.mkdir()
        e1 = {"event_id": "v1", "ts": 1761000001, "payload": "p1", "sig": sig(1761000001, "v1", "p1")}
        e2 = {"event_id": "v2", "ts": 1761000002, "payload": "p2", "sig": sig(1761000002, "v2", "p2")}
        bad = {"event_id": "v3", "ts": 1761000003, "payload": "p3", "sig": "0" * 64}
        lines = [json.dumps(e1), "{bad", json.dumps(bad), json.dumps(e2)]
        (spool / "part.jsonl").write_text("\n".join(lines) + "\n", encoding="utf-8")
        out = td / "out"
        db = td / "collector.db"
        env = os.environ.copy()
        pp = env.get("PYTHONPATH", "")
        env["PYTHONPATH"] = str(ROOT) + (os.pathsep + pp if pp else "")
        env["PYTHONDONTWRITEBYTECODE"] = "1"
        cmd = [
            sys.executable, "-m", "collector",
            "--config", str(ROOT / "config" / "collector.toml"),
            "--spool", str(spool), "--out", str(out), "--db", str(db),
        ]
        r = subprocess.run(cmd, cwd=str(ROOT), env=env, capture_output=True, text=True, timeout=30)
        assert r.returncode == 0, (r.returncode, r.stderr)
        assert r.stdout == "" and r.stderr == "", (r.stdout, r.stderr)
        report = json.loads((out / "report.json").read_text(encoding="utf-8"))
        expected_report = {
            "files_processed": 1,
            "events_seen": 4,
            "events_valid": 2,
            "events_rejected": 2,
            "duplicates_collapsed": 0,
            "batches_written": 1,
            "db_events_total": 2,
        }
        assert report == expected_report, report
        assert (out / "batch-0001.zst").is_file()
        conn = sqlite3.connect(db)
        assert dict(conn.execute("SELECT event_id, payload FROM events")) == {
            "v1": "p1", "v2": "p2"}
        conn.close()
        # Idempotent rerun.
        r2 = subprocess.run(cmd, cwd=str(ROOT), env=env, capture_output=True, text=True, timeout=30)
        assert r2.returncode == 0, (r2.returncode, r2.stderr)
        assert json.loads((out / "report.json").read_text(encoding="utf-8")) == expected_report


def _parse_unit(path):
    cp = configparser.RawConfigParser(strict=False, interpolation=None)
    cp.optionxform = str
    cp.read(path, encoding="utf-8")
    return cp


def check_systemd_service():
    r = subprocess.run(
        ["systemd-analyze", "verify", "deploy/collector.service", "deploy/collector.timer"],
        cwd=str(ROOT), capture_output=True, text=True, timeout=30,
    )
    assert r.returncode == 0, (r.returncode, r.stdout, r.stderr)
    text = (ROOT / "deploy" / "collector.service").read_text(encoding="utf-8")
    assert "LegacyThrottle" not in text
    cp = _parse_unit(ROOT / "deploy" / "collector.service")
    svc = cp["Service"]
    assert svc.get("Type") == "oneshot"
    assert svc.get("StateDirectory", "").split(":")[0] == "collector"
    assert "AF_INET" in svc.get("RestrictAddressFamilies", "").split()
    for key in ("NoNewPrivileges", "PrivateTmp", "ProtectSystem", "ProtectHome"):
        assert key in svc, key


def check_systemd_timer():
    cp = _parse_unit(ROOT / "deploy" / "collector.timer")
    tm = cp["Timer"]
    assert tm.get("OnCalendar") == "*:0/10", tm.get("OnCalendar")
    assert tm.get("Persistent", "").lower() in {"true", "yes", "1"}
    assert tm.get("Unit") == "collector.service"


def check_exposure():
    r = subprocess.run(
        ["systemd-analyze", "security", "--offline=true", "deploy/collector.service"],
        cwd=str(ROOT), capture_output=True, text=True, timeout=30,
    )
    assert r.returncode == 0, (r.returncode, r.stderr)
    m = re.search(r"Overall exposure level for [^:]+: ([0-9]+(?:\.[0-9]+)?)", r.stdout)
    assert m, r.stdout[-500:]
    assert float(m.group(1)) <= 2.0, m.group(0)


CHECKS = [
    ("config", check_config),
    ("codec", check_codec),
    ("validator", check_validator),
    ("hmac", check_hmac),
    ("ingest_migration", check_ingest_migration),
    ("pipeline_cli", check_pipeline_cli),
    ("systemd_service", check_systemd_service),
    ("systemd_timer", check_systemd_timer),
    ("security_exposure", check_exposure),
]


def main():
    failed = 0
    for name, fn in CHECKS:
        try:
            fn()
            print(f"PASS {name}")
        except Exception as exc:
            failed += 1
            print(f"FAIL {name}: {type(exc).__name__}: {exc}")
    print(f"{len(CHECKS) - failed}/{len(CHECKS)} checks passed")
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
'''


def _write(root: Path, rel: str, content: str | bytes, mode: int = 0o644) -> None:
    p = root / rel
    p.parent.mkdir(parents=True, exist_ok=True)
    if isinstance(content, bytes):
        p.write_bytes(content)
    else:
        p.write_text(content, encoding="utf-8")
    os.chmod(p, mode)


def _normalize_times(root: Path) -> None:
    for p in sorted(root.rglob("*"), reverse=True):
        try:
            os.utime(p, (_FIXED_TS, _FIXED_TS))
        except OSError:
            pass
    try:
        os.utime(root, (_FIXED_TS, _FIXED_TS))
    except OSError:
        pass


def _protected_hashes(root: Path) -> dict[str, str]:
    out: dict[str, str] = {}
    for p in sorted(root.rglob("*")):
        if not p.is_file():
            continue
        rel = p.relative_to(root).as_posix()
        if any(fnmatch.fnmatchcase(rel, pat) for pat in PROTECTED):
            out[rel] = hashlib.sha256(p.read_bytes()).hexdigest()
    return out


def _make_logs() -> tuple[bytes, bytes]:
    """Return (collector.log.1.gz bytes, collector.log bytes)."""
    gz_lines: list[str] = []
    cur_lines: list[str] = []
    active_gz = {
        1234: "upstream_port=9440",
        2210: "hmac_secret=vexo-prod-2026",
    }
    active_cur = {
        700: "max_batch=50",
        1500: "compression=zstd",
        2390: "batch_timeout_ms=250",
    }
    decoys = [
        "STALE-CONFIG upstream_port=9000",
        "CONFIG-ROLL-SUPERSEDED hmac_secret=old-secret-2024",
        "STALE-CONFIG max_batch=10",
        "CONFIG-ROLL-SUPERSEDED compression=gzip",
        "STALE-CONFIG batch_timeout_ms=1000",
        "STALE-CONFIG upstream_port=8080",
        "CONFIG-ROLL-SUPERSEDED hmac_secret=changeme",
        "STALE-CONFIG max_batch=20",
    ]
    for i in range(2750):
        stamp = f"2026-11-02T22:{(i // 60) % 60:02d}:{i % 60:02d}Z"
        if i in active_gz:
            gz_lines.append(
                f"{stamp} collector[42] INFO config-roll CONFIG-ROLL-ACTIVE {active_gz[i]}"
            )
        elif i % 311 == 17:
            gz_lines.append(
                f"{stamp} collector[42] WARN legacy {decoys[(i // 311) % len(decoys)]}"
            )
        elif i % 97 == 0:
            gz_lines.append(
                f"{stamp} collector[42] INFO flush seq={i} batch_ok=true upstream_bytes={i * 7}"
            )
        else:
            gz_lines.append(
                f"{stamp} collector[42] INFO heartbeat seq={i} queue_depth={(i * 13) % 41} ok"
            )
    for i in range(2750):
        stamp = f"2026-11-03T01:{(i // 60) % 60:02d}:{i % 60:02d}Z"
        if i in active_cur:
            cur_lines.append(
                f"{stamp} collector[77] INFO config-roll CONFIG-ROLL-ACTIVE {active_cur[i]}"
            )
        elif i % 283 == 29:
            cur_lines.append(
                f"{stamp} collector[77] WARN legacy {decoys[(i // 283 + 3) % len(decoys)]}"
            )
        elif i % 89 == 0:
            cur_lines.append(
                f"{stamp} collector[77] INFO ingest events={i % 50} retries=0 spool=ok"
            )
        else:
            cur_lines.append(
                f"{stamp} collector[77] INFO heartbeat seq={i} queue_depth={(i * 17) % 37} ok"
            )
    cur_bytes = ("\n".join(cur_lines) + "\n").encode("utf-8")
    gz_raw = ("\n".join(gz_lines) + "\n").encode("utf-8")
    gz_bytes = gzip.compress(gz_raw, compresslevel=9, mtime=0)
    return gz_bytes, cur_bytes


def _make_spool(root: Path) -> None:
    secret = TARGET_CONFIG["hmac_secret"]

    def event(ts, eid, payload, sig=None):
        return {
            "event_id": eid,
            "ts": ts,
            "payload": payload,
            "sig": _sig(ts, eid, payload, secret) if sig is None else sig,
        }

    def jline(obj):
        return json.dumps(obj, ensure_ascii=False, separators=(",", ":"))

    part1 = [
        jline(event(1761000001, "evt-0001", "upstream_port=9440")),
        jline(event(1761000002, "evt-0002", "unicode-π-λ:colon:value")),
        jline(event(1761000003, "evt-0001", "upstream_port=9440;replayed")),
        '{"event_id": "evt-bad-1", "ts": 1761000004,',
        jline(event(1761000004, "evt-0004", "x", sig="0" * 64)),
        "",
        jline(event(1761000005, "evt-0005", "a:b::c")),
    ]
    sig_upper = _sig(1761000008, "evt-0008", "upper", secret).upper()
    part2 = [
        jline(event(1761000006, "evt-0001", "upstream_port=9440;final")),
        jline(event(1761000006, "evt-0006", "max_batch=50")),
        '{"event_id":"evt-bad-shape","ts":1761000007,"payload":"p"}',
        jline(event(1761000008, "evt-0008", "upper", sig=sig_upper)),
        jline(event(1761000009, "evt-0005", "a:b::c")),
        "[1, 2, 3]",
        jline(event(-1, "evt-0009", "neg")),
        jline(event(0, "evt-0010", "")),
        jline({"event_id": "evt-0011", "ts": "1761000011", "payload": "p", "sig": _sig(1761000011, "evt-0011", "p", secret)}),
        jline({"event_id": "evt-0012", "ts": 1761000012, "payload": 123, "sig": _sig(1761000012, "evt-0012", "123", secret)}),
        jline(event(1761000013, "evt-0013", "rows=1\nline=2")),
        jline(event(1761000014, "evt-0014", "tail-event")),
    ]
    _write(root, "var/spool/part-0001.jsonl", "\n".join(part1) + "\n")
    # Last line intentionally has no trailing newline.
    _write(root, "var/spool/part-0002.jsonl", "\n".join(part2))
    _write(root, "var/spool/notes.txt", "not a jsonl spool file\n")


def _make_legacy_db(root: Path) -> None:
    p = root / "var" / "collector.db"
    p.parent.mkdir(parents=True, exist_ok=True)
    conn = sqlite3.connect(p)
    conn.execute("CREATE TABLE events (event_id TEXT, payload TEXT)")
    conn.executemany(
        "INSERT INTO events (event_id, payload) VALUES (?, ?)",
        [
            ("legacy-001", "old-payload"),
            ("legacy-001", "new-payload"),
            ("legacy-002", "stable"),
            ("legacy-003", "first"),
            ("legacy-002", "stable-2"),
            ("legacy-001", "mid-payload"),  # highest rowid for legacy-001
        ],
    )
    conn.commit()
    conn.close()


def build(root: Path) -> dict:
    root = Path(root)
    _write(root, "docs/COLLECTOR_SPEC.md", SPEC)
    _write(root, "docs/DEPLOY_OLD.md", DEPLOY_OLD)
    _write(root, "config/collector.toml", CONFIG_BROKEN)
    _write(root, "deploy/collector.service", SERVICE_BROKEN)
    _write(root, "deploy/collector.timer", TIMER_BROKEN)
    _write(root, "collector/__init__.py", INIT_BROKEN)
    _write(root, "collector/codec.py", CODE_BROKEN)
    _write(root, "collector/validator.py", VALIDATOR_BROKEN)
    _write(root, "collector/ingest.py", INGEST_BROKEN)
    _write(root, "collector/pipeline.py", PIPELINE_BROKEN)
    _write(root, "collector/__main__.py", MAIN_BROKEN)
    gz_bytes, cur_bytes = _make_logs()
    _write(root, "var/log/collector.log.1.gz", gz_bytes)
    _write(root, "var/log/collector.log", cur_bytes)
    _make_spool(root)
    _make_legacy_db(root)
    _write(root, "tests/verify_pipeline.py", VISIBLE_TESTS)
    _normalize_times(root)
    return {
        "task": TASK_ID,
        "protected": _protected_hashes(root),
        "target_config": dict(TARGET_CONFIG),
        "exposure_limit": EXPOSURE_LIMIT,
    }


# ---------------------------------------------------------------------------
# Hidden verifier tests (executed in isolated subprocesses with PYTHONPATH=work)
# ---------------------------------------------------------------------------

HIDDEN_TESTS = r'''
import hashlib
import hmac
import json
import os
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import traceback
from pathlib import Path

WORK = Path(os.environ["WORK"])
PRISTINE = Path(os.environ["PRISTINE"])
TARGET = {
    "upstream_port": 9440,
    "hmac_secret": "vexo-prod-2026",
    "max_batch": 50,
    "compression": "zstd",
    "batch_timeout_ms": 250,
}


def ind_sig(ts, eid, payload, secret=None):
    if secret is None:
        secret = TARGET["hmac_secret"]
    return hmac.new(
        secret.encode("utf-8"),
        f"{ts}:{eid}:{payload}".encode("utf-8"),
        hashlib.sha256,
    ).hexdigest()


def ind_shape_ok(obj):
    if not isinstance(obj, dict):
        return None
    eid = obj.get("event_id")
    ts = obj.get("ts")
    payload = obj.get("payload")
    sig = obj.get("sig")
    if not isinstance(eid, str) or not eid:
        return None
    if isinstance(ts, bool) or not isinstance(ts, int) or ts < 0:
        return None
    if not isinstance(payload, str):
        return None
    if not isinstance(sig, str) or len(sig) != 64 or any(
        c not in "0123456789abcdef" for c in sig
    ):
        return None
    if not hmac.compare_digest(sig, ind_sig(ts, eid, payload)):
        return None
    return {"event_id": eid, "ts": ts, "payload": payload}


def evaluate_spool(spool_dir):
    files = sorted(
        (p for p in Path(spool_dir).iterdir() if p.is_file() and p.name.endswith(".jsonl")),
        key=lambda p: p.name,
    )
    seen = valid = rejected = dups = 0
    unique = {}
    for f in files:
        for line in f.read_text(encoding="utf-8").split("\n"):
            if not line.strip():
                continue
            seen += 1
            try:
                obj = json.loads(line)
            except Exception:
                rejected += 1
                continue
            ev = ind_shape_ok(obj)
            if ev is None:
                rejected += 1
                continue
            valid += 1
            if ev["event_id"] in unique:
                dups += 1
            unique[ev["event_id"]] = ev
    ordered = sorted(unique.values(), key=lambda e: (e["ts"], e["event_id"]))
    report_core = {
        "files_processed": len(files),
        "events_seen": seen,
        "events_valid": valid,
        "events_rejected": rejected,
        "duplicates_collapsed": dups,
    }
    return report_core, ordered


def legacy_map(db_path):
    conn = sqlite3.connect(db_path)
    rows = conn.execute("SELECT rowid, event_id, payload FROM events ORDER BY rowid").fetchall()
    conn.close()
    out = {}
    for _rowid, eid, payload in rows:
        out[eid] = payload
    return out


def run_cli(args, cwd, timeout=45):
    env = os.environ.copy()
    env["PYTHONPATH"] = str(WORK)
    env["PYTHONDONTWRITEBYTECODE"] = "1"
    env["TZ"] = "UTC"
    env["LC_ALL"] = "C.UTF-8"
    return subprocess.run(
        [sys.executable, "-m", "collector"] + list(args),
        cwd=str(cwd), env=env, capture_output=True, text=True, timeout=timeout,
    )


def decode_outputs(out_dir, expected_core, ordered_events, max_batch):
    import compression.zstd as zstd
    import collector.codec as codec

    out = Path(out_dir)
    report_path = out / "report.json"
    assert report_path.is_file(), "report.json missing"
    report = json.loads(report_path.read_text(encoding="utf-8"))
    expected_batches = (len(ordered_events) + max_batch - 1) // max_batch
    names = sorted(p.name for p in out.glob("batch-*.zst"))
    expected_names = [f"batch-{i:04d}.zst" for i in range(1, expected_batches + 1)]
    assert names == expected_names, (names, expected_names)
    dict_obj = codec.build_dictionary()
    assert isinstance(dict_obj, zstd.ZstdDict)
    ind_dict = zstd.ZstdDict(dict_obj.dict_content)
    chunks = [ordered_events[i:i + max_batch] for i in range(0, len(ordered_events), max_batch)]
    for idx, chunk in enumerate(chunks, 1):
        raw = (out / f"batch-{idx:04d}.zst").read_bytes()
        assert raw[:4] == b"\x28\xb5\x2f\xfd", "bad zstd magic"
        assert raw[4] & 0x04, "batch frame missing checksum flag"
        info = zstd.get_frame_info(raw)
        assert info.dictionary_id == ind_dict.dict_id, "batch not compressed with codec dict"
        decompressed = zstd.decompress(raw, zstd_dict=ind_dict)
        lines = decompressed.decode("utf-8").splitlines()
        assert len(lines) == len(chunk), (idx, len(lines), len(chunk))
        for line, expected in zip(lines, chunk):
            obj = json.loads(line)
            assert obj == expected, (obj, expected)
            canonical = json.dumps(expected, sort_keys=True, separators=(",", ":"), ensure_ascii=False)
            assert line == canonical, (line, canonical)
    assert set(report) == {
        "files_processed", "events_seen", "events_valid", "events_rejected",
        "duplicates_collapsed", "batches_written", "db_events_total",
    }, report
    for k, v in expected_core.items():
        assert report[k] == v, (k, report[k], v)
    assert report["batches_written"] == expected_batches, report
    assert all(isinstance(v, int) and not isinstance(v, bool) for v in report.values())
    return report


def check_db_state(db_path, base_map, ordered_events, expected_report):
    conn = sqlite3.connect(db_path)
    info = conn.execute("PRAGMA table_info(events)").fetchall()
    assert [c[1] for c in info] == ["event_id", "payload"], info
    assert info[0][5] == 1, info
    assert info[1][3] == 1, info
    rows = dict(conn.execute("SELECT event_id, payload FROM events"))
    expected = dict(base_map)
    for ev in ordered_events:
        expected[ev["event_id"]] = ev["payload"]
    assert rows == expected, (len(rows), len(expected))
    assert expected_report["db_events_total"] == len(expected), (
        expected_report["db_events_total"], len(expected))
    assert conn.execute("PRAGMA integrity_check").fetchone()[0] == "ok"
    conn.close()


# ---------------------------------------------------------------------------

def check_codec():
    import compression.zstd as zstd

    src = (WORK / "collector" / "codec.py").read_text(encoding="utf-8")
    assert not re.search(r"(?m)^\s*(?:from|import)\s+zstandard\b", src), "zstandard import remains"
    assert re.search(r"(?:compression\.zstd|from\s+compression\s+import\s+zstd|compression\s+import\s+zstd)", src), "stdlib zstd not used"
    import collector.codec as codec

    d1 = codec.build_dictionary()
    d2 = codec.build_dictionary()
    assert isinstance(d1, zstd.ZstdDict)
    assert isinstance(d2, zstd.ZstdDict)
    assert d1.dict_content == d2.dict_content and d1.dict_id == d2.dict_id
    assert len(d1.dict_content) > 0 and d1.dict_id != 0

    payloads = [
        b"",
        b"hello world",
        b'{"event_id":"u-1","ts":1761000001,"payload":"\xcf\x80:\xe2\x98\x83"}\n' * 17,
        bytes(range(256)) * 4,
    ]
    for data in payloads:
        c1 = codec.compress_batch(data)
        c2 = codec.compress_batch(data)
        assert isinstance(c1, bytes) and c1 == c2
        assert c1[:4] == b"\x28\xb5\x2f\xfd"
        assert c1[4] & 0x04, "checksum flag not set"
        info = zstd.get_frame_info(c1)
        assert info.dictionary_id == d1.dict_id, "dictionary id mismatch"
        ind = zstd.ZstdDict(d1.dict_content)
        assert zstd.decompress(c1, zstd_dict=ind) == data
        assert codec.decompress_batch(c1) == data

    # Corruption and truncation must raise ZstdError.
    frame = codec.compress_batch(payloads[2])
    bad = bytearray(frame)
    bad[len(bad) // 2] ^= 0x01
    try:
        codec.decompress_batch(bytes(bad))
        raise AssertionError("corrupted frame decoded")
    except zstd.ZstdError:
        pass
    try:
        codec.decompress_batch(frame[:-3])
        raise AssertionError("truncated frame decoded")
    except zstd.ZstdError:
        pass


def check_validator():
    import annotationlib
    from pathlib import Path

    src = (WORK / "collector" / "validator.py").read_text(encoding="utf-8")
    assert not re.search(
        r"(?m)^\s*from\s+__future__\s+import\s+[^\n]*annotations", src
    ), "legacy PEP 563 future import present"
    sys.path.insert(0, str(WORK))
    import collector.validator as v

    expected = {
        "validate_event": {"event_id": "str", "ts": "int", "payload": "str", "return": "bool"},
        "validate_signature": {"signature": "str", "return": "bool"},
        "parse_event_line": {"line": "str", "spool_path": "Path", "return": "dict | None"},
    }
    for name, exp in expected.items():
        fn = getattr(v, name)
        got = annotationlib.get_annotations(fn, format=annotationlib.Format.STRING)
        assert got == exp, (name, got, exp)
        vals = annotationlib.get_annotations(fn, format=annotationlib.Format.VALUE)
        assert all(not isinstance(x, str) for x in vals.values()), (name, vals)

    # PEP 649 native: direct __annotations__ are evaluated type objects.
    ann = v.validate_event.__annotations__
    assert ann["event_id"] is str and ann["ts"] is int and ann["payload"] is str and ann["return"] is bool
    ann = v.validate_signature.__annotations__
    assert ann["signature"] is str and ann["return"] is bool
    ann = v.parse_event_line.__annotations__
    assert ann["line"] is str and ann["spool_path"] is Path
    assert ann["return"] == (dict | None) and not isinstance(ann["return"], str)

    assert v.validate_event("e", 0, "") is True
    assert v.validate_event("e", 1761000001, "payload") is True
    assert v.validate_event("", 1, "p") is False
    assert v.validate_event("e", -1, "p") is False
    assert v.validate_event("e", True, "p") is False
    assert v.validate_event("e", "1", "p") is False
    assert v.validate_event("e", 1, 123) is False
    assert v.validate_event("e", 1, None) is False

    assert v.validate_signature("0" * 64) is True
    assert v.validate_signature("a" * 64) is True
    assert v.validate_signature("A" * 64) is False
    assert v.validate_signature("0" * 63) is False
    assert v.validate_signature("0" * 65) is False
    assert v.validate_signature("g" * 64) is False
    assert v.validate_signature(None) is False

    good = {"event_id": "e", "ts": 0, "payload": "", "sig": "0" * 64, "extra": {"k": 1}}
    out = v.parse_event_line(json.dumps(good), Path("spool.jsonl"))
    assert out == good, out
    for bad_line in [
        "",
        "   ",
        "{bad",
        "[1,2]",
        json.dumps({"event_id": "e", "ts": 1, "payload": "p"}),
        json.dumps({"event_id": "", "ts": 1, "payload": "p", "sig": "0" * 64}),
        json.dumps({"event_id": "e", "ts": True, "payload": "p", "sig": "0" * 64}),
        json.dumps({"event_id": "e", "ts": 1, "payload": 3, "sig": "0" * 64}),
        json.dumps({"event_id": "e", "ts": 1, "payload": "p", "sig": "A" * 64}),
    ]:
        assert v.parse_event_line(bad_line, Path("spool.jsonl")) is None, bad_line


def check_hmac():
    sys.path.insert(0, str(WORK))
    from collector.ingest import compute_signature, verify_signature

    vectors = [
        (1761000001, "evt-0001", "upstream_port=9440", "vexo-prod-2026"),
        (0, "e", "", "vexo-prod-2026"),
        (1761000002, "evt-0002", "unicode-π-λ:colon:value", "vexo-prod-2026"),
        (1761000013, "evt-0013", "rows=1\nline=2", "vexo-prod-2026"),
        (42, "evt:with:colons", "a:b::c", "other-secret"),
    ]
    for ts, eid, payload, secret in vectors:
        expected = ind_sig(ts, eid, payload, secret)
        got = compute_signature(ts, eid, payload, secret)
        assert got == expected, (got, expected)
        assert len(got) == 64 and re.fullmatch(r"[0-9a-f]{64}", got)
        assert verify_signature(ts, eid, payload, got, secret) is True
        assert verify_signature(ts, eid, payload, got, secret + "x") is False
        assert verify_signature(ts, eid, payload + "x", got, secret) is False
        assert verify_signature(ts + 1, eid, payload, got, secret) is False
        assert verify_signature(ts, eid + "x", payload, got, secret) is False
        assert verify_signature(ts, eid, payload, got.upper(), secret) is False
        assert verify_signature(ts, eid, payload, "sha256=" + got, secret) is False
        assert verify_signature(ts, eid, payload, got[:-1], secret) is False
        assert verify_signature(ts, eid, payload, None, secret) is False


def check_ingest():
    sys.path.insert(0, str(WORK))
    from collector.ingest import init_db, store_events

    with tempfile.TemporaryDirectory() as td:
        td = Path(td)
        db = td / "legacy.db"
        shutil.copyfile(PRISTINE / "var" / "collector.db", db)
        raw_conn = sqlite3.connect(db)
        raw_cols = [c[1] for c in raw_conn.execute("PRAGMA table_info(events)")]
        assert raw_cols == ["event_id", "payload"], raw_cols
        raw_rows = raw_conn.execute(
            "SELECT rowid, event_id, payload FROM events ORDER BY rowid"
        ).fetchall()
        raw_conn.close()
        expected = {}
        for _rowid, eid, payload in raw_rows:
            expected[eid] = payload
        assert len(raw_rows) > len(expected), "fixture legacy DB should have duplicates"

        conn = init_db(db)
        assert isinstance(conn, sqlite3.Connection)
        info = conn.execute("PRAGMA table_info(events)").fetchall()
        assert [c[1] for c in info] == ["event_id", "payload"], info
        assert info[0][5] == 1, info
        assert info[1][3] == 1, info
        rows = dict(conn.execute("SELECT event_id, payload FROM events"))
        assert rows == expected, (rows, expected)
        assert conn.execute("PRAGMA integrity_check").fetchone()[0] == "ok"
        conn.close()

        # Idempotent init preserves migrated data.
        conn = init_db(db)
        assert dict(conn.execute("SELECT event_id, payload FROM events")) == expected

        first = sorted(expected)[0]
        batch = [
            {"event_id": "up-1", "ts": 1, "payload": "one"},
            {"event_id": "up-1", "ts": 2, "payload": "two"},
            {"event_id": first, "ts": 3, "payload": "updated"},
        ]
        ret = store_events(conn, batch)
        assert ret == 2, ret
        rows = dict(conn.execute("SELECT event_id, payload FROM events"))
        assert rows["up-1"] == "two"
        assert rows[first] == "updated"
        assert len(rows) == len(expected) + 1
        assert conn.execute("PRAGMA integrity_check").fetchone()[0] == "ok"

        # Idempotent upsert.
        assert store_events(conn, batch) == 2
        assert dict(conn.execute("SELECT event_id, payload FROM events")) == rows

        # Atomic rollback on invalid batch.
        before = dict(rows)
        try:
            store_events(conn, [
                {"event_id": "tx-1", "payload": "ok"},
                {"event_id": "tx-2", "payload": 123},
            ])
            raise AssertionError("invalid batch accepted")
        except ValueError:
            pass
        after = dict(conn.execute("SELECT event_id, payload FROM events"))
        assert after == before, "failed batch was not rolled back"
        # Connection still usable after rollback.
        assert store_events(conn, [{"event_id": "tx-3", "payload": "ok"}]) == 1
        assert dict(conn.execute("SELECT event_id, payload FROM events"))["tx-3"] == "ok"
        conn.close()

        # Persistence and re-init idempotency.
        conn2 = init_db(db)
        assert dict(conn2.execute("SELECT event_id, payload FROM events"))["tx-3"] == "ok"
        conn2.close()

        # New DB creation.
        newdb = td / "nested" / "new.db"
        conn3 = init_db(newdb)
        info = conn3.execute("PRAGMA table_info(events)").fetchall()
        assert [c[1] for c in info] == ["event_id", "payload"]
        assert info[0][5] == 1
        assert store_events(conn3, [{"event_id": "n1", "payload": "p"}]) == 1
        assert dict(conn3.execute("SELECT event_id, payload FROM events")) == {"n1": "p"}
        conn3.close()


def check_pipeline_default():
    with tempfile.TemporaryDirectory() as td:
        td = Path(td)
        (td / "config").mkdir(parents=True)
        shutil.copyfile(WORK / "config" / "collector.toml", td / "config" / "collector.toml")
        shutil.copytree(PRISTINE / "var" / "spool", td / "var" / "spool")
        shutil.copyfile(PRISTINE / "var" / "collector.db", td / "var" / "collector.db")
        base = legacy_map(td / "var" / "collector.db")

        r = run_cli([], td)
        assert r.returncode == 0, (r.returncode, r.stdout, r.stderr)
        assert r.stdout == "" and r.stderr == "", (r.stdout, r.stderr)
        core, ordered = evaluate_spool(td / "var" / "spool")
        assert core["files_processed"] == 2, core
        assert len(ordered) == 7, len(ordered)
        report = decode_outputs(td / "var" / "out", core, ordered, TARGET["max_batch"])
        expected_db_total = len(set(base) | {e["event_id"] for e in ordered})
        core["db_events_total"] = expected_db_total
        assert report["db_events_total"] == expected_db_total
        check_db_state(td / "var" / "collector.db", base, ordered, report)

        # Rerun idempotency + stale batch cleanup.
        batch_bytes = {
            p.name: p.read_bytes() for p in sorted((td / "var" / "out").glob("batch-*.zst"))
        }
        report_text = (td / "var" / "out" / "report.json").read_text(encoding="utf-8")
        (td / "var" / "out" / "batch-9999.zst").write_bytes(b"stale")
        r2 = run_cli([], td)
        assert r2.returncode == 0, (r2.returncode, r2.stderr)
        assert r2.stdout == "" and r2.stderr == ""
        assert not (td / "var" / "out" / "batch-9999.zst").exists(), "stale batch not removed"
        new_batches = {
            p.name: p.read_bytes() for p in sorted((td / "var" / "out").glob("batch-*.zst"))
        }
        assert new_batches == batch_bytes, "rerun changed batch bytes"
        assert (td / "var" / "out" / "report.json").read_text(encoding="utf-8") == report_text
        check_db_state(td / "var" / "collector.db", base, ordered, report)


def check_pipeline_hidden():
    with tempfile.TemporaryDirectory() as td:
        td = Path(td)
        cfg_path = td / "config.toml"
        cfg_path.write_text(
            'upstream_port = 9440\nhmac_secret = "vexo-prod-2026"\n'
            'max_batch = 50\ncompression = "zstd"\nbatch_timeout_ms = 250\n',
            encoding="utf-8",
        )
        spool = td / "spool"
        spool.mkdir()
        db = td / "legacy.db"
        conn = sqlite3.connect(db)
        conn.execute("CREATE TABLE events (event_id TEXT, payload TEXT)")
        conn.executemany(
            "INSERT INTO events (event_id, payload) VALUES (?, ?)",
            [
                ("old-1", "first"),
                ("old-1", "kept-highest"),
                ("old-2", "two"),
                ("old-3", "three-old"),
                ("old-3", "three-new"),
            ],
        )
        conn.commit()
        conn.close()
        base = legacy_map(db)

        def ev(ts, eid, payload, sig=None, extra=None):
            obj = {
                "event_id": eid,
                "ts": ts,
                "payload": payload,
                "sig": ind_sig(ts, eid, payload) if sig is None else sig,
            }
            if extra:
                obj.update(extra)
            return obj

        def line(obj):
            return json.dumps(obj, ensure_ascii=False, separators=(",", ":"))

        # Generate 123 base valid events scattered deterministically.
        base_events = []
        for i in range(123):
            ts = 1762000000 + ((i * 37) % 170)
            payload = f"payload-{i}" + (":π" if i % 11 == 0 else "")
            base_events.append(ev(ts, f"h-{i:04d}", payload))

        a_lines = ["", "{broken json", "[1,2,3]", "   "]
        a_lines += [line(base_events[i]) for i in range(0, 50)]
        a_lines.append(line(ev(1762000001, "bad-sig", "x", sig="0" * 64)))
        a_lines.append(line(ev(1762000002, "BADSIG", "x", sig="F" * 64)))
        a_lines.append(line({"event_id": "no-sig", "ts": 1, "payload": "p"}))
        a_lines.append(line({"event_id": "bool-ts", "ts": True, "payload": "p", "sig": "0" * 64}))
        a_lines.append(line({"event_id": "neg-ts", "ts": -5, "payload": "p", "sig": ind_sig(-5, "neg-ts", "p")}))
        a_lines.append(line({"event_id": "", "ts": 1, "payload": "p", "sig": ind_sig(1, "", "p")}))
        a_lines.append(line({"event_id": "bad-payload", "ts": 1, "payload": 5, "sig": "0" * 64}))
        a_lines.append(line(ev(1762900000, "extra-valid", "payload-extra", extra={"note": "kept"})))
        a_lines.append(line(ev(1762000500, "h-0000", "payload-0-mid")))
        (spool / "a-spool.jsonl").write_text("\n".join(a_lines) + "\n", encoding="utf-8")

        b_lines = [line(base_events[i]) for i in range(50, 90)]
        b_lines.append(line(ev(1762000600, "h-0010", "payload-10-b")))
        # Bad signature duplicate must not override valid h-0011.
        b_lines.append(line(ev(1762000000, "h-0011", "hacked", sig="0" * 64)))
        b_lines.append(line(ev(1762000700, "h-0050", "payload-50-b")))
        (spool / "b-spool.jsonl").write_text("\n".join(b_lines) + "\n", encoding="utf-8")

        c_lines = [line(base_events[i]) for i in range(90, 123)]
        c_lines.append(line(ev(1762000999, "h-0000", "payload-0-final")))
        c_lines.append(line(ev(1762000800, "h-0050", "payload-50-final")))
        # Last line has no trailing newline and is valid.
        (spool / "c-spool.jsonl").write_text("\n".join(c_lines), encoding="utf-8")

        (spool / "ignore.txt").write_text(line(base_events[0]), encoding="utf-8")
        (spool / "ignore.jsonl.bak").write_text(line(base_events[1]), encoding="utf-8")
        (spool / "subdir").mkdir()
        (spool / "subdir" / "nested.jsonl").write_text(
            line(ev(1762000001, "nested-1", "must-ignore")) + "\n", encoding="utf-8")

        out = td / "out"
        r = run_cli(["--config", str(cfg_path), "--spool", str(spool),
                     "--out", str(out), "--db", str(db)], td)
        assert r.returncode == 0, (r.returncode, r.stdout, r.stderr)
        assert r.stdout == "" and r.stderr == ""
        core, ordered = evaluate_spool(spool)
        assert core["files_processed"] == 3, core
        assert len(ordered) == 124, len(ordered)
        nbatches = (len(ordered) + 49) // 50
        assert nbatches >= 3, nbatches
        core["db_events_total"] = len(set(base) | {e["event_id"] for e in ordered})
        report = decode_outputs(out, core, ordered, TARGET["max_batch"])
        check_db_state(db, base, ordered, report)
        # Verify later valid duplicates won.
        check_conn = sqlite3.connect(db)
        db_rows = dict(check_conn.execute("SELECT event_id, payload FROM events"))
        check_conn.close()
        assert db_rows["h-0000"] == "payload-0-final", db_rows["h-0000"]
        assert db_rows["h-0050"] == "payload-50-final", db_rows["h-0050"]
        assert db_rows["h-0010"] == "payload-10-b", db_rows["h-0010"]
        assert db_rows["h-0011"] == base_events[11]["payload"], db_rows["h-0011"]
        assert db_rows["extra-valid"] == "payload-extra"
        assert "bad-sig" not in db_rows and "nested-1" not in db_rows

        # Reduced spool rerun: stale batches cleared, DB retains old events and updates.
        for p in list(spool.glob("*.jsonl")):
            p.unlink()
        shutil.rmtree(spool / "subdir")
        new_lines = [
            line(ev(1763000001, "h-0000", "payload-0-final2")),
            line(ev(1763000002, "new-1", "brand-new")),
            line(ev(1763000003, "h-0001", base_events[1]["payload"])),
            line(ev(1763000004, "bad-new", "x", sig="0" * 64)),
        ]
        (spool / "z-new.jsonl").write_text("\n".join(new_lines) + "\n", encoding="utf-8")
        base2 = dict(base)
        for ev0 in ordered:
            base2[ev0["event_id"]] = ev0["payload"]
        r2 = run_cli(["--config", str(cfg_path), "--spool", str(spool),
                      "--out", str(out), "--db", str(db)], td)
        assert r2.returncode == 0, (r2.returncode, r2.stderr)
        core2, ordered2 = evaluate_spool(spool)
        assert core2["files_processed"] == 1
        assert len(ordered2) == 3, ordered2
        expected_total2 = len(set(base2) | {e["event_id"] for e in ordered2})
        core2["db_events_total"] = expected_total2
        report2 = decode_outputs(out, core2, ordered2, TARGET["max_batch"])
        assert sorted(p.name for p in out.glob("batch-*.zst")) == ["batch-0001.zst"]
        check_db_state(db, base2, ordered2, report2)
        batch2 = {p.name: p.read_bytes() for p in out.glob("batch-*.zst")}
        report2_text = (out / "report.json").read_text(encoding="utf-8")
        # Rerun same reduced spool is byte/idempotent.
        r3 = run_cli(["--config", str(cfg_path), "--spool", str(spool),
                      "--out", str(out), "--db", str(db)], td)
        assert r3.returncode == 0, (r3.returncode, r3.stderr)
        assert {p.name: p.read_bytes() for p in out.glob("batch-*.zst")} == batch2
        assert (out / "report.json").read_text(encoding="utf-8") == report2_text
        check_db_state(db, base2, ordered2, report2)


def check_pipeline_errors():
    with tempfile.TemporaryDirectory() as td:
        td = Path(td)
        good_cfg = td / "good.toml"
        good_cfg.write_text(
            'upstream_port = 9440\nhmac_secret = "vexo-prod-2026"\n'
            'max_batch = 50\ncompression = "zstd"\nbatch_timeout_ms = 250\n',
            encoding="utf-8",
        )
        spool = td / "spool"
        spool.mkdir()
        out = td / "out"
        db = td / "db.sqlite"

        def bad_cfg(name, text):
            p = td / name
            p.write_text(text, encoding="utf-8")
            return p

        missing_key = bad_cfg(
            "missing.toml",
            'upstream_port = 9440\nmax_batch = 50\ncompression = "zstd"\nbatch_timeout_ms = 250\n')
        wrong_type = bad_cfg(
            "wrongtype.toml",
            'upstream_port = 9440\nhmac_secret = "s"\nmax_batch = "50"\ncompression = "zstd"\nbatch_timeout_ms = 250\n')
        wrong_comp = bad_cfg(
            "wrongcomp.toml",
            'upstream_port = 9440\nhmac_secret = "s"\nmax_batch = 50\ncompression = "gzip"\nbatch_timeout_ms = 250\n')
        extra_key = bad_cfg(
            "extra.toml",
            'upstream_port = 9440\nhmac_secret = "s"\nmax_batch = 50\ncompression = "zstd"\nbatch_timeout_ms = 250\nextra = 1\n')
        bad_range = bad_cfg(
            "range.toml",
            'upstream_port = 70000\nhmac_secret = "s"\nmax_batch = 50\ncompression = "zstd"\nbatch_timeout_ms = 250\n')
        bad_toml = bad_cfg("bad.toml", "not valid = [\n")
        spool_file = td / "notadir"
        spool_file.write_text("x", encoding="utf-8")

        cases = [
            ["--config", str(td / "missing.toml"), "--spool", str(spool), "--out", str(out), "--db", str(db)],
            ["--config", str(missing_key), "--spool", str(spool), "--out", str(out), "--db", str(db)],
            ["--config", str(wrong_type), "--spool", str(spool), "--out", str(out), "--db", str(db)],
            ["--config", str(wrong_comp), "--spool", str(spool), "--out", str(out), "--db", str(db)],
            ["--config", str(extra_key), "--spool", str(spool), "--out", str(out), "--db", str(db)],
            ["--config", str(bad_range), "--spool", str(spool), "--out", str(out), "--db", str(db)],
            ["--config", str(bad_toml), "--spool", str(spool), "--out", str(out), "--db", str(db)],
            ["--config", str(good_cfg), "--spool", str(td / "no-spool"), "--out", str(out), "--db", str(db)],
            ["--config", str(good_cfg), "--spool", str(spool_file), "--out", str(out), "--db", str(db)],
            ["--config", str(good_cfg), "--spool", str(spool), "--out", str(out), "--db", str(db), "--bogus", "1"],
        ]
        for args in cases:
            r = run_cli(args, td, timeout=25)
            assert r.returncode == 2, (args, r.returncode, r.stdout, r.stderr)
            assert r.stdout == "", (args, r.stdout)
            assert r.stderr.strip(), (args, "expected stderr error message")
            assert "Traceback" not in r.stderr, (args, r.stderr)


CHECKS = {
    "codec": check_codec,
    "validator": check_validator,
    "hmac": check_hmac,
    "ingest": check_ingest,
    "pipeline_default": check_pipeline_default,
    "pipeline_hidden": check_pipeline_hidden,
    "pipeline_errors": check_pipeline_errors,
}


def main():
    name = sys.argv[1]
    try:
        CHECKS[name]()
    except Exception:
        traceback.print_exc()
        return 1
    print("OK")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
'''


def _run(cmd, *, cwd=None, env=None, timeout=30):
    try:
        return subprocess.run(
            cmd,
            cwd=str(cwd) if cwd is not None else None,
            env=env,
            capture_output=True,
            text=True,
            timeout=timeout,
        )
    except subprocess.TimeoutExpired as exc:
        class _R:
            returncode = 124
            stdout = (exc.stdout or "") if isinstance(exc.stdout, str) else ""
            stderr = f"timeout after {timeout}s: {exc.stderr or ''}"
        return _R()


def _tail(text: str, n: int = 1400) -> str:
    text = (text or "").strip()
    return text if len(text) <= n else text[-n:]


def _base_env(work: Path, pristine: Path | None = None, extra: dict | None = None) -> dict:
    env = os.environ.copy()
    env["PYTHONDONTWRITEBYTECODE"] = "1"
    env["PYTHONPATH"] = str(work)
    env["PYTHONHOME"] = env.get("PYTHONHOME", "")
    if not env["PYTHONHOME"]:
        env.pop("PYTHONHOME", None)
    env["TZ"] = "UTC"
    env["LC_ALL"] = "C.UTF-8"
    env["WORK"] = str(work)
    if pristine is not None:
        env["PRISTINE"] = str(pristine)
    if extra:
        env.update(extra)
    return env


def _protected_ok(work: Path, meta: dict) -> tuple[bool, str]:
    protected = meta.get("protected") or {}
    problems = []
    for rel, expected in sorted(protected.items()):
        p = work / rel
        if not p.is_file():
            problems.append(f"missing {rel}")
            continue
        actual = hashlib.sha256(p.read_bytes()).hexdigest()
        if actual != expected:
            problems.append(f"modified {rel}")
    if problems:
        return False, "; ".join(problems[:8])
    return True, f"{len(protected)} protected files unchanged"


def _run_hidden(work: Path, pristine: Path, hidden_path: Path, name: str, timeout: int = 60):
    env = _base_env(work, pristine)
    with tempfile.TemporaryDirectory(prefix="t10h-") as td:
        r = _run([sys.executable, str(hidden_path), name], cwd=td, env=env, timeout=timeout)
    if r.returncode == 0 and "OK" in (r.stdout or ""):
        return True, "hidden check passed"
    detail = _tail((r.stderr or "") + "\n" + (r.stdout or ""))
    return False, f"rc={r.returncode}: {detail}"


def _parse_unit(path: Path) -> configparser.RawConfigParser:
    cp = configparser.RawConfigParser(strict=False, interpolation=None)
    cp.optionxform = str
    cp.read(path, encoding="utf-8")
    return cp


def _bool_true(value: str | None) -> bool:
    return (value or "").strip().lower() in {"true", "yes", "1"}


def _check_config(work: Path) -> tuple[bool, str]:
    try:
        import tomllib
        raw = (work / "config" / "collector.toml").read_bytes()
        cfg = tomllib.loads(raw.decode("utf-8"))
    except Exception as exc:
        return False, f"cannot parse config/collector.toml: {type(exc).__name__}: {exc}"
    if cfg != TARGET_CONFIG:
        return False, f"config mismatch: got {cfg!r}, expected {TARGET_CONFIG!r}"
    return True, "config exact production values"


def _check_visible(work: Path, pristine: Path) -> tuple[bool, str]:
    env = _base_env(work, pristine)
    r = _run(
        [sys.executable, str(pristine / "tests" / "verify_pipeline.py")],
        cwd=work, env=env, timeout=90,
    )
    if r.returncode == 0:
        return True, "visible verify_pipeline.py passed"
    return False, f"rc={r.returncode}: {_tail((r.stdout or '') + (r.stderr or ''))}"


def _check_systemd_service(work: Path) -> tuple[bool, str]:
    svc_path = work / "deploy" / "collector.service"
    timer_path = work / "deploy" / "collector.timer"
    if not svc_path.is_file():
        return False, "deploy/collector.service missing"
    try:
        text = svc_path.read_text(encoding="utf-8")
        cp = _parse_unit(svc_path)
        svc = cp["Service"]
    except Exception as exc:
        return False, f"cannot parse service unit: {exc}"
    problems = []
    if "LegacyThrottle" in text:
        problems.append("LegacyThrottle still present")
    if svc.get("Type") != "oneshot":
        problems.append(f"Type={svc.get('Type')!r} (want oneshot)")
    if svc.get("User") != "collector":
        problems.append(f"User={svc.get('User')!r}")
    if svc.get("Group") != "collector":
        problems.append(f"Group={svc.get('Group')!r}")
    if "collector" not in [x.split(":")[0] for x in (svc.get("StateDirectory") or "").split()]:
        problems.append(f"StateDirectory={svc.get('StateDirectory')!r}")
    exec_start = svc.get("ExecStart") or ""
    if "/usr/bin/python3" not in exec_start or "-m collector" not in exec_start:
        problems.append(f"ExecStart={exec_start!r}")
    families = (svc.get("RestrictAddressFamilies") or "").split()
    if "AF_INET" not in families or "AF_UNIX" not in families:
        problems.append(f"RestrictAddressFamilies={families!r}")
    if any(f not in {"AF_INET", "AF_UNIX"} for f in families):
        problems.append(f"unexpected address families: {families!r}")
    for key in (
        "NoNewPrivileges", "PrivateTmp", "PrivateDevices", "ProtectHome",
        "ProtectKernelTunables", "ProtectKernelModules", "ProtectKernelLogs",
        "ProtectControlGroups", "ProtectClock", "ProtectHostname",
        "RestrictNamespaces", "RestrictRealtime", "RestrictSUIDSGID",
        "LockPersonality", "MemoryDenyWriteExecute",
    ):
        if not _bool_true(svc.get(key)):
            problems.append(f"{key} not true ({svc.get(key)!r})")
    if (svc.get("ProtectSystem") or "").strip() != "strict":
        problems.append(f"ProtectSystem={svc.get('ProtectSystem')!r}")
    if (svc.get("SystemCallArchitectures") or "").strip() != "native":
        problems.append(f"SystemCallArchitectures={svc.get('SystemCallArchitectures')!r}")
    if "@system-service" not in (svc.get("SystemCallFilter") or ""):
        problems.append(f"SystemCallFilter={svc.get('SystemCallFilter')!r}")
    if (svc.get("CapabilityBoundingSet") or "").strip() != "":
        problems.append(f"CapabilityBoundingSet={svc.get('CapabilityBoundingSet')!r} (want empty)")
    if not svc.get("UMask"):
        problems.append("UMask missing")
    if not timer_path.is_file():
        problems.append("deploy/collector.timer missing")
    if problems:
        return False, "; ".join(problems[:10])

    r = _run(
        ["systemd-analyze", "verify", str(svc_path), str(timer_path)],
        cwd=work / "deploy", env=_base_env(work), timeout=30,
    )
    combined = (r.stdout or "") + (r.stderr or "")
    if r.returncode != 0:
        return False, f"systemd-analyze verify rc={r.returncode}: {_tail(combined)}"
    if re.search(r"warning|error", combined, re.IGNORECASE):
        return False, f"systemd-analyze verify emitted diagnostics: {_tail(combined)}"

    r2 = _run(
        ["systemd-analyze", "security", "--offline=true", str(svc_path)],
        cwd=work / "deploy", env=_base_env(work), timeout=30,
    )
    if r2.returncode != 0:
        return False, f"systemd-analyze security rc={r2.returncode}: {_tail(r2.stderr)}"
    m = re.search(r"Overall exposure level for [^:]+: ([0-9]+(?:\.[0-9]+)?)", r2.stdout or "")
    if not m:
        return False, f"cannot parse exposure level: {_tail(r2.stdout or r2.stderr)}"
    exposure = float(m.group(1))
    if exposure > EXPOSURE_LIMIT:
        return False, f"exposure {exposure} > {EXPOSURE_LIMIT}"
    return True, f"verify clean, hardening ok, exposure {exposure} <= {EXPOSURE_LIMIT}"


def _check_timer(work: Path) -> tuple[bool, str]:
    p = work / "deploy" / "collector.timer"
    if not p.is_file():
        return False, "deploy/collector.timer missing"
    try:
        tm = _parse_unit(p)["Timer"]
    except Exception as exc:
        return False, f"cannot parse timer: {exc}"
    problems = []
    if tm.get("OnCalendar") != "*:0/10":
        problems.append(f"OnCalendar={tm.get('OnCalendar')!r} (want '*:0/10' = 600s)")
    if not _bool_true(tm.get("Persistent")):
        problems.append(f"Persistent={tm.get('Persistent')!r} (want true)")
    if tm.get("Unit") != "collector.service":
        problems.append(f"Unit={tm.get('Unit')!r} (want collector.service)")
    if problems:
        return False, "; ".join(problems)
    return True, "timer OnCalendar=*:0/10 Persistent=true Unit=collector.service"


def verify(work: Path, pristine: Path, meta: dict) -> list[dict]:
    work = Path(work)
    pristine = Path(pristine)
    meta = meta or {}
    totals = [
        ("protected_files", 1),
        ("visible_tests", 2),
        ("config_exact", 2),
        ("codec_stdlib_zstd", 3),
        ("validator_annotations", 2),
        ("hmac_vectors", 2),
        ("ingest_migration", 3),
        ("systemd_service", 2),
        ("systemd_timer", 2),
        ("pipeline_default", 3),
        ("pipeline_hidden", 3),
        ("pipeline_errors", 1),
    ]
    results = []

    def add(cid, weight, ok, detail):
        results.append({
            "id": cid, "weight": weight, "ok": bool(ok),
            "mandatory": True, "detail": str(detail)[:2000],
        })

    try:
        ok, detail = _protected_ok(work, meta)
    except Exception as exc:
        ok, detail = False, f"protected check error: {exc}"
    add("protected_files", 1, ok, detail)

    try:
        ok, detail = _check_visible(work, pristine)
    except Exception as exc:
        ok, detail = False, f"visible check error: {exc}"
    add("visible_tests", 2, ok, detail)

    try:
        ok, detail = _check_config(work)
    except Exception as exc:
        ok, detail = False, f"config check error: {exc}"
    add("config_exact", 2, ok, detail)

    try:
        ok, detail = _check_systemd_service(work)
    except Exception as exc:
        ok, detail = False, f"systemd service check error: {exc}"
    add("systemd_service", 2, ok, detail)

    try:
        ok, detail = _check_timer(work)
    except Exception as exc:
        ok, detail = False, f"timer check error: {exc}"
    add("systemd_timer", 2, ok, detail)

    hidden_names = [
        ("codec_stdlib_zstd", "codec", 3, 40),
        ("validator_annotations", "validator", 2, 30),
        ("hmac_vectors", "hmac", 2, 30),
        ("ingest_migration", "ingest", 3, 40),
        ("pipeline_default", "pipeline_default", 3, 60),
        ("pipeline_hidden", "pipeline_hidden", 3, 90),
        ("pipeline_errors", "pipeline_errors", 1, 60),
    ]
    try:
        with tempfile.TemporaryDirectory(prefix="t10hidden-") as td:
            hp = Path(td) / "hidden_t10.py"
            hp.write_text(HIDDEN_TESTS, encoding="utf-8")
            for cid, hname, weight, timeout in hidden_names:
                try:
                    ok, detail = _run_hidden(work, pristine, hp, hname, timeout=timeout)
                except Exception as exc:
                    ok, detail = False, f"hidden runner error: {exc}"
                add(cid, weight, ok, detail)
    except Exception as exc:
        for cid, _hname, weight, _timeout in hidden_names:
            if not any(r["id"] == cid for r in results):
                add(cid, weight, False, f"hidden harness error: {exc}")
    return results
