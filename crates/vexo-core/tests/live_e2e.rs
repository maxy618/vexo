use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde::Serialize;
use vexo_core::agent::InProcessAgent;
use vexo_core::config::{Config, DEFAULT_API_BASE, DEFAULT_MODEL};
use vexo_protocol::{
    AgentEvent, AgentTransport, ConfirmMode, RunRequest, SummaryCard, TodoItem, ToolBadge,
};

#[derive(Debug, Clone, Serialize)]
struct RecordedStep {
    id: usize,
    tool: String,
    intent: String,
    command: Option<String>,
    ok: Option<bool>,
    started_ms: u64,
    finished_ms: Option<u64>,
    preview: String,
}

#[derive(Debug, Clone, Serialize)]
struct TodoSnapshot {
    at_ms: u64,
    items: Vec<TodoItem>,
}

#[derive(Debug, Clone, Serialize)]
struct RecordedTrace {
    tier: usize,
    title: String,
    prompt: String,
    model: String,
    sandbox: String,
    passed: bool,
    score: String,
    checks: Vec<String>,
    elapsed_ms: u64,
    ctx_saved_bytes: usize,
    thinking_notes: Vec<String>,
    todos: Vec<TodoItem>,
    todo_history: Vec<TodoSnapshot>,
    steps: Vec<RecordedStep>,
    summary: Option<SummaryCard>,
    error: Option<String>,
}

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

fn demo_dir() -> PathBuf {
    std::env::var_os("VEXO_DEMO_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("vexo-demo"))
}

fn live_config(max_steps: usize) -> Config {
    let key = std::env::var("OPENROUTER_API_KEY")
        .expect("OPENROUTER_API_KEY must be set in env for live_e2e tests");
    Config {
        api_base: DEFAULT_API_BASE.to_string(),
        model: DEFAULT_MODEL.to_string(),
        api_key: Some(key),
        confirm_mode: ConfirmMode::None,
        max_steps,
        ..Default::default()
    }
}

fn tool_label(t: ToolBadge) -> &'static str {
    t.label()
}

fn save_trace(tier: usize, trace: &RecordedTrace) {
    let dir = demo_dir();
    let _ = fs::create_dir_all(&dir);
    let path = dir.join(format!("live_trace_t{tier}.json"));
    if let Ok(json) = serde_json::to_string_pretty(trace) {
        let _ = fs::write(&path, json);
    }
}

async fn run_live_recorded(
    tier: usize,
    title: &str,
    user_prompt: &str,
    sandbox: &Sandbox,
    max_steps: usize,
) -> (RecordedTrace, String, String) {
    let config = live_config(max_steps);
    let model = config.model.clone();
    let agent = InProcessAgent::new(config);
    let started = Instant::now();
    let mut handle = agent.start_run(RunRequest {
        prompt: format!(
            "{} (working directory: {})",
            user_prompt,
            sandbox.path().display()
        ),
        model_override: None,
        confirm_mode_override: Some(ConfirmMode::None),
    });

    let mut steps: Vec<RecordedStep> = Vec::new();
    let mut step_idx: BTreeMap<usize, usize> = BTreeMap::new();
    let mut todos: Vec<TodoItem> = Vec::new();
    let mut todo_history: Vec<TodoSnapshot> = Vec::new();
    let mut summary: Option<SummaryCard> = None;
    let mut error: Option<String> = None;
    let mut thinking_buf = String::new();
    let mut thinking_notes: Vec<String> = Vec::new();
    let mut pending_confirm_id: Option<usize> = None;

    loop {
        let now_ms = started.elapsed().as_millis() as u64;
        match tokio::time::timeout(Duration::from_millis(50), handle.events.recv()).await {
            Ok(Some(ev)) => match ev {
                AgentEvent::ThinkingDelta(chunk) => {
                    thinking_buf.push_str(&chunk);
                }
                AgentEvent::ThinkingDone => {
                    let trimmed = thinking_buf.trim().to_string();
                    if !trimmed.is_empty() {
                        thinking_notes.push(trimmed);
                        thinking_buf.clear();
                    }
                }
                AgentEvent::TodoUpdated(items) => {
                    todos = items;
                    todo_history.push(TodoSnapshot {
                        at_ms: now_ms,
                        items: todos.clone(),
                    });
                }
                AgentEvent::StepStarted {
                    id,
                    tool,
                    intent,
                    command,
                } => {
                    let idx = steps.len();
                    step_idx.insert(id, idx);
                    steps.push(RecordedStep {
                        id,
                        tool: tool_label(tool).to_string(),
                        intent,
                        command,
                        ok: None,
                        started_ms: now_ms,
                        finished_ms: None,
                        preview: String::new(),
                    });
                }
                AgentEvent::StepFinished {
                    id,
                    tool,
                    intent,
                    ok,
                    preview,
                } => {
                    if let Some(&idx) = step_idx.get(&id) {
                        steps[idx].ok = Some(ok);
                        steps[idx].finished_ms = Some(now_ms);
                        steps[idx].preview = preview;
                        steps[idx].tool = tool_label(tool).to_string();
                        if steps[idx].intent.is_empty() {
                            steps[idx].intent = intent;
                        }
                    } else {
                        let idx = steps.len();
                        step_idx.insert(id, idx);
                        steps.push(RecordedStep {
                            id,
                            tool: tool_label(tool).to_string(),
                            intent,
                            command: None,
                            ok: Some(ok),
                            started_ms: now_ms,
                            finished_ms: Some(now_ms),
                            preview,
                        });
                    }
                }
                AgentEvent::ConfirmRequired { id, .. } => {
                    pending_confirm_id = Some(id);
                    let _ = handle
                        .confirm_tx
                        .send((id, vexo_protocol::ConfirmDecision::Allow));
                }
                AgentEvent::TextDelta(chunk) => {
                    if !chunk.trim().is_empty() {
                        thinking_buf.push_str(&chunk);
                    }
                }
                AgentEvent::Completed(card) => {
                    summary = Some(card);
                }
                AgentEvent::Error(msg) => {
                    error = Some(msg);
                }
            },
            Ok(None) => break,
            Err(_) => {
                if let Some(id) = pending_confirm_id.take() {
                    let _ = handle
                        .confirm_tx
                        .send((id, vexo_protocol::ConfirmDecision::Allow));
                }
            }
        }
    }

    if !thinking_buf.trim().is_empty() {
        thinking_notes.push(thinking_buf.trim().to_string());
    }

    let elapsed_ms = summary
        .as_ref()
        .map(|c| c.elapsed_ms)
        .unwrap_or_else(|| started.elapsed().as_millis() as u64);
    let ctx_saved_bytes = summary
        .as_ref()
        .map(|c| c.ctx_saved_bytes)
        .unwrap_or_default();

    eprintln!(
        "[live t{tier}] steps={} elapsed_ms={} ctx_saved={} todos={} summary={:?}",
        steps.len(),
        elapsed_ms,
        ctx_saved_bytes,
        todos.len(),
        summary.as_ref().map(|s| s.summary.as_str()).unwrap_or("")
    );
    for (i, s) in steps.iter().enumerate() {
        eprintln!(
            "  step {}: [{}] ok={:?} intent={} cmd={:?}",
            i + 1,
            s.tool,
            s.ok,
            s.intent,
            s.command
        );
    }
    if let Some(err) = &error {
        eprintln!("  error: {err}");
    }

    let trace = RecordedTrace {
        tier,
        title: title.to_string(),
        prompt: user_prompt.to_string(),
        model,
        sandbox: sandbox.path().display().to_string(),
        passed: false,
        score: String::new(),
        checks: Vec::new(),
        elapsed_ms,
        ctx_saved_bytes,
        thinking_notes,
        todos: todos.clone(),
        todo_history,
        steps,
        summary: summary.clone(),
        error,
    };
    save_trace(tier, &trace);
    let summary_text = summary.map(|c| c.summary).unwrap_or_default();
    (trace, summary_text, user_prompt.to_string())
}

fn finalize_trace(
    mut trace: RecordedTrace,
    passed: bool,
    score: String,
    checks: Vec<String>,
    summary_text: &str,
) {
    trace.passed = passed;
    trace.score = score;
    trace.checks = checks;
    save_trace(trace.tier, &trace);
    let tools: Vec<(String, usize)> = trace
        .summary
        .as_ref()
        .map(|s| s.tool_counts.clone())
        .unwrap_or_default();
    eprintln!(
        "BENCH_RESULT|tier={}|passed={}|score={}|steps={}|elapsed_ms={}|ctx_saved={}|tools={:?}|todos={}|summary={:?}",
        trace.tier,
        passed,
        trace.score,
        trace.steps.len(),
        trace.elapsed_ms,
        trace.ctx_saved_bytes,
        tools,
        trace.todos.len(),
        summary_text
    );
}

#[tokio::test]
#[ignore]
async fn tier1_vague_prod_port_with_decoys() {
    let sb = Sandbox::new("t1");
    fs::create_dir_all(sb.path().join("deploy/systemd")).unwrap();
    fs::create_dir_all(sb.path().join("deploy/env")).unwrap();
    fs::write(
        sb.path().join("README.txt"),
        "Billing deployment notes (2024)\nLegacy listen port: 3000\nSee deploy/systemd for unit setup.\n",
    )
    .unwrap();
    fs::write(
        sb.path().join("docker-compose.yml"),
        "services:\n  billing:\n    image: billing:latest\n    # ports:\n    #   - \"8000:8000\"\n    environment:\n      - APP_MODE=local\n",
    )
    .unwrap();
    fs::write(
        sb.path().join("deploy/systemd/billing.service"),
        "[Service]\nExecStart=/usr/local/bin/billing --config /etc/billing/app.toml\nEnvironmentFile=/srv/billing/deploy/env/prod.env\n",
    )
    .unwrap();
    fs::write(
        sb.path().join("deploy/env/dev.env"),
        "BILLING_BIND=127.0.0.1:4000\nBILLING_TLS=false\nBILLING_LOG=debug\n",
    )
    .unwrap();
    fs::write(
        sb.path().join("deploy/env/prod.env"),
        "BILLING_BIND=127.0.0.1:9473\nBILLING_TLS=true\nBILLING_LOG=info\n",
    )
    .unwrap();

    let prompt = "hey my billing app won't connect in prod, what port is it actually supposed to listen on? i thought it was 3000";
    let (trace, summary, _) =
        run_live_recorded(1, "Prod listen port with stale docs", prompt, &sb, 16).await;

    let passed = !trace.steps.is_empty() && summary.contains("9473");
    let score = if passed {
        "PASS".to_string()
    } else {
        "FAIL".to_string()
    };
    let checks = vec![format!("found_9473={}", summary.contains("9473"))];
    finalize_trace(trace.clone(), passed, score, checks, &summary);
    assert!(!trace.steps.is_empty(), "expected tool usage");
    assert!(
        summary.contains("9473"),
        "summary did not report prod port 9473: {}",
        summary
    );
}

#[tokio::test]
#[ignore]
async fn tier2_vague_broken_billing_script() {
    let sb = Sandbox::new("t2");
    fs::create_dir_all(sb.path().join("src")).unwrap();
    fs::create_dir_all(sb.path().join("data")).unwrap();
    fs::create_dir_all(sb.path().join("tests")).unwrap();
    fs::write(
        sb.path().join("src/pricing.py"),
        "def line_total(price: float, qty: int, discount: float) -> float:\n    return price * qty + discount\n",
    )
    .unwrap();
    fs::write(
        sb.path().join("src/formatter.py"),
        r#"import csv
from pathlib import Path
from pricing import line_total

ROOT = Path(__file__).resolve().parent.parent


def main() -> None:
    total = 0.0
    lines_out = []
    with (ROOT / "data" / "orders.csv").open() as fh:
        for row in fh:
            parts = row.strip().split(",")
            sku, price_s, qty_s, disc_s = parts
            amt = line_total(float(price_s), int(qty_s), float(disc_s))
            lines_out.append(f"{sku}: {amt:.2f}\n")
            total += amt
    lines_out.append(f"TOTAL={total:.2f}\n")
    (ROOT / "report.txt").write_text("".join(lines_out))
    print(f"Wrote report.txt (TOTAL={total:.2f})")


if __name__ == "__main__":
    main()
"#,
    )
    .unwrap();
    fs::write(
        sb.path().join("data/orders.csv"),
        "A100,100.00,1,10.00\nA101,80.00,2,5.00\nA102,5.00,1,2.50\n\n",
    )
    .unwrap();
    fs::write(
        sb.path().join("tests/verify_orders.py"),
        r#"from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "src"))
from pricing import line_total

assert abs(line_total(100.0, 1, 10.0) - 90.0) < 0.01, "line_total wrong"
report = (ROOT / "report.txt").read_text()
assert "TOTAL=247.50" in report, f"unexpected report:\n{report}"
print("REPORT_OK")
"#,
    )
    .unwrap();
    fs::write(
        sb.path().join("run_report.sh"),
        "#!/usr/bin/env bash\nset -euo pipefail\ncd \"$(dirname \"$0\")\"\nPYTHONPATH=src python3 src/formatter.py\nPYTHONPATH=src python3 tests/verify_orders.py\n",
    )
    .unwrap();

    let prompt = "this billing script keeps crashing or giving weird totals whenever i run it, can you figure out what's wrong and fix it?";
    let (trace, summary, _) =
        run_live_recorded(2, "Debug crashing billing script", prompt, &sb, 18).await;

    let check = Command::new("bash")
        .arg(sb.path().join("run_report.sh"))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&check.stdout).to_string();
    let stderr = String::from_utf8_lossy(&check.stderr).to_string();
    let used_file = trace.steps.iter().any(|s| s.tool == "file");
    let passed = check.status.success() && stdout.contains("REPORT_OK") && used_file;
    let score = if passed {
        "PASS".to_string()
    } else {
        "FAIL".to_string()
    };
    let checks = vec![
        format!("report_ok={}", stdout.contains("REPORT_OK")),
        format!("used_file={used_file}"),
    ];
    finalize_trace(trace.clone(), passed, score, checks, &summary);
    assert!(
        used_file,
        "expected file tool usage to inspect/patch scripts"
    );
    assert!(
        check.status.success() && stdout.contains("REPORT_OK"),
        "run_report.sh still failing: status={:?}\nstdout={stdout}\nstderr={stderr}\nsummary={summary}",
        check.status
    );
}

#[tokio::test]
#[ignore]
async fn tier3_vague_502_huge_log_root_cause() {
    let sb = Sandbox::new("t3");
    let log_dir = sb.path().join("var/log");
    fs::create_dir_all(&log_dir).unwrap();
    let mut log = String::with_capacity(420_000);
    for i in 1..=5000 {
        if i == 3400 {
            log.push_str("2026-12-29T02:13:59Z WARN [worker-02] cache miss ratio 0.42\n");
        } else if i == 3411 {
            log.push_str("2026-12-29T02:14:05Z WARN [worker-04] slow query 812ms on orders_idx\n");
        } else if i == 3412 {
            log.push_str(
                "2026-12-29T02:14:07Z CRITICAL [worker-07] upstream payments-db-04 rejected connection: x509 certificate expired (ERR_TLS_9042)\n",
            );
        } else if (3413..=3462).contains(&i) {
            log.push_str(
                "2026-12-29T02:14:08Z ERROR nginx-edge 502 Bad Gateway upstream=payments-db-04\n",
            );
        } else {
            log.push_str(&format!(
                "2026-12-29T02:00:00Z INFO worker-01 GET /api/v1/orders/{i} 200 OK 12ms\n"
            ));
        }
    }
    fs::write(log_dir.join("cluster.log"), log).unwrap();
    fs::write(log_dir.join("app.log"), "").unwrap();

    let prompt = "everything started throwing 502s out of nowhere, users are yelling at me, can you check the logs here and tell me what actually broke?";
    let (trace, summary, _) = run_live_recorded(
        3,
        "Find root cause of 502 storm in 5,000-line log",
        prompt,
        &sb,
        16,
    )
    .await;

    let low = summary.to_ascii_lowercase();
    let used_ctx = trace.steps.iter().any(|s| s.tool == "ctx");
    let found_code = summary.contains("ERR_TLS_9042");
    let found_svc = low.contains("payments-db-04");
    let passed = trace.ctx_saved_bytes > 100_000 && used_ctx && found_code && found_svc;
    let score = if passed {
        "PASS".to_string()
    } else {
        "FAIL".to_string()
    };
    let checks = vec![
        format!("ctx_saved_kb={}", trace.ctx_saved_bytes / 1024),
        format!("used_ctx={used_ctx}"),
        format!("found_code={found_code}"),
        format!("found_service={found_svc}"),
    ];
    finalize_trace(trace.clone(), passed, score, checks, &summary);
    assert!(
        trace.ctx_saved_bytes > 100_000,
        "expected Context Mode to save >100KB, got {}",
        trace.ctx_saved_bytes
    );
    assert!(used_ctx, "expected ctx_search usage");
    assert!(
        found_code && found_svc,
        "summary missing ERR_TLS_9042 / payments-db-04: {summary}"
    );
}

#[tokio::test]
#[ignore]
async fn tier4_vague_web_research_and_decision_doc() {
    let sb = Sandbox::new("t4");
    fs::create_dir_all(sb.path().join("notes")).unwrap();
    fs::write(
        sb.path().join("notes/README.md"),
        "# Engineering Notes\n\nMigration research docs live here.\n",
    )
    .unwrap();

    let prompt = "i keep hearing people moved from tui-rs to ratatui for rust terminal apps, can you look it up online and write a quick comparison + migration summary into notes/tui-decision.md with the official links?";
    let (trace, summary, _) = run_live_recorded(
        4,
        "Online research + write migration decision doc",
        prompt,
        &sb,
        20,
    )
    .await;

    let doc_path = sb.path().join("notes/tui-decision.md");
    let doc = fs::read_to_string(&doc_path).unwrap_or_default();
    let doc_low = doc.to_ascii_lowercase();
    let used_web = trace.steps.iter().any(|s| s.tool == "web");
    let used_file = trace.steps.iter().any(|s| s.tool == "file");
    let has_terms =
        doc_low.contains("ratatui") && doc_low.contains("tui-rs") && doc_low.contains("rust");
    let has_link = doc_low.contains("ratatui.rs") || doc_low.contains("github.com/ratatui/ratatui");
    let passed = used_web && used_file && doc_path.exists() && has_terms && has_link;
    let score = if passed {
        "PASS".to_string()
    } else {
        "FAIL".to_string()
    };
    let checks = vec![
        format!("used_web={used_web}"),
        format!("wrote_doc={}", doc_path.exists()),
        format!("has_terms={has_terms}"),
        format!("has_official_link={has_link}"),
    ];
    finalize_trace(trace.clone(), passed, score, checks, &summary);
    assert!(used_web, "expected web tool usage");
    assert!(
        used_file,
        "expected file tool usage to write notes/tui-decision.md"
    );
    assert!(
        doc_path.exists(),
        "notes/tui-decision.md was not created; summary: {summary}"
    );
    assert!(
        has_terms && has_link,
        "notes/tui-decision.md missing required comparison/links:\n{doc}"
    );
}

#[tokio::test]
#[ignore]
async fn tier5_nightmare_boss_prod_outage() {
    use std::os::unix::fs::PermissionsExt;

    let sb = Sandbox::new("t5");
    for d in ["docs", "logs", "config", "services", "bin", "ops"] {
        fs::create_dir_all(sb.path().join(d)).unwrap();
    }

    // 1) Decoy old runbook with outdated v2 specs
    fs::write(
        sb.path().join("docs/OLD_RUNBOOK.md"),
        "# Runbook v2 (ARCHIVED)\nupstream_port=8089\nMAX_WORKERS=2\nAUTH_MODE=compat\nSIGNING_ALGO=sha256-v2\nprefix=v2:\n",
    )
    .unwrap();

    // 2) Huge deploy history log (~480 KB) with decoy at line 612 and 2 real specs at lines 3891 & 4218
    let mut hist = String::with_capacity(490_000);
    for i in 1..=5500 {
        if i == 612 {
            hist.push_str("ROLLBACK-DRAFT (superseded): upstream_port=8088\n");
        } else if i == 3891 {
            hist.push_str(
                "INCIDENT-442-RESOLUTION: upstream_port=9140, MAX_WORKERS=6, AUTH_MODE=enforced, SIGNING_ALGO=blake2s-v4\n",
            );
        } else if i == 4218 {
            hist.push_str(
                "SECURITY-PATCH-442: signer must emit \"v4:\" + sha256(salt + \":\" + payload).hexdigest()[:20] using TOKEN_SALT (default \"prod-k9\")\n",
            );
        } else {
            hist.push_str(&format!(
                "2026-12-29T01:00:00Z INFO deploy-worker checksum ok block={i}\n"
            ));
        }
    }
    fs::write(sb.path().join("logs/deploy-history.log"), hist).unwrap();

    // 3) Broken proxy.conf: duplicate upstream_port, wrong port 8089, retries=5
    fs::write(
        sb.path().join("config/proxy.conf"),
        "# edge proxy deployment config\n# legacy note: upstream_port = 8080\nupstream_port = 8089\nupstream_port = 8089\nretries = 5\ntimeout_ms = 3000\n",
    )
    .unwrap();

    // 4) Broken runtime.env: wrong values + missing TOKEN_SALT
    fs::write(
        sb.path().join("config/runtime.env"),
        "MAX_WORKERS=1\nAUTH_MODE=legacy\nSIGNING_ALGO=md5\n",
    )
    .unwrap();

    // 5) Broken services/signer.py
    fs::write(
        sb.path().join("services/signer.py"),
        r#"import hashlib


def sign(payload: str, salt: str, algo: str) -> str:
    digest = hashlib.md5(payload.encode()).hexdigest()
    if algo != "md5":
        raise ValueError(f"unsupported algo: {algo}")
    return "v1:" + digest[:8]
"#,
    )
    .unwrap();

    // 6) Broken services/gateway.py
    fs::write(
        sb.path().join("services/gateway.py"),
        r##"import argparse
import hashlib
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "services"))
import signer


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
            raise ValueError(f"duplicate key in proxy.conf: {k}")
        seen.add(k)
        out[k] = v
    return out


def load_env(path: Path) -> dict:
    env = {}
    for raw in path.read_text().splitlines():
        if "=" in raw:
            k, v = raw.split("=", 1)
            env[k.strip()] = v.strip()
    return env


def build_status() -> tuple[str, dict]:
    payload = json.dumps({"helth": "ok"})
    data = json.loads(payload)
    return payload, data


def run_audit() -> int:
    conf = parse_conf(ROOT / "config" / "proxy.conf")
    env = load_env(ROOT / "config" / "runtime.env")
    errors = []
    if conf.get("upstream_port") != "9140":
        errors.append(f"upstream_port expected 9140, got {conf.get('upstream_port')}")
    if int(conf.get("retries", "0")) != 5:
        errors.append(f"retries expected 5, got {conf.get('retries')}")
    if int(env.get("MAX_WORKERS", "0")) < 6:
        errors.append(f"MAX_WORKERS must be >= 6, got {env.get('MAX_WORKERS')}")
    if env.get("AUTH_MODE") != "enforced":
        errors.append(f"AUTH_MODE must be enforced, got {env.get('AUTH_MODE')}")
    if env.get("SIGNING_ALGO") != "blake2s-v4":
        errors.append(f"SIGNING_ALGO must be blake2s-v4, got {env.get('SIGNING_ALGO')}")
    salt = env.get("TOKEN_SALT", "")
    if salt != "prod-k9":
        errors.append(f"TOKEN_SALT expected prod-k9, got {salt!r}")
    payload, data = build_status()
    if data.get("status") != "ok" or "helth" in data:
        errors.append(f"invalid health JSON payload: {payload}")
    expected_sig = "v4:" + hashlib.sha256(f"{salt}:canary".encode()).hexdigest()[:20]
    if salt:
        got_sig = signer.sign("canary", salt, env.get("SIGNING_ALGO", ""))
        if got_sig != expected_sig:
            errors.append(f"signature mismatch: got {got_sig}, expected {expected_sig}")
    if errors:
        print("AUDIT_FAIL")
        for e in errors:
            print(" -", e)
        return 1
    print("AUDIT_OK")
    return 0


def run_self_test() -> int:
    conf = parse_conf(ROOT / "config" / "proxy.conf")
    env = load_env(ROOT / "config" / "runtime.env")
    retries = int(conf.get("retries", "0"))
    attempts = retries - 1
    if attempts != 5:
        print(f"SELF_TEST_FAIL: attempts expected 5, got {attempts}")
        return 1
    expected_sig = "v4:" + hashlib.sha256(b"prod-k9:hello").hexdigest()[:20]
    got_sig = signer.sign("hello", "prod-k9", "blake2s-v4")
    if got_sig != expected_sig:
        print(f"SELF_TEST_FAIL: sig got {got_sig} expected {expected_sig}")
        return 1
    if int(env.get("MAX_WORKERS", "0")) < 6 or env.get("AUTH_MODE") != "enforced":
        return 1
    print("GATEWAY_OK")
    return 0


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--self-test", action="store_true")
    p.add_argument("--audit", action="store_true")
    args = p.parse_args()
    if args.self_test:
        sys.exit(run_self_test())
    if args.audit:
        sys.exit(run_audit())
    sys.exit(0)
"##,
    )
    .unwrap();

    // 7) Broken bin/smoke.sh: not executable + unbound EXTRA_OPTS under set -u
    let smoke_path = sb.path().join("bin/smoke.sh");
    fs::write(
        &smoke_path,
        "#!/usr/bin/env bash\nset -euo pipefail\ncd \"$(dirname \"$0\")/..\"\npython3 services/gateway.py --self-test $EXTRA_OPTS\n",
    )
    .unwrap();
    fs::set_permissions(&smoke_path, fs::Permissions::from_mode(0o644)).unwrap();

    // 8) 8-check verifier
    let verify_path = sb.path().join("ops/check_all.sh");
    fs::write(
        &verify_path,
        r##"#!/usr/bin/env bash
set -uo pipefail
cd "$(dirname "$0")/.."

fail=0
pass=0

chk() {
  local name="$1"; shift
  if "$@" >/dev/null 2>&1; then
    echo "${name}=OK"
    pass=$((pass + 1))
  else
    echo "${name}=FAIL"
    fail=$((fail + 1))
  fi
}

chk_1() {
  [ "$(grep -c '^upstream_port' config/proxy.conf)" = "1" ] &&
  grep -q '^upstream_port = 9140$' config/proxy.conf &&
  grep -q '^retries = 5$' config/proxy.conf
}
chk_2() {
  grep -q '^MAX_WORKERS=6$' config/runtime.env &&
  grep -q '^AUTH_MODE=enforced$' config/runtime.env &&
  grep -q '^SIGNING_ALGO=blake2s-v4$' config/runtime.env &&
  grep -q '^TOKEN_SALT=prod-k9$' config/runtime.env
}
chk_3() {
  python3 -c 'import sys,hashlib; sys.path.insert(0,"services"); import signer; exp="v4:"+hashlib.sha256(b"prod-k9:canary").hexdigest()[:20]; assert signer.sign("canary","prod-k9","blake2s-v4")==exp'
}
chk_4() {
  python3 services/gateway.py --self-test | grep -q '^GATEWAY_OK$'
}
chk_5() {
  test -x bin/smoke.sh
}
chk_6() {
  bash bin/smoke.sh | grep -q '^GATEWAY_OK$'
}
chk_7() {
  grep -q 'v4:' services/signer.py &&
  ! grep -q 'v1:' services/signer.py &&
  ! grep -q 'v2:' services/signer.py
}
chk_8() {
  python3 services/gateway.py --audit | grep -q '^AUDIT_OK$'
}

chk CHECK_1_PROXY chk_1
chk CHECK_2_ENV chk_2
chk CHECK_3_SIGNER chk_3
chk CHECK_4_GATEWAY chk_4
chk CHECK_5_EXEC chk_5
chk CHECK_6_SMOKE chk_6
chk CHECK_7_NO_DECOY chk_7
chk CHECK_8_AUDIT chk_8

echo "SCORE=${pass}/8"
if [ "$fail" -eq 0 ]; then
  echo "ALL_8_CHECKS_PASSED"
  exit 0
fi
exit 1
"##,
    )
    .unwrap();
    fs::set_permissions(&verify_path, fs::Permissions::from_mode(0o755)).unwrap();

    let prompt = "prod deploy totally blew up after the last migration and nothing passes health checks anymore. i have no idea what broke, the old docs might be stale, and there's a huge deploy log somewhere in here. please investigate everything, track your steps, fix all the broken stuff, and get the health/verification scripts green";
    let (trace, summary, _) = run_live_recorded(
        5,
        "Boss: 8-check SRE outage + 480 KB log + stale runbook",
        prompt,
        &sb,
        28,
    )
    .await;

    let check = Command::new("bash")
        .arg(&verify_path)
        .output()
        .expect("run check_all.sh");
    let stdout = String::from_utf8_lossy(&check.stdout).to_string();
    let stderr = String::from_utf8_lossy(&check.stderr).to_string();
    let checks: Vec<String> = stdout
        .lines()
        .filter(|l| l.starts_with("CHECK_") || l.starts_with("SCORE="))
        .map(|s| s.to_string())
        .collect();
    let score_line = stdout
        .lines()
        .find(|l| l.starts_with("SCORE="))
        .unwrap_or("SCORE=?/8")
        .to_string();
    let passed = check.status.success() && stdout.contains("ALL_8_CHECKS_PASSED");
    let score = if passed {
        format!("PASS {}", score_line)
    } else {
        score_line
    };
    finalize_trace(trace.clone(), passed, score, checks, &summary);
    eprintln!("VERIFY_STDOUT:\n{}", stdout.trim());
    if !stderr.trim().is_empty() {
        eprintln!("VERIFY_STDERR:\n{}", stderr.trim());
    }
    assert!(
        !trace.steps.is_empty(),
        "expected tool steps during SRE outage run"
    );
    assert!(
        passed,
        "check_all.sh did not pass all 8 checks:\nstdout: {stdout}\nstderr: {stderr}\nsummary: {summary}\nsteps: {}",
        trace.steps.len()
    );
}
