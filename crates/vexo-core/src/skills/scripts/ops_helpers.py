#!/usr/bin/env python3
"""Vexo built-in operational skill helpers (media, data, systemd, net, rescue, audit)."""

from __future__ import annotations

import csv
import json
import os
import shutil
import subprocess
import sys


def run_capture(cmd: list[str], timeout: int = 20) -> dict:
    try:
        proc = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
        return {
            "ok": proc.returncode == 0,
            "exit_code": proc.returncode,
            "stdout": proc.stdout[:4000],
            "stderr": proc.stderr[:1500],
        }
    except FileNotFoundError:
        return {"ok": False, "exit_code": None, "stdout": "", "stderr": f"binary not found: {cmd[0]}"}
    except subprocess.TimeoutExpired:
        return {"ok": False, "exit_code": None, "stdout": "", "stderr": f"timed out: {' '.join(cmd)}"}


def probe_media(path: str) -> dict:
    if not os.path.exists(path):
        return {"ok": False, "error": f"file not found: {path}"}
    ffprobe = shutil.which("ffprobe")
    if ffprobe:
        res = run_capture(
            [
                ffprobe,
                "-v",
                "quiet",
                "-print_format",
                "json",
                "-show_format",
                "-show_streams",
                path,
            ]
        )
        if res["ok"]:
            try:
                data = json.loads(res["stdout"])
                return {"ok": True, "engine": "ffprobe", "info": data}
            except Exception:
                pass
    return {
        "ok": True,
        "engine": "stat",
        "size_bytes": os.path.getsize(path),
        "hint": "Install ffmpeg/ffprobe for stream probing.",
    }


def profile_csv(path: str) -> dict:
    if not os.path.exists(path):
        return {"ok": False, "error": f"file not found: {path}"}
    with open(path, "r", encoding="utf-8", errors="replace", newline="") as f:
        reader = csv.reader(f)
        rows = list(reader)
    if not rows:
        return {"ok": False, "error": "empty csv"}
    headers = rows[0]
    ncols = len(headers)
    ragged = sum(1 for r in rows[1:] if len(r) != ncols)
    return {
        "ok": True,
        "headers": headers,
        "row_count": len(rows) - 1,
        "col_count": ncols,
        "ragged_rows": ragged,
        "sample": rows[1:4],
    }


def check_systemd_unit(path: str) -> dict:
    if not os.path.exists(path):
        return {"ok": False, "error": f"file not found: {path}"}
    res = run_capture(["systemd-analyze", "verify", path], timeout=15)
    out = {
        "ok": True,
        "verify_ok": res["ok"],
        "output": (res["stdout"] + res["stderr"]).strip()[:2000],
    }
    if path.endswith(".service"):
        sec = run_capture(
            ["systemd-analyze", "security", "--offline=true", "--no-pager", path],
            timeout=15,
        )
        sec_text = (sec["stdout"] + "\n" + sec["stderr"]).strip()
        exposure = None
        failed_checks = []
        for line in sec_text.splitlines():
            if "Overall exposure level" in line:
                tail = line.split(":", 1)[-1].strip()
                tokens = tail.split()
                for tok in tokens:
                    try:
                        exposure = float(tok)
                        break
                    except ValueError:
                        continue
            elif line.lstrip().startswith("✗"):
                failed_checks.append(line.strip()[:180])
        out["security_ok"] = sec["ok"]
        out["exposure"] = exposure
        out["failed_checks"] = failed_checks[:25]
        out["security_output"] = sec_text[:4000]
    return out


def audit_listening_ports() -> dict:
    res = run_capture(["ss", "-tulpn"], timeout=10)
    lines = [ln for ln in res["stdout"].splitlines() if ln.strip()]
    return {"ok": res["ok"], "count": max(0, len(lines) - 1), "lines": lines[:40]}


if __name__ == "__main__":
    print(json.dumps({"ok": True, "helpers": ["probe_media", "profile_csv", "check_systemd_unit", "audit_listening_ports"]}))
