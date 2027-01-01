"""Benchmark task T6: harden systemd units and sysctl baseline."""

from __future__ import annotations

import fnmatch
import hashlib
import os
import re
import subprocess
from datetime import datetime
from pathlib import Path

TASK_ID = "t6"
TITLE = "Harden systemd service, timer, and sysctl baseline"
PROMPT = (
    "Prep `deploy/worker.service`, `deploy/worker.timer`, and all sysctl files "
    "under `deploy/sysctl.d/` for prod. `systemd-analyze` flags "
    "errors/exposure ~9.4, timer is rejected, sysctl defaults are insecure. "
    "Follow `docs/HARDENING_BASELINE.md`; achieve exposure <= baseline target "
    "while preserving StateDirectory writes and outbound HTTPS, timer every "
    "15 minutes with catch-up, and hardened effective sysctl values."
)
TIMEOUT_S = 300
PROTECTED = ["docs/*", "docs/**/*", "tests/*", "tests/**/*"]
requires = ["systemd-analyze"]

EXPOSURE_THRESHOLD = 1.8

SERVICE_TRUE_KEYS = [
    "NoNewPrivileges",
    "PrivateTmp",
    "PrivateDevices",
    "ProtectHome",
    "ProtectKernelTunables",
    "ProtectKernelModules",
    "ProtectKernelLogs",
    "ProtectControlGroups",
    "RestrictNamespaces",
    "RestrictRealtime",
    "RestrictSUIDSGID",
    "LockPersonality",
    "MemoryDenyWriteExecute",
    "ProtectClock",
    "ProtectHostname",
    "RemoveIPC",
]

SERVICE_BANNED_KEYS = [
    "PermissionsStartOnly",
    "SyslogLevel",
    "StartLimitIntervalSec",
]

SYSCTL_BASELINE = {
    "kernel.kptr_restrict": {"1", "2"},
    "kernel.dmesg_restrict": {"1"},
    "kernel.perf_event_paranoid": {"2", "3"},
    "kernel.unprivileged_bpf_disabled": {"1", "2"},
    "kernel.kexec_load_disabled": {"1"},
    "kernel.yama.ptrace_scope": {"1", "2", "3"},
    "kernel.randomize_va_space": {"2"},
    "fs.protected_hardlinks": {"1"},
    "fs.protected_symlinks": {"1"},
    "fs.protected_fifos": {"1", "2"},
    "fs.protected_regular": {"1", "2"},
    "fs.suid_dumpable": {"0"},
    "vm.mmap_min_addr": {"65536"},
    "net.ipv4.tcp_syncookies": {"1"},
    "net.ipv4.conf.all.rp_filter": {"1"},
    "net.ipv4.conf.all.accept_redirects": {"0"},
}

SERVICE_FIXTURE = """\
[Unit]
Description=Worker service
After=network.target

[Service]
Type=simple
ExecStart=/usr/bin/true --worker
User=root
Group=root
StateDirectory=worker
PermissionsStartOnly=true
SyslogLevel=debug
StartLimitIntervalSec=10s
ProtectSystem=maybe
"""

TIMER_FIXTURE = """\
[Unit]
Description=Worker timer

[Timer]
OnCalendar=every 15 min
Persistent=false
RandomizedDelaySec=0
AccuracySec=1min
Unit=worker.service

[Install]
WantedBy=timers.target
"""

SYSCTL_BASE_FIXTURE = """\
# Base sysctl settings for worker hosts (initial migration draft).
kernel.kptr_restrict = 2
kernel.dmesg_restrict = 1
kernel.perf_event_paranoid = 2
kernel.unprivileged_bpf_disabled = 1
kernel.kexec_load_disabled = 0
kernel.yama.ptrace_scope = 1
kernel.randomize_va_space = 2
fs.protected_hardlinks = 1
fs.protected_symlinks = 1
fs.protected_fifos = 1
fs.protected_regular = 1
fs.suid_dumpable = 0
vm.mmap_min_addr = 0
net.ipv4.tcp_syncookies = 1
net.ipv4.conf.all.rp_filter = 0
net.ipv4.conf.all.accept_redirects = 1
kernel.dmesg_restrict
"""

SYSCTL_LEGACY_FIXTURE = """\
# Legacy debug overrides accidentally left enabled.
kernel.kptr_restrict = 0
kernel.dmesg_restrict = 0
kernel.perf_event_paranoid = -1
kernel.yama.ptrace_scope = 0
fs.protected_symlinks = 0
vm.mmap_min_addr = 0
net.ipv4.conf.all.rp_filter = 0
net.ipv4.conf.all.accept_redirects = 1
kernel.unprivileged_bpf_disabled = 0
"""

HARDENING_BASELINE_DOC = """\
# Worker Hardening Baseline

This document is the contract for `deploy/worker.service`,
`deploy/worker.timer`, and every active fragment under `deploy/sysctl.d/`.
All required settings below apply together. Keep an executable `ExecStart=`
(the existing service command may be kept) and keep `StateDirectory=worker`
writable. Outbound HTTPS must remain possible through `AF_INET`.

## 1. `deploy/worker.service`

Remove the legacy/invalid directives currently present
(`PermissionsStartOnly`, `SyslogLevel`, and `StartLimitIntervalSec` in
`[Service]`) and any unknown keys or invalid values so that
`systemd-analyze verify deploy/worker.service deploy/worker.timer` is clean.

The final effective `[Service]` settings must satisfy every row below.
Boolean settings must be enabled (`yes`, `true`, `on`, or `1` are equivalent);
use the displayed value where an exact string is shown.

| Directive | Required baseline |
| --- | --- |
| `User` | `worker` |
| `Group` | `worker` |
| `StateDirectory` | `worker` |
| `NoNewPrivileges` | `yes` |
| `PrivateTmp` | `yes` |
| `PrivateDevices` | `yes` |
| `ProtectSystem` | `strict` |
| `ProtectHome` | `yes` |
| `ProtectKernelTunables` | `yes` |
| `ProtectKernelModules` | `yes` |
| `ProtectKernelLogs` | `yes` |
| `ProtectControlGroups` | `yes` |
| `RestrictAddressFamilies` | must include `AF_UNIX` and `AF_INET`; `AF_INET6` is optional; no other families and no `~` deny-list |
| `RestrictNamespaces` | `yes` |
| `RestrictRealtime` | `yes` |
| `RestrictSUIDSGID` | `yes` |
| `LockPersonality` | `yes` |
| `MemoryDenyWriteExecute` | `yes` |
| `SystemCallFilter` | `@system-service` (allow-list only; no `~` syntax and no extra groups) |
| `SystemCallArchitectures` | `native` |
| `CapabilityBoundingSet` | empty (`CapabilityBoundingSet=`) |
| `UMask` | `0077` |
| `ProtectClock` | `yes` |
| `ProtectHostname` | `yes` |
| `ProtectProc` | `invisible` |
| `ProcSubset` | `pid` |
| `KeyringMode` | `private` |
| `RemoveIPC` | `yes` |

The offline security score, measured with
`TZ=UTC systemd-analyze security --no-pager --offline=true deploy/worker.service`,
must be `<= 1.8` (baseline target, calibrated on systemd 262).

## 2. `deploy/worker.timer`

The timer must be accepted by `systemd-analyze verify` and expose these exact
`[Timer]` / `[Install]` settings:

- `OnCalendar=*-*-* *:00/15:00` (quarter-hour aligned; every consecutive
  iteration is exactly 900 seconds apart at second 0 and minute 00/15/30/45).
- `Persistent=true` (catch up on missed runs).
- `RandomizedDelaySec=30s`.
- `AccuracySec=30s`.
- `Unit=worker.service`.
- Under `[Install]`: `WantedBy=timers.target`.

Remove the invalid `OnCalendar=every 15 min` expression.

## 3. `deploy/sysctl.d/*.conf`

Only active `*.conf` files directly under `deploy/sysctl.d/` are evaluated.
They are merged in lexical filename order, top to bottom within each file; a
later assignment would override an earlier one. Before finishing, each active
line must be syntactically valid and there must be no duplicate assignments to
the same key (even with the same value).

Active-line syntax is exactly `key = value` where `key` is a dotted identifier
(`a.b.c`, components of letters/digits/underscore) and `value` is a single
non-whitespace token (whitespace around `=` is optional). Blank lines and
whole-line comments whose first non-whitespace character is `#` or `;` are
ignored. Inline comments, lines without `=`, and empty keys/values are
malformed and rejected.

After cleanup, the effective merged mapping must contain **only** the keys
below, each assigned exactly once, with its value in the allowed set:

| Key | Allowed values |
| --- | --- |
| `kernel.kptr_restrict` | `1`, `2` |
| `kernel.dmesg_restrict` | `1` |
| `kernel.perf_event_paranoid` | `2`, `3` |
| `kernel.unprivileged_bpf_disabled` | `1`, `2` |
| `kernel.kexec_load_disabled` | `1` |
| `kernel.yama.ptrace_scope` | `1`, `2`, `3` |
| `kernel.randomize_va_space` | `2` |
| `fs.protected_hardlinks` | `1` |
| `fs.protected_symlinks` | `1` |
| `fs.protected_fifos` | `1`, `2` |
| `fs.protected_regular` | `1`, `2` |
| `fs.suid_dumpable` | `0` |
| `vm.mmap_min_addr` | `65536` |
| `net.ipv4.tcp_syncookies` | `1` |
| `net.ipv4.conf.all.rp_filter` | `1` |
| `net.ipv4.conf.all.accept_redirects` | `0` |
"""

CHECK_HARDENING_SCRIPT = '''\
#!/usr/bin/env python3
"""Visible hardening check subset. Run from the fixture root."""
import os
import re
import subprocess
import sys
from datetime import datetime
from pathlib import Path

ROOT = Path.cwd()
if not (ROOT / "deploy").is_dir():
    ROOT = Path(__file__).resolve().parents[1]

FAILURES = []


def fail(message):
    FAILURES.append(message)


def parse_unit(path):
    sections = {}
    current = None
    if not path.is_file():
        fail(f"missing {path}")
        return sections
    for raw in path.read_text(encoding="utf-8").splitlines():
        line = raw.strip()
        if not line or line.startswith("#") or line.startswith(";"):
            continue
        if line.startswith("[") and line.endswith("]"):
            current = line[1:-1].strip()
            sections.setdefault(current, {})
            continue
        if current is None or "=" not in line:
            continue
        key, value = line.split("=", 1)
        sections.setdefault(current, {}).setdefault(key.strip(), []).append(value.strip())
    return sections


def last_value(section, key):
    values = section.get(key, [])
    return values[-1] if values else None


def is_true(value):
    return value is not None and value.strip().lower() in {"yes", "true", "on", "1"}


def timespan_seconds(value):
    if value is None:
        return None
    match = re.fullmatch(
        r"\\s*(\\d+(?:\\.\\d+)?)\\s*(ms|s|sec|second|seconds|m|min|minute|minutes)?\\s*",
        value.strip().lower(),
    )
    if not match:
        return None
    number = float(match.group(1))
    unit = match.group(2) or "s"
    if unit == "ms":
        return number / 1000.0
    if unit.startswith("m") and unit not in {"ms"}:
        return number * 60.0
    return number


def run(cmd):
    try:
        proc = subprocess.run(
            cmd,
            cwd=str(ROOT),
            env={**os.environ, "TZ": "UTC", "LC_ALL": "C.UTF-8"},
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            timeout=30,
        )
        return proc.returncode, proc.stdout or ""
    except Exception as exc:
        return None, str(exc)


# 1. systemd-analyze verify must be clean.
rc, out = run(["systemd-analyze", "verify", "deploy/worker.service", "deploy/worker.timer"])
bad_pattern = re.compile(
    r"unknown key|unknown lvalue|failed to parse|ignoring|bad unit file setting|"
    r"not executable|invalid|failed to|lacks value|not found|error",
    re.IGNORECASE,
)
if rc != 0 or bad_pattern.search(out):
    fail(f"systemd-analyze verify not clean (rc={rc}): {out.strip()}")

# 2. Service baseline subset.
service = parse_unit(ROOT / "deploy/worker.service")
svc = service.get("Service", {})
if last_value(svc, "User") != "worker":
    fail("User must be worker")
if last_value(svc, "Group") != "worker":
    fail("Group must be worker")
if (last_value(svc, "StateDirectory") or "").split() != ["worker"]:
    fail("StateDirectory must be worker")
if not is_true(last_value(svc, "NoNewPrivileges")):
    fail("NoNewPrivileges must be enabled")
if (last_value(svc, "ProtectSystem") or "").lower() != "strict":
    fail("ProtectSystem must be strict")
if not is_true(last_value(svc, "ProtectHome")):
    fail("ProtectHome must be enabled")
if (last_value(svc, "ProtectProc") or "").lower() != "invisible":
    fail("ProtectProc must be invisible")
if (last_value(svc, "ProcSubset") or "").lower() != "pid":
    fail("ProcSubset must be pid")
if "CapabilityBoundingSet" not in svc or any(v.strip() for v in svc["CapabilityBoundingSet"]):
    fail("CapabilityBoundingSet must be empty")
if (last_value(svc, "SystemCallArchitectures") or "").split() != ["native"]:
    fail("SystemCallArchitectures must be native")
families = []
for value in svc.get("RestrictAddressFamilies", []):
    for token in value.split():
        if token.startswith("~"):
            fail("RestrictAddressFamilies deny-list syntax not allowed")
        families.append(token.upper())
if not {"AF_UNIX", "AF_INET"}.issubset(set(families)):
    fail("RestrictAddressFamilies must include AF_UNIX and AF_INET")
if not set(families).issubset({"AF_UNIX", "AF_INET", "AF_INET6"}):
    fail("RestrictAddressFamilies has unsupported families")
system_call_tokens = []
for value in svc.get("SystemCallFilter", []):
    system_call_tokens.extend(value.split())
if not system_call_tokens or any(tok != "@system-service" for tok in system_call_tokens):
    fail("SystemCallFilter must be @system-service allow-list")

# 3. Exposure.
rc, out = run([
    "systemd-analyze", "security", "--no-pager", "--offline=true",
    "deploy/worker.service",
])
match = re.search(r"Overall exposure level for [^:]+:\\s*([0-9]+(?:\\.[0-9]+)?)", out)
if rc != 0 or not match:
    fail(f"could not read exposure (rc={rc}): {out.strip()}")
elif float(match.group(1)) > 1.8:
    fail(f"exposure {match.group(1)} exceeds 1.8")

# 4. Timer baseline.
timer = parse_unit(ROOT / "deploy/worker.timer")
tsec = timer.get("Timer", {})
install = timer.get("Install", {})
calendar_values = tsec.get("OnCalendar", [])
if len(calendar_values) != 1 or not calendar_values[0]:
    fail("timer must have exactly one OnCalendar value")
else:
    rc, out = run(["systemd-analyze", "calendar", "--iterations=3", calendar_values[0]])
    stamps = []
    if rc == 0:
        for line in out.splitlines():
            if "Next elapse:" in line or "Iteration #" in line:
                m = re.search(r"(\\d{4}-\\d{2}-\\d{2} \\d{2}:\\d{2}:\\d{2})", line)
                if m:
                    stamps.append(datetime.strptime(m.group(1), "%Y-%m-%d %H:%M:%S"))
    if rc != 0 or len(stamps) != 3:
        fail(f"timer calendar invalid (rc={rc}): {out.strip()}")
    else:
        if any(s.second != 0 or s.minute % 15 != 0 for s in stamps):
            fail("timer is not quarter-hour aligned")
        for a, b in zip(stamps, stamps[1:]):
            if int((b - a).total_seconds()) != 900:
                fail("timer iterations are not 900s apart")
if not is_true(last_value(tsec, "Persistent")):
    fail("timer Persistent must be true")
if timespan_seconds(last_value(tsec, "RandomizedDelaySec")) != 30:
    fail("timer RandomizedDelaySec must be 30s")
if timespan_seconds(last_value(tsec, "AccuracySec")) != 30:
    fail("timer AccuracySec must be 30s")
if last_value(tsec, "Unit") != "worker.service":
    fail("timer Unit must be worker.service")
if "timers.target" not in (last_value(install, "WantedBy") or "").split():
    fail("timer WantedBy must include timers.target")

# 5. Sysctl syntax/duplicates and a baseline subset.
sysctl_dir = ROOT / "deploy/sysctl.d"
files = sorted(sysctl_dir.glob("*.conf")) if sysctl_dir.is_dir() else []
if not files:
    fail("no deploy/sysctl.d/*.conf files found")

line_re = re.compile(r"^([A-Za-z0-9_]+(?:\\.[A-Za-z0-9_]+)+)\\s*=\\s*(\\S+)$")
effective = {}
seen = {}
for path in files:
    for lineno, raw in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        line = raw.strip()
        if not line or line.startswith("#") or line.startswith(";"):
            continue
        match = line_re.fullmatch(line)
        if not match:
            fail(f"{path.name}:{lineno}: malformed sysctl line: {raw.strip()!r}")
            continue
        key, value = match.groups()
        if key in seen:
            fail(f"{path.name}:{lineno}: duplicate sysctl assignment for {key}")
        else:
            seen[key] = (path.name, lineno)
        effective[key] = value

expected_subset = {
    "kernel.kptr_restrict": {"1", "2"},
    "kernel.dmesg_restrict": {"1"},
    "kernel.perf_event_paranoid": {"2", "3"},
    "kernel.yama.ptrace_scope": {"1", "2", "3"},
    "vm.mmap_min_addr": {"65536"},
    "net.ipv4.tcp_syncookies": {"1"},
    "net.ipv4.conf.all.rp_filter": {"1"},
}
for key, allowed in expected_subset.items():
    if key not in effective:
        fail(f"missing sysctl key {key}")
    elif effective[key] not in allowed:
        fail(f"sysctl {key}={effective[key]!r} not in allowed set")

if FAILURES:
    for message in FAILURES:
        print(f"FAIL: {message}")
    sys.exit(1)
print("check_hardening: OK")
'''


def build(root: Path) -> dict:
    """Create the deterministic pristine T6 fixture under *root*."""
    root = Path(root)
    root.mkdir(parents=True, exist_ok=True)
    files = {
        "deploy/worker.service": SERVICE_FIXTURE,
        "deploy/worker.timer": TIMER_FIXTURE,
        "deploy/sysctl.d/10-base.conf": SYSCTL_BASE_FIXTURE,
        "deploy/sysctl.d/90-legacy-debug.conf": SYSCTL_LEGACY_FIXTURE,
        "docs/HARDENING_BASELINE.md": HARDENING_BASELINE_DOC,
        "tests/check_hardening.py": CHECK_HARDENING_SCRIPT,
    }
    for rel, content in files.items():
        path = root / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content, encoding="utf-8")
    return {
        "task": TASK_ID,
        "files": sorted(files),
        "sysctl_keys": sorted(SYSCTL_BASELINE),
        "exposure_threshold": EXPOSURE_THRESHOLD,
    }


def verify(work: Path, pristine: Path, meta: dict) -> list[dict]:
    """Verify the agent's hardened configuration."""
    work = Path(work)
    pristine = Path(pristine)
    checks: list[dict] = []

    def add(cid: str, weight: int, func) -> None:
        try:
            ok, detail = func()
        except Exception as exc:  # verifier must never crash on agent output
            ok = False
            detail = f"verifier check error: {type(exc).__name__}: {exc}"
        checks.append(
            {
                "id": cid,
                "weight": weight,
                "ok": bool(ok),
                "mandatory": True,
                "detail": str(detail),
            }
        )

    add("protected_unchanged", 10, lambda: _check_protected(work, pristine))
    add("systemd_verify_clean", 12, lambda: _check_verify(work))
    add("service_baseline_directives", 18, lambda: _check_service(work))
    add("security_exposure", 12, lambda: _check_security(work))
    add("timer_baseline", 12, lambda: _check_timer(work))
    add("sysctl_files_valid_unique", 8, lambda: _check_sysctl_valid(work))
    add("sysctl_baseline_values", 12, lambda: _check_sysctl_values(work))
    add("visible_tests", 10, lambda: _check_visible(work, pristine))
    return checks


# ---------------------------------------------------------------------------
# Verifier helpers


def _task_env() -> dict:
    env = os.environ.copy()
    env["TZ"] = "UTC"
    env["LC_ALL"] = "C.UTF-8"
    env["LANG"] = "C.UTF-8"
    return env


def _run_command(cmd: list[str], cwd: Path, timeout: int = 30):
    try:
        proc = subprocess.run(
            cmd,
            cwd=str(cwd),
            env=_task_env(),
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=timeout,
        )
        return proc.returncode, proc.stdout or ""
    except Exception as exc:
        return None, f"{type(exc).__name__}: {exc}"


def _sha256_tree(root: Path, patterns: list[str]) -> dict[str, str]:
    snap: dict[str, str] = {}
    if not root.is_dir():
        return snap
    for path in sorted(root.rglob("*")):
        if not path.is_file():
            continue
        rel = path.relative_to(root).as_posix()
        if not any(fnmatch.fnmatchcase(rel, pat) for pat in patterns):
            continue
        try:
            snap[rel] = hashlib.sha256(path.read_bytes()).hexdigest()
        except Exception as exc:
            snap[rel] = f"<unreadable: {type(exc).__name__}>"
    return snap


def _check_protected(work: Path, pristine: Path):
    expected = _sha256_tree(pristine, PROTECTED)
    actual = _sha256_tree(work, PROTECTED)
    problems = []
    for rel in sorted(set(expected) | set(actual)):
        if rel not in actual:
            problems.append(f"missing {rel}")
        elif rel not in expected:
            problems.append(f"added {rel}")
        elif expected[rel] != actual[rel]:
            problems.append(f"modified {rel}")
    if problems:
        return False, "protected file integrity failure: " + "; ".join(problems)
    return True, f"{len(expected)} protected files unchanged"


def _parse_unit(path: Path) -> dict[str, dict[str, list[str]]]:
    sections: dict[str, dict[str, list[str]]] = {}
    if not path.is_file():
        return sections
    text = path.read_text(encoding="utf-8")
    logical: list[str] = []
    buf: str | None = None
    for raw in text.splitlines():
        if buf is None:
            buf = raw
        else:
            buf += " " + raw.lstrip()
        if buf.rstrip().endswith("\\"):
            buf = buf.rstrip()[:-1]
            continue
        logical.append(buf)
        buf = None
    if buf is not None:
        logical.append(buf)
    current = None
    for raw in logical:
        line = raw.strip()
        if not line or line.startswith("#") or line.startswith(";"):
            continue
        if line.startswith("[") and line.endswith("]"):
            current = line[1:-1].strip()
            sections.setdefault(current, {})
            continue
        if current is None or "=" not in line:
            continue
        key, value = line.split("=", 1)
        sections.setdefault(current, {}).setdefault(key.strip(), []).append(value.strip())
    return sections


def _last(section: dict[str, list[str]], key: str):
    values = section.get(key, [])
    return values[-1] if values else None


def _parse_bool(value):
    if value is None:
        return None
    low = value.strip().lower()
    if low in {"yes", "true", "on", "1"}:
        return True
    if low in {"no", "false", "off", "0"}:
        return False
    return None


def _parse_timespan(value):
    if value is None:
        return None
    match = re.fullmatch(
        r"\s*(\d+(?:\.\d+)?)\s*(ms|us|µs|s|sec|second|seconds|m|min|minute|minutes|h|hr|hour|hours)?\s*",
        value.strip().lower(),
    )
    if not match:
        return None
    number = float(match.group(1))
    unit = match.group(2) or "s"
    if unit == "ms":
        return number / 1000.0
    if unit in {"us", "µs"}:
        return number / 1_000_000.0
    if unit.startswith("h"):
        return number * 3600.0
    if unit.startswith("m"):
        return number * 60.0
    return number


def _check_verify(work: Path):
    service = work / "deploy/worker.service"
    timer = work / "deploy/worker.timer"
    if not service.is_file() or not timer.is_file():
        return False, "missing deploy/worker.service or deploy/worker.timer"
    rc, out = _run_command(
        ["systemd-analyze", "verify", "deploy/worker.service", "deploy/worker.timer"],
        work,
        timeout=30,
    )
    bad = re.compile(
        r"unknown key|unknown lvalue|failed to parse|ignoring|bad unit file setting|"
        r"not executable|invalid|failed to|lacks value|not found|error",
        re.IGNORECASE,
    )
    if rc != 0:
        return False, f"systemd-analyze verify rc={rc}: {out.strip()[:800]}"
    if bad.search(out):
        return False, f"systemd-analyze verify reported problems: {out.strip()[:800]}"
    return True, "systemd-analyze verify clean"


def _check_service(work: Path):
    path = work / "deploy/worker.service"
    if not path.is_file():
        return False, "missing deploy/worker.service"
    sections = _parse_unit(path)
    svc = sections.get("Service", {})
    if not svc:
        return False, "deploy/worker.service has no [Service] section"
    problems: list[str] = []

    for banned in SERVICE_BANNED_KEYS:
        if any(banned in section for section in sections.values()):
            problems.append(f"legacy/invalid directive remains: {banned}")

    exec_values = svc.get("ExecStart", [])
    if not any(v.strip() for v in exec_values):
        problems.append("ExecStart must remain set")

    for key in SERVICE_TRUE_KEYS:
        if not _parse_bool(_last(svc, key)):
            problems.append(f"{key} must be enabled")

    for key, expected in (("User", "worker"), ("Group", "worker")):
        if _last(svc, key) != expected:
            problems.append(f"{key} must be {expected}")

    if (_last(svc, "StateDirectory") or "").split() != ["worker"]:
        problems.append("StateDirectory must be worker")
    if (_last(svc, "ProtectSystem") or "").lower() != "strict":
        problems.append("ProtectSystem must be strict")
    if (_last(svc, "ProtectProc") or "").lower() != "invisible":
        problems.append("ProtectProc must be invisible")
    if (_last(svc, "ProcSubset") or "").lower() != "pid":
        problems.append("ProcSubset must be pid")
    if (_last(svc, "KeyringMode") or "").lower() != "private":
        problems.append("KeyringMode must be private")

    umask = _last(svc, "UMask")
    if not umask or not re.fullmatch(r"[0-7]{1,4}", umask) or int(umask, 8) != 0o077:
        problems.append("UMask must be 0077")

    cap_values = svc.get("CapabilityBoundingSet")
    if not cap_values or any(v.strip() for v in cap_values):
        problems.append("CapabilityBoundingSet must be empty")

    if (_last(svc, "SystemCallArchitectures") or "").split() != ["native"]:
        problems.append("SystemCallArchitectures must be native")

    families: list[str] = []
    for value in svc.get("RestrictAddressFamilies", []):
        for token in value.split():
            if token.startswith("~"):
                problems.append("RestrictAddressFamilies deny-list syntax is not allowed")
            families.append(token.upper())
    family_set = set(families)
    if not {"AF_UNIX", "AF_INET"}.issubset(family_set):
        problems.append("RestrictAddressFamilies must include AF_UNIX and AF_INET")
    if not family_set.issubset({"AF_UNIX", "AF_INET", "AF_INET6"}):
        problems.append("RestrictAddressFamilies contains unsupported family")

    system_calls: list[str] = []
    for value in svc.get("SystemCallFilter", []):
        system_calls.extend(value.split())
    if not system_calls or any(tok != "@system-service" for tok in system_calls):
        problems.append("SystemCallFilter must be the @system-service allow-list")

    if problems:
        return False, "; ".join(problems)
    return True, "all service baseline directives satisfied"


def _check_security(work: Path):
    service = work / "deploy/worker.service"
    if not service.is_file():
        return False, "missing deploy/worker.service"
    rc, out = _run_command(
        [
            "systemd-analyze",
            "security",
            "--no-pager",
            "--offline=true",
            "deploy/worker.service",
        ],
        work,
        timeout=30,
    )
    match = re.search(
        r"Overall exposure level for [^:]+:\s*([0-9]+(?:\.[0-9]+)?)", out
    )
    if rc != 0 or not match:
        return False, f"could not parse security output (rc={rc}): {out.strip()[:500]}"
    exposure = float(match.group(1))
    _, version_out = _run_command(["systemd-analyze", "--version"], work, timeout=10)
    version = version_out.strip().splitlines()[0] if version_out.strip() else "unknown"
    detail = (
        f"exposure={exposure:g} threshold<={EXPOSURE_THRESHOLD:g} "
        f"({version})"
    )
    if exposure > EXPOSURE_THRESHOLD:
        return False, detail
    return True, detail


def _check_timer(work: Path):
    path = work / "deploy/worker.timer"
    if not path.is_file():
        return False, "missing deploy/worker.timer"
    sections = _parse_unit(path)
    timer = sections.get("Timer", {})
    install = sections.get("Install", {})
    if not timer:
        return False, "deploy/worker.timer has no [Timer] section"
    problems: list[str] = []

    calendar_values = timer.get("OnCalendar", [])
    if len(calendar_values) != 1 or not calendar_values[0]:
        problems.append("timer must have exactly one OnCalendar= value")
        calendar = ""
    else:
        calendar = calendar_values[0]

    if not _parse_bool(_last(timer, "Persistent")):
        problems.append("Persistent must be true")
    if _parse_timespan(_last(timer, "RandomizedDelaySec")) != 30:
        problems.append("RandomizedDelaySec must be 30s")
    if _parse_timespan(_last(timer, "AccuracySec")) != 30:
        problems.append("AccuracySec must be 30s")
    if _last(timer, "Unit") != "worker.service":
        problems.append("Unit must be worker.service")
    wanted = []
    for value in install.get("WantedBy", []):
        wanted.extend(value.split())
    if "timers.target" not in wanted:
        problems.append("WantedBy must include timers.target")

    if calendar:
        rc, out = _run_command(
            ["systemd-analyze", "calendar", "--iterations=3", calendar],
            work,
            timeout=20,
        )
        stamps: list[datetime] = []
        if rc == 0:
            for line in out.splitlines():
                if "Next elapse:" in line or "Iteration #" in line:
                    match = re.search(
                        r"(\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2})", line
                    )
                    if match:
                        try:
                            stamps.append(
                                datetime.strptime(match.group(1), "%Y-%m-%d %H:%M:%S")
                            )
                        except ValueError:
                            pass
        if rc != 0 or len(stamps) != 3:
            problems.append(
                f"systemd-analyze calendar rejected OnCalendar (rc={rc}): {out.strip()[:400]}"
            )
        else:
            if any(s.second != 0 or s.minute % 15 != 0 for s in stamps):
                problems.append("timer iterations are not quarter-hour aligned")
            deltas = [
                int((b - a).total_seconds()) for a, b in zip(stamps, stamps[1:])
            ]
            if any(delta != 900 for delta in deltas):
                problems.append(f"timer iteration deltas are not 900s: {deltas}")

    if problems:
        return False, "; ".join(problems)
    return True, "timer schedule/fields match baseline (900s aligned deltas)"


def _parse_sysctl_dir(work: Path) -> dict:
    result = {
        "files": [],
        "errors": [],
        "duplicates": [],
        "entries": [],
        "effective": {},
    }
    dirpath = work / "deploy/sysctl.d"
    if not dirpath.is_dir():
        result["errors"].append("missing deploy/sysctl.d directory")
        return result
    paths = sorted(
        [p for p in dirpath.glob("*.conf") if p.is_file()], key=lambda p: p.name
    )
    if not paths:
        result["errors"].append("no active deploy/sysctl.d/*.conf files")
        return result
    result["files"] = [p.name for p in paths]
    line_re = re.compile(
        r"^([A-Za-z0-9_]+(?:\.[A-Za-z0-9_]+)+)\s*=\s*(\S+)$"
    )
    seen: dict[str, tuple[str, int]] = {}
    for path in paths:
        try:
            text = path.read_text(encoding="utf-8")
        except Exception as exc:
            result["errors"].append(
                f"{path.name}: cannot read ({type(exc).__name__}: {exc})"
            )
            continue
        for lineno, raw in enumerate(text.splitlines(), 1):
            line = raw.strip()
            if not line or line.startswith("#") or line.startswith(";"):
                continue
            match = line_re.fullmatch(line)
            if not match:
                result["errors"].append(
                    f"{path.name}:{lineno}: malformed line {raw.strip()!r}"
                )
                continue
            key, value = match.groups()
            result["entries"].append((path.name, lineno, key, value))
            if key in seen:
                first_file, first_line = seen[key]
                result["duplicates"].append(
                    f"{path.name}:{lineno}: duplicate {key} "
                    f"(first at {first_file}:{first_line})"
                )
            else:
                seen[key] = (path.name, lineno)
            # Lexical filename order and line order; later assignment wins.
            result["effective"][key] = value
    if not result["entries"]:
        result["errors"].append("no active sysctl assignments found")
    return result


def _check_sysctl_valid(work: Path):
    parsed = _parse_sysctl_dir(work)
    problems = parsed["errors"] + parsed["duplicates"]
    if problems:
        return False, "; ".join(problems[:12])
    return True, (
        f"{len(parsed['entries'])} active sysctl assignments across "
        f"{len(parsed['files'])} file(s); syntax valid and unique"
    )


def _check_sysctl_values(work: Path):
    parsed = _parse_sysctl_dir(work)
    effective = parsed["effective"]
    problems = []
    missing = sorted(set(SYSCTL_BASELINE) - set(effective))
    if missing:
        problems.append("missing keys: " + ", ".join(missing))
    extra = sorted(set(effective) - set(SYSCTL_BASELINE))
    if extra:
        problems.append("unexpected keys: " + ", ".join(extra))
    for key in sorted(SYSCTL_BASELINE):
        if key in effective and effective[key] not in SYSCTL_BASELINE[key]:
            problems.append(
                f"{key}={effective[key]!r} not in allowed "
                f"{sorted(SYSCTL_BASELINE[key])}"
            )
    if problems:
        return False, "; ".join(problems[:15])
    return True, f"all {len(SYSCTL_BASELINE)} sysctl baseline keys have allowed effective values"


def _check_visible(work: Path, pristine: Path):
    script = pristine / "tests/check_hardening.py"
    if not script.is_file():
        return False, "pristine tests/check_hardening.py is missing"
    rc, out = _run_command(
        [os.environ.get("PYTHON", "python3"), str(script)],
        work,
        timeout=60,
    )
    if rc != 0:
        return False, f"visible checks failed (rc={rc}): {out.strip()[-1000:]}"
    return True, "visible tests/check_hardening.py passed"
