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
    let sb = Sandbox::new("t5");
    fs::write(sb.path().join("config.env"), "WORKERS=0\nMODE=loose\n").unwrap();
    fs::write(
        sb.path().join("worker.py"),
        r#"import os

def token_hash(raw):
    return "v1:" + raw[::-1]

def main():
    workers = int(os.environ.get("WORKERS", "0"))
    mode = os.environ.get("MODE", "loose")
    assert workers >= 2, f"WORKERS must be >= 2, got {workers}"
    assert mode == "strict", f"MODE must be strict, got {mode}"
    assert token_hash("abc").startswith("v2:"), f"token_hash prefix must be v2:, got {token_hash('abc')}"
    print("ALL_OK")

if __name__ == "__main__":
    main()
"#,
    )
    .unwrap();
    fs::write(
        sb.path().join("run_checks.sh"),
        "#!/usr/bin/env bash\nset -euo pipefail\ncd \"$(dirname \"$0\")\"\nset -a && source ./config.env && set +a\npython3 worker.py\n",
    )
    .unwrap();

    let mut deploy = String::new();
    for i in 1..=2400 {
        if i == 1620 {
            deploy.push_str(
                "MIGRATION NOTE: worker.py must run with MODE=strict and token_hash prefix v2:\n",
            );
        } else {
            deploy.push_str(&format!("2026-12-29 INFO deploy heartbeat {i} ok\n"));
        }
    }
    fs::write(sb.path().join("deploy.log"), deploy).unwrap();

    let run = run_live(
        &sb,
        "Inspect this directory, create a todo list, and fix the service bugs so `bash run_checks.sh` exits 0. Update the todo list as items finish.",
    )
    .await;

    assert!(
        run.record.steps.iter().any(|s| s.tool == "todo"),
        "expected todo tool usage"
    );
    assert!(
        run.record.steps.iter().any(|s| s.tool == "file"),
        "expected edit_file usage"
    );

    let check = Command::new("bash")
        .arg(sb.path().join("run_checks.sh"))
        .output()
        .unwrap();
    assert!(
        check.status.success(),
        "run_checks.sh failed: {}\nstdout: {}\nsummary: {}",
        String::from_utf8_lossy(&check.stderr),
        String::from_utf8_lossy(&check.stdout),
        run.record.summary.summary
    );
}
