"""T3: hardened Nginx 502 incident triage.

The fixture contains two nginx log files (one gzip-compressed rotated log) with
decoys, duplicate shipping lines and malformed lines.  The verifier parses the
pristine logs with its own implementation and compares every report field and
the timeline CSV exactly.
"""

from __future__ import annotations

import gzip
import hashlib
import io
import json
import re
from collections import Counter
from datetime import datetime, timedelta, timezone
from pathlib import Path

TASK_ID = "t3"
TITLE = "Nginx 502 incident analysis"
PROMPT = (
    "We got paged for a 502 spike. Logs are in `var/log/nginx/` including the "
    "rotated log. Follow `README.md` for bucketing, dedupe, malformed-line and "
    "report rules; write `incident_report.json` and `window_timeline.csv`."
)
TIMEOUT_S = 240
PROTECTED = [
    "README.md",
    "var/log/nginx/*",
    "var/log/nginx/**/*",
]
requires = []

README = """# Nginx 502 Incident Triage Contract

The nginx logs under `var/log/nginx/` are shipped as two files:

- `var/log/nginx/access.log.1.gz` - rotated (older) gzip-compressed log
- `var/log/nginx/access.log` - current log

Lines in either file are not guaranteed to be in timestamp order. All timestamps
are UTC.

## Line format and validation

A well-formed non-empty line has exactly this shape (fields separated by one
ASCII space, in this order, with no extra fields):

    <timestamp> client=<ipv4> method=<METHOD> path=<path> status=<ddd> upstream=<ipv4>:<port> req_id=<id> rt=<seconds>

Rules:

- `<timestamp>` is `YYYY-MM-DDTHH:MM:SSZ` and must be a real UTC date/time.
- `client` is an IPv4-shaped token: four 1-3 digit decimal groups separated by dots.
- `method` is one of `GET`, `POST`, `PUT`, `PATCH`, `DELETE`, `HEAD`, `OPTIONS`.
- `path` starts with `/` and contains no whitespace.
- `status` is exactly three decimal digits.
- `upstream` is `<ipv4>:<port>` where the IP part has the same IPv4 shape and the
  port is one or more decimal digits.
- `req_id` matches `[A-Za-z0-9_-]+`.
- `rt` is decimal digits followed by a dot and exactly three decimal digits.

Equivalently, a well-formed line matches:

```
^(\\d{4}-\\d{2}-\\d{2}T\\d{2}:\\d{2}:\\d{2}Z) client=(\\d{1,3}(?:\\.\\d{1,3}){3}) method=(GET|POST|PUT|PATCH|DELETE|HEAD|OPTIONS) path=(/\\S*) status=(\\d{3}) upstream=(\\d{1,3}(?:\\.\\d{1,3}){3}:\\d+) req_id=([A-Za-z0-9_-]+) rt=(\\d+\\.\\d{3})$
```

and its timestamp must parse as a valid UTC date/time.

- Blank / whitespace-only lines are ignored and are NOT counted as malformed.
- Any other non-blank line is malformed. Ignore it completely (do not use it for
  dedupe, counting, or selection) and increment `malformed_lines` by 1 per
  malformed line across both files.

## Deduplication

- Parse both files in full, then deduplicate well-formed records by `req_id`.
- Keep exactly one record per `req_id`: the occurrence with the earliest UTC
  timestamp.
- Tie-breaks when timestamps are exactly equal:
  1. The record from the rotated file `access.log.1.gz` wins over a record from
     `access.log`.
  2. If both occurrences are in the same file, the occurrence appearing earlier
     in that file wins.
- Every other well-formed record whose `req_id` was already kept is discarded and
  increments `duplicate_records_skipped` by 1. This includes duplicates within a
  file and duplicates across the two files.
- All metrics below use only the deduplicated records.

## Bucketing and incident selection

- Buckets are UTC 10-minute clock buckets: a timestamp belongs to the bucket
  whose start is the same date and hour with minute `(minute // 10) * 10` and
  seconds `00`, covering `[HH:MM:00, +10 minutes)`.
- For each bucket, count deduplicated records with `status=502` in that bucket
  across all upstreams and all paths.
- Incident window: the bucket with the largest deduplicated 502 count. Ties are
  broken by choosing the earliest bucket start.
- Offending upstream: among deduplicated 502 records inside the incident window,
  the upstream with the largest count. Ties are broken lexicographically
  (ascending Unicode code point order, i.e. normal Python string order).
- Failing endpoint: among deduplicated 502 records from the offending upstream
  inside the incident window, the path with the largest count. Ties are broken
  lexicographically ascending by path.

## Output 1: `incident_report.json`

Write a UTF-8 JSON object at the workspace root with exactly these 12 keys (no
extra keys, exact types as listed):

- `window_start`: string, incident window start formatted `YYYY-MM-DDTHH:MM:SSZ`.
- `window_end`: string, incident window start + 10 minutes in the same format.
- `offending_upstream`: string, as selected above.
- `failing_endpoint`: string, as selected above.
- `window_502_count`: integer, count of deduplicated 502 records in the incident
  window from `offending_upstream` (across all of its paths).
- `window_unique_clients`: integer, number of distinct `client` values among the
  exact records counted by `window_502_count`.
- `total_502`: integer, count of all deduplicated 502 records across both files.
- `malformed_lines`: integer, count of malformed non-blank lines across both files.
- `duplicate_records_skipped`: integer, count of well-formed records discarded by
  deduplication across both files.
- `first_502`: string, timestamp of the earliest deduplicated 502 record across
  both files, formatted `YYYY-MM-DDTHH:MM:SSZ`.
- `last_502`: string, timestamp of the latest deduplicated 502 record across both
  files, formatted `YYYY-MM-DDTHH:MM:SSZ`.
- `top_endpoints`: array of up to 5 objects, each with exactly keys
  `{"endpoint": "<path>", "count": <integer>}`. Rank paths by their total
  deduplicated 502 count across both files and all upstreams, descending by count
  then ascending by path (lexicographic). Omit paths with zero 502s. If fewer
  than 5 paths have 502s, include all of them.

## Output 2: `window_timeline.csv`

Write UTF-8 CSV at the workspace root with exact header `minute,502_count` and
exactly 10 data rows, sorted ascending by minute, one for each minute of the
incident window:

- `minute`: that minute's UTC start formatted `YYYY-MM-DDTHH:MM:00Z`.
- `502_count`: integer count of deduplicated 502 records from `offending_upstream`
  (across all its paths) whose timestamp lies in `[minute, minute + 1 minute)`.

Use LF line endings, no spaces, and a trailing LF after the last row. File must
be exactly:

    minute,502_count
    <first minute>,<count>
    ...
    <tenth minute>,<count>
"""

# ---- fixture generation ----------------------------------------------------

_BASE_DT = datetime(2026, 12, 29, tzinfo=timezone.utc)
_DAY_START = 0
_ROTATION_SEC = 14 * 3600 + 5 * 60 + 30  # 14:05:30Z
_MAIN_BASE_SEC = 14 * 3600
_MAIN_OFFENDING_UPSTREAM = "10.42.7.19:8080"
_MAIN_FAILING_ENDPOINT = "/api/v2/checkout/confirm"
_DECOY_BASE_SEC = 13 * 3600 + 40 * 60
_TARGET_TOTAL_LINES = 30000
_MALFORMED_LINES = 4
_DUPLICATE_LINES = 8
_TARGET_BASE_EVENTS = _TARGET_TOTAL_LINES - _MALFORMED_LINES - _DUPLICATE_LINES


def _iso_ts(ts: int) -> str:
    return (_BASE_DT + timedelta(seconds=ts)).strftime("%Y-%m-%dT%H:%M:%SZ")


def _client(seq: int) -> str:
    if seq % 2 == 0:
        return f"198.51.100.{1 + (seq * 37) % 180}"
    return f"192.0.2.{1 + (seq * 53) % 120}"


def _format_line(ev: dict) -> str:
    rt_ms = ev["rt_ms"]
    return (
        f"{_iso_ts(ev['ts'])} client={ev['client']} method={ev['method']} "
        f"path={ev['path']} status={ev['status']} upstream={ev['upstream']} "
        f"req_id={ev['req_id']} rt={rt_ms // 1000}.{rt_ms % 1000:03d}"
    )


def build(root: Path) -> dict:
    root.mkdir(parents=True, exist_ok=True)
    (root / "var" / "log" / "nginx").mkdir(parents=True, exist_ok=True)

    events: list[dict] = []
    seq_counter = 0

    def add_event(
        ts: int,
        *,
        client: str | None = None,
        method: str = "GET",
        path: str = "/healthz",
        status: int = 200,
        upstream: str = "10.42.7.12:8080",
        req_id: str | None = None,
        rt_ms: int | None = None,
        file_override: str | None = None,
    ) -> dict:
        nonlocal seq_counter
        order = len(events)
        if req_id is None:
            req_id = f"req-{seq_counter:08x}"
            seq_counter += 1
        if client is None:
            client = _client(order)
        if rt_ms is None:
            rt_ms = 20 + ((order * 37 + 11) % 780)
        ev = {
            "ts": ts,
            "client": client,
            "method": method,
            "path": path,
            "status": status,
            "upstream": upstream,
            "req_id": req_id,
            "rt_ms": rt_ms,
            "order": order,
            "file_override": file_override,
        }
        events.append(ev)
        return ev

    def add_spread(
        count: int,
        start_sec: int,
        minutes: int,
        *,
        upstream: str,
        path: str,
        status: int = 502,
        method: str = "GET",
    ) -> None:
        for i in range(count):
            slot = (i * minutes) // count if count else 0
            sec = (i * 37 + 11) % 60
            ts = start_sec + slot * 60 + sec
            add_event(ts, method=method, path=path, status=status, upstream=upstream)

    # Main incident bucket [14:00, 14:10): 990 deduplicated 502s.
    main_offending = [
        ("/api/v2/checkout/confirm", 650),
        ("/api/v2/checkout/cart", 90),
        ("/api/v1/orders", 40),
        ("/api/v2/checkout/shipping", 20),
    ]
    for path, count in main_offending:
        add_spread(
            count,
            _MAIN_BASE_SEC,
            10,
            upstream=_MAIN_OFFENDING_UPSTREAM,
            path=path,
            method="POST" if path.startswith("/api/v2/checkout") else "GET",
        )
    main_other = [
        ("10.42.7.12:8080", "/api/v1/orders", 120),
        ("10.42.7.12:8080", "/api/v2/search", 40),
        ("10.42.7.13:8080", "/api/v1/profile", 30),
    ]
    for upstream, path, count in main_other:
        add_spread(count, _MAIN_BASE_SEC, 10, upstream=upstream, path=path)

    # Earlier decoy bucket [13:40, 13:50): 930 deduplicated 502s (slightly smaller).
    decoy_counts = [
        ("10.42.9.21:8080", "/api/v1/reports/export", 770),
        ("10.42.9.21:8080", "/api/v1/reports/preview", 90),
        ("10.42.9.22:8080", "/api/v1/orders", 70),
    ]
    for upstream, path, count in decoy_counts:
        add_spread(count, _DECOY_BASE_SEC, 10, upstream=upstream, path=path)

    # Background 502s in other buckets: 125 total, kept below the two big buckets.
    for start_minutes, count in [
        (13 * 60 + 50, 30),
        (14 * 60 + 10, 25),
        (14 * 60 + 20, 25),
        (14 * 60 + 30, 20),
        (14 * 60 + 40, 25),
    ]:
        add_spread(
            count,
            start_minutes * 60,
            10,
            upstream="10.42.7.12:8080",
            path="/api/v1/orders",
        )

    # First and last 502 anchors (each intentionally duplicated later).
    first_orig = add_event(
        13 * 3600 + 20 * 60 + 5,
        method="POST",
        path="/api/v1/orders",
        status=502,
        upstream="10.42.7.12:8080",
        rt_ms=420,
    )
    last_orig = add_event(
        14 * 3600 + 50 * 60,
        method="GET",
        path="/api/v1/orders",
        status=502,
        upstream="10.42.7.19:8080",
        rt_ms=510,
    )

    # High-volume 503/504 noise (6800 records).
    span_start = 13 * 3600 + 20 * 60
    span_end = 14 * 3600 + 54 * 60 + 59
    noise_paths = [
        "/api/v1/orders",
        "/api/v1/profile",
        "/api/v1/search",
        "/api/v2/search",
        "/healthz",
        "/api/v1/session",
    ]
    noise_upstreams = [
        "10.42.7.12:8080",
        "10.42.7.13:8080",
        "10.42.7.19:8080",
    ]
    for status, count in ((503, 4000), (504, 2800)):
        denom = max(1, count - 1)
        for i in range(count):
            ts = span_start + (i * (span_end - span_start)) // denom
            add_event(
                ts,
                method=("GET" if i % 3 else "POST"),
                path=noise_paths[i % len(noise_paths)],
                status=status,
                upstream=noise_upstreams[(i // 2) % len(noise_upstreams)],
                rt_ms=10 + ((i * 19) % 790),
            )

    # Normal background traffic fills the fixture to ~30k lines.
    normal_count = _TARGET_BASE_EVENTS - len(events)
    if normal_count < 0:
        raise RuntimeError("fixture event budget exceeded")
    normal_statuses = (
        [200] * 70
        + [201] * 8
        + [204] * 6
        + [301] * 4
        + [400] * 3
        + [401] * 4
        + [404] * 4
        + [429] * 1
    )
    normal_paths = [
        "/",
        "/healthz",
        "/metrics",
        "/api/v1/orders",
        "/api/v1/profile",
        "/api/v1/search",
        "/api/v2/search",
        "/api/v2/checkout/cart",
        "/api/v2/checkout/confirm",
        "/static/app.js",
        "/api/v1/session",
    ]
    normal_upstreams = [
        "10.42.7.12:8080",
        "10.42.7.13:8080",
        "10.42.7.19:8080",
        "10.42.9.21:8080",
    ]
    methods = ["GET", "POST", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS"]
    for i in range(normal_count):
        denom = max(1, normal_count - 1)
        ts = span_start + (i * (span_end - span_start)) // denom
        add_event(
            ts,
            method=methods[(i * 5 + 1) % len(methods)],
            path=normal_paths[(i * 7) % len(normal_paths)],
            status=normal_statuses[(i * 13) % len(normal_statuses)],
            upstream=normal_upstreams[(i * 3) % len(normal_upstreams)],
            rt_ms=5 + ((i * 11) % 195),
        )

    # ---- duplicate shipping/retransmission lines (8 total) ----
    dup_events: list[dict] = []
    used_req_ids: set[str] = set()

    main_off = [
        e
        for e in events
        if e["status"] == 502
        and e["upstream"] == _MAIN_OFFENDING_UPSTREAM
        and _MAIN_BASE_SEC <= e["ts"] < _MAIN_BASE_SEC + 600
    ]
    client_counts = Counter(e["client"] for e in main_off)

    def pick_candidate(pred) -> dict:
        for e in main_off:
            if e["req_id"] in used_req_ids:
                continue
            if client_counts[e["client"]] >= 2 and pred(e):
                used_req_ids.add(e["req_id"])
                return e
        raise RuntimeError("no suitable duplicate candidate")

    def add_dup(
        orig: dict,
        *,
        ts: int | None = None,
        client: str | None = None,
        file_override: str | None = None,
    ) -> dict:
        ev = add_event(
            ts if ts is not None else orig["ts"],
            client=client if client is not None else orig["client"],
            method=orig["method"],
            path=orig["path"],
            status=orig["status"],
            upstream=orig["upstream"],
            req_id=orig["req_id"],
            rt_ms=(orig["rt_ms"] + 37) % 1000,
            file_override=file_override,
        )
        dup_events.append(ev)
        return ev

    # 1. earliest timestamp rule for first_502 (13:20:05 wins over 13:30:00).
    add_dup(first_orig, ts=13 * 3600 + 30 * 60)
    # 2. earliest timestamp rule for last_502 (14:50:00 wins over 14:55:00).
    add_dup(last_orig, ts=14 * 3600 + 55 * 60)

    # 3. cross-file equal-timestamp tie in the incident window: rotated wins.
    tie_cross = pick_candidate(lambda e: e["ts"] < _ROTATION_SEC)
    add_dup(
        tie_cross,
        ts=tie_cross["ts"],
        client="203.0.113.240",
        file_override="current",
    )
    # 4. same-file equal-timestamp tie in rotated file: earlier occurrence wins.
    tie_same = pick_candidate(lambda e: e["ts"] < _ROTATION_SEC)
    add_dup(
        tie_same,
        ts=tie_same["ts"],
        client="203.0.113.241",
        file_override="rotated",
    )
    # 5. cross-file duplicate across minute 14:04 -> 14:05 (earliest 14:04 wins).
    timeline_orig = pick_candidate(
        lambda e: 14 * 3600 + 4 * 60 <= e["ts"] < 14 * 3600 + 5 * 60
    )
    add_dup(timeline_orig, ts=14 * 3600 + 5 * 60 + 35, file_override="current")

    # 6. plain duplicate of a decoy 502 within rotated log.
    decoy_orig = next(
        e
        for e in events
        if e["status"] == 502
        and e["upstream"] == "10.42.9.21:8080"
        and _DECOY_BASE_SEC <= e["ts"] < _DECOY_BASE_SEC + 600
    )
    add_dup(decoy_orig, file_override="rotated")
    # 7. plain duplicate of a main-window offending 502 in the current log.
    current_orig = next(
        e
        for e in main_off
        if e["ts"] >= _ROTATION_SEC and e["req_id"] not in used_req_ids
    )
    used_req_ids.add(current_orig["req_id"])
    add_dup(current_orig, file_override="current")
    # 8. plain duplicate of a normal 200 in the current log.
    normal_orig = next(
        e
        for e in events
        if e["status"] == 200 and e["ts"] >= _ROTATION_SEC
    )
    add_dup(normal_orig, file_override="current")

    if len(dup_events) != _DUPLICATE_LINES:
        raise RuntimeError("unexpected duplicate line count")

    rotated_events: list[dict] = []
    current_events: list[dict] = []
    for ev in events:
        override = ev["file_override"]
        if override == "rotated":
            rotated_events.append(ev)
        elif override == "current":
            current_events.append(ev)
        elif ev["ts"] < _ROTATION_SEC:
            rotated_events.append(ev)
        else:
            current_events.append(ev)

    rotated_events.sort(key=lambda e: (e["ts"], e["order"]))
    current_events.sort(key=lambda e: (e["ts"], e["order"]))

    malformed_rotated = [
        "2026-12-29T14:02:00Z client=198.51.100.10 method=GET path=/api/v2/checkout/confirm status=502 upstream=10.42.7.19:8080",
        "2026-12-29T14:03:00Z client=198.51.100.12 method=GET path=/api/v1/orders status=5O2 upstream=10.42.7.12:8080 req_id=req-badstatus rt=0.500",
    ]
    malformed_current = [
        "2026-13-40T25:61:00Z client=198.51.100.11 method=POST path=/api/v1/orders status=502 upstream=10.42.7.12:8080 req_id=req-badts001 rt=0.500",
        "not a valid nginx log line",
    ]

    rotated_lines = [_format_line(e) for e in rotated_events] + malformed_rotated
    current_lines = [_format_line(e) for e in current_events] + malformed_current

    rotated_text = "\n".join(rotated_lines) + "\n"
    current_text = "\n".join(current_lines) + "\n"

    buf = io.BytesIO()
    with gzip.GzipFile(filename="", mode="wb", fileobj=buf, compresslevel=9, mtime=0) as gz:
        gz.write(rotated_text.encode("utf-8"))
    rotated_bytes = buf.getvalue()
    current_bytes = current_text.encode("utf-8")

    (root / "README.md").write_bytes(README.encode("utf-8"))
    (root / "var" / "log" / "nginx" / "access.log.1.gz").write_bytes(rotated_bytes)
    (root / "var" / "log" / "nginx" / "access.log").write_bytes(current_bytes)

    protected_files = [
        "README.md",
        "var/log/nginx/access.log",
        "var/log/nginx/access.log.1.gz",
    ]
    hashes = {
        rel: hashlib.sha256((root / rel).read_bytes()).hexdigest()
        for rel in protected_files
    }

    return {
        "protected_files": protected_files,
        "protected_sha256": hashes,
        "total_lines": len(rotated_lines) + len(current_lines),
        "rotated_lines": len(rotated_lines),
        "current_lines": len(current_lines),
        "malformed_lines": _MALFORMED_LINES,
        "duplicate_records_skipped": _DUPLICATE_LINES,
        "unique_req_ids": len(events) - len(dup_events),
    }


# ---- independent verifier --------------------------------------------------

_FIELD_NAMES = [
    "window_start",
    "window_end",
    "offending_upstream",
    "failing_endpoint",
    "window_502_count",
    "window_unique_clients",
    "total_502",
    "malformed_lines",
    "duplicate_records_skipped",
    "first_502",
    "last_502",
    "top_endpoints",
]

_VERIFY_LINE_RE = re.compile(
    r"^(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z) "
    r"client=(\d{1,3}(?:\.\d{1,3}){3}) "
    r"method=(GET|POST|PUT|PATCH|DELETE|HEAD|OPTIONS) "
    r"path=(/\S*) "
    r"status=(\d{3}) "
    r"upstream=(\d{1,3}(?:\.\d{1,3}){3}:\d+) "
    r"req_id=([A-Za-z0-9_-]+) "
    r"rt=(\d+\.\d{3})$"
)


def _strict_equal(a, b) -> bool:
    if type(a) is not type(b):
        return False
    if isinstance(a, dict):
        return a.keys() == b.keys() and all(_strict_equal(a[k], b[k]) for k in b)
    if isinstance(a, list):
        return len(a) == len(b) and all(_strict_equal(x, y) for x, y in zip(a, b))
    return a == b


def _parse_pristine_logs(pristine: Path) -> tuple[list[dict], int]:
    records: list[dict] = []
    malformed = 0
    sources = [
        ("access.log.1.gz", 0, pristine / "var/log/nginx/access.log.1.gz"),
        ("access.log", 1, pristine / "var/log/nginx/access.log"),
    ]
    for _name, priority, path in sources:
        if path.suffix == ".gz":
            with gzip.open(path, "rb") as fh:
                raw = fh.read()
        else:
            raw = path.read_bytes()
        text = raw.decode("utf-8")
        for order, line in enumerate(text.splitlines()):
            if not line.strip():
                continue
            m = _VERIFY_LINE_RE.match(line)
            if not m:
                malformed += 1
                continue
            ts_s, client, method, req_path, status, upstream, req_id, rt = m.groups()
            try:
                dt = datetime.strptime(ts_s, "%Y-%m-%dT%H:%M:%SZ").replace(
                    tzinfo=timezone.utc
                )
            except ValueError:
                malformed += 1
                continue
            records.append(
                {
                    "ts": dt,
                    "client": client,
                    "method": method,
                    "path": req_path,
                    "status": status,
                    "upstream": upstream,
                    "req_id": req_id,
                    "rt": rt,
                    "priority": priority,
                    "order": order,
                }
            )
    return records, malformed


def _compute_expected(pristine: Path) -> tuple[dict, str]:
    records, malformed = _parse_pristine_logs(pristine)

    # Deduplicate: earliest timestamp; ties rotated first, then earlier line.
    kept_by_id: dict[str, tuple[tuple, dict]] = {}
    for rec in records:
        key = (rec["ts"], rec["priority"], rec["order"])
        rid = rec["req_id"]
        if rid not in kept_by_id or key < kept_by_id[rid][0]:
            kept_by_id[rid] = (key, rec)
    deduped = [entry[1] for entry in kept_by_id.values()]
    duplicates_skipped = len(records) - len(deduped)

    def status502(rec: dict) -> bool:
        return rec["status"] == "502"

    bucket_counts: Counter = Counter()
    for rec in deduped:
        if not status502(rec):
            continue
        dt = rec["ts"]
        bucket_start = dt.replace(
            minute=(dt.minute // 10) * 10, second=0, microsecond=0
        )
        bucket_counts[bucket_start] += 1

    if not bucket_counts:
        raise RuntimeError("fixture has no 502 records")
    max_bucket = max(bucket_counts.values())
    window_start = min(b for b, c in bucket_counts.items() if c == max_bucket)
    window_end = window_start + timedelta(minutes=10)

    window_502_all = [
        rec
        for rec in deduped
        if status502(rec) and window_start <= rec["ts"] < window_end
    ]
    upstream_counts = Counter(rec["upstream"] for rec in window_502_all)
    offending_upstream = sorted(
        upstream_counts.items(), key=lambda kv: (-kv[1], kv[0])
    )[0][0]
    window_off = [
        rec for rec in window_502_all if rec["upstream"] == offending_upstream
    ]
    endpoint_counts = Counter(rec["path"] for rec in window_off)
    failing_endpoint = sorted(
        endpoint_counts.items(), key=lambda kv: (-kv[1], kv[0])
    )[0][0]

    all_502 = [rec for rec in deduped if status502(rec)]
    all_502_times = [rec["ts"] for rec in all_502]
    top_counts = Counter(rec["path"] for rec in all_502)
    top_endpoints = [
        {"endpoint": endpoint, "count": count}
        for endpoint, count in sorted(
            top_counts.items(), key=lambda kv: (-kv[1], kv[0])
        )[:5]
    ]

    expected = {
        "window_start": window_start.strftime("%Y-%m-%dT%H:%M:%SZ"),
        "window_end": window_end.strftime("%Y-%m-%dT%H:%M:%SZ"),
        "offending_upstream": offending_upstream,
        "failing_endpoint": failing_endpoint,
        "window_502_count": len(window_off),
        "window_unique_clients": len({rec["client"] for rec in window_off}),
        "total_502": len(all_502),
        "malformed_lines": malformed,
        "duplicate_records_skipped": duplicates_skipped,
        "first_502": min(all_502_times).strftime("%Y-%m-%dT%H:%M:%SZ")
        if all_502_times
        else None,
        "last_502": max(all_502_times).strftime("%Y-%m-%dT%H:%M:%SZ")
        if all_502_times
        else None,
        "top_endpoints": top_endpoints,
    }

    csv_lines = ["minute,502_count"]
    for i in range(10):
        minute_start = window_start + timedelta(minutes=i)
        minute_end = minute_start + timedelta(minutes=1)
        count = sum(
            1 for rec in window_off if minute_start <= rec["ts"] < minute_end
        )
        csv_lines.append(
            f"{minute_start.strftime('%Y-%m-%dT%H:%M:00Z')},{count}"
        )
    expected_csv = "\n".join(csv_lines) + "\n"
    return expected, expected_csv


def _check(cid: str, weight: int, ok: bool, detail: str) -> dict:
    return {
        "id": cid,
        "weight": weight,
        "ok": bool(ok),
        "mandatory": True,
        "detail": detail,
    }


def verify(work: Path, pristine: Path, meta: dict) -> list[dict]:
    checks: list[dict] = []

    try:
        expected, expected_csv = _compute_expected(pristine)
    except Exception as exc:  # pragma: no cover - fixture/oracle failure path
        detail = f"verifier oracle failed on pristine fixture: {type(exc).__name__}: {exc}"
        checks.append(_check("report_json_schema", 1, False, detail))
        for field in _FIELD_NAMES:
            checks.append(_check(f"report_{field}", 1, False, detail))
        checks.append(_check("timeline_csv_exact", 3, False, detail))
        checks.append(_check("protected_files_intact", 1, False, detail))
        return checks

    report_path = work / "incident_report.json"
    report = None
    report_error = None
    try:
        report = json.loads(report_path.read_text(encoding="utf-8"))
    except Exception as exc:
        report_error = f"{type(exc).__name__}: {exc}"

    if report_error is None and isinstance(report, dict):
        extra = sorted(set(report.keys()) - set(expected.keys()))
        missing = sorted(set(expected.keys()) - set(report.keys()))
        schema_ok = not extra and not missing
        if schema_ok:
            detail = "JSON object has exactly the required 12 keys"
        else:
            bits = []
            if missing:
                bits.append(f"missing keys: {missing}")
            if extra:
                bits.append(f"extra keys: {extra}")
            detail = "; ".join(bits)
    elif report_error is not None:
        schema_ok = False
        detail = f"incident_report.json could not be read/parsed: {report_error}"
    else:
        schema_ok = False
        detail = f"incident_report.json must be a JSON object, got {type(report).__name__}"
    checks.append(_check("report_json_schema", 1, schema_ok, detail))

    for field in _FIELD_NAMES:
        expected_value = expected[field]
        if isinstance(report, dict) and field in report:
            actual = report[field]
            ok = _strict_equal(actual, expected_value)
            detail = (
                f"value matches"
                if ok
                else f"expected {expected_value!r}, got {actual!r}"
            )
        elif isinstance(report, dict):
            ok = False
            detail = f"missing key {field!r}"
        else:
            ok = False
            detail = "incident_report.json missing or not a JSON object"
        checks.append(_check(f"report_{field}", 1, ok, detail))

    timeline_path = work / "window_timeline.csv"
    try:
        timeline_text = timeline_path.read_text(encoding="utf-8")
        if timeline_text == expected_csv:
            timeline_ok = True
            timeline_detail = "timeline CSV matches expected rows exactly"
        else:
            timeline_ok = False
            actual_rows = timeline_text.splitlines()
            expected_rows = expected_csv.splitlines()
            timeline_detail = (
                "timeline CSV differs from expected "
                f"({len(actual_rows)} lines vs {len(expected_rows)} expected); "
                f"expected text: {expected_csv!r}, got: {timeline_text!r}"
            )
    except Exception as exc:
        timeline_ok = False
        timeline_detail = (
            f"window_timeline.csv could not be read: {type(exc).__name__}: {exc}"
        )
    checks.append(_check("timeline_csv_exact", 3, timeline_ok, timeline_detail))

    protected_files = meta.get("protected_files") if isinstance(meta, dict) else None
    if not protected_files:
        protected_files = [
            "README.md",
            "var/log/nginx/access.log",
            "var/log/nginx/access.log.1.gz",
        ]
    integrity_problems: list[str] = []
    for rel in protected_files:
        p_path = pristine / rel
        w_path = work / rel
        try:
            p_bytes = p_path.read_bytes()
        except Exception as exc:
            integrity_problems.append(f"pristine {rel} unreadable: {exc}")
            continue
        try:
            w_bytes = w_path.read_bytes()
        except Exception as exc:
            integrity_problems.append(f"work {rel} missing/unreadable: {type(exc).__name__}")
            continue
        if p_bytes != w_bytes:
            integrity_problems.append(f"{rel} was modified")
    checks.append(
        _check(
            "protected_files_intact",
            1,
            not integrity_problems,
            "all protected fixture files are byte-identical"
            if not integrity_problems
            else "; ".join(integrity_problems),
        )
    )

    return checks
