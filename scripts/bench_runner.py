#!/usr/bin/env python3
"""Symmetric 10-task benchmark runner for vexo and OpenCode.

Both agents receive the same pristine fixture copy, identical prompt and
equivalent isolated environment/timeout. Verifiers live outside the agent
worktree and are executed in a separate process with the pristine fixture and
pre-run metadata. Scoring is quality-first: strict pass, weighted partial
score, elapsed time, then tokens/steps if available.

Usage:
  python3 scripts/bench_runner.py --tasks all --agent both
  python3 scripts/bench_runner.py --tasks t1,t3 --agent vexo
  python3 scripts/bench_runner.py --dry-run
"""
import argparse
import datetime
import hashlib
import importlib.util
import json
import os
import re
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import time
import traceback
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TASKS_DIR = Path(__file__).resolve().parent / "bench" / "tasks"
DEFAULT_MODEL = "nvidia/nemotron-3.5-super-vl:free"
OPENCODE_BIN = "opencode"
VEXO_BIN = str(ROOT / "target" / "release" / "vexo")
VEXO_EFFORT = os.environ.get("VEXO_BENCH_EFFORT", "medium")
VERIFY_TIMEOUT_S = 120


# ---------------------------------------------------------------------------
# Task loading
# ---------------------------------------------------------------------------

def load_task_module(task_id: str):
    path = TASKS_DIR / f"{task_id}.py"
    if not path.exists():
        raise FileNotFoundError(f"task module not found: {path}")
    spec = importlib.util.spec_from_file_location(f"bench_task_{task_id}", path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def discover_tasks(selection: str) -> list[str]:
    if selection in ("all", "", None):
        found = []
        for p in TASKS_DIR.glob("t*.py"):
            m = re.fullmatch(r"t(\d+)", p.stem)
            if m:
                found.append((int(m.group(1)), p.stem))
        return [name for _, name in sorted(found)]
    return [t.strip() for t in selection.split(",") if t.strip()]


def load_api_key() -> str:
    key = os.environ.get("OPENROUTER_API_KEY", "").strip()
    if key:
        return key
    cfg = Path.home() / ".config" / "vexo" / "config.toml"
    if cfg.exists():
        try:
            import tomllib

            data = tomllib.loads(cfg.read_text())
            key = str((data.get("provider_keys") or {}).get("openrouter", "")).strip()
            if not key:
                key = str(data.get("api_key") or "").strip()
        except Exception:
            key = ""
    return key


# ---------------------------------------------------------------------------
# Filesystem helpers
# ---------------------------------------------------------------------------

def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def expand_protected(root: Path, patterns: list[str]) -> list[Path]:
    found = set()
    for pat in patterns or []:
        for p in root.glob(pat):
            if p.is_file() or p.is_symlink():
                found.add(p.relative_to(root))
            elif p.is_dir():
                for sub in p.rglob("*"):
                    if sub.is_file() or sub.is_symlink():
                        found.add(sub.relative_to(root))
    return sorted(found)


def snapshot_protected(root: Path, patterns: list[str]) -> dict[str, str]:
    out = {}
    for rel in expand_protected(root, patterns):
        p = root / rel
        if p.is_file() and not p.is_symlink():
            out[str(rel)] = sha256_file(p)
        else:
            out[str(rel)] = "symlink:" + os.readlink(p) if p.is_symlink() else "missing"
    return out


def check_protected(work: Path, snap: dict[str, str]) -> tuple[bool, list[str]]:
    problems = []
    for rel, expected in snap.items():
        p = work / rel
        if expected.startswith("symlink:"):
            if not p.is_symlink() or "symlink:" + os.readlink(p) != expected:
                problems.append(f"protected symlink changed: {rel}")
        elif not p.is_file():
            problems.append(f"protected file removed: {rel}")
        elif sha256_file(p) != expected:
            problems.append(f"protected file modified: {rel}")
    return (not problems), problems


def work_fingerprint(root: Path) -> dict[str, tuple[int, int]]:
    """Lightweight snapshot for detecting whether an agent actually did work."""
    out: dict[str, tuple[int, int]] = {}
    for p in root.rglob("*"):
        rel = p.relative_to(root)
        if ".git" in rel.parts or "__pycache__" in rel.parts:
            continue
        if p.is_file() or p.is_symlink():
            try:
                st = p.lstat()
                out[str(rel)] = (st.st_size, st.st_mtime_ns)
            except OSError:
                pass
    return out


def build_pristine(task_id: str, mod, dest: Path) -> dict:
    if dest.exists():
        shutil.rmtree(dest)
    dest.mkdir(parents=True)
    meta = mod.build(dest)
    if meta is None:
        meta = {}
    if not isinstance(meta, dict):
        raise TypeError(f"{task_id}: build() must return a dict, got {type(meta)!r}")
    (dest.parent / f"{task_id}.meta.json").write_text(json.dumps(meta, indent=2, sort_keys=True))
    return meta


def isolated_env(base_home: Path, cfg: Path, data: Path, cache: Path, state: Path, tmp: Path) -> dict:
    env = {
        "PATH": os.environ.get("PATH", "/usr/local/bin:/usr/bin:/bin"),
        "HOME": str(base_home),
        "XDG_CONFIG_HOME": str(cfg),
        "XDG_DATA_HOME": str(data),
        "XDG_CACHE_HOME": str(cache),
        "XDG_STATE_HOME": str(state),
        "TMPDIR": str(tmp),
        "TERM": "dumb",
        "LANG": "C.UTF-8",
        "LC_ALL": "C.UTF-8",
        "TZ": "UTC",
        "PYTHONDONTWRITEBYTECODE": "1",
        "GIT_CONFIG_NOSYSTEM": "1",
        "GIT_CONFIG_GLOBAL": "/dev/null",
        "USER": os.environ.get("USER", "bench"),
        "LOGNAME": os.environ.get("LOGNAME", os.environ.get("USER", "bench")),
    }
    return env


def verifier_env() -> dict:
    env = {
        "PATH": os.environ.get("PATH", "/usr/local/bin:/usr/bin:/bin"),
        "HOME": os.environ.get("HOME", "/tmp"),
        "TERM": "dumb",
        "LANG": "C.UTF-8",
        "LC_ALL": "C.UTF-8",
        "TZ": "UTC",
        "PYTHONDONTWRITEBYTECODE": "1",
        "GIT_CONFIG_NOSYSTEM": "1",
    }
    return env


# ---------------------------------------------------------------------------
# Agent adapters
# ---------------------------------------------------------------------------

def write_vexo_config(cfg: Path, model: str, api_key: str, effort: str = "medium") -> None:
    d = cfg / "vexo"
    d.mkdir(parents=True, exist_ok=True)
    path = d / "config.toml"
    def q(s: str) -> str:
        return json.dumps(s)
    path.write_text(
        "\n".join(
            [
                'provider = "openrouter"',
                'api_base = "https://openrouter.ai/api/v1"',
                f"model = {q(model)}",
                f"provider_keys.openrouter = {q(api_key)}",
                "auto_update_check = false",
                'confirm_mode = "none"',
                f'effort = "{effort}"',
                'theme = "aurora"',
                "",
            ]
        )
    )
    os.chmod(path, 0o600)


def parse_vexo_trace(output: str) -> dict:
    out = {"tokens": None, "steps": None, "tool_counts": {}}
    m = re.search(r"Tokens:\s*prompt=(\d+)\s+completion=(\d+)", output)
    if m:
        out["tokens"] = (int(m.group(1)), int(m.group(2)))
    m = re.search(r"Steps \((\d+)\):", output)
    if m:
        out["steps"] = int(m.group(1))
    for tool in re.findall(r"\]\s+([a-z_]+)\s+-", output):
        out["tool_counts"][tool] = out["tool_counts"].get(tool, 0) + 1
    return out


def execute_agent(
    agent: str,
    task_id: str,
    prompt: str,
    work: Path,
    env_dirs: dict,
    model: str,
    api_key: str,
    timeout_s: int,
    run_dir: Path,
) -> dict:
    stdout_path = run_dir / "agent_stdout.log"
    stderr_path = run_dir / "agent_stderr.log"
    home = env_dirs["home"]
    cfg = env_dirs["cfg"]
    data = env_dirs["data"]
    cache = env_dirs["cache"]
    state = env_dirs["state"]
    tmp = env_dirs["tmp"]

    if agent == "vexo":
        write_vexo_config(cfg, model, api_key, VEXO_EFFORT)
        env = isolated_env(home, cfg, data, cache, state, tmp)
        args = [
            VEXO_BIN,
            "--no-update-check",
            "--provider",
            "openrouter",
            "-m",
            model,
            "--confirm",
            "turbo",
            "--effort",
            VEXO_EFFORT,
            prompt,
        ]
    elif agent == "opencode":
        oc_cfg_dir = cfg / "opencode"
        oc_cfg_dir.mkdir(parents=True, exist_ok=True)
        oc_cfg = oc_cfg_dir / "opencode.json"
        if not oc_cfg.exists():
            oc_cfg.write_text(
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
        env = isolated_env(home, cfg, data, cache, state, tmp)
        env["OPENROUTER_API_KEY"] = api_key
        args = [
            OPENCODE_BIN,
            "run",
            "--standalone",
            "--auto",
            "--archived",
            "--format",
            "json",
            "-m",
            f"openrouter/{model}",
            prompt,
        ]
    else:
        raise ValueError(f"unknown agent {agent}")

    t0 = time.monotonic()
    timed_out = False
    rc = 0
    with stdout_path.open("wb") as fout, stderr_path.open("wb") as ferr:
        proc = subprocess.Popen(
            args,
            cwd=str(work),
            env=env,
            stdout=fout,
            stderr=ferr,
            start_new_session=True,
        )
        try:
            rc = proc.wait(timeout=timeout_s)
        except subprocess.TimeoutExpired:
            timed_out = True
            rc = 124
            try:
                os.killpg(proc.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            try:
                proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                pass
    elapsed_ms = int((time.monotonic() - t0) * 1000)
    stdout = stdout_path.read_text(errors="replace")
    stderr = stderr_path.read_text(errors="replace")

    tokens = None
    steps = None
    tool_counts: dict[str, int] = {}
    final_text = ""

    if agent == "opencode":
        input_tok = 0
        output_tok = 0
        have_tok = False
        text_parts = []
        step_n = 0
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
                    have_tok = True
                if isinstance(tok.get("output"), (int, float)):
                    output_tok += int(tok["output"])
                    have_tok = True
            elif etype == "tool_use":
                step_n += 1
                tname = part.get("tool") or "tool"
                tool_counts[tname] = tool_counts.get(tname, 0) + 1
            elif etype == "text":
                txt = part.get("text")
                if isinstance(txt, str) and txt.strip():
                    text_parts.append(txt.strip())
        if have_tok:
            tokens = (input_tok, output_tok)
        steps = step_n
        final_text = "\n".join(text_parts[-6:])[:4000]
    else:
        # Non-interactive vexo prints a concise summary; read trace metadata when available.
        trace_text = ""
        if not timed_out:
            try:
                tproc = subprocess.run(
                    [VEXO_BIN, "trace"],
                    cwd=str(work),
                    env=env,
                    capture_output=True,
                    text=True,
                    timeout=15,
                )
                trace_text = tproc.stdout
                (run_dir / "vexo_trace.txt").write_text(trace_text)
            except Exception:
                trace_text = ""
        parsed = parse_vexo_trace(trace_text)
        tokens = parsed["tokens"]
        steps = parsed["steps"]
        tool_counts = parsed["tool_counts"]
        final_text = stdout.strip()[:4000]

    return {
        "rc": rc,
        "timed_out": timed_out,
        "elapsed_ms": elapsed_ms,
        "tokens": tokens,
        "steps": steps,
        "tool_counts": tool_counts,
        "final_text": final_text,
        "stdout_path": str(stdout_path),
        "stderr_path": str(stderr_path),
        "stderr_tail": stderr[-800:],
    }


# ---------------------------------------------------------------------------
# Verifier subprocess
# ---------------------------------------------------------------------------

def run_verify_subprocess(module_path: Path, work: Path, pristine: Path, meta_path: Path, out_path: Path, scratch: Path) -> dict:
    cmd = [
        sys.executable,
        str(Path(__file__).resolve()),
        "--verify-task",
        str(module_path),
        str(work),
        str(pristine),
        str(meta_path),
        str(out_path),
    ]
    try:
        p = subprocess.run(
            cmd,
            cwd=str(scratch),
            env=verifier_env(),
            capture_output=True,
            text=True,
            timeout=VERIFY_TIMEOUT_S,
        )
    except subprocess.TimeoutExpired:
        return {"ok": False, "error": f"verifier timed out after {VERIFY_TIMEOUT_S}s"}
    if out_path.exists():
        try:
            return json.loads(out_path.read_text())
        except Exception as e:
            return {"ok": False, "error": f"bad verifier output: {e}"}
    return {
        "ok": False,
        "error": f"verifier exited {p.returncode}: {p.stderr[-1000:]}",
    }


def normalize_checks(checks) -> list[dict]:
    out = []
    for i, c in enumerate(checks or []):
        if not isinstance(c, dict):
            out.append(
                {
                    "id": f"check_{i}",
                    "weight": 1,
                    "ok": bool(c),
                    "mandatory": True,
                    "detail": "",
                }
            )
            continue
        out.append(
            {
                "id": str(c.get("id", f"check_{i}")),
                "weight": float(c.get("weight", 1) or 0),
                "ok": bool(c.get("ok", False)),
                "mandatory": bool(c.get("mandatory", True)),
                "detail": str(c.get("detail", ""))[:800],
            }
        )
    return out


def verify_entry_mode(args) -> int:
    module_path, work, pristine, meta_path, out_path = map(Path, args)
    out = {"ok": False, "checks": []}
    try:
        spec = importlib.util.spec_from_file_location("bench_task_verify", module_path)
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        meta = json.loads(meta_path.read_text()) if meta_path.exists() else {}
        checks = mod.verify(work, pristine, meta)
        out = {"ok": True, "checks": normalize_checks(checks)}
    except Exception:
        out = {"ok": False, "error": traceback.format_exc()}
    out_path.write_text(json.dumps(out, indent=2))
    return 0


# ---------------------------------------------------------------------------
# Scoring / reporting
# ---------------------------------------------------------------------------

def score_run(checks: list[dict], integrity_ok: bool, timed_out: bool, rc: int, verify_ok: bool) -> dict:
    mandatory = [c for c in checks if c.get("mandatory", True)]
    all_mandatory = bool(mandatory) and all(c["ok"] for c in mandatory)
    if not checks:
        all_mandatory = False
    total_w = sum(c["weight"] for c in checks)
    got_w = sum(c["weight"] for c in checks if c["ok"])
    partial = (got_w / total_w) if total_w > 0 else 0.0
    if not verify_ok or not integrity_ok:
        partial = 0.0
    strict = bool(
        verify_ok
        and integrity_ok
        and not timed_out
        and rc == 0
        and all_mandatory
    )
    if not verify_ok:
        failure = "VERIFIER_ERROR"
    elif not integrity_ok:
        failure = "INTEGRITY_FAIL"
    elif timed_out:
        failure = "AGENT_TIMEOUT"
    elif strict:
        failure = "OK"
    elif rc != 0:
        failure = "AGENT_CRASH"
    else:
        failure = "VERIFY_FAIL"
    return {
        "strict_pass": strict,
        "partial": round(partial, 4),
        "failure_class": failure,
    }


def agent_summary(runs: list[dict]) -> dict:
    valid = [r for r in runs if r.get("failure_class") != "VERIFIER_ERROR"]
    n = len(valid)
    if n == 0:
        return {
            "valid_runs": 0,
            "strict_passes": 0,
            "strict_rate": 0.0,
            "mean_partial": 0.0,
            "median_elapsed_ms": None,
            "sum_elapsed_ms": None,
            "tokens_in": None,
            "tokens_out": None,
            "steps_available": False,
            "median_steps": None,
        }
    strict_n = sum(1 for r in valid if r.get("strict_pass"))
    partials = [float(r.get("partial", 0.0)) for r in valid]
    elapsed = [int(r.get("elapsed_ms") or 0) for r in valid]
    tok_pairs = [r.get("tokens") for r in valid if isinstance(r.get("tokens"), (list, tuple)) and len(r["tokens"]) == 2]
    tokens_in = sum(int(t[0]) for t in tok_pairs) if tok_pairs and len(tok_pairs) == n else None
    tokens_out = sum(int(t[1]) for t in tok_pairs) if tok_pairs and len(tok_pairs) == n else None
    steps_vals = [r.get("steps") for r in valid]
    return {
        "valid_runs": n,
        "strict_passes": strict_n,
        "strict_rate": strict_n / n,
        "mean_partial": sum(partials) / n,
        "median_elapsed_ms": int(statistics.median(elapsed)),
        "sum_elapsed_ms": sum(elapsed),
        "tokens_in": tokens_in,
        "tokens_out": tokens_out,
        "steps_available": all(isinstance(s, int) for s in steps_vals),
        "median_steps": int(statistics.median(steps_vals)) if all(isinstance(s, int) for s in steps_vals) and steps_vals else None,
    }


def head_to_head(task_map: dict) -> dict:
    out = {}
    for task_id, agents in task_map.items():
        summaries = {a: agent_summary(agents.get(a, [])) for a in ("vexo", "opencode")}
        compare = {}
        for a in ("vexo", "opencode"):
            s = summaries[a]
            key = [
                s["strict_rate"],
                s["mean_partial"],
                -(s["median_elapsed_ms"] if s["median_elapsed_ms"] is not None else 10**12),
                -((s["tokens_in"] or 0) + (s["tokens_out"] or 0)) if s["tokens_in"] is not None and s["tokens_out"] is not None else 0,
                -(s["median_steps"] or 0) if s["median_steps"] is not None else 0,
            ]
            compare[a] = key
        if compare["vexo"] > compare["opencode"]:
            winner = "vexo"
        elif compare["opencode"] > compare["vexo"]:
            winner = "opencode"
        else:
            winner = "tie"
        out[task_id] = {"agents": summaries, "winner": winner}
    return out


def overall_summary(task_head: dict) -> dict:
    overall = {}
    for a in ("vexo", "opencode"):
        rows = [task_head[t]["agents"][a] for t in task_head if task_head[t]["agents"][a]["valid_runs"] > 0]
        n_tasks = len(rows)
        if n_tasks == 0:
            overall[a] = None
            continue
        tasks_won = sum(1 for t in task_head if task_head[t]["winner"] == a)
        strict_rates = [r["strict_rate"] for r in rows]
        partials = [r["mean_partial"] for r in rows]
        elapsed_med = [r["median_elapsed_ms"] for r in rows if r["median_elapsed_ms"] is not None]
        tok_in = [r["tokens_in"] for r in rows]
        tok_out = [r["tokens_out"] for r in rows]
        tokens_total = (
            sum(tok_in) + sum(tok_out)
            if all(x is not None for x in tok_in) and all(x is not None for x in tok_out)
            else None
        )
        steps = [r["median_steps"] for r in rows if r["median_steps"] is not None]
        strict_total = sum(r["strict_passes"] for r in rows)
        valid_total = sum(r["valid_runs"] for r in rows)
        overall[a] = {
            "tasks_won": tasks_won,
            "valid_runs": valid_total,
            "strict_passes": strict_total,
            "strict_rate_mean": sum(strict_rates) / n_tasks,
            "strict_rate_global": strict_total / valid_total if valid_total else 0.0,
            "mean_partial": sum(partials) / n_tasks,
            "median_elapsed_sum_ms": sum(elapsed_med) if len(elapsed_med) == n_tasks else None,
            "tokens_total": tokens_total,
            "median_steps_sum": sum(steps) if len(steps) == n_tasks else None,
        }
    keys = {}
    for a in ("vexo", "opencode"):
        o = overall[a]
        if not o:
            keys[a] = None
            continue
        keys[a] = [
            o["strict_rate_mean"],
            o["strict_passes"],
            o["mean_partial"],
            -(o["median_elapsed_sum_ms"] if o["median_elapsed_sum_ms"] is not None else 10**12),
            -(o["tokens_total"] if o["tokens_total"] is not None else 0),
            -(o["median_steps_sum"] if o["median_steps_sum"] is not None else 0),
        ]
    if keys["vexo"] is None or keys["opencode"] is None:
        winner = "incomplete"
    elif keys["vexo"] > keys["opencode"]:
        winner = "vexo"
    elif keys["opencode"] > keys["vexo"]:
        winner = "opencode"
    else:
        winner = "tie"
    return {"agents": overall, "winner": winner}


def fmt_partial(v) -> str:
    return f"{v * 100:.1f}%" if isinstance(v, (int, float)) else "-"


def print_summary(task_head: dict, overall: dict, out_dir: Path) -> None:
    print("\n=== Per-task results ===")
    print(f"{'task':<5} {'vexo strict':<12} {'vexo part':<10} {'vexo ms':<9} | {'oc strict':<12} {'oc part':<10} {'oc ms':<9} | winner")
    for tid in sorted(task_head, key=lambda s: int(re.sub(r"\D", "", s) or 0)):
        v = task_head[tid]["agents"]["vexo"]
        o = task_head[tid]["agents"]["opencode"]
        print(
            f"{tid:<5} {v['strict_passes']}/{v['valid_runs']:<10} {fmt_partial(v['mean_partial']):<10} "
            f"{str(v['median_elapsed_ms'] or '-'):<9} | {o['strict_passes']}/{o['valid_runs']:<10} "
            f"{fmt_partial(o['mean_partial']):<10} {str(o['median_elapsed_ms'] or '-'):<9} | {task_head[tid]['winner']}"
        )
    print("\n=== Overall ===")
    for a in ("vexo", "opencode"):
        o = overall["agents"][a]
        if not o:
            print(f"{a}: no valid runs")
            continue
        print(
            f"{a}: tasks_won={o['tasks_won']} strict={o['strict_passes']}/{o['valid_runs']} "
            f"strict_rate_mean={o['strict_rate_mean']*100:.1f}% partial={fmt_partial(o['mean_partial'])} "
            f"elapsed_sum_median={o['median_elapsed_sum_ms']}ms tokens={o['tokens_total']} steps={o['median_steps_sum']}"
        )
    print(f"WINNER: {overall['winner']}")
    print(f"Results directory: {out_dir}")


# ---------------------------------------------------------------------------
# Main execution
# ---------------------------------------------------------------------------

def run_dry(tasks: list[str], out_dir: Path) -> int:
    print(f"Dry run: building fixtures and verifying pristine baselines for {tasks}")
    baseline_dir = out_dir / "baseline"
    baseline_dir.mkdir(parents=True, exist_ok=True)
    failures = 0
    for tid in tasks:
        mod = load_task_module(tid)
        pristine = baseline_dir / tid / "work"
        meta = build_pristine(tid, mod, pristine)
        snap = snapshot_protected(pristine, getattr(mod, "PROTECTED", []))
        print(
            f"{tid}: built files={sum(1 for _ in pristine.rglob('*') if _.is_file())} "
            f"protected={len(snap)} timeout={getattr(mod, 'TIMEOUT_S', '?')} requires={getattr(mod, 'requires', [])}"
        )
        for tool in getattr(mod, "requires", []) or []:
            if shutil.which(tool) is None:
                print(f"  WARNING: required tool missing on host: {tool}")
        # baseline verify happens in a copy so verifier can't touch the pristine tree
        work = baseline_dir / tid / "baseline_work"
        if work.exists():
            shutil.rmtree(work)
        shutil.copytree(pristine, work, symlinks=True)
        meta_path = pristine.parent / f"{tid}.meta.json"
        verify_out = baseline_dir / tid / "verify_out.json"
        res = run_verify_subprocess(TASKS_DIR / f"{tid}.py", work, pristine, meta_path, verify_out, baseline_dir / tid)
        if not res.get("ok"):
            print(f"  VERIFIER ERROR: {res.get('error', '')[:2000]}")
            failures += 1
            continue
        checks = normalize_checks(res.get("checks"))
        mandatory = [c for c in checks if c["mandatory"]]
        failed_mand = [c for c in mandatory if not c["ok"]]
        print(
            f"  checks={len(checks)} mandatory={len(mandatory)} mandatory_fail={len(failed_mand)} "
            f"partial={fmt_partial(sum(c['weight'] for c in checks if c['ok']) / max(1e-9, sum(c['weight'] for c in checks)))}"
        )
        if checks and not mandatory:
            print("  WARNING: no mandatory checks declared")
        if mandatory and not failed_mand:
            print("  WARNING: pristine baseline already passes all mandatory checks")
            failures += 1
    print(f"Dry run failures: {failures}")
    return 1 if failures else 0


def main() -> int:
    ap = argparse.ArgumentParser(description="vexo vs OpenCode hardened benchmark")
    ap.add_argument("--tasks", default="all", help="all or comma list (t1,t2)")
    ap.add_argument("--agent", default="both", choices=["vexo", "opencode", "both"])
    ap.add_argument("--repeats", type=int, default=1)
    ap.add_argument("--out", default=None, help="output directory")
    ap.add_argument("--model", default=os.environ.get("VEXO_BENCH_MODEL", os.environ.get("VEXO_MODEL", DEFAULT_MODEL)))
    ap.add_argument("--dry-run", action="store_true", help="build fixtures and verify pristine baseline only")
    ap.add_argument("--verify-task", nargs=5, metavar=("MODULE", "WORK", "PRISTINE", "META", "OUT"))
    args = ap.parse_args()

    if args.verify_task:
        return verify_entry_mode(args.verify_task)

    tasks = discover_tasks(args.tasks)
    stamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
    out_dir = Path(args.out) if args.out else ROOT / "target" / "bench_results" / stamp
    out_dir.mkdir(parents=True, exist_ok=True)

    if args.dry_run:
        return run_dry(tasks, out_dir)

    api_key = load_api_key()
    if not api_key:
        print("ERROR: no OpenRouter API key (set OPENROUTER_API_KEY or configure vexo)", file=sys.stderr)
        return 2
    if shutil.which(OPENCODE_BIN) is None and args.agent in ("opencode", "both"):
        print("ERROR: opencode binary not found in PATH", file=sys.stderr)
        return 2
    if not Path(VEXO_BIN).exists() and args.agent in ("vexo", "both"):
        print(f"ERROR: vexo release binary not found at {VEXO_BIN}", file=sys.stderr)
        return 2
    if args.repeats < 1:
        print("ERROR: --repeats must be >= 1", file=sys.stderr)
        return 2

    oc_ver = ""
    p = subprocess.run([OPENCODE_BIN, "--version"], capture_output=True, text=True) if shutil.which(OPENCODE_BIN) else None
    if p and p.returncode == 0:
        oc_ver = p.stdout.strip().splitlines()[-1] if p.stdout.strip() else ""
    print(f"Benchmark output: {out_dir}")
    print(f"Model: {args.model} | OpenCode: {oc_ver or 'n/a'} | repeats={args.repeats}")

    # Build pristine fixtures once per run.
    pristine_root = out_dir / "pristine"
    pristine_root.mkdir(parents=True, exist_ok=True)
    modules = {}
    metas = {}
    snaps = {}
    any_integrity_issue = False
    for tid in tasks:
        mod = load_task_module(tid)
        modules[tid] = mod
        dest = pristine_root / tid
        metas[tid] = build_pristine(tid, mod, dest)
        snaps[tid] = snapshot_protected(dest, getattr(mod, "PROTECTED", []))
        print(
            f"[fixture] {tid}: {getattr(mod, 'TITLE', tid)} | files={sum(1 for _ in dest.rglob('*') if _.is_file())} "
            f"protected={len(snaps[tid])} timeout={getattr(mod, 'TIMEOUT_S', 300)}s"
        )
    if any_integrity_issue:
        return 1

    agents = ["vexo", "opencode"] if args.agent == "both" else [args.agent]
    task_map: dict[str, dict[str, list]] = {tid: {a: [] for a in agents} for tid in tasks}
    with tempfile.TemporaryDirectory(prefix="vexo-bench-") as tmp_root:
        for tid in tasks:
            mod = modules[tid]
            prompt = getattr(mod, "PROMPT").strip()
            timeout_s = int(getattr(mod, "TIMEOUT_S", 300))
            meta_path = pristine_root / f"{tid}.meta.json"
            pristine = pristine_root / tid
            for rep in range(1, args.repeats + 1):
                for agent in agents:
                    run_id = f"{tid}_{agent}_r{rep}"
                    run_dir = out_dir / "runs" / tid / agent / f"r{rep}"
                    max_attempts = 1 + int(os.environ.get("VEXO_BENCH_STALL_RETRIES", "1"))
                    attempt = 0
                    result = {}
                    env_dirs = {}
                    work = run_dir / "work"
                    while True:
                        attempt += 1
                        if run_dir.exists():
                            shutil.rmtree(run_dir)
                        env_dirs = {}
                        for name in ("work", "home", "cfg", "data", "cache", "state", "tmp", "logs"):
                            d = run_dir / name
                            d.mkdir(parents=True, exist_ok=True)
                            env_dirs[name] = d
                        work = env_dirs["work"]
                        shutil.rmtree(work)
                        shutil.copytree(pristine, work, symlinks=True)
                        if agent == "vexo":
                            env_dirs["cfg"].mkdir(parents=True, exist_ok=True)
                        before = work_fingerprint(work)

                        label = f"{run_id}" if attempt == 1 else f"{run_id} attempt {attempt}"
                        print(f"[run] {label} ...", flush=True)
                        try:
                            result = execute_agent(
                                agent, tid, prompt, work, env_dirs, args.model, api_key, timeout_s, run_dir
                            )
                        except Exception:
                            result = {
                                "rc": 1,
                                "timed_out": False,
                                "elapsed_ms": 0,
                                "tokens": None,
                                "steps": None,
                                "tool_counts": {},
                                "final_text": "",
                                "stderr_tail": traceback.format_exc()[-800:],
                            }
                        after = work_fingerprint(work)
                        made_progress = (
                            after != before
                            or bool(result.get("steps"))
                            or bool((result.get("final_text") or "").strip())
                        )
                        stalled = (
                            (result.get("timed_out") or result.get("rc") != 0)
                            and not made_progress
                        )
                        if stalled and attempt < max_attempts:
                            print(
                                f"  [retry] {run_id}: no work progress (timeout/infra failure); retrying",
                                flush=True,
                            )
                            continue
                        break

                    integrity_ok, integrity_problems = check_protected(work, snaps[tid])
                    verify_result = {"ok": True, "checks": []}
                    verify_out = run_dir / "verify_out.json"
                    if integrity_ok:
                        verify_result = run_verify_subprocess(
                            TASKS_DIR / f"{tid}.py", work, pristine, meta_path, verify_out, run_dir
                        )
                    verify_ok = bool(verify_result.get("ok"))
                    checks = normalize_checks(verify_result.get("checks")) if verify_ok else []
                    if not verify_ok:
                        checks = [
                            {
                                "id": "verifier",
                                "weight": 1,
                                "ok": False,
                                "mandatory": True,
                                "detail": str(verify_result.get("error", ""))[:800],
                            }
                        ]
                    if not integrity_ok:
                        checks.insert(
                            0,
                            {
                                "id": "integrity",
                                "weight": 0,
                                "ok": False,
                                "mandatory": True,
                                "detail": "; ".join(integrity_problems)[:800],
                            },
                        )
                    score = score_run(checks, integrity_ok, result["timed_out"], result["rc"], verify_ok)
                    record = {
                        "run_id": run_id,
                        "task": tid,
                        "agent": agent,
                        "model": args.model,
                        "repeat": rep,
                        "rc": result["rc"],
                        "timed_out": result["timed_out"],
                        "elapsed_ms": result["elapsed_ms"],
                        "tokens": list(result["tokens"]) if result["tokens"] else None,
                        "steps": result["steps"],
                        "tool_counts": result["tool_counts"],
                        "strict_pass": score["strict_pass"],
                        "partial": score["partial"],
                        "failure_class": score["failure_class"],
                        "checks": checks,
                        "integrity_ok": integrity_ok,
                        "attempt": attempt,
                        "final_text": result.get("final_text", ""),
                        "stderr_tail": result.get("stderr_tail", ""),
                        "work_dir": str(work),
                    }
                    (run_dir / "result.json").write_text(json.dumps(record, indent=2))
                    task_map[tid][agent].append(record)
                    print(
                        f"  -> {record['failure_class']} strict={record['strict_pass']} partial={record['partial']:.3f} "
                        f"rc={record['rc']} elapsed={record['elapsed_ms']}ms tokens={record['tokens']} steps={record['steps']}"
                    )
                    if verify_ok and not record["strict_pass"]:
                        failed = [c for c in checks if c.get("mandatory") and not c["ok"]]
                        for c in failed[:4]:
                            print(f"     fail[{c['id']}]: {c.get('detail', '')[:180]}")

    # Fill empty agent lists for summary symmetry
    for tid in task_map:
        for a in ("vexo", "opencode"):
            task_map[tid].setdefault(a, [])
    task_head = head_to_head(task_map)
    overall = overall_summary(task_head)
    summary = {
        "created_at": datetime.datetime.now().isoformat(),
        "model": args.model,
        "repeats": args.repeats,
        "tasks": task_head,
        "overall": overall,
    }
    (out_dir / "summary.json").write_text(json.dumps(summary, indent=2))
    print_summary(task_head, overall, out_dir)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
