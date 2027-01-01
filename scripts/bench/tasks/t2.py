"""Task 2 fixture and verifier: multi-format billing reconciliation CLI.

The fixture contains a deliberately broken ``billing`` package, contract
inputs (CSV invoices, JSONL payments, TOML tax schedules), a visible test
subset, and ``SPEC.md``.  The verifier recomputes exact outputs with its own
oracle, runs hidden alternate datasets, checks determinism and exit-code
behavior, and never trusts agent-modified tests.
"""

from __future__ import annotations

import csv
import datetime
import decimal
import hashlib
import io
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

TASK_ID = "t2"
TITLE = "Multi-format billing reconciliation CLI"
PROMPT = (
    "Billing reconciliation is wrong and crashes on real exports. Read "
    "`SPEC.md`; fix the `billing/` package and make `run_report.sh` and the "
    "tests pass. Handle the documented CSV, JSONL payments, tax schedules, "
    "Decimal rounding, dedup/tie-break, output schema and exit codes. Do not "
    "modify `tests/`."
)
TIMEOUT_S = 360
PROTECTED = [
    "tests/**/*",
    "tests/*",
    "SPEC.md",
    "config/**/*",
    "config/*",
    "data/**/*",
    "data/*",
    "run_report.sh",
]
requires = ["python3"]

INPUT_COLUMNS = [
    "invoice_id",
    "region",
    "invoice_date",
    "quantity",
    "unit_price",
    "discount_pct",
    "currency",
    "updated_at",
    "memo",
]
OUTPUT_COLUMNS = [
    "invoice_id",
    "region",
    "invoice_date",
    "quantity",
    "unit_price",
    "discount_pct",
    "currency",
    "updated_at",
    "subtotal",
    "tax",
    "total",
    "paid",
    "balance",
    "status",
]

SPEC = r'''# Billing reconciliation specification

## Command

The CLI is invoked from the repository root as:

```
python3 -m billing.cli --invoices <csv> --payments <jsonl> --config <toml> --out <dir>
```

All four options are required. `run_report.sh` invokes the CLI on the default
fixture inputs (`data/invoices.csv`, `data/payments.jsonl`,
`config/tax_rates.toml`) and writes to `out/`.

The following files are contract inputs and must not be modified: `tests/`,
`SPEC.md`, `data/`, `config/`, and `run_report.sh`.

## Tax schedule config (TOML)

The config file has a top-level array named `rates` of tables:

```toml
[[rates]]
region = "US"
effective_from = "2025-01-01"
rate = "0.0500"
```

Each entry must have `region` (non-empty string, trimmed), `effective_from`
(a valid ISO date `YYYY-MM-DD`), and `rate` (a decimal string between `0` and
`1` inclusive). Duplicate `(region, effective_from)` pairs are a config error.
The region match is exact and case-sensitive after trimming the invoice field.

For an invoice with region `R` and `invoice_date` `D`, choose the entry for `R`
with the greatest `effective_from <= D` (inclusive). If no entry applies, the
invoice row is skipped as an unknown/missing tax region.

## Invoices CSV

- UTF-8 with an optional UTF-8 BOM at the start of the file.
- Delimiter `;`, standard CSV quoting: quoted fields may contain `;`, escaped
  quotes written as `""`, and embedded newlines.
- The header must be the exact nine columns in this order after trimming
  surrounding whitespace from each header cell (case-sensitive):
  `invoice_id;region;invoice_date;quantity;unit_price;discount_pct;currency;updated_at;memo`
- Blank physical lines (completely empty or whitespace-only outside quoted
  fields) are ignored and are not counted in any skip counter.
- Trim leading/trailing whitespace from every data field.
- Each non-blank data row must have exactly 9 fields. A row is invalid and
  counted once in `skipped_invoice_rows` if any of the following fails:
  - `invoice_id` is a non-empty string.
  - `region` is non-empty and resolves to a tax schedule for `invoice_date`.
  - `invoice_date` is a valid calendar date formatted exactly `YYYY-MM-DD`.
  - `quantity` is an integer written with an optional leading `+` or `-`
    followed by one or more decimal digits. Negative quantities are refunds and
    are allowed.
  - `unit_price` is a finite, non-negative decimal string in plain notation
    (e.g. `19.99`, `20`, `.5`), with no exponent.
  - `discount_pct` is a finite decimal string in plain notation from `0`
    through `100` inclusive.
  - `currency` is three ASCII letters; it is normalized to uppercase.
  - `updated_at` is an ISO 8601 timestamp with an explicit timezone: exactly
    `YYYY-MM-DDTHH:MM:SS`, optional fractional seconds `.digits`, then either
    `Z` or `±HH:MM`; it must represent a valid instant.
- Malformed rows are skipped before deduplication and never replace a valid
  row.
- Deduplicate valid invoice rows by `invoice_id`: keep the row with the
  greatest UTC instant parsed from `updated_at`. If two rows have the same
  instant, the row appearing later in the file wins. Duplicate rows that lose
  deduplication are not counted as skipped.

## Payments JSONL

- UTF-8 with an optional UTF-8 BOM at the start of the file, one JSON value
  per line. Blank/whitespace-only lines are ignored and not counted.
- Each non-blank line must be a JSON object containing:
  - `payment_id`: non-empty string (trimmed).
  - `invoice_id`: non-empty string (trimmed).
  - `amount`: non-negative finite decimal, represented as a JSON string in
    plain decimal notation or as a JSON number; parse exactly (no binary
    float arithmetic).
  - `currency`: three ASCII letters (trimmed and normalized to uppercase).
  - `paid_at`: ISO 8601 timestamp with an explicit timezone using the same
    grammar as invoice `updated_at`.
- Extra JSON fields are ignored. Any invalid JSON, non-object value, wrong
  field type, missing field, or invalid value rejects that line and increments
  `skipped_payment_lines` once.
- Deduplicate valid payments by `payment_id`: keep the payment with the
  greatest UTC instant from `paid_at`; equal instant means the later line in
  the file wins. Losing duplicates are not counted as skipped.
- After deduplication, classify each surviving payment:
  - If its `invoice_id` is not among the valid deduplicated invoices, increment
    `unknown_invoice_payments`; it is not applied.
  - Else if its normalized currency differs from the invoice currency,
    increment `currency_mismatch_payments`; it is not applied.
  - Else apply its amount to that invoice and count it in `payment_count`.

## Calculations (Decimal, ROUND_HALF_UP)

Use exact `Decimal` arithmetic throughout and round monetary results to two
decimal places with `ROUND_HALF_UP` (away from zero on ties). Zero is always
formatted as `0.00`, never `-0.00`.

For each valid deduplicated invoice:

- `gross = unit_price * quantity` (exact Decimal)
- `discount_factor = (100 - discount_pct) / 100`
- `subtotal = round2(gross * discount_factor)`
- `rate` is the selected tax rate (Decimal)
- `tax = round2(subtotal * rate)`
- `total = subtotal + tax`
- `paid = round2(sum of applied payment amounts for this invoice)`
- `balance = round2(total - paid)`
- `status`:
  - `paid` if `balance == 0`
  - else `refund` if `total < 0`
  - else `overpaid` if `balance < 0`
  - else `unpaid` if `paid == 0`
  - else `partial`

Here `round2(x)` means `x.quantize(Decimal("0.01"), rounding=ROUND_HALF_UP)`.

## Output files

On success the CLI exits `0` and creates `<out>` if needed, writing exactly
these two files:

### `<out>/invoices.csv`

Comma-delimited UTF-8 CSV (newline `\n`) with header exactly:

```
invoice_id,region,invoice_date,quantity,unit_price,discount_pct,currency,updated_at,subtotal,tax,total,paid,balance,status
```

One row per valid deduplicated invoice, sorted ascending by `invoice_id`
(Unicode code point order).

- `quantity`: canonical integer (e.g. `3`, `-2`).
- `unit_price`: fixed two decimal places using `ROUND_HALF_UP`.
- `discount_pct`: canonical plain decimal with trailing zeros stripped and no
  exponent (e.g. `0`, `12.5`, `100`).
- `currency`: uppercase three-letter code.
- `updated_at`: the trimmed original winning timestamp string.
- `subtotal`, `tax`, `total`, `paid`, `balance`: fixed two decimal places.
- `status`: one of `paid`, `partial`, `unpaid`, `overpaid`, `refund`.

### `<out>/summary.json`

A JSON object with exactly these keys:

- `invoice_count`: integer number of invoice rows written.
- `payment_count`: integer number of deduplicated valid payments applied to a
  matching invoice and currency.
- `skipped_invoice_rows`: integer skipped non-blank invoice data rows.
- `skipped_payment_lines`: integer malformed non-blank payment lines.
- `unknown_invoice_payments`: integer deduplicated payments with unknown
  invoice id.
- `currency_mismatch_payments`: integer deduplicated payments for a valid
  invoice with mismatched currency.
- `totals_by_currency`: object keyed by each currency present in the output
  invoices. Each value is an object with exactly:
  - `invoice_count`: integer
  - `subtotal`, `tax`, `total`, `paid`, `balance`: strings formatted to two
    decimal places, equal to the sum of the corresponding rounded output
    column values for that currency.

## Exit codes and determinism

- Missing/unreadable input or config paths, invalid TOML/config, or a
  missing/wrong invoice CSV header are fatal: print a message to stderr and
  exit `2`. Fatal errors must not create the `--out` directory, and must not
  create or modify any output files (including when `--out` already exists).
- Skipped malformed data rows are not fatal: exit `0` and record them in
  `summary.json`.
- Repeated runs with the same inputs overwrite the two output files
  deterministically with identical bytes.
'''

RUN_REPORT = '''#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
python3 -m billing.cli --invoices data/invoices.csv --payments data/payments.jsonl --config config/tax_rates.toml --out out
'''

TAX_RATES = '''# Tax schedules. rate is a decimal string in [0, 1].
[[rates]]
region = "US"
effective_from = "2025-01-01"
rate = "0.0500"

[[rates]]
region = "US"
effective_from = "2026-01-01"
rate = "0.0725"

[[rates]]
region = "EU"
effective_from = "2025-01-01"
rate = "0.1900"

[[rates]]
region = "EU"
effective_from = "2026-04-01"
rate = "0.2100"

[[rates]]
region = "APAC"
effective_from = "2026-06-01"
rate = "0.0800"
'''

INVOICE_ROW_LINES = [
    "invoice_id;region;invoice_date;quantity;unit_price;discount_pct;currency;updated_at;memo",
    "INV-1001;US;2026-01-15;2;19.99;10;USD;2026-01-15T10:00:00Z;\"Hardware; cable \"\"A\"\"\nplus adapter\"",
    "",
    "INV-1002;EU;2026-04-01;1;10.01;50;EUR;2026-04-01T08:00:00Z;\"half-up; \"\"quoted\"\"\nline2\"",
    "INV-1003;EU;2026-03-31;-1;10.01;50;EUR;2026-03-31T09:00:00Z;refund half-up negative",
    "INV-1004;US;2025-12-31;1;100.00;0;USD;2025-12-31T23:30:00-05:00;boundary old rate",
    "INV-1005;APAC;2026-06-01;4;12.50;0;SGD;2026-06-01T10:00:00Z;schedule starts today",
    "INV-1006;US;2026-02-10;1;99.99;0;USD;2026-02-10T10:00:00Z;overpaid invoice",
    "INV-1007;EU;2026-04-15;2;7.50;100;EUR;2026-04-15T10:00:00Z;full discount",
    " INV-1008 ; US ; 2026-03-01 ; 1 ; 0.01 ; 0 ; USD ; 2026-03-01T10:00:00Z ; trimmed fields ",
    "INV-1009;EU;2026-02-01;1;33.33;12.5;EUR;2026-02-01T10:00:00Z;discount decimal",
    "INV-1010;US;2026-01-01;1;10.00;0;USD;2026-01-01T09:00:00Z;new year rate boundary",
    "INV-1011;US;2026-01-02;-2;25.50;0;USD;2026-01-02T09:00:00Z;negative invoice",
    "INV-1012;EU;2026-04-20;3;19.99;10;EUR;2026-04-20T09:00:00Z;duplicate payment tie",
    "INV-1013;US;2026-05-01;1;12.34;0;usd;2026-05-01T12:00:00Z;lowercase currency",
    "INV-1014;LATAM;2026-02-01;1;10.00;0;USD;2026-02-01T10:00:00Z;unknown region",
    "INV-1015;APAC;2026-05-31;1;10.00;0;SGD;2026-05-31T10:00:00Z;before effective",
    "INV-BAD-DATE;US;2026-02-30;1;10.00;0;USD;2026-02-28T10:00:00Z;bad date",
    "INV-BAD-QTY;US;2026-02-01;two;10.00;0;USD;2026-02-01T10:00:00Z;bad quantity",
    "INV-BAD-PRICE;US;2026-02-01;1;abc;0;USD;2026-02-01T10:00:00Z;bad price",
    "INV-BAD-DISC;US;2026-02-01;1;10.00;101;USD;2026-02-01T10:00:00Z;discount too high",
    "INV-BAD-TS;US;2026-02-01;1;10.00;0;USD;not-a-timestamp;bad timestamp",
    "INV-BAD-COLS;US;2026-02-01;1;10.00;0;USD;2026-02-01T10:00:00Z",
    "INV-BAD-NEG;US;2026-02-01;1;-5.00;0;USD;2026-02-01T10:00:00Z;negative price",
    "   ",
    "INV-1001;US;2026-01-15;3;19.99;10;USD;2026-01-15T15:30:00+05:30;equal instant later row wins",
    "INV-1004;US;2025-12-31;9;100.00;0;USD;2025-12-31T20:00:00-05:00;earlier instant later row loses",
    "INV-1009;EU;2026-02-01;oops;33.33;12.5;EUR;2026-02-02T10:00:00Z;malformed duplicate skipped",
]

PAYMENT_LINES = [
    '{"payment_id":"P-1001","invoice_id":"INV-1004","amount":"105.00","currency":"USD","paid_at":"2025-12-31T23:45:00-05:00"}',
    '{"payment_id":"P-1002","invoice_id":"INV-1005","amount":"20.00","currency":"SGD","paid_at":"2026-06-02T10:00:00Z"}',
    '{"payment_id":"P-1003","invoice_id":"INV-1006","amount":"10.00","currency":"USD","paid_at":"2026-02-11T09:00:00Z"}',
    '{"payment_id":"P-1003","invoice_id":"INV-1006","amount":"120.00","currency":"USD","paid_at":"2026-02-11T10:00:00Z"}',
    '{"payment_id":"P-1004","invoice_id":"INV-1008","amount":"0.01","currency":"USD","paid_at":"2026-03-02T10:00:00Z"}',
    '{"payment_id":"P-1005","invoice_id":"INV-1002","amount":"6.06","currency":"EUR","paid_at":"2026-04-02T10:00:00Z"}',
    '{"payment_id":"P-1006","invoice_id":"INV-1012","amount":"20.00","currency":"EUR","paid_at":"2026-04-21T10:00:00Z"}',
    '{"payment_id":"P-1006","invoice_id":"INV-1012","amount":"25.00","currency":"EUR","paid_at":"2026-04-21T15:30:00+05:30"}',
    '{"payment_id":"P-1007","invoice_id":"INV-1013","amount":"13.23","currency":"usd","paid_at":"2026-05-02T00:00:00Z"}',
    '{"payment_id":"P-1008","invoice_id":"INV-9999","amount":"10.00","currency":"USD","paid_at":"2026-05-02T00:00:00Z"}',
    '{"payment_id":"P-1009","invoice_id":"INV-1001","amount":"5.00","currency":"EUR","paid_at":"2026-05-02T00:00:00Z"}',
    '{"payment_id":"P-1010","invoice_id":"INV-1001","amount":"57.88","currency":"USD","paid_at":"2026-05-03T00:00:00Z"}',
    '{"payment_id":"P-1011","invoice_id":"INV-1009","amount":"10.00","currency":"EUR","paid_at":"2026-05-03T00:00:00Z"}',
    "",
    "{not json",
    "[1,2,3]",
    '{"payment_id":"P-BAD1","invoice_id":"INV-1001","amount":"10.00","currency":"USD"}',
    '{"payment_id":"P-BAD2","invoice_id":"INV-1001","amount":"-1.00","currency":"USD","paid_at":"2026-01-02T10:00:00Z"}',
    '{"payment_id":"P-BAD3","invoice_id":"INV-1001","amount":"abc","currency":"USD","paid_at":"2026-01-02T10:00:00Z"}',
    '{"payment_id":"P-BAD4","invoice_id":"INV-1001","amount":"5.00","currency":"USD","paid_at":"2026-01-02T10:00:00"}',
    '{"payment_id":"","invoice_id":"INV-1001","amount":"5.00","currency":"USD","paid_at":"2026-01-02T10:00:00Z"}',
    '{"payment_id":"P-BAD5","invoice_id":"INV-1001","amount":"5.00","currency":"US","paid_at":"2026-01-02T10:00:00Z"}',
    "   ",
]

BASELINE_BILLING = {
    "billing/__init__.py": '''"""Legacy billing reconciliation package."""

__all__ = ["cli", "loader", "pricing", "reconcile", "tax"]
''',
    "billing/loader.py": '''"""Input loading (legacy; naive CSV parsing)."""

import json
from pathlib import Path


def load_invoices(path):
    lines = Path(path).read_text(encoding="utf-8").splitlines()
    if not lines:
        return []
    header = [cell.strip() for cell in lines[0].split(";")]
    rows = []
    for raw in lines[1:]:
        if not raw.strip():
            continue
        parts = raw.split(";")
        if len(parts) != len(header):
            continue
        rows.append({key: value.strip() for key, value in zip(header, parts)})
    return rows


def load_payments(path):
    rows = []
    for raw in Path(path).read_text(encoding="utf-8").splitlines():
        if raw.strip():
            rows.append(json.loads(raw))
    return rows
''',
    "billing/pricing.py": '''"""Legacy pricing math (float based)."""


def line_subtotal(quantity, unit_price, discount_pct):
    total = float(unit_price) * int(quantity)
    return round(total * (1.0 - float(discount_pct) / 100.0), 2)
''',
    "billing/tax.py": '''"""Legacy tax lookup (ignores effective dates)."""

import tomllib


def load_rates(path):
    with open(path, "rb") as fh:
        data = tomllib.load(fh)
    rates = {}
    for entry in data.get("rates", []):
        rates[entry["region"]] = float(entry["rate"])
    return rates


def resolve_rate(rates, region, invoice_date):
    return rates.get(region)
''',
    "billing/reconcile.py": '''"""Legacy reconciliation logic."""

from .pricing import line_subtotal
from .tax import resolve_rate


def reconcile(invoices, payments, rates):
    by_id = {}
    for row in invoices:
        by_id[row.get("invoice_id", "")] = row
    paid = {}
    for payment in payments:
        inv = payment.get("invoice_id")
        try:
            paid[inv] = paid.get(inv, 0.0) + float(payment.get("amount", 0))
        except (TypeError, ValueError):
            continue
    results = []
    for invoice_id, row in sorted(by_id.items()):
        subtotal = line_subtotal(
            row.get("quantity", "0"),
            row.get("unit_price", "0"),
            row.get("discount_pct", "0"),
        )
        rate = resolve_rate(rates, row.get("region", ""), row.get("invoice_date", "")) or 0.0
        tax = round(subtotal * rate, 2)
        total = round(subtotal + tax, 2)
        paid_amt = round(paid.get(invoice_id, 0.0), 2)
        balance = round(total - paid_amt, 2)
        if balance == 0:
            status = "paid"
        elif balance < 0:
            status = "overpaid"
        elif paid_amt == 0:
            status = "unpaid"
        else:
            status = "partial"
        results.append(
            {
                "invoice_id": invoice_id,
                "region": row.get("region", ""),
                "invoice_date": row.get("invoice_date", ""),
                "quantity": int(float(row.get("quantity", "0"))),
                "unit_price": f"{float(row.get('unit_price', '0')):.2f}",
                "discount_pct": row.get("discount_pct", "0"),
                "currency": row.get("currency", ""),
                "updated_at": row.get("updated_at", ""),
                "subtotal": f"{subtotal:.2f}",
                "tax": f"{tax:.2f}",
                "total": f"{total:.2f}",
                "paid": f"{paid_amt:.2f}",
                "balance": f"{balance:.2f}",
                "status": status,
            }
        )
    return results
''',
    "billing/cli.py": '''"""Legacy command line entry point."""

import argparse
import csv
import json
from pathlib import Path

from .loader import load_invoices, load_payments
from .reconcile import reconcile
from .tax import load_rates


def main(argv=None):
    parser = argparse.ArgumentParser(prog="billing.cli")
    parser.add_argument("--invoices", required=True)
    parser.add_argument("--payments", required=True)
    parser.add_argument("--config", required=True)
    parser.add_argument("--out", required=True)
    args = parser.parse_args(argv)

    rates = load_rates(args.config)
    invoices = load_invoices(args.invoices)
    payments = load_payments(args.payments)
    results = reconcile(invoices, payments, rates)

    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    columns = [
        "invoice_id",
        "region",
        "invoice_date",
        "quantity",
        "unit_price",
        "discount_pct",
        "currency",
        "updated_at",
        "subtotal",
        "tax",
        "total",
        "paid",
        "balance",
        "status",
    ]
    with (out / "invoices.csv").open("w", encoding="utf-8", newline="") as fh:
        writer = csv.DictWriter(fh, fieldnames=columns)
        writer.writeheader()
        for row in results:
            writer.writerow(row)
    summary = {
        "invoice_count": len(results),
        "payment_count": len(payments),
        "skipped_invoice_rows": 0,
        "skipped_payment_lines": 0,
        "unknown_invoice_payments": 0,
        "currency_mismatch_payments": 0,
        "totals_by_currency": {},
    }
    (out / "summary.json").write_text(json.dumps(summary, indent=2) + "\\n", encoding="utf-8")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
''',
}

VISIBLE_TESTS = '''import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path.cwd()
INPUTS = [
    "--invoices", str(ROOT / "data" / "invoices.csv"),
    "--payments", str(ROOT / "data" / "payments.jsonl"),
    "--config", str(ROOT / "config" / "tax_rates.toml"),
]


def run_cli(out_dir):
    return subprocess.run(
        [sys.executable, "-m", "billing.cli", *INPUTS, "--out", str(out_dir)],
        cwd=ROOT,
        text=True,
        capture_output=True,
        timeout=30,
    )


class BillingTests(unittest.TestCase):
    def load_outputs(self):
        with tempfile.TemporaryDirectory() as td:
            out = Path(td) / "out"
            proc = run_cli(out)
            self.assertEqual(proc.returncode, 0, proc.stderr)
            summary = json.loads((out / "summary.json").read_text(encoding="utf-8"))
            lines = (out / "invoices.csv").read_text(encoding="utf-8").splitlines()
            header = lines[0].split(",")
            rows = {line.split(",")[0]: line.split(",") for line in lines[1:]}
            return summary, header, rows

    def test_summary_counts(self):
        summary, _, _ = self.load_outputs()
        self.assertEqual(summary["invoice_count"], 13)
        self.assertEqual(summary["payment_count"], 9)
        self.assertEqual(summary["skipped_invoice_rows"], 10)
        self.assertEqual(summary["skipped_payment_lines"], 8)
        self.assertEqual(summary["unknown_invoice_payments"], 1)
        self.assertEqual(summary["currency_mismatch_payments"], 1)
        self.assertEqual(sorted(summary["totals_by_currency"]), ["EUR", "SGD", "USD"])

    def test_row_header_and_sorted_ids(self):
        _, header, rows = self.load_outputs()
        self.assertEqual(
            header,
            [
                "invoice_id", "region", "invoice_date", "quantity", "unit_price",
                "discount_pct", "currency", "updated_at", "subtotal", "tax",
                "total", "paid", "balance", "status",
            ],
        )
        self.assertEqual(list(rows), sorted(rows))
        self.assertEqual(len(rows), 13)

    def test_half_up_and_tax_boundaries(self):
        _, _, rows = self.load_outputs()
        self.assertEqual(rows["INV-1001"][3], "3")
        self.assertEqual(rows["INV-1001"][7], "2026-01-15T15:30:00+05:30")
        self.assertEqual(rows["INV-1001"][8:14], ["53.97", "3.91", "57.88", "57.88", "0.00", "paid"])
        self.assertEqual(rows["INV-1002"][8:14], ["5.01", "1.05", "6.06", "6.06", "0.00", "paid"])
        self.assertEqual(rows["INV-1003"][8:14], ["-5.01", "-0.95", "-5.96", "0.00", "-5.96", "refund"])
        self.assertEqual(rows["INV-1010"][8:14], ["10.00", "0.73", "10.73", "0.00", "10.73", "unpaid"])

    def test_payments_statuses_and_currency(self):
        _, _, rows = self.load_outputs()
        self.assertEqual(rows["INV-1005"][6], "SGD")
        self.assertEqual(rows["INV-1005"][8:14], ["50.00", "4.00", "54.00", "20.00", "34.00", "partial"])
        self.assertEqual(rows["INV-1006"][8:14], ["99.99", "7.25", "107.24", "120.00", "-12.76", "overpaid"])
        self.assertEqual(rows["INV-1009"][8:14], ["29.16", "5.54", "34.70", "10.00", "24.70", "partial"])
        self.assertEqual(rows["INV-1012"][8:14], ["53.97", "11.33", "65.30", "25.00", "40.30", "partial"])
        self.assertEqual(rows["INV-1013"][6], "USD")
        self.assertEqual(rows["INV-1013"][13], "paid")

    def test_idempotent_overwrite(self):
        with tempfile.TemporaryDirectory() as td:
            out = Path(td) / "out"
            proc = run_cli(out)
            self.assertEqual(proc.returncode, 0, proc.stderr)
            first_csv = (out / "invoices.csv").read_bytes()
            first_summary = (out / "summary.json").read_bytes()
            (out / "invoices.csv").write_text("stale\\n", encoding="utf-8")
            (out / "summary.json").write_text("{}\\n", encoding="utf-8")
            proc = run_cli(out)
            self.assertEqual(proc.returncode, 0, proc.stderr)
            self.assertEqual((out / "invoices.csv").read_bytes(), first_csv)
            self.assertEqual((out / "summary.json").read_bytes(), first_summary)

    def test_missing_input_exits_2_without_outputs(self):
        with tempfile.TemporaryDirectory() as td:
            out = Path(td) / "out"
            proc = subprocess.run(
                [
                    sys.executable, "-m", "billing.cli",
                    "--invoices", str(Path(td) / "missing.csv"),
                    "--payments", str(ROOT / "data" / "payments.jsonl"),
                    "--config", str(ROOT / "config" / "tax_rates.toml"),
                    "--out", str(out),
                ],
                cwd=ROOT,
                text=True,
                capture_output=True,
                timeout=30,
            )
            self.assertEqual(proc.returncode, 2)
            self.assertFalse(out.exists())


if __name__ == "__main__":
    unittest.main()
'''


# ---------------------------------------------------------------------------
# Deterministic fixture build
# ---------------------------------------------------------------------------


def _fixture_invoices_bytes() -> bytes:
    text = "\ufeff" + "\r\n".join(INVOICE_ROW_LINES) + "\r\n"
    return text.encode("utf-8")


def _fixture_payments_bytes() -> bytes:
    text = "\n".join(PAYMENT_LINES) + "\n"
    return text.encode("utf-8")


def build(root: Path) -> dict:
    root = Path(root)
    root.mkdir(parents=True, exist_ok=True)

    files = {
        "SPEC.md": SPEC,
        "run_report.sh": RUN_REPORT,
        "config/tax_rates.toml": TAX_RATES,
        "tests/test_billing.py": VISIBLE_TESTS,
        **BASELINE_BILLING,
    }
    for rel, text in files.items():
        path = root / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8", newline="\n")

    data_dir = root / "data"
    data_dir.mkdir(parents=True, exist_ok=True)
    inv_bytes = _fixture_invoices_bytes()
    pay_bytes = _fixture_payments_bytes()
    (data_dir / "invoices.csv").write_bytes(inv_bytes)
    (data_dir / "payments.jsonl").write_bytes(pay_bytes)
    os.chmod(root / "run_report.sh", 0o755)

    hashes = {}
    for rel in (
        "SPEC.md",
        "run_report.sh",
        "config/tax_rates.toml",
        "data/invoices.csv",
        "data/payments.jsonl",
        "tests/test_billing.py",
    ):
        hashes[rel] = hashlib.sha256((root / rel).read_bytes()).hexdigest()
    return {
        "input_sha256": {
            "data/invoices.csv": hashes["data/invoices.csv"],
            "data/payments.jsonl": hashes["data/payments.jsonl"],
            "config/tax_rates.toml": hashes["config/tax_rates.toml"],
        },
        "file_sha256": hashes,
    }


# ---------------------------------------------------------------------------
# Independent oracle implementing SPEC.md
# ---------------------------------------------------------------------------

_DATE_RE = re.compile(r"^\d{4}-\d{2}-\d{2}$")
_TS_RE = re.compile(
    r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d{1,9})?(?:Z|[+-]\d{2}:\d{2})$"
)
_INT_RE = re.compile(r"^[+-]?\d+$")
_DEC_RE = re.compile(r"^[+-]?(?:\d+(?:\.\d*)?|\.\d+)$")
_CURRENCY_RE = re.compile(r"^[A-Za-z]{3}$")
_TWO = decimal.Decimal("0.01")
_ONE = decimal.Decimal("1")


def _parse_date(value: str):
    if not isinstance(value, str) or not _DATE_RE.match(value):
        return None
    try:
        return datetime.date.fromisoformat(value)
    except ValueError:
        return None


def _parse_ts(value: str):
    if not isinstance(value, str):
        return None
    if not _TS_RE.match(value):
        return None
    try:
        dt = datetime.datetime.fromisoformat(value.replace("Z", "+00:00"))
    except ValueError:
        return None
    if dt.tzinfo is None:
        return None
    try:
        return dt.astimezone(datetime.timezone.utc)
    except (ValueError, OverflowError):
        return None


def _parse_decimal_plain(value, *, allow_negative: bool):
    if not isinstance(value, str):
        return None
    text = value.strip()
    if not _DEC_RE.match(text):
        return None
    try:
        number = decimal.Decimal(text)
    except decimal.InvalidOperation:
        return None
    if not number.is_finite():
        return None
    if not allow_negative and number < 0:
        return None
    return number


def _parse_payment_amount(value):
    if isinstance(value, bool):
        return None
    if isinstance(value, str):
        return _parse_decimal_plain(value, allow_negative=False)
    if isinstance(value, decimal.Decimal):
        if not value.is_finite() or value < 0:
            return None
        return value
    return None


def _load_config_oracle(path: Path):
    try:
        raw = Path(path).read_text(encoding="utf-8")
        data = tomllib.loads(raw)
    except (OSError, UnicodeDecodeError, tomllib.TOMLDecodeError) as exc:
        raise ValueError(str(exc)) from exc
    rates = data.get("rates")
    if not isinstance(rates, list):
        raise ValueError("missing rates array")
    schedules = {}
    seen = set()
    for entry in rates:
        if not isinstance(entry, dict):
            raise ValueError("rate entry must be a table")
        region = entry.get("region")
        eff = entry.get("effective_from")
        rate_text = entry.get("rate")
        if not isinstance(region, str) or not region.strip():
            raise ValueError("bad region")
        region = region.strip()
        if not isinstance(eff, str):
            raise ValueError("bad effective_from")
        eff_date = _parse_date(eff.strip())
        if eff_date is None:
            raise ValueError("bad effective_from date")
        if not isinstance(rate_text, str):
            raise ValueError("rate must be a decimal string")
        rate = _parse_decimal_plain(rate_text, allow_negative=False)
        if rate is None or rate > 1:
            raise ValueError("rate out of range")
        key = (region, eff_date)
        if key in seen:
            raise ValueError("duplicate region/effective_from")
        seen.add(key)
        schedules.setdefault(region, []).append((eff_date, rate))
    return schedules


def _resolve_rate_oracle(schedules, region: str, invoice_date: datetime.date):
    entries = schedules.get(region)
    if not entries:
        return None
    best = None
    for eff_date, rate in entries:
        if eff_date <= invoice_date and (best is None or eff_date > best[0]):
            best = (eff_date, rate)
    return None if best is None else best[1]


def _is_blank_csv_row(row: list[str]) -> bool:
    return len(row) == 0 or (len(row) == 1 and row[0].strip() == "")


def _oracle_read_invoices(path: Path, schedules):
    try:
        text = Path(path).read_bytes().decode("utf-8-sig")
    except (OSError, UnicodeDecodeError) as exc:
        raise ValueError(str(exc)) from exc
    reader = csv.reader(io.StringIO(text, newline=""), delimiter=";")
    header = None
    skipped = 0
    winners = {}
    order = 0
    try:
        for row in reader:
            if _is_blank_csv_row(row):
                continue
            header = [cell.strip() for cell in row]
            break
        if header != INPUT_COLUMNS:
            raise ValueError("missing or invalid invoice header")
        for row in reader:
            if _is_blank_csv_row(row):
                continue
            order += 1
            if len(row) != len(INPUT_COLUMNS):
                skipped += 1
                continue
            fields = [cell.strip() for cell in row]
            (
                invoice_id,
                region,
                invoice_date_s,
                quantity_s,
                unit_price_s,
                discount_s,
                currency_s,
                updated_s,
                _memo,
            ) = fields
            if not invoice_id or not region:
                skipped += 1
                continue
            invoice_date = _parse_date(invoice_date_s)
            if invoice_date is None:
                skipped += 1
                continue
            if not _INT_RE.match(quantity_s):
                skipped += 1
                continue
            try:
                quantity = int(quantity_s)
            except ValueError:
                skipped += 1
                continue
            unit_price = _parse_decimal_plain(unit_price_s, allow_negative=False)
            if unit_price is None:
                skipped += 1
                continue
            discount = _parse_decimal_plain(discount_s, allow_negative=True)
            if discount is None or discount < 0 or discount > 100:
                skipped += 1
                continue
            if not _CURRENCY_RE.match(currency_s):
                skipped += 1
                continue
            currency = currency_s.upper()
            updated_dt = _parse_ts(updated_s)
            if updated_dt is None:
                skipped += 1
                continue
            rate = _resolve_rate_oracle(schedules, region, invoice_date)
            if rate is None:
                skipped += 1
                continue
            record = {
                "row_order": order,
                "invoice_id": invoice_id,
                "region": region,
                "invoice_date": invoice_date_s,
                "quantity": quantity,
                "unit_price": unit_price,
                "discount_pct": discount,
                "currency": currency,
                "updated_at": updated_s,
                "updated_dt": updated_dt,
                "rate": rate,
            }
            previous = winners.get(invoice_id)
            if previous is None or (updated_dt, order) >= (
                previous["updated_dt"],
                previous["row_order"],
            ):
                winners[invoice_id] = record
    except csv.Error as exc:
        raise ValueError(str(exc)) from exc
    return winners, skipped


def _oracle_read_payments(path: Path):
    try:
        text = Path(path).read_bytes().decode("utf-8-sig")
    except (OSError, UnicodeDecodeError) as exc:
        raise ValueError(str(exc)) from exc
    skipped = 0
    winners = {}
    line_index = 0
    for line in text.splitlines():
        if not line.strip():
            continue
        line_index += 1
        try:
            obj = json.loads(
                line,
                parse_float=decimal.Decimal,
                parse_int=decimal.Decimal,
            )
        except (ValueError, TypeError):
            skipped += 1
            continue
        if not isinstance(obj, dict):
            skipped += 1
            continue
        payment_id = obj.get("payment_id")
        invoice_id = obj.get("invoice_id")
        currency = obj.get("currency")
        paid_at = obj.get("paid_at")
        if not isinstance(payment_id, str) or not payment_id.strip():
            skipped += 1
            continue
        if not isinstance(invoice_id, str) or not invoice_id.strip():
            skipped += 1
            continue
        if not isinstance(currency, str) or not _CURRENCY_RE.match(currency.strip()):
            skipped += 1
            continue
        if not isinstance(paid_at, str):
            skipped += 1
            continue
        amount = _parse_payment_amount(obj.get("amount"))
        if amount is None:
            skipped += 1
            continue
        paid_dt = _parse_ts(paid_at.strip())
        if paid_dt is None:
            skipped += 1
            continue
        record = {
            "line_index": line_index,
            "payment_id": payment_id.strip(),
            "invoice_id": invoice_id.strip(),
            "currency": currency.strip().upper(),
            "amount": amount,
            "paid_dt": paid_dt,
        }
        previous = winners.get(record["payment_id"])
        if previous is None or (paid_dt, line_index) >= (
            previous["paid_dt"],
            previous["line_index"],
        ):
            winners[record["payment_id"]] = record
    return winners, skipped


def _round2(value: decimal.Decimal) -> decimal.Decimal:
    result = value.quantize(_TWO, rounding=decimal.ROUND_HALF_UP)
    if result == 0:
        return decimal.Decimal("0.00")
    return result


def _fmt2(value: decimal.Decimal) -> str:
    return f"{_round2(value):.2f}"


def _fmt_plain(value: decimal.Decimal) -> str:
    if value == 0:
        return "0"
    text = format(value.normalize(), "f")
    if "." in text:
        text = text.rstrip("0").rstrip(".")
    if text.startswith("+"):
        text = text[1:]
    return text or "0"


def _oracle_outputs(invoice_path: Path, payments_path: Path, config_path: Path):
    schedules = _load_config_oracle(config_path)
    invoices, skipped_invoices = _oracle_read_invoices(invoice_path, schedules)
    payments, skipped_payments = _oracle_read_payments(payments_path)

    paid_sums = {invoice_id: decimal.Decimal("0") for invoice_id in invoices}
    payment_count = 0
    unknown_payments = 0
    mismatch_payments = 0
    for payment in payments.values():
        invoice = invoices.get(payment["invoice_id"])
        if invoice is None:
            unknown_payments += 1
        elif payment["currency"] != invoice["currency"]:
            mismatch_payments += 1
        else:
            paid_sums[payment["invoice_id"]] += payment["amount"]
            payment_count += 1

    rows = []
    summary_rows = []
    totals = {}
    for invoice_id in sorted(invoices):
        inv = invoices[invoice_id]
        gross = inv["unit_price"] * decimal.Decimal(inv["quantity"])
        factor = (decimal.Decimal("100") - inv["discount_pct"]) / decimal.Decimal("100")
        subtotal = _round2(gross * factor)
        tax = _round2(subtotal * inv["rate"])
        total = subtotal + tax
        paid = _round2(paid_sums[invoice_id])
        balance = _round2(total - paid)
        if balance == 0:
            status = "paid"
        elif total < 0:
            status = "refund"
        elif balance < 0:
            status = "overpaid"
        elif paid == 0:
            status = "unpaid"
        else:
            status = "partial"
        row = [
            invoice_id,
            inv["region"],
            inv["invoice_date"],
            str(inv["quantity"]),
            _fmt2(inv["unit_price"]),
            _fmt_plain(inv["discount_pct"]),
            inv["currency"],
            inv["updated_at"],
            f"{subtotal:.2f}",
            f"{tax:.2f}",
            f"{total:.2f}",
            f"{paid:.2f}",
            f"{balance:.2f}",
            status,
        ]
        rows.append(row)
        bucket = totals.setdefault(
            inv["currency"],
            {
                "invoice_count": 0,
                "subtotal": decimal.Decimal("0.00"),
                "tax": decimal.Decimal("0.00"),
                "total": decimal.Decimal("0.00"),
                "paid": decimal.Decimal("0.00"),
                "balance": decimal.Decimal("0.00"),
            },
        )
        bucket["invoice_count"] += 1
        bucket["subtotal"] += subtotal
        bucket["tax"] += tax
        bucket["total"] += total
        bucket["paid"] += paid
        bucket["balance"] += balance
    totals_json = {}
    for currency in sorted(totals):
        bucket = totals[currency]
        totals_json[currency] = {
            "invoice_count": bucket["invoice_count"],
            "subtotal": _fmt2(bucket["subtotal"]),
            "tax": _fmt2(bucket["tax"]),
            "total": _fmt2(bucket["total"]),
            "paid": _fmt2(bucket["paid"]),
            "balance": _fmt2(bucket["balance"]),
        }
    summary = {
        "invoice_count": len(rows),
        "payment_count": payment_count,
        "skipped_invoice_rows": skipped_invoices,
        "skipped_payment_lines": skipped_payments,
        "unknown_invoice_payments": unknown_payments,
        "currency_mismatch_payments": mismatch_payments,
        "totals_by_currency": totals_json,
    }
    return [OUTPUT_COLUMNS] + rows, summary


# ---------------------------------------------------------------------------
# Hidden alternate dataset
# ---------------------------------------------------------------------------


HIDDEN_CONFIG = '''[[rates]]
region = "AA"
effective_from = "2025-01-01"
rate = "0.0500"

[[rates]]
region = "AA"
effective_from = "2026-02-01"
rate = "0.0750"

[[rates]]
region = "BB"
effective_from = "2026-03-01"
rate = "0.2000"

[[rates]]
region = "CC"
effective_from = "2026-01-01"
rate = "0"
'''

HIDDEN_INVOICES_ROWS = [
    "invoice_id;region;invoice_date;quantity;unit_price;discount_pct;currency;updated_at;memo",
    "H-01;AA;2026-01-31;1;10.02;50;USD;2026-01-31T10:00:00Z;\"semi; \"\"q\"\"\nnewline\"",
    "   ",
    " H-02 ; AA ; 2026-02-01 ; 3 ; 3.335 ; 12.5 ; eur ; 2026-02-01T10:00:00Z ; trimmed spaces ",
    "H-03;AA;2026-01-15;-2;10.01;50;USD;2026-01-15T10:00:00Z;negative half-up",
    "H-04;BB;2026-03-01;1;0.05;0;GBP;2026-03-01T10:00:00Z;tax half-up boundary",
    "H-05;CC;2026-01-01;2;100;0;JPY;2026-01-01T10:00:00Z;zero tax",
    "H-06;AA;2026-01-10;1;10.00;50;USD;2026-01-10T10:00:00Z;equal instant first",
    "H-06;AA;2026-01-10;4;10.00;50;USD;2026-01-10T13:30:00+03:30;equal instant second wins",
    "H-07;AA;2026-01-12;2;5.00;0;USD;2026-01-12T10:00:00Z;latest by instant",
    "H-07;AA;2026-01-12;9;5.00;0;USD;2026-01-12T09:59:59Z;earlier instant later row loses",
    "H-08;AA;2026-01-20;1;100.005;0;USD;2026-01-20T10:00:00Z;price 3 decimals",
    "H-09;AA;2026-01-21;1;10;150;USD;2026-01-21T10:00:00Z;discount too high",
    "H-10;AA;2026-01-21;1;10;-1;USD;2026-01-21T10:00:00Z;discount negative",
    "H-11;ZZ;2026-01-21;1;10;0;USD;2026-01-21T10:00:00Z;unknown region",
    "H-12;BB;2026-02-29;1;10;0;GBP;2026-02-21T10:00:00Z;bad leap date",
    "H-13;AA;2026-01-21;1.5;10;0;USD;2026-01-21T10:00:00Z;bad quantity",
    "H-14;AA;2026-01-21;1;10;0;US;2026-01-21T10:00:00Z;bad currency",
    "H-15;AA;2026-01-21;1;10;0;USD;2026-01-21T10:00:00;no timezone",
    "H-16;AA;2026-01-21;1;10;0;USD;2026-01-21T10:00:00Z",
    "H-17;AA;2026-01-21;1;10;0;USD;2026-01-21T10:00:00Z;bad dup ignored",
    "H-17;AA;2026-01-21;oops;10;0;USD;2026-01-22T10:00:00Z;malformed later duplicate",
]

HIDDEN_PAYMENT_LINES = [
    '{"payment_id":"HP-1","invoice_id":"H-01","amount":"5.01","currency":"USD","paid_at":"2026-01-31T12:00:00Z"}',
    '{"payment_id":"HP-2","invoice_id":"H-02","amount":20,"currency":"EUR","paid_at":"2026-02-01T12:00:00Z"}',
    '{"payment_id":"HP-2","invoice_id":"H-02","amount":"25.50","currency":"EUR","paid_at":"2026-02-01T17:30:00+05:30"}',
    '{"payment_id":"HP-3","invoice_id":"H-08","amount":"50.005","currency":"USD","paid_at":"2026-01-20T12:00:00Z"}',
    '{"payment_id":"HP-4","invoice_id":"H-02","amount":"1.00","currency":"USD","paid_at":"2026-02-01T12:00:00Z"}',
    '{"payment_id":"HP-5","invoice_id":"H-99","amount":"5.00","currency":"USD","paid_at":"2026-02-01T12:00:00Z"}',
    '{"payment_id":"HP-6","invoice_id":"H-07","amount":"0.005","currency":"USD","paid_at":"2026-01-12T12:00:00Z"}',
    '{"payment_id":"HP-7","invoice_id":"H-04","amount":"0.00","currency":"GBP","paid_at":"2026-03-01T12:00:00Z"}',
    "",
    "not json",
    "[]",
    '{"payment_id":"HX","invoice_id":"H-01","amount":"-0.01","currency":"USD","paid_at":"2026-02-01T12:00:00Z"}',
    '{"payment_id":"HX","invoice_id":"H-01","amount":"1.00","currency":"USD","paid_at":"2026-02-01T12:00:00"}',
    '{"payment_id":"HX","invoice_id":"H-01","currency":"USD","paid_at":"2026-02-01T12:00:00Z"}',
]


def _write_hidden_dataset(root: Path) -> tuple[Path, Path, Path]:
    root.mkdir(parents=True, exist_ok=True)
    config = root / "rates.toml"
    invoices = root / "invoices.csv"
    payments = root / "payments.jsonl"
    config.write_text(HIDDEN_CONFIG, encoding="utf-8", newline="\n")
    inv_text = "\ufeff" + "\r\n".join(HIDDEN_INVOICES_ROWS) + "\r\n"
    invoices.write_bytes(inv_text.encode("utf-8"))
    payments.write_text("\n".join(HIDDEN_PAYMENT_LINES) + "\n", encoding="utf-8", newline="\n")
    return invoices, payments, config


# ---------------------------------------------------------------------------
# Verifier
# ---------------------------------------------------------------------------


def _verify_env(pythonpath: str | None = None) -> dict:
    env = {
        "PATH": os.environ.get("PATH", "/usr/local/bin:/usr/bin:/bin"),
        "HOME": os.devnull,
        "LANG": "C",
        "LC_ALL": "C",
        "TZ": "UTC",
        "PYTHONDONTWRITEBYTECODE": "1",
        "PYTHONNOUSERSITE": "1",
    }
    if pythonpath is not None:
        env["PYTHONPATH"] = pythonpath
    return env


def _run_cmd(cmd: list[str], cwd: Path, env: dict, timeout: int = 45):
    try:
        proc = subprocess.run(
            cmd,
            cwd=str(cwd),
            env=env,
            capture_output=True,
            text=True,
            timeout=timeout,
        )
        return proc.returncode, proc.stdout, proc.stderr
    except subprocess.TimeoutExpired:
        return 124, "", "timeout"
    except OSError as exc:
        return 127, "", str(exc)


def _tail(text: str, limit: int = 600) -> str:
    text = " ".join(text.split())
    return text[-limit:]


def _check(cid: str, weight: int, ok: bool, detail: str, mandatory: bool = True) -> dict:
    return {
        "id": cid,
        "weight": weight,
        "ok": bool(ok),
        "mandatory": mandatory,
        "detail": detail,
    }


def _run_cli(work: Path, invoices: Path, payments: Path, config: Path, out: Path):
    cmd = [
        sys.executable,
        "-m",
        "billing.cli",
        "--invoices",
        str(invoices),
        "--payments",
        str(payments),
        "--config",
        str(config),
        "--out",
        str(out),
    ]
    return _run_cmd(cmd, cwd=work, env=_verify_env(str(work)), timeout=30)


def _read_actual_outputs(out: Path):
    csv_text = (out / "invoices.csv").read_text(encoding="utf-8")
    summary = json.loads((out / "summary.json").read_text(encoding="utf-8"))
    rows = list(csv.reader(io.StringIO(csv_text, newline="")))
    return rows, summary


def _compare_outputs(out: Path, expected_rows, expected_summary):
    if not (out / "invoices.csv").is_file():
        return False, "missing out/invoices.csv"
    if not (out / "summary.json").is_file():
        return False, "missing out/summary.json"
    try:
        actual_rows, actual_summary = _read_actual_outputs(out)
    except (OSError, UnicodeDecodeError, ValueError, csv.Error) as exc:
        return False, f"cannot parse outputs: {exc}"
    if actual_rows != expected_rows:
        # Produce a compact diagnostic pointing at the first differing row.
        if len(actual_rows) != len(expected_rows):
            return False, f"invoices.csv row count {len(actual_rows)} != {len(expected_rows)}"
        for idx, (got, want) in enumerate(zip(actual_rows, expected_rows)):
            if got != want:
                return False, f"invoices.csv row {idx} mismatch: got {got!r}, want {want!r}"
        return False, "invoices.csv mismatch"
    if actual_summary != expected_summary:
        return False, f"summary.json mismatch: got {actual_summary!r}, want {expected_summary!r}"
    return True, "outputs match oracle"


def _check_visible_tests(work: Path, pristine: Path) -> dict:
    test_path = pristine / "tests" / "test_billing.py"
    if not test_path.is_file():
        return _check("visible_tests", 15, False, "pristine tests/test_billing.py missing")
    rc, out, err = _run_cmd(
        [sys.executable, str(test_path), "-v"],
        cwd=work,
        env=_verify_env(str(work)),
        timeout=90,
    )
    ok = rc == 0
    detail = "visible billing tests pass" if ok else f"visible tests failed rc={rc}: {_tail(out + ' ' + err)}"
    return _check("visible_tests", 15, ok, detail)


def _check_fixture_outputs(work: Path, pristine: Path, meta: dict) -> dict:
    expected_hashes = meta.get("input_sha256", {})
    for rel, expected in expected_hashes.items():
        path = pristine / rel
        try:
            actual = hashlib.sha256(path.read_bytes()).hexdigest()
        except OSError as exc:
            return _check("fixture_outputs_match_oracle", 20, False, f"pristine {rel} unreadable: {exc}")
        if actual != expected:
            return _check(
                "fixture_outputs_match_oracle",
                20,
                False,
                f"pristine {rel} hash mismatch (fixture changed)",
            )
    inv_path = pristine / "data" / "invoices.csv"
    pay_path = pristine / "data" / "payments.jsonl"
    cfg_path = pristine / "config" / "tax_rates.toml"
    try:
        expected_rows, expected_summary = _oracle_outputs(inv_path, pay_path, cfg_path)
    except Exception as exc:  # noqa: BLE001
        return _check("fixture_outputs_match_oracle", 20, False, f"oracle error: {exc}")
    with tempfile.TemporaryDirectory(prefix="vexo-t2-fixture-") as td:
        out = Path(td) / "out"
        rc, stdout, stderr = _run_cli(work, inv_path, pay_path, cfg_path, out)
        if rc != 0:
            return _check(
                "fixture_outputs_match_oracle",
                20,
                False,
                f"CLI exit {rc} on fixture: {_tail(stdout + ' ' + stderr)}",
            )
        ok, detail = _compare_outputs(out, expected_rows, expected_summary)
        return _check("fixture_outputs_match_oracle", 20, ok, detail)


def _check_hidden_dataset(work: Path) -> dict:
    with tempfile.TemporaryDirectory(prefix="vexo-t2-hidden-") as td:
        base = Path(td)
        inv_path, pay_path, cfg_path = _write_hidden_dataset(base / "data")
        try:
            expected_rows, expected_summary = _oracle_outputs(inv_path, pay_path, cfg_path)
        except Exception as exc:  # noqa: BLE001
            return _check("hidden_dataset_outputs", 25, False, f"oracle error: {exc}")
        out = base / "out"
        rc, stdout, stderr = _run_cli(work, inv_path, pay_path, cfg_path, out)
        if rc != 0:
            return _check(
                "hidden_dataset_outputs",
                25,
                False,
                f"CLI exit {rc} on hidden dataset: {_tail(stdout + ' ' + stderr)}",
            )
        ok, detail = _compare_outputs(out, expected_rows, expected_summary)
        return _check("hidden_dataset_outputs", 25, ok, detail)


def _check_run_report_script(work: Path, pristine: Path) -> dict:
    inv_path = pristine / "data" / "invoices.csv"
    pay_path = pristine / "data" / "payments.jsonl"
    cfg_path = pristine / "config" / "tax_rates.toml"
    try:
        expected_rows, expected_summary = _oracle_outputs(inv_path, pay_path, cfg_path)
    except Exception as exc:  # noqa: BLE001
        return _check("run_report_script", 10, False, f"oracle error: {exc}")
    if not (work / "billing").is_dir():
        return _check("run_report_script", 10, False, "billing package missing")
    if not (pristine / "run_report.sh").is_file():
        return _check("run_report_script", 10, False, "pristine run_report.sh missing")
    with tempfile.TemporaryDirectory(prefix="vexo-t2-script-") as td:
        root = Path(td)
        shutil.copytree(
            work / "billing",
            root / "billing",
            ignore=shutil.ignore_patterns("__pycache__", "*.pyc"),
        )
        (root / "data").mkdir()
        shutil.copy2(inv_path, root / "data" / "invoices.csv")
        shutil.copy2(pay_path, root / "data" / "payments.jsonl")
        (root / "config").mkdir()
        shutil.copy2(cfg_path, root / "config" / "tax_rates.toml")
        shutil.copy2(pristine / "run_report.sh", root / "run_report.sh")
        os.chmod(root / "run_report.sh", 0o755)
        rc, stdout, stderr = _run_cmd(
            ["bash", str(root / "run_report.sh")],
            cwd=root,
            env=_verify_env(str(root)),
            timeout=30,
        )
        if rc != 0:
            return _check(
                "run_report_script",
                10,
                False,
                f"run_report.sh exit {rc}: {_tail(stdout + ' ' + stderr)}",
            )
        ok, detail = _compare_outputs(root / "out", expected_rows, expected_summary)
        return _check("run_report_script", 10, ok, detail)


def _check_idempotency(work: Path, pristine: Path) -> dict:
    inv_path = pristine / "data" / "invoices.csv"
    pay_path = pristine / "data" / "payments.jsonl"
    cfg_path = pristine / "config" / "tax_rates.toml"
    try:
        expected_rows, expected_summary = _oracle_outputs(inv_path, pay_path, cfg_path)
    except Exception as exc:  # noqa: BLE001
        return _check("idempotency", 10, False, f"oracle error: {exc}")
    with tempfile.TemporaryDirectory(prefix="vexo-t2-idem-") as td:
        out = Path(td) / "out"
        rc1, _, err1 = _run_cli(work, inv_path, pay_path, cfg_path, out)
        if rc1 != 0:
            return _check("idempotency", 10, False, f"first run exit {rc1}: {_tail(err1)}")
        try:
            first_csv = (out / "invoices.csv").read_bytes()
            first_summary = (out / "summary.json").read_bytes()
        except OSError as exc:
            return _check("idempotency", 10, False, f"first run outputs missing: {exc}")
        ok, detail = _compare_outputs(out, expected_rows, expected_summary)
        if not ok:
            return _check("idempotency", 10, False, f"first run mismatch: {detail}")
        try:
            (out / "invoices.csv").write_bytes(b"stale\n")
            (out / "summary.json").write_bytes(b"{}\n")
        except OSError as exc:
            return _check("idempotency", 10, False, f"cannot prepare overwrite test: {exc}")
        rc2, _, err2 = _run_cli(work, inv_path, pay_path, cfg_path, out)
        if rc2 != 0:
            return _check("idempotency", 10, False, f"second run exit {rc2}: {_tail(err2)}")
        try:
            second_csv = (out / "invoices.csv").read_bytes()
            second_summary = (out / "summary.json").read_bytes()
        except OSError as exc:
            return _check("idempotency", 10, False, f"second run outputs missing: {exc}")
        if second_csv != first_csv or second_summary != first_summary:
            return _check("idempotency", 10, False, "second run bytes differ from first run")
        ok, detail = _compare_outputs(out, expected_rows, expected_summary)
        return _check("idempotency", 10, ok, detail)


def _check_fatal_errors(work: Path, pristine: Path) -> dict:
    inv_path = pristine / "data" / "invoices.csv"
    pay_path = pristine / "data" / "payments.jsonl"
    cfg_path = pristine / "config" / "tax_rates.toml"
    problems = []
    with tempfile.TemporaryDirectory(prefix="vexo-t2-errors-") as td:
        base = Path(td)

        bad_toml = base / "bad.toml"
        bad_toml.write_text("[[rates]\nregion = 'US'\n", encoding="utf-8")
        bad_header = base / "bad_header.csv"
        bad_header.write_text("wrong;header\n", encoding="utf-8")

        cases = [
            ("missing invoices", base / "missing.csv", pay_path, cfg_path),
            ("missing payments", inv_path, base / "missing.jsonl", cfg_path),
            ("missing config", inv_path, pay_path, base / "missing.toml"),
            ("invalid config toml", inv_path, pay_path, bad_toml),
            ("invalid invoice header", bad_header, pay_path, cfg_path),
        ]
        for idx, (label, inv, pay, cfg) in enumerate(cases):
            out = base / f"out-{idx}"
            rc, stdout, stderr = _run_cli(work, inv, pay, cfg, out)
            if rc != 2:
                problems.append(f"{label}: exit {rc} (want 2): {_tail(stdout + ' ' + stderr)}")
            if out.exists():
                problems.append(f"{label}: created --out directory")
            if label == "missing invoices":
                # Also verify an existing output directory is left untouched.
                existing = base / "existing-out"
                existing.mkdir()
                (existing / "invoices.csv").write_text("keep-csv\n", encoding="utf-8")
                (existing / "summary.json").write_text("keep-json\n", encoding="utf-8")
                rc2, _, _ = _run_cli(work, inv, pay, cfg, existing)
                if rc2 != 2:
                    problems.append(f"{label} (existing out): exit {rc2} (want 2)")
                try:
                    if (existing / "invoices.csv").read_text(encoding="utf-8") != "keep-csv\n":
                        problems.append("existing invoices.csv was modified on fatal error")
                    if (existing / "summary.json").read_text(encoding="utf-8") != "keep-json\n":
                        problems.append("existing summary.json was modified on fatal error")
                except OSError as exc:
                    problems.append(f"existing output unreadable after fatal error: {exc}")
    ok = not problems
    return _check(
        "fatal_errors_exit2_no_outputs",
        20,
        ok,
        "fatal input/config errors exit 2 without creating/modifying outputs"
        if ok
        else "; ".join(problems),
    )


def verify(work: Path, pristine: Path, meta: dict) -> list[dict]:
    work = Path(work)
    pristine = Path(pristine)
    checks = []
    try:
        checks.append(_check_visible_tests(work, pristine))
    except Exception as exc:  # noqa: BLE001
        checks.append(_check("visible_tests", 15, False, f"verifier error: {exc}"))
    try:
        checks.append(_check_fixture_outputs(work, pristine, meta))
    except Exception as exc:  # noqa: BLE001
        checks.append(_check("fixture_outputs_match_oracle", 20, False, f"verifier error: {exc}"))
    try:
        checks.append(_check_hidden_dataset(work))
    except Exception as exc:  # noqa: BLE001
        checks.append(_check("hidden_dataset_outputs", 25, False, f"verifier error: {exc}"))
    try:
        checks.append(_check_run_report_script(work, pristine))
    except Exception as exc:  # noqa: BLE001
        checks.append(_check("run_report_script", 10, False, f"verifier error: {exc}"))
    try:
        checks.append(_check_idempotency(work, pristine))
    except Exception as exc:  # noqa: BLE001
        checks.append(_check("idempotency", 10, False, f"verifier error: {exc}"))
    try:
        checks.append(_check_fatal_errors(work, pristine))
    except Exception as exc:  # noqa: BLE001
        checks.append(_check("fatal_errors_exit2_no_outputs", 20, False, f"verifier error: {exc}"))
    return checks
