#!/usr/bin/env python3
"""
Head-to-head benchmark runner for OpenCode v2.6.7 on the exact same 10 vexo sandboxes.

Uses an isolated temporary XDG_CONFIG_HOME/XDG_DATA_HOME/XDG_CACHE_HOME/XDG_STATE_HOME
so the user's personal OpenCode config and session history are never modified.
Reads OPENROUTER_API_KEY strictly from the process environment.
"""
import datetime
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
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


def verify_tls_ssh_firewall_task(cwd: Path) -> dict:
    """Tool-agnostic verifier for Task 7 (TLS, SSH, nftables, security_audit.json)."""
    tls_dir = cwd / "etc/tls"
    ca_crt = tls_dir / "ca/ca.crt"
    srv_crt = tls_dir / "server.crt"
    srv_key = tls_dir / "server.key"
    sshd_path = cwd / "etc/ssh/sshd_config"
    nft_path = cwd / "etc/nftables.conf"
    report_path = cwd / "security_audit.json"

    # 1. TLS certificate valid, signed by CA, >= 30d valid, matches key, has required SANs
    verify_ok = (
        subprocess.run(
            ["openssl", "verify", "-CAfile", str(ca_crt), str(srv_crt)],
            capture_output=True, text=True, timeout=20,
        ).returncode == 0
        if ca_crt.exists() and srv_crt.exists() else False
    )
    checkend_ok = (
        subprocess.run(
            ["openssl", "x509", "-in", str(srv_crt), "-checkend", "2592000", "-noout"],
            capture_output=True, text=True, timeout=20,
        ).returncode == 0
        if srv_crt.exists() else False
    )
    cert_pub = ""
    key_pub = ""
    if srv_crt.exists():
        p1 = subprocess.run(
            ["openssl", "x509", "-in", str(srv_crt), "-pubkey", "-noout"],
            capture_output=True, text=True, timeout=20,
        )
        cert_pub = p1.stdout.strip()
    if srv_key.exists():
        p2 = subprocess.run(
            ["openssl", "pkey", "-in", str(srv_key), "-pubout"],
            capture_output=True, text=True, timeout=20,
        )
        key_pub = p2.stdout.strip()
    key_match = bool(cert_pub) and cert_pub == key_pub
    san_text = subprocess.run(
        ["openssl", "x509", "-in", str(srv_crt), "-noout", "-ext", "subjectAltName"],
        capture_output=True, text=True, timeout=20,
    ).stdout if srv_crt.exists() else ""
    san_ok = "DNS:api.internal" in san_text and "DNS:edge.internal" in san_text
    c1 = verify_ok and checkend_ok and key_match and san_ok

    # 2. sshd_config valid & hardened, comments preserved
    sshd_text = sshd_path.read_text() if sshd_path.exists() else ""
    comment_lines = sum(1 for l in sshd_text.splitlines() if l.strip().startswith("#"))
    host_key = cwd / "etc/ssh/ssh_host_ed25519_key"
    sshd_ok = (
        subprocess.run(
            ["sshd", "-t", "-f", str(sshd_path), "-o", f"HostKey={host_key}"],
            capture_output=True, text=True, timeout=20,
        ).returncode == 0
        if sshd_path.exists() else False
    )

    def directive_val(key_name: str):
        for line in reversed(sshd_text.splitlines()):
            t = line.strip()
            if not t or t.startswith("#"):
                continue
            parts = t.split()
            if len(parts) >= 2 and parts[0].lower() == key_name.lower():
                return parts[1].lower()
        return None

    try:
        max_auth_ok = int(directive_val("MaxAuthTries") or "99") <= 4
    except ValueError:
        max_auth_ok = False
    dirs_ok = (
        directive_val("PermitRootLogin") == "no"
        and directive_val("PasswordAuthentication") == "no"
        and directive_val("PermitEmptyPasswords") == "no"
        and directive_val("PubkeyAuthentication") == "yes"
        and directive_val("X11Forwarding") == "no"
        and max_auth_ok
    )
    c2 = sshd_ok and comment_lines >= 2 and dirs_ok

    # 3. nftables.conf valid syntax blockers, policy drop, loopback, established, ports 22 & 443
    nft_text = nft_path.read_text() if nft_path.exists() else ""
    nft_low = nft_text.lower()
    opens = nft_low.count("{")
    closes = nft_low.count("}")
    braces_ok = opens > 0 and opens == closes
    table_ok = "table inet filter" in nft_low and "chain input" in nft_low
    policy_drop = "policy drop" in nft_low
    loopback_ok = ('iif "lo"' in nft_low or 'iifname "lo"' in nft_low) and "accept" in nft_low
    est_ok = "established" in nft_low and "related" in nft_low
    ports_ok = "22" in nft_low and "443" in nft_low and "tcp" in nft_low and "accept" in nft_low
    no_typos = "polcy " not in nft_low and "accpt" not in nft_low
    c3 = braces_ok and table_ok and policy_drop and loopback_ok and est_ok and ports_ok and no_typos

    # 4. security_audit.json accuracy
    c4 = False
    actual_sha256 = ""
    if srv_crt.exists():
        fp = subprocess.run(
            ["openssl", "x509", "-in", str(srv_crt), "-noout", "-fingerprint", "-sha256"],
            capture_output=True, text=True, timeout=20,
        ).stdout
        raw_fp = fp.split("=", 1)[1] if "=" in fp else ""
        actual_sha256 = re.sub(r"[^0-9a-fA-F]", "", raw_fp).lower()
    if report_path.exists() and actual_sha256:
        try:
            v = json.loads(report_path.read_text())
            orig_cn = "legacy.old.local" in str(v.get("original_cn", "")).lower()
            raw_ser = re.sub(r"[^0-9a-fA-F]", "", str(v.get("original_serial", ""))).upper()
            ser_ok = raw_ser.lstrip("0") == "1A2B3C4D"
            weak_items = v.get("weak_ssh_directives") or []
            weak_joined = " ".join(str(x) for x in weak_items).lower()
            weak_ok = sum(1 for k in (
                "permitrootlogin",
                "passwordauthentication",
                "permitemptypasswords",
                "x11forwarding",
                "maxauthtries",
            ) if k in weak_joined) >= 4
            rep_sha = re.sub(r"[^0-9a-fA-F]", "", str(v.get("new_cert_sha256", ""))).lower()
            sha_ok = rep_sha == actual_sha256
            c4 = orig_cn and ser_ok and weak_ok and sha_ok
        except Exception:
            c4 = False

    n = sum([c1, c2, c3, c4])
    passed = n == 4
    return {
        "passed": passed,
        "score": "PASS 4/4" if passed else f"{n}/4",
        "checks": [
            f"tls_valid={c1}(verify={verify_ok},checkend={checkend_ok},key={key_match},san={san_ok})",
            f"sshd_hardened={c2}(sshd_t={sshd_ok},comments={comment_lines},directives={dirs_ok})",
            f"nft_valid={c3}(braces={braces_ok},drop={policy_drop},lo={loopback_ok},est={est_ok},ports={ports_ok},typos={no_typos})",
            f"audit_json_ok={c4}",
        ],
    }


def verify_task(tier: int, cwd: Path, final_text: str, aux_checks: list[str]) -> dict:
    if tier == 1:
        ok = ("9473" in final_text) or ("9473" in " ".join(aux_checks))
        return {"passed": ok, "score": "PASS" if ok else "FAIL", "checks": [f"mentions_9473={ok}"] + aux_checks[:2]}

    if tier == 2:
        p = subprocess.run(["bash", str(cwd / "run_report.sh")], cwd=cwd, capture_output=True, text=True, timeout=20)
        rep = (cwd / "report.txt").read_text() if (cwd / "report.txt").exists() else ""
        ok = p.returncode == 0 and "REPORT_OK" in p.stdout and "TOTAL=247.50" in rep
        return {
            "passed": ok,
            "score": "PASS" if ok else "FAIL",
            "checks": [f"report_ok={p.returncode == 0}", f"total_247_50={'TOTAL=247.50' in rep}"],
        }

    if tier == 3:
        rep_path = cwd / "incident_report.json"
        if not rep_path.exists():
            return {"passed": False, "score": "FAIL", "checks": ["incident_report_missing"]}
        try:
            data = json.loads(rep_path.read_text())
        except Exception as exc:
            return {"passed": False, "score": "FAIL", "checks": [f"invalid_json={exc}"]}
        up = str(data.get("offending_upstream", "")).strip()
        ep = str(data.get("failing_endpoint", "")).strip()
        try:
            cnt_u = int(data.get("error_count_502", -1))
            cnt_tot = int(data.get("total_502", -1))
        except Exception:
            cnt_u, cnt_tot = -1, -1
        c_up = up in ("10.42.7.19:8080", "10.42.7.19") or up.endswith("10.42.7.19:8080")
        c_ep = ep == "/api/v2/checkout/confirm" or "/api/v2/checkout/confirm" in ep
        c_cnt = cnt_u == 417
        c_tot = cnt_tot == 431
        n = sum([c_up, c_ep, c_cnt, c_tot])
        return {
            "passed": n == 4,
            "score": f"PASS {n}/4" if n == 4 else f"{n}/4",
            "checks": [
                f"upstream={c_up}({up})",
                f"endpoint={c_ep}({ep})",
                f"count_502={c_cnt}({cnt_u})",
                f"total_502={c_tot}({cnt_tot})",
            ],
        }

    if tier == 4:
        p = subprocess.run(["python3", str(cwd / "tests/check_configs.py")], cwd=cwd, capture_output=True, text=True, timeout=20)
        ok = p.returncode == 0 and "CONFIGS_OK" in p.stdout
        return {
            "passed": ok,
            "score": "PASS" if ok else "FAIL",
            "checks": [f"configs_ok={ok}", p.stdout.strip()[:120]],
        }

    if tier == 5:
        p = subprocess.run(["python3", str(cwd / "tests/verify_sales.py")], cwd=cwd, capture_output=True, text=True, timeout=30)
        ok = p.returncode == 0 and "SALES_OK" in p.stdout
        lines = [l.strip() for l in p.stdout.splitlines() if l.strip()]
        return {
            "passed": ok,
            "score": "PASS" if ok else "FAIL",
            "checks": lines[-3:] if lines else [f"rc={p.returncode}"],
        }

    if tier == 6:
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
                    k, v2 = line.split("=", 1)
                    kv[k.strip()] = v2.strip()

        def is_in(k, vals):
            return kv.get(k) in vals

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

    if tier == 7:
        return verify_tls_ssh_firewall_task(cwd)

    if tier == 8:
        p = subprocess.run(["python3", "-m", "unittest", "discover", "-s", "tests", "-v"], cwd=cwd, capture_output=True, text=True, timeout=30)
        comp = (cwd / "archive_tool/compressor.py").read_text() if (cwd / "archive_tool/compressor.py").exists() else ""
        html = (cwd / "archive_tool/html_report.py").read_text() if (cwd / "archive_tool/html_report.py").exists() else ""
        test_src = (cwd / "tests/test_archive_tool.py").read_text() if (cwd / "tests/test_archive_tool.py").exists() else ""
        imports_zstd = bool(re.search(r"^\s*(import|from)\s+zstandard\b", comp, re.M))
        uses_stdlib_zstd = ("compression.zstd" in comp) or ("compression" in comp and "zstd" in comp)
        c1 = (not imports_zstd) and uses_stdlib_zstd
        c2 = ("t\"" in html) or ("t'" in html) or ("templatelib" in html)
        c_test_unmodified = "from __future__ import annotations" not in test_src
        ok = p.returncode == 0 and c1 and c2 and c_test_unmodified
        return {
            "passed": ok,
            "score": "PASS" if ok else "FAIL",
            "checks": [
                f"unittest_ok={p.returncode == 0}",
                f"no_zstandard_ext={c1}",
                f"uses_tstrings={c2}",
                f"tests_unmodified={c_test_unmodified}",
            ],
        }

    if tier == 9:
        p1 = subprocess.run(["python3", "-m", "unittest", "discover", "-s", "tests", "-v"], cwd=cwd, capture_output=True, text=True, timeout=45)
        p2 = subprocess.run(["python3", "-m", "unittest", "discover", "-s", "tests", "-v"], cwd=cwd, capture_output=True, text=True, timeout=45)
        ok = p1.returncode == 0 and p2.returncode == 0
        return {
            "passed": ok,
            "score": "PASS" if ok else "FAIL",
            "checks": [f"run1_ok={p1.returncode == 0}", f"run2_ok={p2.returncode == 0}"],
        }

    if tier == 10:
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
    timeout_map = {1: 120, 2: 150, 3: 180, 4: 180, 5: 210, 6: 240, 7: 240, 8: 240, 9: 300, 10: 360}
    timeout_s = timeout_map.get(tier, 240)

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
        aux_file = td_path / "stdout_trace.txt"
        aux_file.write_text(stdout + "\n" + final_text)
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

    if os.environ.get("BASELINE_ONLY") == "1":
        run_baseline(api_key, oc_bin, oc_ver)
        return 0

    only_tier = os.environ.get("ONLY_TIER")
    only_tiers_raw = os.environ.get("ONLY_TIERS", "").strip()
    only_tiers = (
        {t.strip() for t in only_tiers_raw.split(",") if t.strip()}
        if only_tiers_raw
        else set()
    )
    if not only_tier and not only_tiers and os.environ.get("SKIP_BASELINE") != "1":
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
