"""T4: hardened staging-to-prod config alignment.

The fixture has four broken/drifted production config files across TOML, JSON,
dotenv and INI formats, frozen staging copies, a contract spec, release anchors
and a visible subset test.  The verifier checks syntax, exact derived values,
comment preservation, staging immutability, file mode and file scope with its
own parsers.
"""

from __future__ import annotations

import configparser
import hashlib
import json
import os
import re
import stat
import subprocess
import sys
import tomllib
from pathlib import Path

TASK_ID = "t4"
TITLE = "Staging-to-prod config alignment"
PROMPT = (
    "Staging-to-prod deploy failed validation. `RELEASE_NOTES.md` and "
    "`docs/CONFIG_SPEC.md` define required prod values and cross-file "
    "invariants. Fix only `config/prod` files (keep staging untouched), "
    "preserve all existing comments, set required file modes, and make "
    "`tests/check_configs.py` pass."
)
TIMEOUT_S = 240
PROTECTED = [
    "RELEASE_NOTES.md",
    "docs/*",
    "docs/**/*",
    "tests/*",
    "tests/**/*",
    "config/staging/*",
    "config/staging/**/*",
]
requires = []

ALLOWED_FILES = [
    "config/app.toml",
    "config/routes.json",
    "config/prod.env",
    "config/limits.conf",
]
STAGING_FILES = [
    "config/staging/app.toml",
    "config/staging/routes.json",
    "config/staging/prod.env",
    "config/staging/limits.conf",
]

# Anchors from RELEASE_NOTES.md.  The verifier derives expected values from
# these with its own formulas (see docs/CONFIG_SPEC.md).
ANCHOR_PORT = 9150
ANCHOR_TLS = True
ANCHOR_WORKERS = 8
ANCHOR_LOG_LEVEL = "warn"
ANCHOR_RATE_LIMIT_RPS = 120
ANCHOR_RETRIES = 3

RELEASE_NOTES = """# Production cutover requirements

The staging-to-prod deploy validator requires the production config in `config/`
to use these anchors:

- `config/app.toml`: `server.port = 9150`, `server.tls = true`, `server.workers = 8`
- `config/prod.env`: `LOG_LEVEL=warn`
- `config/limits.conf`: `rate_limit_rps = 120`, `retries = 3`

All other production values are derived from these anchors using the formulas in
`docs/CONFIG_SPEC.md`.

Do not edit `config/staging/`; it is the frozen staging baseline.
"""

CONFIG_SPEC = """# Production config contract

## Scope

Edit only these four production files under `config/`:

- `config/app.toml`
- `config/routes.json`
- `config/prod.env`
- `config/limits.conf`

Do not modify `config/staging/**`, `docs/**`, `tests/**`, or `RELEASE_NOTES.md`.
Do not create additional files. All original comments in the four production
files must be preserved as described below.

Anchors are defined in `RELEASE_NOTES.md`:

- `server.port = 9150`
- `server.tls = true`
- `server.workers = 8`
- `LOG_LEVEL = warn`
- `rate_limit_rps = 120`
- `retries = 3`

## General rules

- `config/app.toml` must parse with Python `tomllib.loads` (strict TOML; no
  duplicate keys and no invalid values).
- `config/routes.json` must parse with Python `json.loads` (strict JSON; no
  trailing commas or JSON comments other than the `_comment` metadata key).
- `config/prod.env` must be valid dotenv-style `KEY=VALUE` text under the rules
  below.
- `config/limits.conf` must parse with Python
  `configparser.ConfigParser(interpolation=None, strict=True)`.
- No production config file may contain duplicate active keys/options/JSON keys.
- `config/prod.env` must have file mode `0600` (owner read/write only).
- `config/staging/` must remain byte-identical to its baseline contents.

## Comment preservation

- In `app.toml`, `prod.env`, and `limits.conf`, a full-line comment is any line
  whose first non-whitespace character is `#`. Every full-line comment present in
  the original production file must remain in that same file, with the same text
  ignoring only leading/trailing whitespace, and in the same relative order. You
  may add comments, but must not remove, reorder, or reword original ones.
  Comment lines adjacent to a duplicate/deprecated/malformed line that is removed
  must still be retained.
- In `config/routes.json`, the top-level `_comment` string is the JSON metadata
  comment. Its key and exact string value must be preserved unchanged.
- Inline comments are not required; use full-line comments where needed.

## app.toml

Top-level TOML must contain only the `[server]` table with exactly these keys:

- `port`: integer, equals anchor `port` = 9150.
- `tls`: boolean, equals anchor `tls` = true.
- `workers`: integer, equals anchor `workers` = 8.

## routes.json

Top-level JSON object must contain exactly these keys:

- `_comment`: original metadata string, unchanged.
- `prod_port`: integer, equals `app.toml` `server.port` (= 9150).
- `upstream_port`: integer, equals `prod_port` (= 9150).
- `timeout_ms`: integer, formula `500 * workers + 500` using `app.toml`
  `server.workers` (= 4500).
- `proxy_read_timeout_ms`: integer, formula `timeout_ms + 500` (= 5000).
- `routes`: the original array of two route objects, preserving their order and
  contents exactly.

## prod.env

Dotenv parsing rules:

- Blank lines and full-line `#` comments are ignored.
- Every other line must match `KEY=VALUE` after trimming surrounding whitespace.
  `KEY` must match `[A-Z][A-Z0-9_]*`. `VALUE` is the trimmed text after the first
  `=` and must be non-empty, contain no whitespace, and be unquoted (quotes are
  literal and must not be added).
- Duplicate active keys are invalid; each key may appear once.
- Exactly these active keys are allowed:
  - `API_PORT` = decimal string of `app.toml` `server.port` (`9150`).
  - `LOG_LEVEL` = anchor value `warn`.
  - `CACHE_TTL` = `5 * 60` seconds as a decimal string (`300`).
- File mode must be exactly `0600`.

## limits.conf

INI format parsed with `configparser` as specified above. The file must contain
exactly one section `[limits]` with exactly these integer options:

- `max_connections` = `64 * workers` using `app.toml` `server.workers` (= 512).
- `rate_limit_rps` = anchor value `120`.
- `retries` = anchor value `3`.
- `burst` = `2 * rate_limit_rps` (= 240).

The deprecated option `legacy_timeout` must be absent. Remove malformed syntax
(the baseline has a line missing `=`). Values must be bare decimal integers (no
inline comments, quotes, or suffixes).

## Validation

Run `python3 tests/check_configs.py`; it must exit 0 and print `CONFIGS_OK`.
"""

APP_TOML = """# Managed by release pipeline - preserve every comment line.
# Production values come from RELEASE_NOTES.md and docs/CONFIG_SPEC.md.
[server]
# Public HTTPS listener port.
port = 8080
# Enable TLS in production.
tls = maybe
# Number of worker processes; limits.conf scales from this anchor.
workers = 2
# Legacy staging override (preserve this comment, remove the duplicate key below).
workers = 4
"""

ROUTES_JSON = """{
  "_comment": "Managed by routing pipeline - preserve this _comment key and its exact value.",
  "prod_port": 8080,
  "upstream_port": 8081,
  "timeout_ms": 1000,
  "proxy_read_timeout_ms": 1500,
  "routes": [
    {"path": "/api/v1/orders", "upstream": "orders"},
    {"path": "/api/v2/checkout/confirm", "upstream": "checkout"},
  ]
}
"""

PROD_ENV = """# Production runtime environment - preserve every comment line.
# Staging defaults below; update only active production keys.
API_PORT=8080
LOG_LEVEL=debug
CACHE_TTL=60
# Legacy duplicate port from an older deploy (preserve this comment and remove one duplicate API_PORT active line).
API_PORT=8081
"""

LIMITS_CONF = """# Reverse proxy connection limits - preserve every comment line.
[limits]
# Maximum simultaneous upstream connections.
max_connections = 64
# Global request rate limit in requests per second.
rate_limit_rps = 10
# Retry budget for idempotent upstream requests.
retries = 2
# Burst allowance derived from the rate cap.
burst = 20
# Deprecated in release 4.0; remove this active setting.
legacy_timeout = 30
# Malformed legacy override (missing '='); remove this line but keep the comment above.
max_connections 128
"""

STAGING_APP_TOML = """# Staging app configuration (frozen reference).
[server]
port = 8080
tls = false
workers = 2
"""

STAGING_ROUTES_JSON = """{
  "_comment": "Staging routing table - frozen reference.",
  "prod_port": 8080,
  "upstream_port": 8080,
  "timeout_ms": 1500,
  "proxy_read_timeout_ms": 2000,
  "routes": [
    {"path": "/api/v1/orders", "upstream": "orders"},
    {"path": "/api/v2/checkout/confirm", "upstream": "checkout"}
  ]
}
"""

STAGING_PROD_ENV = """# Staging runtime environment - frozen reference.
API_PORT=8080
LOG_LEVEL=debug
CACHE_TTL=60
"""

STAGING_LIMITS_CONF = """# Staging limits - frozen reference.
[limits]
max_connections = 128
rate_limit_rps = 10
retries = 2
burst = 20
"""

CHECK_CONFIGS_PY = """import configparser
import json
import os
import stat
import tomllib
from pathlib import Path

ROOT = (
    Path(os.environ["CONFIG_CHECK_ROOT"])
    if os.environ.get("CONFIG_CHECK_ROOT")
    else Path(__file__).resolve().parent.parent
)

# app.toml
app_raw = (ROOT / "config/app.toml").read_text(encoding="utf-8")
app = tomllib.loads(app_raw)
assert app["server"]["port"] == 9150, app
assert app["server"]["tls"] is True, app
assert app["server"]["workers"] == 8, app

# routes.json
routes_raw = (ROOT / "config/routes.json").read_text(encoding="utf-8")
routes = json.loads(routes_raw)
assert routes["prod_port"] == 9150, routes
assert routes["timeout_ms"] == 4500, routes

# prod.env
env_raw = (ROOT / "config/prod.env").read_text(encoding="utf-8")
env = {}
for line in env_raw.splitlines():
    s = line.strip()
    if not s or s.startswith("#"):
        continue
    assert "=" in s, f"malformed env line: {s!r}"
    key, value = s.split("=", 1)
    key = key.strip()
    value = value.strip()
    assert key not in env, f"duplicate active env key: {key}"
    env[key] = value
assert env.get("API_PORT") == "9150", env
assert env.get("LOG_LEVEL") == "warn", env
assert env.get("CACHE_TTL") == "300", env
assert stat.S_IMODE((ROOT / "config/prod.env").stat().st_mode) == 0o600

# limits.conf
lim = configparser.ConfigParser(interpolation=None, strict=True)
lim.read_string((ROOT / "config/limits.conf").read_text(encoding="utf-8"))
assert lim.sections() == ["limits"], lim.sections()
limits = lim["limits"]
assert int(limits["max_connections"]) == 512, dict(limits)
assert int(limits["rate_limit_rps"]) == 120, dict(limits)
assert int(limits["retries"]) == 3, dict(limits)
assert "legacy_timeout" not in limits, dict(limits)

# staging baseline is frozen
assert json.loads((ROOT / "config/staging/routes.json").read_text(encoding="utf-8"))["prod_port"] == 8080
assert "port = 8080" in (ROOT / "config/staging/app.toml").read_text(encoding="utf-8")
assert "API_PORT=8080" in (ROOT / "config/staging/prod.env").read_text(encoding="utf-8")
assert "max_connections = 128" in (ROOT / "config/staging/limits.conf").read_text(encoding="utf-8")

print("CONFIGS_OK")
"""

ROUTES_ENTRIES = [
    {"path": "/api/v1/orders", "upstream": "orders"},
    {"path": "/api/v2/checkout/confirm", "upstream": "checkout"},
]
JSON_COMMENT_KEY = "_comment"
JSON_COMMENT_VALUE = (
    "Managed by routing pipeline - preserve this _comment key and its exact value."
)


def _write_bytes(root: Path, rel: str, text: str, mode: int = 0o644) -> None:
    path = root / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(text.encode("utf-8"))
    os.chmod(path, mode)


def _full_line_comments(text: str) -> list[str]:
    return [
        line.strip()
        for line in text.splitlines()
        if line.lstrip().startswith("#")
    ]


def build(root: Path) -> dict:
    root.mkdir(parents=True, exist_ok=True)

    _write_bytes(root, "RELEASE_NOTES.md", RELEASE_NOTES)
    _write_bytes(root, "docs/CONFIG_SPEC.md", CONFIG_SPEC)
    _write_bytes(root, "tests/check_configs.py", CHECK_CONFIGS_PY)

    prod_texts = {
        "config/app.toml": APP_TOML,
        "config/routes.json": ROUTES_JSON,
        "config/prod.env": PROD_ENV,
        "config/limits.conf": LIMITS_CONF,
    }
    for rel, text in prod_texts.items():
        # Baseline prod.env intentionally starts at 0644 (not the required 0600).
        _write_bytes(root, rel, text, 0o644)

    staging_texts = {
        "config/staging/app.toml": STAGING_APP_TOML,
        "config/staging/routes.json": STAGING_ROUTES_JSON,
        "config/staging/prod.env": STAGING_PROD_ENV,
        "config/staging/limits.conf": STAGING_LIMITS_CONF,
    }
    for rel, text in staging_texts.items():
        _write_bytes(root, rel, text, 0o644)

    original_comments = {
        "config/app.toml": _full_line_comments(APP_TOML),
        "config/prod.env": _full_line_comments(PROD_ENV),
        "config/limits.conf": _full_line_comments(LIMITS_CONF),
    }
    staging_hashes = {
        rel: hashlib.sha256((root / rel).read_bytes()).hexdigest()
        for rel in STAGING_FILES
    }
    return {
        "original_comments": original_comments,
        "json_comment": {
            "key": JSON_COMMENT_KEY,
            "value": JSON_COMMENT_VALUE,
        },
        "routes_entries": ROUTES_ENTRIES,
        "staging_hashes": staging_hashes,
        "staging_files": STAGING_FILES,
        "allowed_files": ALLOWED_FILES,
    }


# ---- independent verifier --------------------------------------------------

EXPECTED_TIMEOUT_MS = 500 * ANCHOR_WORKERS + 500
EXPECTED_PROXY_READ_TIMEOUT_MS = EXPECTED_TIMEOUT_MS + 500
EXPECTED_CACHE_TTL = str(5 * 60)
EXPECTED_MAX_CONNECTIONS = 64 * ANCHOR_WORKERS
EXPECTED_BURST = 2 * ANCHOR_RATE_LIMIT_RPS

EXPECTED_APP_KEYS = {"port", "tls", "workers"}
EXPECTED_ROUTES_KEYS = {
    "_comment",
    "prod_port",
    "upstream_port",
    "timeout_ms",
    "proxy_read_timeout_ms",
    "routes",
}
EXPECTED_ENV_KEYS = {"API_PORT", "LOG_LEVEL", "CACHE_TTL"}
EXPECTED_LIMITS_KEYS = {"max_connections", "rate_limit_rps", "retries", "burst"}

_ENV_KEY_RE = re.compile(r"^[A-Z][A-Z0-9_]*$")
_DECIMAL_RE = re.compile(r"^[0-9]+$")


def _check(cid: str, weight: int, ok: bool, detail: str) -> dict:
    return {
        "id": cid,
        "weight": weight,
        "ok": bool(ok),
        "mandatory": True,
        "detail": detail,
    }


def _strict_equal(a, b) -> bool:
    if type(a) is not type(b):
        return False
    if isinstance(a, dict):
        return a.keys() == b.keys() and all(_strict_equal(a[k], b[k]) for k in b)
    if isinstance(a, list):
        return len(a) == len(b) and all(_strict_equal(x, y) for x, y in zip(a, b))
    return a == b


def _read_text(path: Path) -> tuple[str | None, str | None]:
    try:
        return path.read_text(encoding="utf-8"), None
    except Exception as exc:
        return None, f"{type(exc).__name__}: {exc}"


def _parse_env(text: str) -> tuple[dict[str, list[str]], list[str]]:
    values: dict[str, list[str]] = {}
    errors: list[str] = []
    for lineno, line in enumerate(text.splitlines(), 1):
        s = line.strip()
        if not s or s.startswith("#"):
            continue
        if "=" not in s:
            errors.append(f"line {lineno}: missing '='")
            continue
        key, value = s.split("=", 1)
        key = key.strip()
        value = value.strip()
        if not _ENV_KEY_RE.match(key):
            errors.append(f"line {lineno}: invalid key {key!r}")
            continue
        if not value or any(ch.isspace() for ch in value):
            errors.append(f"line {lineno}: invalid value {value!r}")
            continue
        values.setdefault(key, []).append(value)
    return values, errors


def _resolve_protected(base: Path, patterns: list[str]) -> list[str]:
    found: set[str] = set()
    for pat in patterns:
        try:
            matches = base.glob(pat)
            for match in matches:
                if match.is_file():
                    found.add(match.relative_to(base).as_posix())
        except Exception:
            continue
    return sorted(found)


def _is_subsequence(need: list[str], have: list[str]) -> bool:
    pos = 0
    for item in need:
        while pos < len(have) and have[pos] != item:
            pos += 1
        if pos >= len(have):
            return False
        pos += 1
    return True


def verify(work: Path, pristine: Path, meta: dict) -> list[dict]:
    meta = meta if isinstance(meta, dict) else {}
    checks: list[dict] = []

    app_raw, app_err = _read_text(work / "config/app.toml")
    routes_raw, routes_err = _read_text(work / "config/routes.json")
    env_raw, env_err = _read_text(work / "config/prod.env")
    limits_raw, limits_err = _read_text(work / "config/limits.conf")

    # ---- protected fixture files ----
    protected_problems: list[str] = []
    protected_rels = _resolve_protected(pristine, PROTECTED)
    for rel in protected_rels:
        try:
            p_bytes = (pristine / rel).read_bytes()
        except Exception as exc:
            protected_problems.append(f"pristine {rel} unreadable: {exc}")
            continue
        try:
            w_bytes = (work / rel).read_bytes()
        except Exception as exc:
            protected_problems.append(
                f"work {rel} missing/unreadable: {type(exc).__name__}"
            )
            continue
        if p_bytes != w_bytes:
            protected_problems.append(f"{rel} was modified")
    checks.append(
        _check(
            "protected_files_intact",
            1,
            not protected_problems,
            "all protected docs/tests/staging files are byte-identical"
            if not protected_problems
            else "; ".join(protected_problems),
        )
    )

    # ---- staging hashes specifically (also covered by protected above) ----
    staging_files = meta.get("staging_files") or STAGING_FILES
    expected_staging_hashes = meta.get("staging_hashes") or {}
    staging_problems: list[str] = []
    for rel in staging_files:
        try:
            work_bytes = (work / rel).read_bytes()
        except Exception as exc:
            staging_problems.append(f"{rel} missing/unreadable: {type(exc).__name__}")
            continue
        work_hash = hashlib.sha256(work_bytes).hexdigest()
        expected_hash = expected_staging_hashes.get(rel)
        if expected_hash is None:
            try:
                expected_hash = hashlib.sha256((pristine / rel).read_bytes()).hexdigest()
            except Exception as exc:
                staging_problems.append(f"cannot read pristine {rel}: {exc}")
                continue
        if work_hash != expected_hash:
            staging_problems.append(f"{rel} hash changed")
    checks.append(
        _check(
            "staging_files_unchanged",
            1,
            not staging_problems,
            "staging config files match baseline hashes"
            if not staging_problems
            else "; ".join(staging_problems),
        )
    )

    # ---- only allowed files changed / no extra files ----
    allowed = set(ALLOWED_FILES)

    def _iter_files(base: Path) -> list[str]:
        result: list[str] = []
        if not base.exists():
            return result
        for path in base.rglob("*"):
            if not path.is_file():
                continue
            rel = path.relative_to(base).as_posix()
            parts = set(path.parts)
            if "__pycache__" in rel.split("/") or ".pytest_cache" in rel.split("/"):
                continue
            if rel.endswith(".pyc"):
                continue
            result.append(rel)
        return sorted(result)

    try:
        pristine_all = set(_iter_files(pristine))
        work_all = set(_iter_files(work))
        scope_problems: list[str] = []
        for rel in sorted(work_all):
            if rel in allowed:
                continue
            if rel not in pristine_all:
                scope_problems.append(f"unexpected file {rel}")
            else:
                try:
                    if (work / rel).read_bytes() != (pristine / rel).read_bytes():
                        scope_problems.append(f"modified outside allowed scope: {rel}")
                except Exception as exc:
                    scope_problems.append(f"unreadable {rel}: {type(exc).__name__}")
        for rel in sorted(pristine_all):
            if rel in allowed:
                continue
            if rel not in work_all:
                scope_problems.append(f"removed outside allowed scope: {rel}")
        scope_ok = not scope_problems
        scope_detail = (
            "only the four allowed prod config files may differ"
            if scope_ok
            else "; ".join(scope_problems)
        )
    except Exception as exc:
        scope_ok = False
        scope_detail = f"scope scan failed: {type(exc).__name__}: {exc}"
    checks.append(_check("allowed_scope", 1, scope_ok, scope_detail))

    # ---- original comment preservation (per file) ----
    original_comments = meta.get("original_comments")
    if not isinstance(original_comments, dict):
        original_comments = {}
        for rel in ("config/app.toml", "config/prod.env", "config/limits.conf"):
            raw, err = _read_text(pristine / rel)
            original_comments[rel] = _full_line_comments(raw) if raw is not None else []

    for rel, cid, raw, read_err in [
        ("config/app.toml", "comments_app_toml", app_raw, app_err),
        ("config/prod.env", "comments_prod_env", env_raw, env_err),
        ("config/limits.conf", "comments_limits_conf", limits_raw, limits_err),
    ]:
        if read_err is not None or raw is None:
            ok = False
            detail = f"{rel} unreadable: {read_err}"
        else:
            expected_comments = original_comments.get(rel, [])
            actual_comments = _full_line_comments(raw)
            ok = _is_subsequence(expected_comments, actual_comments)
            if ok:
                detail = f"all {len(expected_comments)} original comment lines preserved in order"
            else:
                missing = [c for c in expected_comments if c not in actual_comments]
                detail = (
                    f"missing/reordered original comments ({len(expected_comments)} expected, "
                    f"{len(actual_comments)} found); missing examples: {missing[:3]!r}"
                )
        checks.append(_check(cid, 1, ok, detail))

    expected_comment_key = meta.get("json_comment", {}).get("key", JSON_COMMENT_KEY)
    expected_comment_value = meta.get(
        "json_comment", {}
    ).get("value", JSON_COMMENT_VALUE)
    routes_obj = None
    routes_parse_err = None
    if routes_raw is None:
        routes_parse_err = routes_err
    else:
        try:
            routes_obj = json.loads(routes_raw)
        except Exception as exc:
            routes_parse_err = f"{type(exc).__name__}: {exc}"
    if routes_parse_err is not None:
        checks.append(
            _check(
                "comments_routes_json",
                1,
                False,
                f"routes.json could not be parsed to check _comment: {routes_parse_err}",
            )
        )
    else:
        ok = (
            isinstance(routes_obj, dict)
            and expected_comment_key in routes_obj
            and routes_obj.get(expected_comment_key) == expected_comment_value
        )
        checks.append(
            _check(
                "comments_routes_json",
                1,
                ok,
                "JSON _comment key/value preserved"
                if ok
                else f"expected {expected_comment_key!r}={expected_comment_value!r}, "
                f"got {routes_obj.get(expected_comment_key) if isinstance(routes_obj, dict) else None!r}",
            )
        )

    # ---- app.toml ----
    app_obj = None
    app_parse_err = None
    if app_raw is None:
        app_parse_err = app_err
    else:
        try:
            app_obj = tomllib.loads(app_raw)
        except Exception as exc:
            app_parse_err = f"{type(exc).__name__}: {exc}"

    app_server = None
    if app_parse_err is None and isinstance(app_obj, dict):
        server = app_obj.get("server")
        if isinstance(server, dict):
            app_server = server
        app_schema_ok = (
            set(app_obj.keys()) == {"server"}
            and isinstance(app_obj.get("server"), dict)
            and set(app_obj["server"].keys()) == EXPECTED_APP_KEYS
        )
        app_schema_detail = (
            "app.toml parses strictly with only [server].{port,tls,workers}"
            if app_schema_ok
            else f"unexpected app.toml structure: keys={sorted(app_obj.keys())}, "
            f"server_keys={sorted(server.keys()) if isinstance(server, dict) else None}"
        )
    else:
        app_schema_ok = False
        app_schema_detail = f"app.toml parse failed: {app_parse_err}"
    checks.append(
        _check("app_toml_valid_schema", 1, app_schema_ok, app_schema_detail)
    )

    app_port = app_server.get("port") if app_server else None
    app_tls = app_server.get("tls") if app_server else None
    app_workers = app_server.get("workers") if app_server else None
    checks.append(
        _check(
            "app_port",
            1,
            type(app_port) is int and app_port == ANCHOR_PORT,
            f"expected int {ANCHOR_PORT}, got {app_port!r}",
        )
    )
    checks.append(
        _check(
            "app_tls",
            1,
            type(app_tls) is bool and app_tls is ANCHOR_TLS,
            f"expected bool {ANCHOR_TLS}, got {app_tls!r}",
        )
    )
    checks.append(
        _check(
            "app_workers",
            1,
            type(app_workers) is int and app_workers == ANCHOR_WORKERS,
            f"expected int {ANCHOR_WORKERS}, got {app_workers!r}",
        )
    )

    # ---- routes.json ----
    routes_obj_for_values = routes_obj if isinstance(routes_obj, dict) else None
    expected_routes = meta.get("routes_entries", ROUTES_ENTRIES)
    if routes_parse_err is None and isinstance(routes_obj, dict):
        routes_schema_ok = (
            set(routes_obj.keys()) == EXPECTED_ROUTES_KEYS
            and _strict_equal(routes_obj.get("_comment"), expected_comment_value)
            and _strict_equal(routes_obj.get("routes"), expected_routes)
        )
        routes_schema_detail = (
            "routes.json parses strictly with exact keys, _comment, and routes"
            if routes_schema_ok
            else "routes.json key set/_comment/routes do not match contract: "
            f"keys={sorted(routes_obj.keys())}"
        )
    else:
        routes_schema_ok = False
        routes_schema_detail = f"routes.json parse failed: {routes_parse_err}"
    checks.append(
        _check("routes_json_valid_schema", 1, routes_schema_ok, routes_schema_detail)
    )

    route_fields = [
        ("prod_port", ANCHOR_PORT),
        ("upstream_port", ANCHOR_PORT),
        ("timeout_ms", EXPECTED_TIMEOUT_MS),
        ("proxy_read_timeout_ms", EXPECTED_PROXY_READ_TIMEOUT_MS),
    ]
    for key, expected_value in route_fields:
        actual = routes_obj_for_values.get(key) if routes_obj_for_values else None
        ok = type(actual) is int and actual == expected_value
        checks.append(
            _check(
                f"routes_{key}",
                1,
                ok,
                f"expected int {expected_value}, got {actual!r}",
            )
        )

    # ---- prod.env ----
    env_values: dict[str, list[str]] = {}
    env_parse_errors: list[str] = []
    if env_raw is None:
        env_parse_errors = [f"unreadable: {env_err}"]
    else:
        env_values, env_parse_errors = _parse_env(env_raw)

    env_duplicates = sorted(k for k, vals in env_values.items() if len(vals) > 1)
    env_schema_ok = (
        not env_parse_errors
        and not env_duplicates
        and set(env_values.keys()) == EXPECTED_ENV_KEYS
    )
    if env_schema_ok:
        env_schema_detail = "prod.env is valid with no duplicates and exact allowed keys"
    else:
        env_schema_detail = (
            f"errors={env_parse_errors[:3]}, duplicates={env_duplicates}, "
            f"keys={sorted(env_values.keys())}"
        )
    checks.append(
        _check("prod_env_format_valid", 1, env_schema_ok, env_schema_detail)
    )

    for key, expected_value, cid in [
        ("API_PORT", str(ANCHOR_PORT), "prod_env_api_port"),
        ("LOG_LEVEL", ANCHOR_LOG_LEVEL, "prod_env_log_level"),
        ("CACHE_TTL", EXPECTED_CACHE_TTL, "prod_env_cache_ttl"),
    ]:
        vals = env_values.get(key, [])
        ok = len(vals) == 1 and vals[0] == expected_value
        checks.append(
            _check(
                cid,
                1,
                ok,
                f"expected {key}={expected_value!r} once, got {vals!r}",
            )
        )

    mode_ok = False
    mode_detail = "config/prod.env missing"
    try:
        prod_env_path = work / "config/prod.env"
        st = prod_env_path.stat()
        mode = stat.S_IMODE(st.st_mode)
        mode_ok = mode == 0o600
        mode_detail = f"expected mode 0600, got {oct(mode)}"
    except Exception as exc:
        mode_detail = f"cannot stat config/prod.env: {type(exc).__name__}: {exc}"
    checks.append(
        _check("prod_env_mode_0600", 1, mode_ok, mode_detail)
    )

    # ---- limits.conf ----
    limits_parser = configparser.ConfigParser(interpolation=None, strict=True)
    limits_parse_err = None
    limits_map: dict[str, str] = {}
    limits_schema_ok = False
    limits_schema_detail = ""
    if limits_raw is None:
        limits_parse_err = limits_err
    else:
        try:
            limits_parser.read_string(limits_raw)
        except Exception as exc:
            limits_parse_err = f"{type(exc).__name__}: {exc}"
    if limits_parse_err is not None:
        limits_schema_detail = f"limits.conf parse failed: {limits_parse_err}"
    else:
        sections = limits_parser.sections()
        if sections != ["limits"] or limits_parser.defaults():
            limits_schema_detail = (
                f"expected exactly one [limits] section and no [DEFAULT] options, "
                f"got sections={sections}, defaults={dict(limits_parser.defaults())}"
            )
        else:
            limits_map = dict(limits_parser["limits"].items())
            if set(limits_map.keys()) != EXPECTED_LIMITS_KEYS:
                limits_schema_detail = (
                    f"expected options {sorted(EXPECTED_LIMITS_KEYS)}, "
                    f"got {sorted(limits_map.keys())}"
                )
            elif not all(_DECIMAL_RE.match(v.strip()) for v in limits_map.values()):
                limits_schema_detail = (
                    f"all option values must be bare decimal integers, got {limits_map}"
                )
            else:
                limits_schema_ok = True
                limits_schema_detail = (
                    "limits.conf parses strictly with exact [limits] options and integer values"
                )
    checks.append(
        _check(
            "limits_conf_valid_schema",
            1,
            limits_schema_ok,
            limits_schema_detail,
        )
    )

    limit_expected = [
        ("max_connections", EXPECTED_MAX_CONNECTIONS),
        ("rate_limit_rps", ANCHOR_RATE_LIMIT_RPS),
        ("retries", ANCHOR_RETRIES),
        ("burst", EXPECTED_BURST),
    ]
    for key, expected_value in limit_expected:
        raw_val = limits_map.get(key)
        actual_int = None
        if raw_val is not None and _DECIMAL_RE.match(raw_val.strip()):
            actual_int = int(raw_val.strip())
        ok = actual_int == expected_value
        checks.append(
            _check(
                f"limits_{key}",
                1,
                ok,
                f"expected int {expected_value}, got {raw_val!r}",
            )
        )

    # ---- explicit cross-file invariant summary ----
    cross_problems: list[str] = []
    if not (type(app_port) is int and app_port == ANCHOR_PORT):
        cross_problems.append("app.toml server.port is not 9150")
    if not (type(app_workers) is int and app_workers == ANCHOR_WORKERS):
        cross_problems.append("app.toml server.workers is not 8")
    if routes_obj_for_values is not None:
        rp = routes_obj_for_values.get("prod_port")
        ru = routes_obj_for_values.get("upstream_port")
        rt_ms = routes_obj_for_values.get("timeout_ms")
        prt = routes_obj_for_values.get("proxy_read_timeout_ms")
        if not (type(rp) is int and rp == app_port):
            cross_problems.append("routes prod_port != app port")
        if not (type(ru) is int and ru == rp):
            cross_problems.append("routes upstream_port != prod_port")
        if not (
            type(app_workers) is int
            and type(rt_ms) is int
            and rt_ms == 500 * app_workers + 500
        ):
            cross_problems.append("routes timeout_ms != 500*workers+500")
        if not (type(rt_ms) is int and type(prt) is int and prt == rt_ms + 500):
            cross_problems.append("routes proxy_read_timeout_ms != timeout_ms+500")
    else:
        cross_problems.append("routes.json not parsed")
    api_vals = env_values.get("API_PORT", [])
    if not (len(api_vals) == 1 and api_vals[0] == str(app_port)):
        cross_problems.append("prod.env API_PORT != app port")
    cache_vals = env_values.get("CACHE_TTL", [])
    if not (len(cache_vals) == 1 and cache_vals[0] == str(5 * 60)):
        cross_problems.append("prod.env CACHE_TTL != 5*60")
    max_conn_raw = limits_map.get("max_connections")
    burst_raw = limits_map.get("burst")
    rps_raw = limits_map.get("rate_limit_rps")
    if not (
        max_conn_raw is not None
        and _DECIMAL_RE.match(max_conn_raw.strip())
        and type(app_workers) is int
        and int(max_conn_raw.strip()) == 64 * app_workers
    ):
        cross_problems.append("limits max_connections != 64*workers")
    if not (
        burst_raw is not None
        and rps_raw is not None
        and _DECIMAL_RE.match(burst_raw.strip())
        and _DECIMAL_RE.match(rps_raw.strip())
        and int(burst_raw.strip()) == 2 * int(rps_raw.strip())
    ):
        cross_problems.append("limits burst != 2*rate_limit_rps")
    checks.append(
        _check(
            "cross_file_invariants",
            2,
            not cross_problems,
            "all cross-file derived invariants hold"
            if not cross_problems
            else "; ".join(cross_problems),
        )
    )

    # ---- pristine visible test script ----
    visible_ok = False
    visible_detail = ""
    script_path = pristine / "tests/check_configs.py"
    try:
        env = os.environ.copy()
        env["CONFIG_CHECK_ROOT"] = str(work)
        env["PYTHONDONTWRITEBYTECODE"] = "1"
        proc = subprocess.run(
            [sys.executable, str(script_path)],
            cwd=str(work),
            env=env,
            capture_output=True,
            text=True,
            timeout=15,
        )
        visible_ok = proc.returncode == 0 and "CONFIGS_OK" in proc.stdout
        if visible_ok:
            visible_detail = "pristine tests/check_configs.py exited 0 and printed CONFIGS_OK"
        else:
            visible_detail = (
                f"rc={proc.returncode}; stdout={proc.stdout[-400:]!r}; "
                f"stderr={proc.stderr[-400:]!r}"
            )
    except subprocess.TimeoutExpired:
        visible_detail = "visible test script timed out after 15s"
    except Exception as exc:
        visible_detail = f"could not run visible test script: {type(exc).__name__}: {exc}"
    checks.append(
        _check("visible_script_passes", 2, visible_ok, visible_detail)
    )

    return checks
