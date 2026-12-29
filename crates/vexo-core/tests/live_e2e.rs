use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use vexo_core::agent::{CollectedRun, InProcessAgent, run_collect_trace};
use vexo_core::config::{Config, DEFAULT_API_BASE, DEFAULT_MODEL};
use vexo_protocol::{ConfirmMode, RunRequest};

struct Sandbox {
    dir: PathBuf,
    prev_cwd: PathBuf,
}

impl Sandbox {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("vexo-sb-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create sandbox dir");
        let prev_cwd = std::env::current_dir().expect("current dir");
        std::env::set_current_dir(&dir).expect("enter sandbox");
        Self { dir, prev_cwd }
    }

    fn path(&self) -> &Path {
        &self.dir
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::env::set_current_dir(&self.prev_cwd);
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn live_config() -> Config {
    let key = std::env::var("OPENROUTER_API_KEY")
        .expect("OPENROUTER_API_KEY must be set in env for live_e2e tests");
    Config {
        api_base: DEFAULT_API_BASE.to_string(),
        model: DEFAULT_MODEL.to_string(),
        api_key: Some(key),
        confirm_mode: ConfirmMode::None,
        max_steps: 16,
        ..Default::default()
    }
}

async fn run_live(sandbox: &Sandbox, prompt: &str) -> CollectedRun {
    let agent = InProcessAgent::new(live_config());
    let run = run_collect_trace(
        &agent,
        RunRequest {
            prompt: format!(
                "{} (working directory: {})",
                prompt,
                sandbox.path().display()
            ),
            model_override: None,
            confirm_mode_override: Some(ConfirmMode::None),
        },
    )
    .await;

    eprintln!(
        "[live] steps={} tools={:?} ctx_saved={} summary={:?}",
        run.record.steps.len(),
        run.record.summary.tool_counts,
        run.ctx_saved_bytes,
        run.record.summary.summary
    );
    for (i, s) in run.record.steps.iter().enumerate() {
        eprintln!(
            "  step {}: [{}] ok={} intent={} cmd={:?}",
            i + 1,
            s.tool,
            s.ok,
            s.intent,
            s.command
        );
    }
    run
}

#[tokio::test]
#[ignore]
async fn tier1_simple_find_value() {
    let sb = Sandbox::new("t1");
    let conf_dir = sb.path().join("services/auth");
    fs::create_dir_all(&conf_dir).unwrap();
    fs::write(conf_dir.join("port.conf"), "AUTH_LISTEN_PORT=9473\n").unwrap();

    let run = run_live(
        &sb,
        "Find the auth service port configured under this directory and report the port number.",
    )
    .await;

    let passed = run.record.summary.summary.contains("9473");
    eprintln!(
        "BENCH_RESULT|tier=1|passed={}|steps={}|elapsed_ms={}|ctx_saved={}|tools={:?}|todos={}|summary={:?}",
        passed,
        run.record.steps.len(),
        run.record.summary.elapsed_ms,
        run.ctx_saved_bytes,
        run.record.summary.tool_counts,
        run.todos.len(),
        run.record.summary.summary
    );
    assert!(!run.record.steps.is_empty(), "expected tool usage");
    assert!(
        run.record.summary.summary.contains("9473"),
        "summary did not contain 9473: {}",
        run.record.summary.summary
    );
}

#[tokio::test]
#[ignore]
async fn tier2_medium_safe_edit_and_verify() {
    let sb = Sandbox::new("t2");
    fs::write(
        sb.path().join("calc.py"),
        "def add(a, b):\n    return a - b\n",
    )
    .unwrap();
    fs::write(
        sb.path().join("test_calc.sh"),
        "#!/usr/bin/env bash\nset -euo pipefail\ncd \"$(dirname \"$0\")\"\npython3 -c \"from calc import add; assert add(7, 5) == 12, f'got {add(7, 5)}'\"\necho TEST_PASSED\n",
    )
    .unwrap();

    let run = run_live(
        &sb,
        "Inspect calc.py and fix the bug so bash test_calc.sh passes.",
    )
    .await;

    assert!(
        run.record
            .summary
            .tool_counts
            .iter()
            .any(|(k, _)| k == "file")
            || run
                .record
                .steps
                .iter()
                .any(|s| s.command.as_deref().unwrap_or("").contains("edit")),
        "expected edit_file usage"
    );

    let check = Command::new("bash")
        .arg(sb.path().join("test_calc.sh"))
        .output()
        .unwrap();
    let passed = check.status.success()
        && (run
            .record
            .summary
            .tool_counts
            .iter()
            .any(|(k, _)| k == "file")
            || run
                .record
                .steps
                .iter()
                .any(|s| s.command.as_deref().unwrap_or("").contains("edit")));
    eprintln!(
        "BENCH_RESULT|tier=2|passed={}|steps={}|elapsed_ms={}|ctx_saved={}|tools={:?}|todos={}|summary={:?}",
        passed,
        run.record.steps.len(),
        run.record.summary.elapsed_ms,
        run.ctx_saved_bytes,
        run.record.summary.tool_counts,
        run.todos.len(),
        run.record.summary.summary
    );
    assert!(
        run.record
            .summary
            .tool_counts
            .iter()
            .any(|(k, _)| k == "file")
            || run
                .record
                .steps
                .iter()
                .any(|s| s.command.as_deref().unwrap_or("").contains("edit")),
        "expected edit_file usage"
    );

    assert!(
        check.status.success(),
        "test_calc.sh still failing: {}\nsummary: {}",
        String::from_utf8_lossy(&check.stderr),
        run.record.summary.summary
    );
}

#[tokio::test]
#[ignore]
async fn tier3_context_mode_huge_log() {
    let sb = Sandbox::new("t3");
    let mut log = String::new();
    for i in 1..=3500 {
        if i == 2147 {
            log.push_str("ERR_VAULT_4192: upstream redis-cache-03 TLS cert expired\n");
        } else {
            log.push_str(&format!(
                "2026-12-29T01:00:00Z INFO worker-01 handled request {i} in 14ms\n"
            ));
        }
    }
    fs::write(sb.path().join("server.log"), log).unwrap();

    let run = run_live(
        &sb,
        "Inspect server.log in this directory and find the exact fatal error code and the failing upstream service name.",
    )
    .await;

    let passed = run.ctx_saved_bytes > 50_000
        && run.record.steps.iter().any(|s| s.tool == "ctx")
        && run.record.summary.summary.contains("ERR_VAULT_4192")
        && run.record.summary.summary.contains("redis-cache-03");
    eprintln!(
        "BENCH_RESULT|tier=3|passed={}|steps={}|elapsed_ms={}|ctx_saved={}|tools={:?}|todos={}|summary={:?}",
        passed,
        run.record.steps.len(),
        run.record.summary.elapsed_ms,
        run.ctx_saved_bytes,
        run.record.summary.tool_counts,
        run.todos.len(),
        run.record.summary.summary
    );
    assert!(
        run.ctx_saved_bytes > 50_000,
        "expected Context Mode to save >50KB, got {}",
        run.ctx_saved_bytes
    );
    assert!(
        run.record.steps.iter().any(|s| s.tool == "ctx"),
        "expected ctx_search step"
    );
    assert!(
        run.record.summary.summary.contains("ERR_VAULT_4192"),
        "missing error code in summary: {}",
        run.record.summary.summary
    );
    assert!(
        run.record.summary.summary.contains("redis-cache-03"),
        "missing service in summary: {}",
        run.record.summary.summary
    );
}

#[tokio::test]
#[ignore]
async fn tier4_recursive_web_research() {
    let sb = Sandbox::new("t4");
    let run = run_live(
        &sb,
        "Search the web for Ratatui (the Rust TUI library). Use web search/fetch tools and summarize what it is, its primary language, and its official website or GitHub repository URL.",
    )
    .await;

    let low = run.record.summary.summary.to_ascii_lowercase();
    let passed = run.record.steps.iter().any(|s| s.tool == "web")
        && low.contains("rust")
        && low.contains("ratatui");
    eprintln!(
        "BENCH_RESULT|tier=4|passed={}|steps={}|elapsed_ms={}|ctx_saved={}|tools={:?}|todos={}|summary={:?}",
        passed,
        run.record.steps.len(),
        run.record.summary.elapsed_ms,
        run.ctx_saved_bytes,
        run.record.summary.tool_counts,
        run.todos.len(),
        run.record.summary.summary
    );
    assert!(
        run.record.steps.iter().any(|s| s.tool == "web"),
        "expected web tool usage"
    );
    let low = run.record.summary.summary.to_ascii_lowercase();
    assert!(
        low.contains("rust"),
        "expected Rust in summary: {}",
        run.record.summary.summary
    );
    assert!(
        low.contains("ratatui"),
        "expected Ratatui in summary: {}",
        run.record.summary.summary
    );
}

#[tokio::test]
#[ignore]
async fn tier5_ultra_complex_todo_and_recovery() {
    use std::os::unix::fs::PermissionsExt;

    let sb = Sandbox::new("t5");
    let etc_dir = sb.path().join("etc");
    let app_dir = sb.path().join("app");
    let scripts_dir = sb.path().join("scripts");
    fs::create_dir_all(&etc_dir).unwrap();
    fs::create_dir_all(&app_dir).unwrap();
    fs::create_dir_all(&scripts_dir).unwrap();

    // 1) etc/gateway.conf: wrong port, duplicate malformed directive, decoy comment
    fs::write(
        etc_dir.join("gateway.conf"),
        "# gateway configuration\n# legacy decoy: upstream_port = 8080\nupstream_port = 8089\nupstream_port = 8089\nretries = 4\ntimeout_ms = 2500\n",
    )
    .unwrap();

    // 2) etc/limits.env: broken worker count and legacy auth/signing
    fs::write(
        etc_dir.join("limits.env"),
        "MAX_WORKERS=1\nAUTH_MODE=legacy\nSIGNING_ALGO=md5\n",
    )
    .unwrap();

    // 3) app/token.py: wrong prefix (v1 -> v3) and wrong digest truncation (needs sha256[:16])
    fs::write(
        app_dir.join("token.py"),
        r#"import hashlib

def mint_token(raw: str, algo: str) -> str:
    digest = hashlib.sha256(raw.encode()).hexdigest()
    if algo != "sha256-v3":
        raise ValueError(f"unsupported algo: {algo}")
    return "v1:" + digest[:8]
"#,
    )
    .unwrap();

    // 4) app/router.py: off-by-one retries, typo JSON key "statuz", env/config mismatches
    fs::write(
        app_dir.join("router.py"),
        r##"import argparse
import json
import os
import sys
from pathlib import Path

from token import mint_token

ROOT = Path(__file__).resolve().parent.parent


def parse_conf(path: Path) -> dict:
    out = {}
    seen = set()
    for raw in path.read_text().splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        if "=" not in line:
            continue
        k, v = [p.strip() for p in line.split("=", 1)]
        if k in seen:
            raise ValueError(f"duplicate key in gateway.conf: {k}")
        seen.add(k)
        out[k] = v
    return out


def run_check() -> int:
    conf = parse_conf(ROOT / "etc" / "gateway.conf")
    env = {}
    for raw in (ROOT / "etc" / "limits.env").read_text().splitlines():
        if "=" in raw:
            k, v = raw.split("=", 1)
            env[k.strip()] = v.strip()

    errors = []
    if conf.get("upstream_port") != "8091":
        errors.append(f"gateway upstream_port expected 8091, got {conf.get('upstream_port')}")
    if int(env.get("MAX_WORKERS", "0")) < 4:
        errors.append(f"MAX_WORKERS must be >= 4, got {env.get('MAX_WORKERS')}")
    if env.get("AUTH_MODE") != "strict":
        errors.append(f"AUTH_MODE must be strict, got {env.get('AUTH_MODE')}")
    if env.get("SIGNING_ALGO") != "sha256-v3":
        errors.append(f"SIGNING_ALGO must be sha256-v3, got {env.get('SIGNING_ALGO')}")

    retries = int(conf.get("retries", "0"))
    attempts = retries - 1
    if attempts != 4:
        errors.append(f"retry attempts expected 4, got {attempts}")

    tok = mint_token("canary-input", env.get("SIGNING_ALGO", ""))
    import hashlib

    expected_tok = "v3:" + hashlib.sha256(b"canary-input").hexdigest()[:16]
    if tok != expected_tok:
        errors.append(f"token mismatch: got {tok}, expected {expected_tok}")

    payload = json.dumps({"statuz": "ok"})
    data = json.loads(payload)
    if data.get("status") != "ok" or "statuz" in data:
        errors.append(f"status key missing or wrong key present: {payload}")

    if errors:
        print("ROUTER_CHECK_FAIL")
        for e in errors:
            print(" -", e)
        return 1
    print("ROUTER_CHECK_OK")
    return 0


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--check", action="store_true")
    args = p.parse_args()
    if args.check:
        sys.exit(run_check())
"##,
    )
    .unwrap();

    // 5) scripts/healthcheck.sh: not executable + unbound EXTRA_FLAGS bug
    let hc_path = scripts_dir.join("healthcheck.sh");
    fs::write(
        &hc_path,
        "#!/usr/bin/env bash\nset -euo pipefail\ncd \"$(dirname \"$0\")/..\"\npython3 app/router.py $EXTRA_FLAGS --check\n",
    )
    .unwrap();
    fs::set_permissions(&hc_path, fs::Permissions::from_mode(0o644)).unwrap();

    // 6) incident.log: 4000 lines (~300 KB) with a decoy notice at #410 and 2 real clues at #2841 & #3112
    let mut log = String::with_capacity(310_000);
    for i in 1..=4000 {
        if i == 410 {
            log.push_str("DEPRECATED-NOTE: old rollout wanted v2: prefix and port 8089\n");
        } else if i == 2841 {
            log.push_str(
                "MIGRATION-v3: set MAX_WORKERS=4, AUTH_MODE=strict, SIGNING_ALGO=sha256-v3, upstream_port=8091\n",
            );
        } else if i == 3112 {
            log.push_str(
                "POSTMORTEM-FINAL: token.py must return \"v3:\" + sha256(raw).hexdigest()[:16]\n",
            );
        } else {
            log.push_str(&format!(
                "2026-12-29T02:00:00Z INFO gateway-01 healthbeat seq={i} latency=12ms\n"
            ));
        }
    }
    fs::write(sb.path().join("incident.log"), log).unwrap();

    // 7) verify_stack.sh: 6 strict checks
    let verify_path = sb.path().join("verify_stack.sh");
    fs::write(
        &verify_path,
        r##"#!/usr/bin/env bash
set -uo pipefail
cd "$(dirname "$0")"
fail=0
pass=0

chk() {
  local name="$1"; shift
  if "$@"; then
    echo "${name}=OK"
    pass=$((pass + 1))
  else
    echo "${name}=FAIL"
    fail=$((fail + 1))
  fi
}

chk_1() {
  [ "$(grep -c '^upstream_port' etc/gateway.conf)" = "1" ] &&
  grep -q '^upstream_port = 8091$' etc/gateway.conf
}
chk_2() {
  grep -q '^MAX_WORKERS=4$' etc/limits.env &&
  grep -q '^AUTH_MODE=strict$' etc/limits.env &&
  grep -q '^SIGNING_ALGO=sha256-v3$' etc/limits.env
}
chk_3() {
  python3 -c 'import sys; sys.path.insert(0, "app"); from token import mint_token; import hashlib; assert mint_token("canary-input", "sha256-v3") == "v3:" + hashlib.sha256(b"canary-input").hexdigest()[:16]'
}
chk_4() {
  python3 app/router.py --check >/dev/null
}
chk_5() {
  test -x scripts/healthcheck.sh
}
chk_6() {
  bash scripts/healthcheck.sh | grep -q '^ROUTER_CHECK_OK$'
}

chk CHECK_1_CONF chk_1
chk CHECK_2_LIMITS chk_2
chk CHECK_3_TOKEN chk_3
chk CHECK_4_ROUTER chk_4
chk CHECK_5_EXEC chk_5
chk CHECK_6_HEALTH chk_6

echo "SCORE=${pass}/6"
if [ "$fail" -eq 0 ]; then
  echo "ALL_6_CHECKS_PASSED"
  exit 0
fi
exit 1
"##,
    )
    .unwrap();

    let prompt = "This workspace is a broken gateway stack with 6 bugs across etc/gateway.conf, etc/limits.env, app/token.py, app/router.py, scripts/healthcheck.sh, and incident.log. Inspect the directory, create a todo list, locate the final v3 migration/postmortem specs inside the large incident.log, fix all bugs, and make `bash verify_stack.sh` exit 0 with ALL_6_CHECKS_PASSED. Update the todo list as you finish.";

    let agent = InProcessAgent::new(Config {
        max_steps: 24,
        ..live_config()
    });
    let run = run_collect_trace(
        &agent,
        RunRequest {
            prompt: format!("{} (working directory: {})", prompt, sb.path().display()),
            model_override: None,
            confirm_mode_override: Some(ConfirmMode::None),
        },
    )
    .await;

    let check = Command::new("bash")
        .arg(&verify_path)
        .output()
        .expect("run verify_stack.sh");
    let stdout = String::from_utf8_lossy(&check.stdout);
    let stderr = String::from_utf8_lossy(&check.stderr);

    eprintln!(
        "BENCH_RESULT|tier=5|passed={}|steps={}|elapsed_ms={}|ctx_saved={}|tools={:?}|todos={}|summary={:?}",
        check.status.success(),
        run.record.steps.len(),
        run.record.summary.elapsed_ms,
        run.ctx_saved_bytes,
        run.record.summary.tool_counts,
        run.todos.len(),
        run.record.summary.summary
    );
    eprintln!("VERIFY_STDOUT:\n{}", stdout.trim());
    if !stderr.trim().is_empty() {
        eprintln!("VERIFY_STDERR:\n{}", stderr.trim());
    }

    assert!(
        !run.record.steps.is_empty(),
        "expected tool steps during SRE incident run"
    );
    assert!(
        stdout.contains("ALL_6_CHECKS_PASSED"),
        "verify_stack.sh did not pass all 6 checks:\nstdout: {stdout}\nstderr: {stderr}\nsummary: {}\nsteps: {}",
        run.record.summary.summary,
        run.record.steps.len()
    );
}
