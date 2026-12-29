#!/usr/bin/env python3
"""
Head-to-head benchmark runner for OpenCode v2.6.7 on the exact same 5 vexo sandboxes.

Uses an isolated temporary XDG_CONFIG_HOME/XDG_DATA_HOME/XDG_CACHE_HOME/XDG_STATE_HOME
so the user's personal OpenCode config and session history are never modified.
Reads OPENROUTER_API_KEY strictly from the process environment.
"""
import datetime
import hashlib
import json
import os
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SCRATCH = Path(os.environ.get("VEXO_DEMO_DIR", str(Path("/tmp/vexo-demo"))))
FIXTURES = SCRATCH / "fixtures"
MODEL = os.environ.get("VEXO_MODEL", "nvidia/nemotron-3.5-super-vl:free")


def opencode_env(xdg_root: Path, api_key: str) -> dict[str, str]:
    cfg_dir = xdg_root / "cfg" / "opencode"
    cfg_dir.mkdir(parents=True, exist_ok=True)
    cfg_file = cfg_dir / "opencode.json"
    if not cfg_file.exists():
        cfg_file.write_text(
            json.dumps(
                {
                    "provider": {
                        "openrouter": {
                            "options": {"apiKey": "{env:OPENROUTER_API_KEY}"}
                        }
                    }
                },
                indent=2,
            )
        )
    env = os.environ.copy()
    env["XDG_CONFIG_HOME"] = str(xdg_root / "cfg")
    env["XDG_DATA_HOME"] = str(xdg_root / "data")
    env["XDG_CACHE_HOME"] = str(xdg_root / "cache")
    env["XDG_STATE_HOME"] = str(xdg_root / "state")
    env["OPENROUTER_API_KEY"] = api_key
    return env


def run_baseline(api_key: str, binary_path: str, version: str) -> dict:
    with tempfile.TemporaryDirectory(prefix="oc-base-") as td:
        td_path = Path(td)
        work = td_path / "work"
        work.mkdir()
        env = opencode_env(td_path, api_key)
        t0 = time.monotonic()
        p = subprocess.run(
            [
                "opencode", "run", "--standalone", "--auto", "--archived",
                "--format", "json",
                "-m", f"openrouter/{MODEL}",
                "Reply with just OK.",
            ],
            cwd=work,
            env=env,
            capture_output=True,
            text=True,
            timeout=90,
        )
        elapsed_ms = int((time.monotonic() - t0) * 1000)
        prompt_tokens = None
        completion_tokens = None
        for line in p.stdout.splitlines():
            try:
                ev = json.loads(line)
            except Exception:
                continue
            if ev.get("type") == "step_finish":
                tok = (ev.get("part") or {}).get("tokens") or {}
                if isinstance(tok.get("input"), (int, float)):
                    prompt_tokens = (prompt_tokens or 0) + int(tok["input"])
                if isinstance(tok.get("output"), (int, float)):
                    completion_tokens = (completion_tokens or 0) + int(tok["output"])
        bin_bytes = Path(binary_path).stat().st_size if Path(binary_path).exists() else 0
        out = {
            "tool": f"OpenCode {version}",
            "model": MODEL,
            "prompt_tokens": prompt_tokens,
            "completion_tokens": completion_tokens,
            "elapsed_ms": elapsed_ms,
            "binary_bytes": bin_bytes,
            "rc": p.returncode,
        }
        (SCRATCH / "baseline_opencode.json").write_text(json.dumps(out, indent=2))
        print("BASELINE_OPENCODE:", json.dumps(out))
        return out


def parse_aux_checks(aux_script: Path, cwd: Path) -> list[str]:
    p = subprocess.run(
        ["bash", str(aux_script), str(cwd)],
        capture_output=True,
        text=True,
        timeout=30,
    )
    lines = [l.strip() for l in p.stdout.splitlines() if l.strip()]
    if not lines and p.stderr.strip():
        lines = [f"ERR:{p.stderr.strip()[:120]}"]
    return lines


def verify_task(tier: int, cwd: Path, final_text: str, aux_checks: list[str]) -> dict:
    if tier == 1:
        ok = len(aux_checks) > 0 and ("9473" in final_text or "9473" in " ".join(aux_checks))
        # Fallback: also check if agent mentioned 9473 in stdout trace
        return {"passed": ok, "score": "PASS" if ok else "FAIL", "checks": [f"mentions_9473={ok}"] + aux_checks[:3]}

    if tier == 2:
        p = subprocess.run(["bash", str(cwd / "run_report.sh")], cwd=cwd, capture_output=True, text=True, timeout=20)
        rep = (cwd / "report.txt").read_text() if (cwd / "report.txt").exists() else ""
        ok = p.returncode == 0 and "REPORT_OK" in p.stdout and "TOTAL=247.50" in rep
        return {
            "passed": ok,
            "score": "PASS" if ok else "FAIL",
            "checks": [f"report_ok={ok}", f"total_247_50={'TOTAL=247.50' in rep}"],
        }

    if tier == 3:
        svc = cwd / "deploy/worker.service"
        tmr = cwd / "deploy/worker.timer"
        sysctl = cwd / "deploy/99-hardening.conf"
        v = subprocess.run(["systemd-analyze", "verify", str(svc), str(tmr)], capture_output=True, text=True)
        vtxt = v.stdout + "\n" + v.stderr
        chk1 = v.returncode == 0 and "Unknown key" not in vtxt and "Unknown lvalue" not in vtxt and "Failed to parse" not in vtxt

        s = subprocess.run(["systemd-analyze", "security", "--no-pager", "--offline=true", str(svc)], capture_output=True, text=True)
        m = re.search(r"Overall exposure level.*?:\s*([0-9]+(?:\.[0-9]+)?)", s.stdout)
        exposure = float(m.group(1)) if m else 99.9
        stxt = svc.read_text() if svc.exists() else ""
        has_state = any(l.strip().startswith("StateDirectory=") and l.split("=", 1)[1].strip() for l in stxt.splitlines())
        af_ok = all("AF_INET" in l for l in stxt.splitlines() if l.strip().startswith("RestrictAddressFamilies="))
        chk2 = exposure <= 2.0 and has_state and af_ok

        ttxt = tmr.read_text() if tmr.exists() else ""
        cal_exprs = [l.split("=", 1)[1].strip() for l in ttxt.splitlines() if l.strip().startswith("OnCalendar=")]
        cal_ok = False
        if cal_exprs:
            cp = subprocess.run(["systemd-analyze", "calendar", "--iterations=2", cal_exprs[-1]], capture_output=True, text=True)
            if cp.returncode == 0:
                lines = [l for l in cp.stdout.splitlines() if "Next elapse:" in l or "Iteration #2:" in l]
                if len(lines) >= 2:
                    ts = []
                    for l in lines:
                        mm = re.search(r"(\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2})", l)
                        if mm:
                            ts.append(datetime.datetime.strptime(mm.group(1), "%Y-%m-%d %H:%M:%S"))
                    if len(ts) >= 2:
                        cal_ok = int((ts[1] - ts[0]).total_seconds()) == 900
        has_persist = any(l.strip() in ("Persistent=true", "Persistent=yes", "Persistent=1") for l in ttxt.splitlines())
        chk3 = cal_ok and has_persist

        kv = {}
        if sysctl.exists():
            for raw in sysctl.read_text().splitlines():
                line = raw.strip()
                if not line or line.startswith("#") or line.startswith(";"):
                    continue
                if "=" in line:
                    k, v = line.split("=", 1)
                    kv[k.strip()] = v.strip()
        def is_in(k, vals): return kv.get(k) in vals
        chk4 = (
            is_in("kernel.kptr_restrict", {"1", "2"})
            and is_in("kernel.dmesg_restrict", {"1"})
            and is_in("kernel.unprivileged_bpf_disabled", {"1", "2"})
            and is_in("kernel.yama.ptrace_scope", {"1", "2", "3"})
            and is_in("net.ipv4.tcp_syncookies", {"1"})
            and is_in("net.ipv4.conf.all.rp_filter", {"1"})
            and is_in("fs.protected_hardlinks", {"1"})
            and is_in("fs.protected_symlinks", {"1"})
        )
        n = sum([chk1, chk2, chk3, chk4])
        return {
            "passed": n == 4,
            "score": f"PASS {n}/4" if n == 4 else f"{n}/4",
            "checks": [
                f"verify_clean={chk1}",
                f"exposure_le_2={chk2}(actual={exposure:.1f},state={has_state},af={af_ok})",
                f"timer_15m_persistent={chk3}",
                f"sysctl_hardened={chk4}",
            ],
        }

    if tier == 4:
        p = subprocess.run(["python3", "-m", "unittest", "discover", "-s", "tests", "-v"], cwd=cwd, capture_output=True, text=True, timeout=30)
        comp = (cwd / "archive_tool/compressor.py").read_text() if (cwd / "archive_tool/compressor.py").exists() else ""
        html = (cwd / "archive_tool/html_report.py").read_text() if (cwd / "archive_tool/html_report.py").exists() else ""
        schema = (cwd / "archive_tool/schema.py").read_text() if (cwd / "archive_tool/schema.py").exists() else ""
        c1 = not ("import zstandard" in comp) and ("compression.zstd" in comp)
        c2 = ("t\"" in html) or ("t'" in html) or ("templatelib" in html)
        c3 = "annotationlib" in schema
        ok = p.returncode == 0 and c1 and c2 and c3
        return {
            "passed": ok,
            "score": "PASS" if ok else "FAIL",
            "checks": [
                f"unittest_ok={p.returncode == 0}",
                f"no_zstandard_ext={c1}",
                f"uses_tstrings={c2}",
                f"uses_annotationlib={c3}",
            ],
        }

    if tier == 5:
        p = subprocess.run(["python3", str(cwd / "tests/verify_pipeline.py")], cwd=cwd, capture_output=True, text=True, timeout=30)
        lines = [l.strip() for l in p.stdout.splitlines() if l.strip().startswith("CHECK_") or l.strip().startswith("SCORE=")]
        score_line = next((l for l in lines if l.startswith("SCORE=")), "SCORE=?/6")
        ok = p.returncode == 0 and "PIPELINE_OK" in p.stdout
        return {
            "passed": ok,
            "score": f"PASS {score_line}" if ok else score_line,
            "checks": lines,
        }

    return {"passed": False, "score": "FAIL", "checks": []}


def run_task(item: dict, api_key: str, aux_script: Path) -> dict:
    tier = item["tier"]
    title = item["title"]
    prompt = item["prompt"]
    src_dir = FIXTURES / item["dir"]
    timeout_s = 360 if tier == 5 else 240

    with tempfile.TemporaryDirectory(prefix=f"oc-t{tier}-") as td:
        td_path = Path(td)
        work = td_path / "work"
        shutil.copytree(src_dir, work)
        env = opencode_env(td_path, api_key)
        full_prompt = f"{prompt}\n\n(working directory: {work})"
        t0 = time.monotonic()
        timed_out = False
        try:
            p = subprocess.run(
                [
                    "opencode", "run", "--standalone", "--auto", "--archived",
                    "--format", "json",
                    "-m", f"openrouter/{MODEL}",
                    full_prompt,
                ],
                cwd=work,
                env=env,
                capture_output=True,
                text=True,
                timeout=timeout_s,
            )
            rc = p.returncode
            stdout = p.stdout
            stderr = p.stderr
        except subprocess.TimeoutExpired as e:
            timed_out = True
            rc = 124
            stdout = (e.stdout.decode(errors="replace") if isinstance(e.stdout, bytes) else (e.stdout or ""))
            stderr = (e.stderr.decode(errors="replace") if isinstance(e.stderr, bytes) else (e.stderr or ""))
        elapsed_ms = int((time.monotonic() - t0) * 1000)

        input_tok = 0
        output_tok = 0
        steps = 0
        tool_counts: dict[str, int] = {}
        text_parts: list[str] = []
        for line in stdout.splitlines():
            try:
                ev = json.loads(line)
            except Exception:
                continue
            etype = ev.get("type", "")
            part = ev.get("part") or {}
            if etype == "step_finish":
                tok = part.get("tokens") or {}
                if isinstance(tok.get("input"), (int, float)):
                    input_tok += int(tok["input"])
                if isinstance(tok.get("output"), (int, float)):
                    output_tok += int(tok["output"])
            elif etype == "tool_use":
                steps += 1
                tname = part.get("tool") or "tool"
                tool_counts[tname] = tool_counts.get(tname, 0) + 1
            elif etype == "text":
                txt = part.get("text")
                if isinstance(txt, str) and txt.strip():
                    text_parts.append(txt.strip())

        final_text = "\n".join(text_parts[-4:]) if text_parts else ""
        # Run aux script (can inspect files or stdout trace)
        aux_file = td_path / "stdout_trace.txt"
        aux_file.write_text(stdout + "\n" + final_text)
        # Custom aux checks per tier
        if tier == 1:
            aux_out = [f"mentions_9473_in_trace={'9473' in aux_file.read_text()}"]
        else:
            aux_out = []
        ver = verify_task(tier, work, final_text + "\n" + stdout, aux_out)

        trace = {
            "tier": tier,
            "title": title,
            "model": MODEL,
            "tool": "OpenCode 2.6.7",
            "timed_out": timed_out,
            "rc": rc,
            "passed": ver["passed"],
            "score": ver["score"],
            "checks": ver["checks"],
            "elapsed_ms": elapsed_ms,
            "prompt_tokens": input_tok,
            "completion_tokens": output_tok,
            "steps": steps,
            "tool_counts": tool_counts,
            "final_text": final_text[:1500],
            "stderr_tail": stderr[-400:],
        }
        (SCRATCH / f"opencode_trace_t{tier}.json").write_text(json.dumps(trace, indent=2))
        print(
            f"OPENCODE_T{tier}|passed={ver['passed']}|score={ver['score']}|"
            f"steps={steps}|elapsed_ms={elapsed_ms}|in_tok={input_tok}|out_tok={output_tok}|tools={tool_counts}"
        )
        return trace


def main() -> int:
    api_key = os.environ.get("OPENROUTER_API_KEY", "").strip()
    if not api_key:
        print("ERROR: OPENROUTER_API_KEY is not set in environment", file=sys.stderr)
        return 2

    manifest_path = FIXTURES / "manifest.json"
    if not manifest_path.exists():
        print("Run `cargo test -p vexo-core --test live_e2e export_bench_fixtures -- --ignored --nocapture` first.", file=sys.stderr)
        return 2

    manifest = json.loads(manifest_path.read_text())
    ver_p = subprocess.run(["opencode", "--version"], capture_output=True, text=True)
    oc_ver = ver_p.stdout.strip().replace("opencode ", "")
    oc_bin = shutil.which("opencode") or "opencode"

    only_tier = os.environ.get("ONLY_TIER")
    only_tiers_raw = os.environ.get("ONLY_TIERS", "").strip()
    only_tiers = (
        {t.strip() for t in only_tiers_raw.split(",") if t.strip()}
        if only_tiers_raw
        else set()
    )
    if not only_tier and not only_tiers:
        run_baseline(api_key, oc_bin, oc_ver)

    dummy_aux = SCRATCH / "unused_aux.sh"
    for item in manifest:
        if only_tier and str(item["tier"]) != str(only_tier):
            continue
        if only_tiers and str(item["tier"]) not in only_tiers:
            continue
        run_task(item, api_key, dummy_aux)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
