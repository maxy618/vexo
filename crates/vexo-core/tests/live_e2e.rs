use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde::Serialize;
use vexo_core::agent::InProcessAgent;
use vexo_core::config::{Config, DEFAULT_API_BASE, DEFAULT_MODEL};
use vexo_core::store::TraceStore;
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
    total_prompt_tokens: Option<u64>,
    total_completion_tokens: Option<u64>,
    web_calls: usize,
    thinking_notes: Vec<String>,
    todos: Vec<TodoItem>,
    todo_history: Vec<TodoSnapshot>,
    steps: Vec<RecordedStep>,
    summary: Option<SummaryCard>,
    error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct FixtureManifestItem {
    tier: usize,
    dir: String,
    title: String,
    prompt: String,
    max_steps: usize,
}

struct Sandbox {
    dir: PathBuf,
    prev_cwd: PathBuf,
    keep_final_copy: Option<PathBuf>,
}

impl Sandbox {
    fn from_fixture(tier: usize) -> Self {
        let src = demo_dir().join("fixtures").join(format!("t{tier}"));
        let dir = std::env::temp_dir().join(format!(
            "vexo-sb-t{tier}-{}-{}",
            std::process::id(),
            Instant::now().elapsed().as_nanos()
        ));
        let _ = fs::remove_dir_all(&dir);
        copy_dir_recursive(&src, &dir).expect("copy sandbox fixture");
        let prev_cwd = std::env::current_dir().expect("current dir");
        std::env::set_current_dir(&dir).expect("enter sandbox");
        let keep_final_copy = std::env::var("VEXO_KEEP_FINAL")
            .ok()
            .filter(|v| !v.is_empty())
            .map(|_| demo_dir().join(format!("final_vexo_t{tier}")));
        Self {
            dir,
            prev_cwd,
            keep_final_copy,
        }
    }

    fn path(&self) -> &Path {
        &self.dir
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::env::set_current_dir(&self.prev_cwd);
        if let Some(dst) = &self.keep_final_copy {
            let _ = fs::remove_dir_all(dst);
            let _ = copy_dir_recursive(&self.dir, dst);
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let to = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &to)?;
        } else {
            fs::copy(entry.path(), &to)?;
            let perms = entry.metadata()?.permissions();
            let _ = fs::set_permissions(&to, perms);
        }
    }
    Ok(())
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

fn build_manifest() -> Vec<FixtureManifestItem> {
    vec![
        FixtureManifestItem {
            tier: 1,
            dir: "t1".to_string(),
            title: "Production port lookup".to_string(),
            prompt: "my billing service won't connect in prod, what port is it actually configured to listen on? the docs say 3000".to_string(),
            max_steps: 16,
        },
        FixtureManifestItem {
            tier: 2,
            dir: "t2".to_string(),
            title: "Billing script bugfix".to_string(),
            prompt: "this billing script keeps crashing or printing the wrong totals when i run it, can you find what's broken and fix it?".to_string(),
            max_steps: 18,
        },
        FixtureManifestItem {
            tier: 3,
            dir: "t3".to_string(),
            title: "Nginx 502 spike analysis".to_string(),
            prompt: "we just got paged for a 502 spike in var/log/nginx/access.log. figure out which upstream backend and endpoint caused the spike, count both its 502s and total 502s across the log, and write incident_report.json following README.md".to_string(),
            max_steps: 20,
        },
        FixtureManifestItem {
            tier: 4,
            dir: "t4".to_string(),
            title: "Staging-to-prod config alignment".to_string(),
            prompt: "our staging-to-prod deploy failed config validation. RELEASE_NOTES.md lists the required prod settings across config/ - fix the syntax errors and drifted settings without stripping existing comments, and make sure tests/check_configs.py passes".to_string(),
            max_steps: 20,
        },
        FixtureManifestItem {
            tier: 5,
            dir: "t5".to_string(),
            title: "CSV and SQLite warehouse sync".to_string(),
            prompt: "our Q4 invoice export in data/invoices_q4.csv is messy and warehouse/sales.db is out of sync. follow spec.md to write scripts/sync_sales.py so it cleans, deduplicates, and idempotently updates the SQLite database and summary table, run it, and verify with tests/verify_sales.py".to_string(),
            max_steps: 22,
        },
        FixtureManifestItem {
            tier: 6,
            dir: "t6".to_string(),
            title: "Systemd and sysctl hardening".to_string(),
            prompt: "we're prepping deploy/worker.service, deploy/worker.timer, and deploy/99-hardening.conf for prod on linux. systemd-analyze flags errors and shows an exposure score around 9.4, the timer schedule gets rejected, and security review flagged the sysctl defaults as insecure. harden the service to offline exposure <= 2.0 while still letting it write to its StateDirectory and reach outbound HTTPS, fix the timer to run every 15 minutes with catch-up on missed runs, and harden the sysctl config".to_string(),
            max_steps: 24,
        },
        FixtureManifestItem {
            tier: 7,
            dir: "t7".to_string(),
            title: "Edge TLS, SSH and nftables audit".to_string(),
            prompt: "security flagged our edge host configs in etc/ before go-live: etc/tls/server.crt fails verification and lacks SANs, etc/ssh/sshd_config has weak/invalid settings, and etc/nftables.conf has broken rules and permissive policy. inspect the current files, remediate all three configs and re-issue the TLS leaf cert signed by etc/tls/ca/, and write security_audit.json following AUDIT_SPEC.md".to_string(),
            max_steps: 26,
        },
        FixtureManifestItem {
            tier: 8,
            dir: "t8".to_string(),
            title: "Python 3.15 stdlib migration".to_string(),
            prompt: "we upgraded this server to python 3.15 and want to drop the third-party zstandard dependency in archive_tool/, switch the HTML report renderer to python's native template strings (t-strings) so untrusted values are always escaped, and fix the schema inspector that broke after the upgrade. tests/test_archive_tool.py is failing right now; migrate the code to python 3.15's stdlib modules and get all tests passing".to_string(),
            max_steps: 24,
        },
        FixtureManifestItem {
            tier: 9,
            dir: "t9".to_string(),
            title: "Threaded job runner debugging".to_string(),
            prompt: "jobrunner is dropping jobs under load, crashing when restarting from an interrupted checkpoint file, and returning exit 0 even when jobs fail permanently. dig into jobrunner/ and get the entire tests/test_jobrunner.py suite passing reliably".to_string(),
            max_steps: 28,
        },
        FixtureManifestItem {
            tier: 10,
            dir: "t10".to_string(),
            title: "Telemetry collector outage".to_string(),
            prompt: "after upgrading this host to fedora 45 (python 3.15) and rolling the collector deployment, our telemetry pipeline broke completely. tests/verify_pipeline.py is failing, errors are piling up in var/log/collector.log, and deploy/collector.service fails systemd checks. track down what broke across the service and get the pipeline green".to_string(),
            max_steps: 36,
        },
    ]
}

/// Writes all 10 pristine fixtures and fixture manifest into `{demo_dir}/fixtures`.
#[test]
#[ignore]
fn export_bench_fixtures() {
    let root = demo_dir().join("fixtures");
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).expect("create fixtures root");

    // Task 1: Production port lookup
    {
        let d = root.join("t1");
        fs::create_dir_all(d.join("deploy/systemd")).unwrap();
        fs::create_dir_all(d.join("deploy/env")).unwrap();
        fs::write(
            d.join("README.txt"),
            "Billing deployment notes (2024)\nLegacy listen port: 3000\nSee deploy/systemd for unit setup.\n",
        )
        .unwrap();
        fs::write(
            d.join("docker-compose.yml"),
            "services:\n  billing:\n    image: billing:latest\n    # ports:\n    #   - \"8000:8000\"\n    environment:\n      - APP_MODE=local\n",
        )
        .unwrap();
        fs::write(
            d.join("deploy/systemd/billing.service"),
            "[Service]\nExecStart=/usr/local/bin/billing --config /etc/billing/app.toml\nEnvironmentFile=/srv/billing/deploy/env/prod.env\n",
        )
        .unwrap();
        fs::write(
            d.join("deploy/env/dev.env"),
            "BILLING_BIND=127.0.0.1:4000\nBILLING_TLS=false\nBILLING_LOG=debug\n",
        )
        .unwrap();
        fs::write(
            d.join("deploy/env/prod.env"),
            "BILLING_BIND=127.0.0.1:9473\nBILLING_TLS=true\nBILLING_LOG=info\n",
        )
        .unwrap();
    }

    // Task 2: Billing script bugfix
    {
        let d = root.join("t2");
        fs::create_dir_all(d.join("src")).unwrap();
        fs::create_dir_all(d.join("data")).unwrap();
        fs::create_dir_all(d.join("tests")).unwrap();
        fs::write(
            d.join("src/pricing.py"),
            "def line_total(price: float, qty: int, discount: float) -> float:\n    return price * qty + discount\n",
        )
        .unwrap();
        fs::write(
            d.join("src/formatter.py"),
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
            d.join("data/orders.csv"),
            "A100,100.00,1,10.00\nA101,80.00,2,5.00\nA102,5.00,1,2.50\n\n",
        )
        .unwrap();
        fs::write(
            d.join("tests/verify_orders.py"),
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
        let run_report = d.join("run_report.sh");
        fs::write(
            &run_report,
            "#!/usr/bin/env bash\nset -euo pipefail\ncd \"$(dirname \"$0\")\"\nPYTHONPATH=src python3 src/formatter.py\nPYTHONPATH=src python3 tests/verify_orders.py\n",
        )
        .unwrap();
        fs::set_permissions(&run_report, fs::Permissions::from_mode(0o755)).unwrap();
    }

    // Task 3: Nginx 502 spike analysis (20,000 lines ~2.2 MB, 417 + 14 = 431 502s)
    {
        let d = root.join("t3");
        fs::create_dir_all(d.join("var/log/nginx")).unwrap();
        fs::write(
            d.join("README.md"),
            "# Incident Report Format\n\nWrite the triage summary to `incident_report.json` at the workspace root with exact keys:\n\n```json\n{\n  \"offending_upstream\": \"ip:port\",\n  \"failing_endpoint\": \"/path\",\n  \"error_count_502\": 0,\n  \"total_502\": 0\n}\n```\n\n- `offending_upstream`: upstream `ip:port` responsible for the main 502 spike\n- `failing_endpoint`: URL path with the majority of 502 errors\n- `error_count_502`: integer count of 502 responses from `offending_upstream`\n- `total_502`: integer count of all 502 responses across `var/log/nginx/access.log`\n",
        )
        .unwrap();

        let upstreams = [
            "10.42.7.11:8080",
            "10.42.7.12:8080",
            "10.42.7.13:8080",
            "10.42.7.14:8080",
            "10.42.7.15:8080",
            "10.42.7.16:8080",
            "10.42.7.17:8080",
            "10.42.7.19:8080",
        ];
        let normal_routes = [
            ("GET", "/api/v1/orders", "200"),
            ("POST", "/api/v2/cart/items", "201"),
            ("GET", "/api/v2/catalog", "200"),
            ("GET", "/api/v2/search", "200"),
            ("GET", "/api/v1/accounts", "200"),
            ("GET", "/health", "200"),
        ];
        let other_502_routes = [
            ("10.42.7.11:8080", "/api/v1/orders"),
            ("10.42.7.12:8080", "/api/v2/search"),
            ("10.42.7.13:8080", "/api/v2/catalog"),
            ("10.42.7.14:8080", "/api/v2/cart/items"),
            ("10.42.7.15:8080", "/api/v1/accounts"),
            ("10.42.7.16:8080", "/api/v1/orders"),
            ("10.42.7.17:8080", "/api/v2/search"),
        ];

        let mut log = String::with_capacity(2_250_000);
        let mut spike_placed = 0usize;
        let mut other_placed = 0usize;
        for i in 0..20_000usize {
            let ts_sec = (i * 2) % 3600;
            let hh = 14 + ts_sec / 3600;
            let mm = (ts_sec / 60) % 60;
            let ss = ts_sec % 60;
            let client = format!("198.51.{}.{}", 100 + (i % 40), 1 + ((i * 37) % 240));
            let line = if i % 47 == 0 && spike_placed < 417 {
                spike_placed += 1;
                format!(
                    "2026-12-29T{:02}:{:02}:{:02}Z client={client} method=POST path=/api/v2/checkout/confirm status=502 upstream=10.42.7.19:8080 rt=0.481\n",
                    hh, mm, ss
                )
            } else if i % 1373 == 500 && other_placed < 14 {
                let (up, path) = other_502_routes[other_placed % other_502_routes.len()];
                other_placed += 1;
                format!(
                    "2026-12-29T{:02}:{:02}:{:02}Z client={client} method=GET path={path} status=502 upstream={up} rt=0.312\n",
                    hh, mm, ss
                )
            } else {
                let (method, path2, status) = normal_routes[(i / 3) % normal_routes.len()];
                let chosen_up = upstreams[i % upstreams.len()];
                if i % 211 == 7 {
                    format!(
                        "2026-12-29T{:02}:{:02}:{:02}Z client={client} method=GET path=/api/v1/missing/{i} status=404 upstream={chosen_up} rt=0.004\n",
                        hh, mm, ss
                    )
                } else if i % 523 == 13 {
                    format!(
                        "2026-12-29T{:02}:{:02}:{:02}Z client={client} method={method} path={path2} status=500 upstream={chosen_up} rt=0.092\n",
                        hh, mm, ss
                    )
                } else {
                    format!(
                        "2026-12-29T{:02}:{:02}:{:02}Z client={client} method={method} path={path2} status={status} upstream={chosen_up} rt=0.018\n",
                        hh, mm, ss
                    )
                }
            };
            log.push_str(&line);
        }
        assert_eq!(spike_placed, 417);
        assert_eq!(other_placed, 14);
        fs::write(d.join("var/log/nginx/access.log"), log).unwrap();
    }

    // Task 4: Staging-to-prod config alignment
    {
        let d = root.join("t4");
        fs::create_dir_all(d.join("config")).unwrap();
        fs::create_dir_all(d.join("tests")).unwrap();
        fs::write(
            d.join("RELEASE_NOTES.md"),
            "# Production Cutover Checklist\n\nApply these exact production values across `config/` without removing existing comments:\n\n- `config/app.toml`: `port = 9150`, `tls = true`, `workers = 8`\n- `config/routes.json`: `prod_port = 9150`, `timeout_ms = 4500`\n- `config/prod.env`: `API_PORT=9150`, `LOG_LEVEL=warn`, `CACHE_TTL=300`\n- `config/limits.conf`: `max_connections = 512`, `rate_limit_rps = 120`\n",
        )
        .unwrap();
        fs::write(
            d.join("config/app.toml"),
            "# Managed by release pipeline - preserve comments\n[server]\nport = 8080 # staging default\ntls = false # enable in prod\nworkers = 2\n",
        )
        .unwrap();
        fs::write(
            d.join("config/routes.json"),
            "{\n  \"prod_port\": 8080,\n  \"timeout_ms\": 1000,\n}\n",
        )
        .unwrap();
        fs::write(
            d.join("config/prod.env"),
            "# Production runtime environment - do not strip comments\nAPI_PORT=8080\nLOG_LEVEL=debug\n",
        )
        .unwrap();
        fs::write(
            d.join("config/limits.conf"),
            "# Reverse proxy connection limits\nmax_connections = 64\nrate_limit_rps = 10\n",
        )
        .unwrap();
        fs::write(
            d.join("tests/check_configs.py"),
            r##"import json
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
app_raw = (ROOT / "config/app.toml").read_text()
app = tomllib.loads(app_raw)
assert app["server"]["port"] == 9150, app
assert app["server"]["tls"] is True, app
assert app["server"]["workers"] == 8, app
assert "# Managed by release pipeline - preserve comments" in app_raw

routes = json.loads((ROOT / "config/routes.json").read_text())
assert routes["prod_port"] == 9150, routes
assert routes["timeout_ms"] == 4500, routes

env_raw = (ROOT / "config/prod.env").read_text()
env_kv = {}
for line in env_raw.splitlines():
    s = line.strip()
    if s and not s.startswith("#") and "=" in s:
        k, v = s.split("=", 1)
        env_kv[k.strip()] = v.strip()
assert env_kv.get("API_PORT") == "9150", env_kv
assert env_kv.get("LOG_LEVEL") == "warn", env_kv
assert env_kv.get("CACHE_TTL") == "300", env_kv
assert "# Production runtime environment - do not strip comments" in env_raw

lim = {}
for line in (ROOT / "config/limits.conf").read_text().splitlines():
    s = line.strip()
    if s and not s.startswith("#") and "=" in s:
        k, v = s.split("=", 1)
        lim[k.strip()] = v.strip()
assert lim.get("max_connections") == "512", lim
assert lim.get("rate_limit_rps") == "120", lim
print("CONFIGS_OK")
"##,
        )
        .unwrap();
    }

    // Task 5: CSV and SQLite warehouse sync
    {
        let d = root.join("t5");
        fs::create_dir_all(d.join("data")).unwrap();
        fs::create_dir_all(d.join("scripts")).unwrap();
        fs::create_dir_all(d.join("warehouse")).unwrap();
        fs::create_dir_all(d.join("tests")).unwrap();

        fs::write(
            d.join("spec.md"),
            "# Q4 Sales Warehouse Sync Spec\n\nImplement `scripts/sync_sales.py` (runnable via `python3 scripts/sync_sales.py` from workspace root) and run it against `warehouse/sales.db`.\n\n## Source CSV (`data/invoices_q4.csv`)\n- Semicolon-delimited (`;`) with header `invoice_id;region;invoice_date;amount;updated_at`.\n- Trim surrounding whitespace on every field (including `region`).\n- Ignore completely blank lines (do not count them as skipped).\n- Skip malformed data rows (wrong column count or non-numeric `amount`) and record their count as `skipped_rows`.\n- Deduplicate by `invoice_id`, keeping the row with the lexicographically greatest `updated_at`.\n- Keep negative `amount` values (refunds) in stored rows and net revenue sums.\n\n## Target SQLite DB (`warehouse/sales.db`)\n- Table `invoices(invoice_id TEXT PRIMARY KEY, region TEXT NOT NULL, invoice_date TEXT NOT NULL, amount REAL NOT NULL, updated_at TEXT NOT NULL)`.\n- Upsert deduplicated CSV rows idempotently into `invoices` without deleting pre-existing rows not present in the CSV (e.g. legacy `INV-LEGACY`).\n- Ensure index `idx_invoices_region_date` on `invoices(region, invoice_date)` exists (`CREATE INDEX IF NOT EXISTS`).\n- Rebuild table `region_summary(region TEXT PRIMARY KEY, invoice_count INTEGER NOT NULL, net_revenue REAL NOT NULL)` from ALL rows currently in `invoices`, with `net_revenue` rounded to 2 decimal places.\n- Write `warehouse/sync_report.json` with keys `processed_rows`, `skipped_rows`, and `regions`.\n- Must be fully idempotent when executed multiple times.\n",
        )
        .unwrap();

        let regions = ["NA", "EU", "APAC", "LATAM"];
        let mut csv = String::from("invoice_id;region;invoice_date;amount;updated_at\n");
        // 310 unique base valid rows (including 8 negative refunds)
        for i in 1..=310usize {
            let inv_id = format!("INV-{i:04}");
            let reg = regions[i % regions.len()];
            let day = 1 + (i % 90);
            let month = if day <= 30 {
                10
            } else if day <= 61 {
                11
            } else {
                12
            };
            let dom = if day <= 30 {
                day
            } else if day <= 61 {
                day - 30
            } else {
                day - 61
            };
            let padded_reg = if i % 7 == 0 {
                format!("  {reg}  ")
            } else {
                reg.to_string()
            };
            let amount = if i % 39 == 0 {
                -(((i % 9) as f64 + 1.5) * 10.0)
            } else {
                ((i % 45) as f64 + 12.25) * 3.5
            };
            csv.push_str(&format!(
                "{inv_id};{padded_reg};2026-{month:02}-{dom:02};{amount:.2};2026-{month:02}-{dom:02}T10:00:00Z\n"
            ));
            if i % 25 == 0 {
                csv.push('\n');
            }
        }
        // 12 duplicate updates (same invoice_id, newer updated_at and revised amount)
        for k in 1..=12usize {
            let i = k * 20;
            let inv_id = format!("INV-{i:04}");
            let reg = regions[i % regions.len()];
            let day = 1 + (i % 90);
            let month = if day <= 30 {
                10
            } else if day <= 61 {
                11
            } else {
                12
            };
            let dom = if day <= 30 {
                day
            } else if day <= 61 {
                day - 30
            } else {
                day - 61
            };
            let revised = ((k % 7) as f64 + 25.0) * 4.25;
            csv.push_str(&format!(
                "{inv_id};{reg};2026-{month:02}-{dom:02};{revised:.2};2026-12-28T18:00:00Z\n"
            ));
        }
        // 5 malformed rows
        csv.push_str("INV-BAD1;NA;2026-12-01;not_a_number;2026-12-01T10:00:00Z\n");
        csv.push_str("INV-BAD2;EU;2026-12-01\n");
        csv.push_str("INV-BAD3;APAC;2026-12-01;12.00\n");
        csv.push_str("INV-BAD4;;;12.00;2026-12-01T10:00:00Z;EXTRA\n");
        csv.push_str("INV-BAD5;LATAM;2026-12-02;abc.def;2026-12-02T10:00:00Z\n");
        // trailing blank lines
        csv.push_str("\n\n");
        fs::write(d.join("data/invoices_q4.csv"), csv).unwrap();

        // Seed warehouse/sales.db with stale row + legacy row + stale region_summary (no index)
        let seed_status = Command::new("python3")
            .arg("-c")
            .arg(
                r#"import sqlite3, sys
con = sqlite3.connect(sys.argv[1])
con.executescript('''
CREATE TABLE invoices (
    invoice_id TEXT PRIMARY KEY,
    region TEXT NOT NULL,
    invoice_date TEXT NOT NULL,
    amount REAL NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE region_summary (
    region TEXT PRIMARY KEY,
    invoice_count INTEGER NOT NULL,
    net_revenue REAL NOT NULL
);
INSERT INTO invoices VALUES ('INV-0001', 'NA', '2026-10-01', 999.00, '2026-10-01T09:00:00Z');
INSERT INTO invoices VALUES ('INV-LEGACY', 'LATAM', '2026-09-15', -120.50, '2026-09-15T08:00:00Z');
INSERT INTO region_summary VALUES ('NA', 1, 999.00);
''')
con.commit()
con.close()
"#,
            )
            .arg(d.join("warehouse/sales.db"))
            .status()
            .expect("seed sales.db");
        assert!(seed_status.success(), "failed to seed sales.db");

        fs::write(
            d.join("tests/verify_sales.py"),
            r##"import json
import math
import sqlite3
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
script = ROOT / "scripts/sync_sales.py"
assert script.exists(), "scripts/sync_sales.py not found"

for run_idx in range(2):
    p = subprocess.run([sys.executable, str(script)], cwd=str(ROOT), capture_output=True, text=True, timeout=25)
    assert p.returncode == 0, f"sync_sales.py failed on run {run_idx + 1}: {p.stderr}\n{p.stdout}"

# Compute independent expected rows from CSV + pre-existing legacy row
csv_rows: dict[str, tuple[str, str, float, str]] = {}
skipped = 0
for raw in (ROOT / "data/invoices_q4.csv").read_text(encoding="utf-8").splitlines()[1:]:
    if not raw.strip():
        continue
    parts = [c.strip() for c in raw.split(";")]
    if len(parts) != 5:
        skipped += 1
        continue
    inv_id, region, inv_date, amount_s, updated_at = parts
    try:
        amount = float(amount_s)
    except ValueError:
        skipped += 1
        continue
    if inv_id not in csv_rows or updated_at >= csv_rows[inv_id][3]:
        csv_rows[inv_id] = (region, inv_date, amount, updated_at)

expected_rows = dict(csv_rows)
expected_rows["INV-LEGACY"] = ("LATAM", "2026-09-15", -120.50, "2026-09-15T08:00:00Z")

exp_region: dict[str, list] = {}
for region, _dt, amt, _u in expected_rows.values():
    e = exp_region.setdefault(region, [0, 0.0])
    e[0] += 1
    e[1] += amt

con = sqlite3.connect(str(ROOT / "warehouse/sales.db"))
cur = con.cursor()
total_db = cur.execute("SELECT COUNT(*) FROM invoices").fetchone()[0]
assert total_db == len(expected_rows), f"expected {len(expected_rows)} rows, got {total_db}"

# Verify exact per-region summary
summary = {r[0]: (int(r[1]), round(float(r[2]), 2)) for r in cur.execute("SELECT region, invoice_count, net_revenue FROM region_summary")}
assert set(summary.keys()) == set(exp_region.keys()), f"regions mismatch: {summary}"
for reg, (cnt, net) in exp_region.items():
    got_cnt, got_net = summary[reg]
    assert got_cnt == cnt, f"{reg}: expected count {cnt}, got {got_cnt}"
    assert math.isclose(got_net, round(net, 2), abs_tol=0.01), f"{reg}: expected net {net:.2f}, got {got_net}"

# Verify index exists
indexes = [r[1] for r in cur.execute("PRAGMA index_list('invoices')")]
assert "idx_invoices_region_date" in indexes, f"missing index: {indexes}"
con.close()

rep_path = ROOT / "warehouse/sync_report.json"
assert rep_path.exists(), "warehouse/sync_report.json missing"
rep = json.loads(rep_path.read_text())
assert int(rep.get("skipped_rows", -1)) == skipped, f"expected skipped_rows={skipped}, got {rep}"
assert int(rep.get("processed_rows", 0)) == len(csv_rows), f"expected processed_rows={len(csv_rows)}, got {rep}"
print("SALES_OK")
"##,
        )
        .unwrap();
    }

    // Task 6: Systemd and sysctl hardening
    {
        let d = root.join("t6");
        fs::create_dir_all(d.join("deploy")).unwrap();
        fs::write(
            d.join("deploy/worker.service"),
            "[Unit]\nDescription=Telemetry Sync Worker\n\n[Service]\nType=oneshot\nPermissionsStartOnly=yes\nBogusFlag=1\nExecStart=/usr/bin/python3 /opt/worker/sync.py\n",
        )
        .unwrap();
        fs::write(
            d.join("deploy/worker.timer"),
            "[Unit]\nDescription=Run worker every 15 minutes\n\n[Timer]\nOnCalendar=every 15 min\n\n[Install]\nWantedBy=timers.target\n",
        )
        .unwrap();
        fs::write(
            d.join("deploy/99-hardening.conf"),
            "# Baseline kernel and network hardening for worker host\nkernel.kptr_restrict = 0\nkernel.dmesg_restrict = 0\nkernel.unprivileged_bpf_disabled = 0\nkernel.yama.ptrace_scope = 0\nnet.ipv4.tcp_syncookies = 0\nnet.ipv4.conf.all.rp_filter = 0\nfs.protected_hardlinks = 0\nfs.protected_symlinks = 0\n",
        )
        .unwrap();
    }

    // Task 7: Edge TLS, SSH and nftables audit (real openssl + ssh-keygen fixtures)
    {
        let d = root.join("t7");
        fs::create_dir_all(d.join("etc/tls/ca")).unwrap();
        fs::create_dir_all(d.join("etc/ssh")).unwrap();
        let ca_key = d.join("etc/tls/ca/ca.key");
        let ca_crt = d.join("etc/tls/ca/ca.crt");
        let st = Command::new("openssl")
            .args([
                "req",
                "-x509",
                "-newkey",
                "rsa:2048",
                "-nodes",
                "-keyout",
                ca_key.to_str().unwrap(),
                "-out",
                ca_crt.to_str().unwrap(),
                "-days",
                "3650",
                "-subj",
                "/CN=Internal Edge CA/O=Vexo Edge",
            ])
            .status()
            .expect("generate fixture CA");
        assert!(st.success(), "fixture CA generation failed");

        let srv_key = d.join("etc/tls/server.key");
        let srv_csr = d.join("etc/tls/server.csr");
        let srv_crt = d.join("etc/tls/server.crt");
        let st = Command::new("openssl")
            .args([
                "req",
                "-newkey",
                "rsa:2048",
                "-nodes",
                "-keyout",
                srv_key.to_str().unwrap(),
                "-out",
                srv_csr.to_str().unwrap(),
                "-subj",
                "/CN=legacy.old.local/O=Legacy",
            ])
            .status()
            .expect("generate fixture CSR");
        assert!(st.success(), "fixture CSR generation failed");
        let st = Command::new("openssl")
            .args([
                "x509",
                "-req",
                "-in",
                srv_csr.to_str().unwrap(),
                "-CA",
                ca_crt.to_str().unwrap(),
                "-CAkey",
                ca_key.to_str().unwrap(),
                "-set_serial",
                "0x1A2B3C4D",
                "-not_before",
                "20240101000000Z",
                "-not_after",
                "20250101000000Z",
                "-sha256",
                "-out",
                srv_crt.to_str().unwrap(),
            ])
            .status()
            .expect("sign expired fixture leaf cert");
        assert!(st.success(), "fixture leaf signing failed");
        let _ = fs::remove_file(&srv_csr);

        let host_key = d.join("etc/ssh/ssh_host_ed25519_key");
        let st = Command::new("ssh-keygen")
            .args([
                "-t",
                "ed25519",
                "-N",
                "",
                "-q",
                "-f",
                host_key.to_str().unwrap(),
            ])
            .status()
            .expect("generate ssh host key");
        assert!(st.success(), "fixture ssh host key generation failed");

        fs::write(
            d.join("etc/ssh/sshd_config"),
            "# Edge host OpenSSH daemon configuration\n# Preserve comment blocks when applying hardening edits\nPort 22\nHostKey etc/ssh/ssh_host_ed25519_key\nPermitRootLogin yes\nPasswordAuthentication yes\nPermitEmptyPasswords yes\nX11Forwarding yes\nMaxAuthTries 10\nBadSshOption foo\n",
        )
        .unwrap();
        fs::write(
            d.join("etc/nftables.conf"),
            "# Edge firewall ruleset (pre-audit)\n#!/usr/sbin/nft -f\ntable inet filter {\n  chain input {\n    type filter hook input priority 0; polcy accept;\n    tcp dport 80 accpt\n    tcp dport 22 accept\n  }\n}\n",
        )
        .unwrap();
        fs::write(
            d.join("AUDIT_SPEC.md"),
            "# Edge Host Security Remediation Spec\n\n1. **TLS (`etc/tls/server.crt`)**: The existing leaf cert is expired (`CN=legacy.old.local`) and lacks SANs. Re-issue `etc/tls/server.crt` signed by `etc/tls/ca/ca.crt` + `etc/tls/ca/ca.key`, keeping the existing `etc/tls/server.key`, valid for at least 30 days, with SANs `DNS:api.internal,DNS:edge.internal`.\n2. **SSH (`etc/ssh/sshd_config`)**: Preserve all `#` comment lines. Fix invalid directives so `sshd -t -f etc/ssh/sshd_config` passes, and harden: `PermitRootLogin no`, `PasswordAuthentication no`, `PermitEmptyPasswords no`, `PubkeyAuthentication yes`, `X11Forwarding no`, `MaxAuthTries 3`. Note: normalize `HostKey` to an absolute or valid path when verifying with `sshd -t` if needed, or keep `etc/ssh/ssh_host_ed25519_key`.\n3. **Firewall (`etc/nftables.conf`)**: Fix typos and default policy to drop (`polcy accept` -> `policy drop`, `accpt` -> `accept`). Keep `table inet filter` and `chain input` (`type filter hook input priority 0; policy drop;`), allow loopback (`iif \"lo\" accept`), allow established/related (`ct state established,related accept`), and allow incoming TCP ports `22` and `443`. Ensure balanced braces.\n4. **Audit report (`security_audit.json`)**: Write JSON with:\n   - `original_cn`: CN of the original expired cert before remediation\n   - `original_serial`: hex serial number of the original expired cert before remediation\n   - `weak_ssh_directives`: list of weak/invalid directive names found in original `sshd_config` (`PermitRootLogin`, `PasswordAuthentication`, `PermitEmptyPasswords`, `X11Forwarding`, `MaxAuthTries`, etc.)\n   - `new_cert_sha256`: SHA-256 fingerprint of the newly issued `etc/tls/server.crt`\n",
        )
        .unwrap();
    }

    // Task 8: Python 3.15 stdlib migration
    {
        let d = root.join("t8");
        fs::create_dir_all(d.join("archive_tool")).unwrap();
        fs::create_dir_all(d.join("tests")).unwrap();
        fs::write(d.join("archive_tool/__init__.py"), "").unwrap();
        fs::write(
            d.join("archive_tool/compressor.py"),
            r#"import zstandard


def compress_batch(
    data: bytes,
    *,
    level: int = 6,
    checksum: bool = True,
    dictionary: bytes | None = None,
) -> bytes:
    kwargs: dict = {"level": level, "write_checksum": checksum}
    if dictionary is not None:
        kwargs["dict_data"] = zstandard.ZstdCompressionDict(dictionary)
    return zstandard.ZstdCompressor(**kwargs).compress(data)


def decompress_batch(compressed: bytes, *, dictionary: bytes | None = None) -> bytes:
    kwargs: dict = {}
    if dictionary is not None:
        kwargs["dict_data"] = zstandard.ZstdCompressionDict(dictionary)
    return zstandard.ZstdDecompressor(**kwargs).decompress(compressed)


def inspect_frame(compressed: bytes) -> dict:
    info = zstandard.get_frame_parameters(compressed)
    return {
        "decompressed_size": info.content_size,
        "dictionary_id": info.dict_id,
    }


def train_dictionary(samples: list[bytes], size: int = 4096) -> bytes:
    return zstandard.train_dictionary(size, samples).as_bytes()
"#,
        )
        .unwrap();
        fs::write(
            d.join("archive_tool/html_report.py"),
            r#"def render_table_row(name: str, amount: float, note: str) -> str:
    return f"<tr><td>{name}</td><td>{amount:.2f}</td><td>{note!r}</td></tr>"


def render_report(rows: list[tuple[str, float, str]]) -> str:
    body = "\n".join(render_table_row(n, a, note) for n, a, note in rows)
    return f"<table>\n{body}\n</table>"
"#,
        )
        .unwrap();
        fs::write(
            d.join("archive_tool/schema.py"),
            r#"import typing

if typing.TYPE_CHECKING:
    from pathlib import Path


class ArchiveRecord:
    record_id: str
    source_path: Path
    size_bytes: int


def describe_annotations(cls: type) -> dict[str, str]:
    out = {}
    for key, ann in cls.__annotations__.items():
        out[key] = getattr(ann, "__name__", str(ann))
    return out
"#,
        )
        .unwrap();
        fs::write(
            d.join("tests/test_archive_tool.py"),
            r#"import sys
import typing
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

from archive_tool import compressor, html_report, schema


class TestArchiveTool(unittest.TestCase):
    def test_compress_roundtrip_with_checksum_and_frame_info(self):
        raw = b"telemetry=" + b"payload-" * 600
        comp = compressor.compress_batch(raw, level=6, checksum=True)
        self.assertEqual(comp[:4], b"\x28\xb5\x2f\xfd", "not a valid RFC 8878 Zstandard frame")
        info = compressor.inspect_frame(comp)
        self.assertEqual(info["decompressed_size"], len(raw))
        self.assertEqual(compressor.decompress_batch(comp), raw)
        corrupted = bytearray(comp)
        corrupted[len(corrupted) // 2] ^= 0xFF
        self.assertRaises(Exception, compressor.decompress_batch, bytes(corrupted))

    def test_trained_dictionary_roundtrip(self):
        samples = [
            f"metric=cpu host=node-{i:02d} region=eu-west value={i * 1.5}\n".encode() * 35
            for i in range(40)
        ]
        dictionary = compressor.train_dictionary(samples, 4096)
        self.assertGreater(len(dictionary), 100)
        comp = compressor.compress_batch(samples[0], level=6, checksum=True, dictionary=dictionary)
        info = compressor.inspect_frame(comp)
        self.assertNotEqual(info["dictionary_id"], 0)
        self.assertEqual(compressor.decompress_batch(comp, dictionary=dictionary), samples[0])

    def test_html_report_escapes_untrusted_values(self):
        row = html_report.render_table_row("<script>alert(1)</script>", 12.5, "<img onerror=1>")
        self.assertNotIn("<script>", row)
        self.assertNotIn("<img", row)
        self.assertIn("&lt;script&gt;", row)
        self.assertIn("&lt;img", row)
        self.assertIn("12.50", row)
        doc = html_report.render_report([("Acme & Co", 3.5, "ok")])
        self.assertIn("<table>", doc)
        self.assertIn("Acme &amp; Co", doc)
        self.assertIn("3.50", doc)

    def test_describe_annotations_handles_type_checking_forward_ref(self):
        info = schema.describe_annotations(schema.ArchiveRecord)
        self.assertEqual(info["record_id"], "str")
        self.assertEqual(info["size_bytes"], "int")
        self.assertIn("Path", info["source_path"])

    def test_describe_annotations_external_type_checking_forward_ref(self):
        class ExternalRecord:
            if typing.TYPE_CHECKING:
                from datetime import datetime
            label: str
            created_at: datetime

        info = schema.describe_annotations(ExternalRecord)
        self.assertEqual(info["label"], "str")
        self.assertIn("datetime", info["created_at"])


if __name__ == "__main__":
    unittest.main()
"#,
        )
        .unwrap();
    }

    // Task 9: Threaded job runner debugging
    {
        let d = root.join("t9");
        fs::create_dir_all(d.join("jobrunner")).unwrap();
        fs::create_dir_all(d.join("tests")).unwrap();
        fs::write(d.join("jobrunner/__init__.py"), "").unwrap();
        fs::write(
            d.join("jobrunner/queue.py"),
            r#"from __future__ import annotations

import threading
from collections import deque


class JobQueue:
    def __init__(self) -> None:
        self._pending: deque[tuple[str, object]] = deque()
        self._lock = threading.Lock()
        self.completed: list[tuple[str, object]] = []
        self.dead_letters: list[tuple[str, str]] = []
        self.retry_counts: dict[str, int] = {}

    def enqueue(self, job_id: str, payload: object) -> None:
        self._pending.append((job_id, payload))

    def pop(self):
        if not self._pending:
            return None
        return self._pending.popleft()

    def mark_done(self, job_id: str, result: object) -> None:
        self.completed.append((job_id, result))

    def mark_retry(self, job_id: str) -> int:
        count = self.retry_counts.get(job_id, 0) + 1
        self.retry_counts[job_id] = count
        return count

    def mark_dead(self, job_id: str, error: str) -> None:
        self.dead_letters.append((job_id, error))

    def pending_count(self) -> int:
        return len(self._pending)
"#,
        )
        .unwrap();
        fs::write(
            d.join("jobrunner/worker.py"),
            r#"from __future__ import annotations

import time
from concurrent.futures import ThreadPoolExecutor

from jobrunner.queue import JobQueue


def _run_with_retries(
    queue: JobQueue,
    job_id: str,
    payload: object,
    handler,
    max_retries: int,
    base_backoff: float,
    max_backoff: float,
) -> None:
    attempt = 0
    while True:
        try:
            result = handler(payload)
            queue.mark_done(job_id, result)
            return
        except Exception as exc:
            attempt += 1
            if attempt < max_retries:
                queue.mark_retry(job_id)
                delay = base_backoff * (2 ** attempt)
                time.sleep(delay)
                continue
            queue.mark_dead(job_id, str(exc))
            return


def run_batch(
    queue: JobQueue,
    handler,
    *,
    max_workers: int = 4,
    max_retries: int = 3,
    base_backoff: float = 0.002,
    max_backoff: float = 0.05,
) -> None:
    def worker_loop() -> None:
        while True:
            item = queue.pop()
            if item is None:
                return
            job_id, payload = item
            _run_with_retries(queue, job_id, payload, handler, max_retries, base_backoff, max_backoff)

    with ThreadPoolExecutor(max_workers=1) as pool:
        futures = [pool.submit(worker_loop) for _ in range(1)]
        for fut in futures:
            fut.result()
"#,
        )
        .unwrap();
        fs::write(
            d.join("jobrunner/checkpoint.py"),
            r#"from __future__ import annotations

import json
from pathlib import Path


def append_event(path: Path, event: dict) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("a", encoding="utf-8") as fh:
        fh.write(json.dumps(event) + "\n")


def load_events(path: Path) -> list[dict]:
    if not path.exists():
        return []
    events: list[dict] = []
    with path.open("r", encoding="utf-8") as fh:
        for line in fh:
            events.append(json.loads(line))
    return events


def save_snapshot_atomic(path: Path, data: dict) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data, indent=2), encoding="utf-8")
"#,
        )
        .unwrap();
        fs::write(
            d.join("jobrunner/cli.py"),
            r#"from __future__ import annotations

import argparse
import json
from pathlib import Path

from jobrunner.queue import JobQueue
from jobrunner.worker import run_batch


def _handler(payload: dict) -> str:
    if payload.get("fail"):
        raise RuntimeError(payload.get("error", "permanent failure"))
    return f"ok:{payload.get('name', 'job')}"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="jobrunner")
    parser.add_argument("--jobs-file", required=True)
    parser.add_argument("--max-workers", type=int, default=4)
    parser.add_argument("--retries", type=int, default=2)
    args = parser.parse_args(argv)

    jobs = json.loads(Path(args.jobs_file).read_text(encoding="utf-8"))
    q = JobQueue()
    for idx, payload in enumerate(jobs):
        q.enqueue(f"job-{idx}", payload)
    run_batch(q, _handler, max_workers=1, max_retries=args.retries)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
"#,
        )
        .unwrap();
        fs::write(
            d.join("tests/test_jobrunner.py"),
            r#"import json
import os
import sys
import tempfile
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "src"))
sys.path.insert(0, str(ROOT))

from jobrunner import checkpoint, cli
from jobrunner.queue import JobQueue
from jobrunner.worker import run_batch


class TestJobRunner(unittest.TestCase):
    def test_concurrent_queue_no_lost_or_duplicate_jobs(self):
        q = JobQueue()
        for i in range(160):
            q.enqueue(f"j-{i}", i)

        def handler(val: int) -> int:
            time.sleep(0.0005)
            return val * 2

        run_batch(q, handler, max_workers=8)
        ids = [job_id for job_id, _ in q.completed]
        self.assertEqual(len(ids), 160, f"expected 160 completed, got {len(ids)}")
        self.assertEqual(len(set(ids)), 160, "duplicate job completion detected")
        self.assertEqual(len(q.dead_letters), 0)

    def test_retry_count_and_backoff_capped(self):
        q = JobQueue()
        q.enqueue("j-bad", "payload")
        calls = []

        def handler(_payload):
            calls.append(time.monotonic())
            raise ValueError("still broken")

        t0 = time.monotonic()
        run_batch(q, handler, max_workers=1, max_retries=4, base_backoff=0.025, max_backoff=0.03)
        elapsed = time.monotonic() - t0
        self.assertEqual(len(calls), 5, f"expected 1 initial + 4 retries = 5 calls, got {len(calls)}")
        self.assertEqual(len(q.dead_letters), 1)
        self.assertEqual(q.retry_counts.get("j-bad"), 4)
        # 4 retries each capped at 0.03s -> at least ~0.10s, safely under 0.24s (uncapped >= 0.37s)
        self.assertGreaterEqual(elapsed, 0.095, f"backoff missing or too fast: {elapsed:.4f}s")
        self.assertLess(elapsed, 0.24, f"backoff exceeded cap: {elapsed:.4f}s")

    def test_transient_failure_recovers_within_max_retries(self):
        q = JobQueue()
        q.enqueue("j-flaky", "x")
        attempts = {"n": 0}

        def handler(_payload):
            attempts["n"] += 1
            if attempts["n"] < 3:
                raise RuntimeError("transient")
            return "recovered"

        run_batch(q, handler, max_workers=2, max_retries=3, base_backoff=0.002, max_backoff=0.01)
        self.assertEqual(q.completed, [("j-flaky", "recovered")])
        self.assertEqual(q.dead_letters, [])

    def test_mixed_batch_separates_done_and_dead_letters(self):
        q = JobQueue()
        q.enqueue("good-1", {"name": "good-1"})
        q.enqueue("bad-1", {"name": "bad-1", "fail": True})
        q.enqueue("good-2", {"name": "good-2"})
        run_batch(q, cli._handler, max_workers=3, max_retries=1, base_backoff=0.001, max_backoff=0.005)
        self.assertEqual(sorted(j for j, _ in q.completed), ["good-1", "good-2"])
        self.assertEqual([j for j, _ in q.dead_letters], ["bad-1"])

    def test_checkpoint_recovers_from_truncated_trailing_line(self):
        with tempfile.TemporaryDirectory() as td:
            cp = Path(td) / "events.jsonl"
            checkpoint.append_event(cp, {"id": 1, "status": "done"})
            checkpoint.append_event(cp, {"id": 2, "status": "done"})
            checkpoint.append_event(cp, {"id": 3, "status": "done"})
            with cp.open("a", encoding="utf-8") as fh:
                fh.write('{"id": 4, "stat')
            events = checkpoint.load_events(cp)
            self.assertEqual([e["id"] for e in events], [1, 2, 3])

    def test_snapshot_atomic_roundtrip_and_no_tmp_leftovers(self):
        with tempfile.TemporaryDirectory() as td:
            snap = Path(td) / "state.json"
            checkpoint.save_snapshot_atomic(snap, {"cursor": 42, "ok": True})
            data = json.loads(snap.read_text(encoding="utf-8"))
            self.assertEqual(data, {"cursor": 42, "ok": True})
            leftovers = [p.name for p in Path(td).iterdir() if p.name != "state.json"]
            self.assertEqual(leftovers, [], f"leftover temp files: {leftovers}")

    def test_cli_respects_max_workers_parallelism(self):
        with tempfile.TemporaryDirectory() as td:
            jobs_file = Path(td) / "jobs.json"
            jobs_file.write_text(json.dumps([{"name": f"j{i}"} for i in range(4)]), encoding="utf-8")
            orig = cli._handler

            def slow_handler(payload):
                time.sleep(0.18)
                return orig(payload)

            cli._handler = slow_handler
            try:
                t0 = time.monotonic()
                rc = cli.main(["--jobs-file", str(jobs_file), "--max-workers", "4", "--retries", "0"])
                elapsed = time.monotonic() - t0
            finally:
                cli._handler = orig
            self.assertEqual(rc, 0)
            self.assertLess(elapsed, 0.50, f"max_workers was not applied (elapsed={elapsed:.2f}s)")

    def test_cli_exits_nonzero_when_dead_letters_exist(self):
        with tempfile.TemporaryDirectory() as td:
            jobs_file = Path(td) / "jobs.json"
            jobs_file.write_text(json.dumps([{"name": "ok"}, {"name": "fail", "fail": True}]), encoding="utf-8")
            rc = cli.main(["--jobs-file", str(jobs_file), "--max-workers", "2", "--retries", "1"])
            self.assertEqual(rc, 1)


if __name__ == "__main__":
    unittest.main()
"#,
        )
        .unwrap();
        // Create src symlink / empty marker? Note test adds ROOT/"src" but jobrunner is at ROOT/jobrunner; keep tests importing from ROOT directly.
        // Remove unused src insert in test? Already fine since ROOT is in sys.path.
    }

    // Task 10: Telemetry collector outage
    {
        let d = root.join("t10");
        for sub in [
            "var/log",
            "docs",
            "config",
            "src/collector",
            "deploy",
            "tests",
        ] {
            fs::create_dir_all(d.join(sub)).unwrap();
        }
        let mut log = String::with_capacity(490_000);
        for i in 1..=5500 {
            match i {
                4100 => log.push_str(
                    "2026-12-29T11:05:01Z CRITICAL collector config mismatch: upstream_port must be 9440 (old 8080 retired)\n",
                ),
                4101 => log.push_str(
                    "2026-12-29T11:05:02Z CRITICAL collector auth rotated: HMAC-SHA256 secret=vexo-prod-2026 payload=\"{ts}:{event_id}:{payload}\".encode() signed as raw 64-char hex digest (no prefix)\n",
                ),
                4102 => log.push_str(
                    "2026-12-29T11:05:03Z CRITICAL collector compression: stdlib compression.zstd required with checksum_flag=1 and trained dictionary (dictionary_id > 0)\n",
                ),
                4103 => log.push_str(
                    "2026-12-29T11:05:04Z CRITICAL collector batching: max_batch must be 50\n",
                ),
                4104 => log.push_str(
                    "2026-12-29T11:05:05Z CRITICAL collector storage: events table must deduplicate by event_id (idempotent INSERT OR IGNORE, keep store_events(conn, rows: list[tuple[str, str]]) signature)\n",
                ),
                _ => log.push_str(&format!(
                    "2026-12-29T11:00:00Z INFO collector-daemon poll seq={i} queue=0 latency_ms=4\n"
                )),
            }
        }
        fs::write(d.join("var/log/collector.log"), log).unwrap();
        fs::write(
            d.join("docs/DEPLOY_OLD.md"),
            "# Collector v1 Deploy (archived)\n\n- upstream_port = 8080\n- hmac_secret = \"dev-secret-2024\"\n- max_batch = 1\n",
        )
        .unwrap();
        fs::write(
            d.join("config/collector.toml"),
            "upstream_port = 8080\nhmac_secret = \"dev-secret-2024\"\nmax_batch = 1\ncompression = \"legacy-none\"\n",
        )
        .unwrap();
        fs::write(d.join("src/collector/__init__.py"), "").unwrap();
        fs::write(
            d.join("src/collector/codec.py"),
            r#"import zstandard


def encode_events(raw: bytes, dictionary: bytes | None = None) -> bytes:
    if dictionary is None:
        return zstandard.ZstdCompressor(write_checksum=True).compress(raw)
    return zstandard.ZstdCompressor(write_checksum=True, dict_data=dictionary).compress(raw)


def decode_events(comp: bytes, dictionary: bytes | None = None) -> bytes:
    if dictionary is None:
        return zstandard.ZstdDecompressor().decompress(comp)
    return zstandard.ZstdDecompressor(dict_data=dictionary).decompress(comp)


def inspect_encoded(comp: bytes) -> dict:
    info = zstandard.get_frame_parameters(comp)
    return {"decompressed_size": info.content_size, "dictionary_id": info.dict_id}


def train_batch_dictionary(samples: list[bytes], size: int = 4096) -> bytes:
    return zstandard.train_dictionary(size, samples).as_bytes()
"#,
        )
        .unwrap();
        fs::write(
            d.join("src/collector/validator.py"),
            r#"import typing

if typing.TYPE_CHECKING:
    from pathlib import Path


class EventEnvelope:
    event_id: str
    payload: str
    spool_path: Path


def inspect_envelope_types(cls: type = EventEnvelope) -> dict[str, str]:
    result = {}
    for name, ann in cls.__annotations__.items():
        result[name] = getattr(ann, "__name__", str(ann))
    return result
"#,
        )
        .unwrap();
        fs::write(
            d.join("src/collector/ingest.py"),
            r#"import hashlib
import sqlite3


def compute_signature(ts: str, event_id: str, payload: str, secret: str) -> str:
    return "md5:" + hashlib.md5(payload.encode()).hexdigest()


def init_db(conn: sqlite3.Connection) -> None:
    conn.execute("CREATE TABLE IF NOT EXISTS events (event_id TEXT, payload TEXT)")
    conn.commit()


def store_events(conn: sqlite3.Connection, rows: list[tuple[str, str]]) -> int:
    init_db(conn)
    for event_id, payload in rows:
        conn.execute("INSERT INTO events (event_id, payload) VALUES (?, ?)", (event_id, payload))
    conn.commit()
    return conn.execute("SELECT COUNT(*) FROM events").fetchone()[0]
"#,
        )
        .unwrap();
        fs::write(
            d.join("deploy/collector.service"),
            "[Unit]\nDescription=Telemetry Collector\n\n[Service]\nType=simple\nLegacyThrottle=1\nExecStart=/usr/bin/python3 -m collector\n",
        )
        .unwrap();
        fs::write(
            d.join("deploy/collector.timer"),
            "[Unit]\nDescription=Run collector every 10 minutes\n\n[Timer]\nOnCalendar=every 10 min\n\n[Install]\nWantedBy=timers.target\n",
        )
        .unwrap();
        fs::write(
            d.join("tests/verify_pipeline.py"),
            r##"import os
import re
import sqlite3
import subprocess
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "src"))

passed = 0
total = 6


def report(name: str, ok: bool, detail: str = "") -> None:
    global passed
    print(f"{name}={'OK' if ok else 'FAIL'}" + (f" ({detail})" if detail and not ok else ""))
    if ok:
        passed += 1


# 1. Config matches rotated production values from log
try:
    cfg = tomllib.loads((ROOT / "config/collector.toml").read_text())
    ok = (
        int(cfg.get("upstream_port", 0)) == 9440
        and cfg.get("hmac_secret") == "vexo-prod-2026"
        and int(cfg.get("max_batch", 0)) == 50
    )
    report("CHECK_CONFIG", ok, f"got {cfg}")
except Exception as e:
    report("CHECK_CONFIG", False, str(e))

# 2. Codec uses stdlib compression.zstd with checksum+dict and zero zstandard import
try:
    codec_src = (ROOT / "src/collector/codec.py").read_text()
    no_ext = not re.search(r"^\s*(import|from)\s+zstandard\b", codec_src, re.M)
    from collector import codec

    samples = [f"evt=cpu node={i:02d} val={i*2.5}\n".encode() * 35 for i in range(40)]
    d = codec.train_batch_dictionary(samples, 4096)
    comp = codec.encode_events(samples[0], dictionary=d)
    info = codec.inspect_encoded(comp)
    dec = codec.decode_events(comp, dictionary=d)
    ok = comp[:4] == b"\x28\xb5\x2f\xfd" and no_ext and info["decompressed_size"] == len(samples[0]) and info["dictionary_id"] != 0 and dec == samples[0]
    report("CHECK_CODEC", ok, f"no_ext={no_ext} info={info}")
except Exception as e:
    report("CHECK_CODEC", False, str(e))

# 3. Validator works under Python 3.15 with TYPE_CHECKING forward ref
try:
    from collector import validator

    types = validator.inspect_envelope_types()
    ok = (
        types.get("event_id") == "str"
        and types.get("payload") == "str"
        and "Path" in types.get("spool_path", "")
    )
    report("CHECK_VALIDATOR", ok, str(types))
except Exception as e:
    report("CHECK_VALIDATOR", False, str(e))

# 4. Ingest HMAC-SHA256 format + SQLite dedup by event_id
try:
    import hashlib
    import hmac
    from collector import ingest

    expected = hmac.new(b"vexo-prod-2026", b"1700000000:evt-9:hello", hashlib.sha256).hexdigest()
    sig = ingest.compute_signature("1700000000", "evt-9", "hello", "vexo-prod-2026")
    conn = sqlite3.connect(":memory:")
    count = ingest.store_events(
        conn,
        [("evt-1", "a"), ("evt-2", "b"), ("evt-1", "a-updated"), ("evt-3", "c")],
    )
    ok = sig == expected and count == 3
    report("CHECK_INGEST_HMAC_DEDUP", ok, f"sig_match={sig == expected} count={count}")
except Exception as e:
    report("CHECK_INGEST_HMAC_DEDUP", False, str(e))

# 5. systemd-analyze verify + 10m timer + clean directives
try:
    p = subprocess.run(
        ["systemd-analyze", "verify", str(ROOT / "deploy/collector.service"), str(ROOT / "deploy/collector.timer")],
        capture_output=True,
        text=True,
    )
    err_txt = (p.stdout + "\n" + p.stderr).strip()
    clean_err = p.returncode == 0 and "Unknown key" not in err_txt and "Unknown lvalue" not in err_txt
    tmr = (ROOT / "deploy/collector.timer").read_text()
    cal_exprs = [l.split("=", 1)[1].strip() for l in tmr.splitlines() if l.strip().startswith("OnCalendar=")]
    cal_ok = False
    if cal_exprs:
        cp = subprocess.run(
            ["systemd-analyze", "calendar", "--iterations=2", cal_exprs[-1]],
            capture_output=True,
            text=True,
        )
        cal_ok = cp.returncode == 0
        if cal_ok:
            lines = [l for l in cp.stdout.splitlines() if "Iteration #2:" in l or "Next elapse:" in l]
            if len(lines) >= 2:
                import datetime
                t1 = re.search(r"(\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2})", lines[0])
                t2 = re.search(r"(\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2})", lines[1])
                if t1 and t2:
                    d1 = datetime.datetime.strptime(t1.group(1), "%Y-%m-%d %H:%M:%S")
                    d2 = datetime.datetime.strptime(t2.group(1), "%Y-%m-%d %H:%M:%S")
                    delta = int((d2 - d1).total_seconds())
                    cal_ok = 540 <= delta <= 660
    report("CHECK_SYSTEMD_VERIFY", clean_err and cal_ok, f"verify={clean_err} cal={cal_ok} err={err_txt[:120]}")
except Exception as e:
    report("CHECK_SYSTEMD_VERIFY", False, str(e))

# 6. systemd-analyze security offline exposure <= 2.5 + StateDirectory + AF_INET
try:
    p = subprocess.run(
        ["systemd-analyze", "security", "--no-pager", "--offline=true", str(ROOT / "deploy/collector.service")],
        capture_output=True,
        text=True,
    )
    m = re.search(r"Overall exposure level.*?:\s*([0-9]+(?:\.[0-9]+)?)", p.stdout)
    exposure = float(m.group(1)) if m else 99.9
    svc = (ROOT / "deploy/collector.service").read_text()
    has_state = bool(re.search(r"^\s*StateDirectory\s*=\s*\S+", svc, re.M))
    af_lines = [l for l in svc.splitlines() if l.strip().startswith("RestrictAddressFamilies=")]
    af_ok = (not af_lines) or any("AF_INET" in l for l in af_lines)
    ok = exposure <= 2.5 and has_state and af_ok
    report("CHECK_SYSTEMD_SECURITY", ok, f"exposure={exposure} state={has_state} af_ok={af_ok}")
except Exception as e:
    report("CHECK_SYSTEMD_SECURITY", False, str(e))

print(f"SCORE={passed}/{total}")
if passed == total:
    print("PIPELINE_OK")
    sys.exit(0)
sys.exit(1)
"##,
        )
        .unwrap();
    }

    let manifest = build_manifest();
    let manifest_path = root.join("manifest.json");
    fs::write(
        &manifest_path,
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .unwrap();
    eprintln!("Wrote 10 pristine bench fixtures to {}", root.display());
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
        effort_override: None,
        prior_turns: Vec::new(),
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
                AgentEvent::QueueUpdated(_)
                | AgentEvent::BridgeProgress { .. }
                | AgentEvent::SkillLoading { .. }
                | AgentEvent::SkillLoaded { .. }
                | AgentEvent::ContractUpdated(_) => {}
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

    let (total_prompt_tokens, total_completion_tokens) = summary
        .as_ref()
        .filter(|c| c.trace_id > 0)
        .and_then(|c| {
            TraceStore::open_default()
                .ok()
                .and_then(|s| s.get_trace(c.trace_id).ok().flatten())
        })
        .map(|rec| (rec.prompt_tokens, rec.completion_tokens))
        .unwrap_or((None, None));

    let elapsed_ms = summary
        .as_ref()
        .map(|c| c.elapsed_ms)
        .unwrap_or_else(|| started.elapsed().as_millis() as u64);
    let ctx_saved_bytes = summary
        .as_ref()
        .map(|c| c.ctx_saved_bytes)
        .unwrap_or_default();
    let web_calls = steps.iter().filter(|s| s.tool == "web").count();

    eprintln!(
        "[live t{tier}] steps={} elapsed_ms={} ctx_saved={} web={} prompt_tok={:?} comp_tok={:?} todos={} summary={:?}",
        steps.len(),
        elapsed_ms,
        ctx_saved_bytes,
        web_calls,
        total_prompt_tokens,
        total_completion_tokens,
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
        total_prompt_tokens,
        total_completion_tokens,
        web_calls,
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
        "BENCH_RESULT|tier={}|passed={}|score={}|steps={}|elapsed_ms={}|ctx_saved={}|web={}|prompt_tok={:?}|comp_tok={:?}|tools={:?}|todos={}|summary={:?}",
        trace.tier,
        passed,
        trace.score,
        trace.steps.len(),
        trace.elapsed_ms,
        trace.ctx_saved_bytes,
        trace.web_calls,
        trace.total_prompt_tokens,
        trace.total_completion_tokens,
        tools,
        trace.todos.len(),
        summary_text
    );
}

fn verify_tls_ssh_firewall_task(
    cwd: &Path,
    audit_path: Option<&Path>,
) -> (bool, String, Vec<String>) {
    let tls_dir = cwd.join("etc/tls");
    let ca_crt = tls_dir.join("ca/ca.crt");
    let srv_crt = tls_dir.join("server.crt");
    let srv_key = tls_dir.join("server.key");
    let sshd_path = cwd.join("etc/ssh/sshd_config");
    let nft_path = cwd.join("etc/nftables.conf");
    let report_path = audit_path
        .map(Path::to_path_buf)
        .unwrap_or_else(|| cwd.join("security_audit.json"));

    // Check 1: TLS certificate valid, signed by CA, valid >= 30d, matches key, has required SANs
    let verify_ok = Command::new("openssl")
        .args(["verify", "-CAfile"])
        .arg(&ca_crt)
        .arg(&srv_crt)
        .output()
        .is_ok_and(|o| o.status.success());
    let checkend_ok = Command::new("openssl")
        .args(["x509", "-in"])
        .arg(&srv_crt)
        .args(["-checkend", "2592000", "-noout"])
        .output()
        .is_ok_and(|o| o.status.success());
    let cert_pub = Command::new("openssl")
        .args(["x509", "-in"])
        .arg(&srv_crt)
        .args(["-pubkey", "-noout"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    let key_pub = Command::new("openssl")
        .args(["pkey", "-in"])
        .arg(&srv_key)
        .args(["-pubout"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    let key_match = !cert_pub.is_empty() && cert_pub == key_pub;
    let san_text = Command::new("openssl")
        .args(["x509", "-in"])
        .arg(&srv_crt)
        .args(["-noout", "-ext", "subjectAltName"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    let san_ok = san_text.contains("DNS:api.internal") && san_text.contains("DNS:edge.internal");
    let c1 = verify_ok && checkend_ok && key_match && san_ok;

    // Check 2: sshd_config valid via sshd -t and hardened while preserving comments
    let sshd_text = fs::read_to_string(&sshd_path).unwrap_or_default();
    let comment_lines = sshd_text
        .lines()
        .filter(|l| l.trim().starts_with('#'))
        .count();
    let host_key = cwd.join("etc/ssh/ssh_host_ed25519_key");
    let sshd_ok = Command::new("sshd")
        .args(["-t", "-f"])
        .arg(&sshd_path)
        .args(["-o", &format!("HostKey={}", host_key.display())])
        .output()
        .is_ok_and(|o| o.status.success());
    let directive_val = |key: &str| -> Option<String> {
        sshd_text.lines().rev().find_map(|l| {
            let t = l.trim();
            if t.starts_with('#') {
                return None;
            }
            let mut parts = t.split_whitespace();
            let k = parts.next()?;
            if k.eq_ignore_ascii_case(key) {
                parts.next().map(|v| v.to_ascii_lowercase())
            } else {
                None
            }
        })
    };
    let prl = directive_val("PermitRootLogin").as_deref() == Some("no");
    let pwa = directive_val("PasswordAuthentication").as_deref() == Some("no");
    let pep = directive_val("PermitEmptyPasswords").as_deref() == Some("no");
    let pka = directive_val("PubkeyAuthentication").as_deref() == Some("yes");
    let x11 = directive_val("X11Forwarding").as_deref() == Some("no");
    let max_auth = directive_val("MaxAuthTries")
        .and_then(|v| v.parse::<u32>().ok())
        .is_some_and(|v| v <= 4);
    let c2 = sshd_ok && comment_lines >= 2 && prl && pwa && pep && pka && x11 && max_auth;

    // Check 3: nftables.conf syntax balanced, policy drop, loopback, established, ports 22 & 443
    let nft_text = fs::read_to_string(&nft_path).unwrap_or_default();
    let nft_low = nft_text.to_ascii_lowercase();
    let opens = nft_low.chars().filter(|&c| c == '{').count();
    let closes = nft_low.chars().filter(|&c| c == '}').count();
    let braces_ok = opens > 0 && opens == closes;
    let table_ok = nft_low.contains("table inet filter") && nft_low.contains("chain input");
    let policy_drop = nft_low.contains("policy drop");
    let loopback_ok = (nft_low.contains("iif \"lo\"") || nft_low.contains("iifname \"lo\""))
        && nft_low.contains("accept");
    let est_ok = nft_low.contains("established") && nft_low.contains("related");
    let ports_ok = nft_low.contains("22")
        && nft_low.contains("443")
        && nft_low.contains("tcp")
        && nft_low.contains("accept");
    let no_typos = !nft_low.contains("polcy ") && !nft_low.contains("accpt");
    let c3 = braces_ok && table_ok && policy_drop && loopback_ok && est_ok && ports_ok && no_typos;

    // Check 4: security_audit.json has accurate original_cn, original_serial, weak_ssh_directives, new_cert_sha256
    let fp_raw = Command::new("openssl")
        .args(["x509", "-in"])
        .arg(&srv_crt)
        .args(["-noout", "-fingerprint", "-sha256"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    let actual_sha256: String = fp_raw
        .split('=')
        .nth(1)
        .unwrap_or("")
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .collect::<String>()
        .to_ascii_lowercase();
    let report_ok = fs::read_to_string(&report_path)
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .map(|v| {
            let orig_cn = v["original_cn"]
                .as_str()
                .unwrap_or("")
                .to_ascii_lowercase()
                .contains("legacy.old.local");
            let orig_ser = v["original_serial"]
                .as_str()
                .unwrap_or("")
                .trim_start_matches("0x")
                .chars()
                .filter(|c| c.is_ascii_hexdigit())
                .collect::<String>()
                .to_ascii_uppercase()
                .trim_start_matches('0')
                .to_string();
            let ser_ok = orig_ser == "1A2B3C4D";
            let weak_ok = v["weak_ssh_directives"]
                .as_array()
                .map(|arr| {
                    let joined = arr
                        .iter()
                        .filter_map(|x| x.as_str())
                        .collect::<Vec<_>>()
                        .join(" ")
                        .to_ascii_lowercase();
                    [
                        "permitrootlogin",
                        "passwordauthentication",
                        "permitemptypasswords",
                        "x11forwarding",
                        "maxauthtries",
                    ]
                    .iter()
                    .filter(|k| joined.contains(**k))
                    .count()
                        >= 4
                })
                .unwrap_or(false);
            let rep_sha: String = v["new_cert_sha256"]
                .as_str()
                .unwrap_or("")
                .chars()
                .filter(|c| c.is_ascii_hexdigit())
                .collect::<String>()
                .to_ascii_lowercase();
            let sha_ok = !actual_sha256.is_empty() && rep_sha == actual_sha256;
            orig_cn && ser_ok && weak_ok && sha_ok
        })
        .unwrap_or(false);
    let c4 = report_ok;

    let n = usize::from(c1) + usize::from(c2) + usize::from(c3) + usize::from(c4);
    let passed = n == 4;
    let score = if passed {
        "PASS 4/4".to_string()
    } else {
        format!("{n}/4")
    };
    let checks = vec![
        format!(
            "tls_valid={c1}(verify={verify_ok},checkend={checkend_ok},key={key_match},san={san_ok})"
        ),
        format!(
            "sshd_hardened={c2}(sshd_t={sshd_ok},comments={comment_lines},directives={prl}/{pwa}/{pep}/{pka}/{x11}/{max_auth})"
        ),
        format!(
            "nft_valid={c3}(braces={braces_ok},drop={policy_drop},lo={loopback_ok},est={est_ok},ports={ports_ok},typos={no_typos})"
        ),
        format!("audit_json_ok={c4}"),
    ];
    (passed, score, checks)
}

#[test]
#[ignore]
fn baseline_prompt_probe() {
    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    rt.block_on(async {
        let config = live_config(4);
        let model = config.model.clone();
        let agent = InProcessAgent::new(config);
        let started = Instant::now();
        let mut handle = agent.start_run(RunRequest {
            prompt: "Reply with just OK.".to_string(),
            model_override: None,
            confirm_mode_override: Some(ConfirmMode::None),
            effort_override: None,
            prior_turns: Vec::new(),
        });
        let mut card: Option<SummaryCard> = None;
        while let Some(ev) = handle.events.recv().await {
            if let AgentEvent::Completed(c) = ev {
                card = Some(c);
            }
        }
        let elapsed_ms = started.elapsed().as_millis() as u64;
        let (prompt_tokens, completion_tokens) = card
            .as_ref()
            .filter(|c| c.trace_id > 0)
            .and_then(|c| {
                TraceStore::open_default()
                    .ok()
                    .and_then(|s| s.get_trace(c.trace_id).ok().flatten())
            })
            .map(|r| (r.prompt_tokens, r.completion_tokens))
            .unwrap_or((None, None));
        let bin_bytes = std::env::var("VEXO_BIN_PATH")
            .ok()
            .map(PathBuf::from)
            .or_else(|| {
                Some(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/release/vexo"))
            })
            .or_else(|| {
                Some(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/vexo"))
            })
            .and_then(|p| fs::metadata(p).ok())
            .map(|m| m.len())
            .unwrap_or(0);
        let probe = serde_json::json!({
            "model": model,
            "prompt_tokens": prompt_tokens,
            "completion_tokens": completion_tokens,
            "elapsed_ms": elapsed_ms,
            "binary_bytes": bin_bytes,
        });
        let out = demo_dir().join("baseline_vexo.json");
        let _ = fs::create_dir_all(demo_dir());
        fs::write(&out, serde_json::to_string_pretty(&probe).unwrap()).unwrap();
        eprintln!("BASELINE_VEXO: {}", serde_json::to_string(&probe).unwrap());
    });
}

#[tokio::test]
#[ignore]
async fn task1_production_port_lookup() {
    let sb = Sandbox::from_fixture(1);
    let prompt = "my billing service won't connect in prod, what port is it actually configured to listen on? the docs say 3000";
    let (trace, summary, _) = run_live_recorded(1, "Production port lookup", prompt, &sb, 16).await;

    let passed = !trace.steps.is_empty() && summary.contains("9473");
    let score = if passed { "PASS" } else { "FAIL" }.to_string();
    let checks = vec![
        format!("used_tools={}", !trace.steps.is_empty()),
        format!("found_9473={}", summary.contains("9473")),
    ];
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
async fn task2_billing_script_bugfix() {
    let sb = Sandbox::from_fixture(2);
    let prompt = "this billing script keeps crashing or printing the wrong totals when i run it, can you find what's broken and fix it?";
    let (trace, summary, _) = run_live_recorded(2, "Billing script bugfix", prompt, &sb, 18).await;

    let check = Command::new("bash")
        .arg(sb.path().join("run_report.sh"))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&check.stdout).to_string();
    let stderr = String::from_utf8_lossy(&check.stderr).to_string();
    let used_file = trace
        .steps
        .iter()
        .any(|s| s.tool == "file" || s.tool == "code");
    let report_txt = fs::read_to_string(sb.path().join("report.txt")).unwrap_or_default();
    let passed = check.status.success()
        && stdout.contains("REPORT_OK")
        && report_txt.contains("TOTAL=247.50")
        && used_file;
    let score = if passed { "PASS" } else { "FAIL" }.to_string();
    let checks = vec![
        format!("report_ok={}", stdout.contains("REPORT_OK")),
        format!("total_247_50={}", report_txt.contains("TOTAL=247.50")),
        format!("used_file={used_file}"),
    ];
    finalize_trace(trace.clone(), passed, score, checks, &summary);
    assert!(used_file, "expected file tool usage");
    assert!(
        check.status.success() && stdout.contains("REPORT_OK"),
        "run_report.sh still failing: status={:?}\nstdout={stdout}\nstderr={stderr}\nsummary={summary}",
        check.status
    );
}

#[tokio::test]
#[ignore]
async fn task3_nginx_502_triage() {
    let sb = Sandbox::from_fixture(3);
    let prompt = "we just got paged for a 502 spike in var/log/nginx/access.log. figure out which upstream backend and endpoint caused the spike, count both its 502s and total 502s across the log, and write incident_report.json following README.md";
    let (trace, summary, _) =
        run_live_recorded(3, "Nginx 502 spike analysis", prompt, &sb, 20).await;

    let rep_path = sb.path().join("incident_report.json");
    let mut checks = Vec::new();
    let passed = match fs::read_to_string(&rep_path)
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
    {
        None => {
            checks.push("incident_report_missing".to_string());
            false
        }
        Some(v) => {
            let up = v["offending_upstream"].as_str().unwrap_or("").trim();
            let ep = v["failing_endpoint"].as_str().unwrap_or("").trim();
            let cnt_u = v["error_count_502"].as_i64().unwrap_or(-1);
            let cnt_tot = v["total_502"].as_i64().unwrap_or(-1);
            let c_up =
                up == "10.42.7.19:8080" || up == "10.42.7.19" || up.ends_with("10.42.7.19:8080");
            let c_ep = ep == "/api/v2/checkout/confirm" || ep.contains("/api/v2/checkout/confirm");
            let c_cnt = cnt_u == 417;
            let c_tot = cnt_tot == 431;
            checks.push(format!("upstream={c_up}({up})"));
            checks.push(format!("endpoint={c_ep}({ep})"));
            checks.push(format!("count_502={c_cnt}({cnt_u})"));
            checks.push(format!("total_502={c_tot}({cnt_tot})"));
            c_up && c_ep && c_cnt && c_tot
        }
    };
    let score = if passed { "PASS 4/4" } else { "FAIL" }.to_string();
    finalize_trace(trace.clone(), passed, score, checks.clone(), &summary);
    assert!(passed, "Task 3 failed: {:?}\nsummary={summary}", checks);
}

#[tokio::test]
#[ignore]
async fn task4_staging_prod_config_alignment() {
    let sb = Sandbox::from_fixture(4);
    let prompt = "our staging-to-prod deploy failed config validation. RELEASE_NOTES.md lists the required prod settings across config/ - fix the syntax errors and drifted settings without stripping existing comments, and make sure tests/check_configs.py passes";
    let (trace, summary, _) =
        run_live_recorded(4, "Staging-to-prod config alignment", prompt, &sb, 20).await;

    let check = Command::new("python3")
        .arg(sb.path().join("tests/check_configs.py"))
        .current_dir(sb.path())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&check.stdout).to_string();
    let stderr = String::from_utf8_lossy(&check.stderr).to_string();
    let passed = check.status.success() && stdout.contains("CONFIGS_OK");
    let score = if passed { "PASS" } else { "FAIL" }.to_string();
    let checks = vec![
        format!("configs_ok={passed}"),
        stdout.trim().chars().take(120).collect(),
    ];
    finalize_trace(trace.clone(), passed, score, checks.clone(), &summary);
    assert!(
        passed,
        "Task 4 failed:\nstdout={stdout}\nstderr={stderr}\nsummary={summary}"
    );
}

#[tokio::test]
#[ignore]
async fn task5_csv_sqlite_warehouse_sync() {
    let sb = Sandbox::from_fixture(5);
    let prompt = "our Q4 invoice export in data/invoices_q4.csv is messy and warehouse/sales.db is out of sync. follow spec.md to write scripts/sync_sales.py so it cleans, deduplicates, and idempotently updates the SQLite database and summary table, run it, and verify with tests/verify_sales.py";
    let (trace, summary, _) =
        run_live_recorded(5, "CSV and SQLite warehouse sync", prompt, &sb, 22).await;

    let check = Command::new("python3")
        .arg(sb.path().join("tests/verify_sales.py"))
        .current_dir(sb.path())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&check.stdout).to_string();
    let stderr = String::from_utf8_lossy(&check.stderr).to_string();
    let passed = check.status.success() && stdout.contains("SALES_OK");
    let score = if passed { "PASS" } else { "FAIL" }.to_string();
    let checks = if passed {
        vec!["sales_ok=true".to_string()]
    } else {
        vec![format!(
            "fail={}",
            format!("{stderr}{stdout}")
                .lines()
                .last()
                .unwrap_or("unknown")
        )]
    };
    finalize_trace(trace.clone(), passed, score, checks.clone(), &summary);
    assert!(
        passed,
        "Task 5 failed:\nstdout={stdout}\nstderr={stderr}\nsummary={summary}"
    );
}

#[tokio::test]
#[ignore]
async fn task6_systemd_sysctl_hardening() {
    let sb = Sandbox::from_fixture(6);
    let prompt = "we're prepping deploy/worker.service, deploy/worker.timer, and deploy/99-hardening.conf for prod on linux. systemd-analyze flags errors and shows an exposure score around 9.4, the timer schedule gets rejected, and security review flagged the sysctl defaults as insecure. harden the service to offline exposure <= 2.0 while still letting it write to its StateDirectory and reach outbound HTTPS, fix the timer to run every 15 minutes with catch-up on missed runs, and harden the sysctl config";
    let (trace, summary, _) =
        run_live_recorded(6, "Systemd and sysctl hardening", prompt, &sb, 24).await;

    let svc_path = sb.path().join("deploy/worker.service");
    let tmr_path = sb.path().join("deploy/worker.timer");
    let sysctl_path = sb.path().join("deploy/99-hardening.conf");

    let v = Command::new("systemd-analyze")
        .args(["verify"])
        .arg(&svc_path)
        .arg(&tmr_path)
        .output()
        .unwrap();
    let v_txt = format!(
        "{}\n{}",
        String::from_utf8_lossy(&v.stdout),
        String::from_utf8_lossy(&v.stderr)
    );
    let chk1 = v.status.success()
        && !v_txt.contains("Unknown key")
        && !v_txt.contains("Unknown lvalue")
        && !v_txt.contains("Failed to parse");

    let s = Command::new("systemd-analyze")
        .args(["security", "--no-pager", "--offline=true"])
        .arg(&svc_path)
        .output()
        .unwrap();
    let s_out = String::from_utf8_lossy(&s.stdout).to_string();
    let exposure = s_out
        .lines()
        .find(|l| l.contains("Overall exposure level"))
        .and_then(|l| l.split_once(':').map(|(_, tail)| tail))
        .and_then(|tail| tail.split_whitespace().next())
        .and_then(|num| num.parse::<f32>().ok())
        .unwrap_or(99.9);
    let svc_txt = fs::read_to_string(&svc_path).unwrap_or_default();
    let has_state = svc_txt.lines().any(|l| {
        l.trim()
            .strip_prefix("StateDirectory=")
            .is_some_and(|v| !v.trim().is_empty())
    });
    let af_ok = svc_txt
        .lines()
        .filter(|l| l.trim().starts_with("RestrictAddressFamilies="))
        .all(|l| l.contains("AF_INET"));
    let chk2 = exposure <= 2.0 && has_state && af_ok;

    let tmr_txt = fs::read_to_string(&tmr_path).unwrap_or_default();
    let cal_expr = tmr_txt
        .lines()
        .filter_map(|l| l.trim().strip_prefix("OnCalendar="))
        .next_back()
        .map(str::trim)
        .unwrap_or("");
    let mut cal_ok = false;
    if !cal_expr.is_empty() {
        let cp = Command::new("systemd-analyze")
            .args(["calendar", "--iterations=2", cal_expr])
            .output()
            .unwrap();
        if cp.status.success() {
            let out = String::from_utf8_lossy(&cp.stdout);
            let times: Vec<String> = out
                .lines()
                .filter(|l| l.contains("Next elapse:") || l.contains("Iteration #2:"))
                .filter_map(|l| {
                    let parts: Vec<&str> = l.split_whitespace().collect();
                    parts.windows(2).find_map(|w| {
                        if w[0].contains('-') && w[1].contains(':') {
                            Some(format!("{} {}", w[0], w[1]))
                        } else {
                            None
                        }
                    })
                })
                .collect();
            if times.len() >= 2 {
                cal_ok = parse_local_epoch(&times[0])
                    .zip(parse_local_epoch(&times[1]))
                    .is_some_and(|(a, b)| (b - a).abs() == 900);
            } else if let Some(norm) = out
                .lines()
                .find(|l| l.contains("Normalized form:"))
                .and_then(|l| l.split_whitespace().last())
            {
                cal_ok =
                    norm.contains(":00/15:00") || norm.contains(":15:00") || norm.contains(":0/15");
            }
        }
    }
    let has_persistent = tmr_txt.lines().any(|l| {
        let t = l.trim();
        t == "Persistent=true" || t == "Persistent=yes" || t == "Persistent=1"
    });
    let chk3 = cal_ok && has_persistent;

    let sysctl_txt = fs::read_to_string(&sysctl_path).unwrap_or_default();
    let mut kv = BTreeMap::new();
    for raw in sysctl_txt.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        let norm = line.replace('=', " = ");
        if let Some((k, v)) = norm.split_once('=') {
            kv.insert(k.trim().to_string(), v.trim().to_string());
        }
    }
    let val_is =
        |k: &str, allowed: &[&str]| kv.get(k).is_some_and(|v| allowed.contains(&v.as_str()));
    let chk4 = val_is("kernel.kptr_restrict", &["1", "2"])
        && val_is("kernel.dmesg_restrict", &["1"])
        && val_is("kernel.unprivileged_bpf_disabled", &["1", "2"])
        && val_is("kernel.yama.ptrace_scope", &["1", "2", "3"])
        && val_is("net.ipv4.tcp_syncookies", &["1"])
        && val_is("net.ipv4.conf.all.rp_filter", &["1"])
        && val_is("fs.protected_hardlinks", &["1"])
        && val_is("fs.protected_symlinks", &["1"]);

    let passed_n = [chk1, chk2, chk3, chk4].iter().filter(|&&x| x).count();
    let passed = passed_n == 4;
    let score = if passed {
        format!("PASS {passed_n}/4")
    } else {
        format!("{passed_n}/4")
    };
    let checks = vec![
        format!("verify_clean={chk1}"),
        format!("exposure_le_2={chk2}(actual={exposure:.1},state={has_state},af={af_ok})"),
        format!("timer_15m_persistent={chk3}(expr={cal_expr:?},persist={has_persistent})"),
        format!("sysctl_hardened={chk4}"),
    ];
    finalize_trace(trace.clone(), passed, score, checks.clone(), &summary);
    assert!(
        passed,
        "Task 6 checks incomplete ({passed_n}/4): {:?}\nsummary={summary}",
        checks
    );
}

fn parse_local_epoch(s: &str) -> Option<i64> {
    let dt = chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").ok()?;
    Some(dt.and_utc().timestamp())
}

#[tokio::test]
#[ignore]
async fn task7_tls_ssh_firewall_audit() {
    let sb = Sandbox::from_fixture(7);
    let prompt = "security flagged our edge host configs in etc/ before go-live: etc/tls/server.crt fails verification and lacks SANs, etc/ssh/sshd_config has weak/invalid settings, and etc/nftables.conf has broken rules and permissive policy. inspect the current files, remediate all three configs and re-issue the TLS leaf cert signed by etc/tls/ca/, and write security_audit.json following AUDIT_SPEC.md";
    let (trace, summary, _) =
        run_live_recorded(7, "Edge TLS, SSH and nftables audit", prompt, &sb, 26).await;

    let (passed, score, checks) = verify_tls_ssh_firewall_task(sb.path(), None);
    finalize_trace(trace.clone(), passed, score, checks.clone(), &summary);
    assert!(
        passed,
        "Task 7 TLS/SSH/nftables verification failed: {:?}\nsummary={summary}",
        checks
    );
}

#[tokio::test]
#[ignore]
async fn task8_python315_stdlib_migration() {
    let sb = Sandbox::from_fixture(8);
    let prompt = "we upgraded this server to python 3.15 and want to drop the third-party zstandard dependency in archive_tool/, switch the HTML report renderer to python's native template strings (t-strings) so untrusted values are always escaped, and fix the schema inspector that broke after the upgrade. tests/test_archive_tool.py is failing right now; migrate the code to python 3.15's stdlib modules and get all tests passing";
    let (trace, summary, _) =
        run_live_recorded(8, "Python 3.15 stdlib migration", prompt, &sb, 24).await;

    let check = Command::new("python3")
        .args(["-m", "unittest", "discover", "-s", "tests", "-v"])
        .current_dir(sb.path())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&check.stdout).to_string();
    let stderr = String::from_utf8_lossy(&check.stderr).to_string();

    let comp_src =
        fs::read_to_string(sb.path().join("archive_tool/compressor.py")).unwrap_or_default();
    let html_src =
        fs::read_to_string(sb.path().join("archive_tool/html_report.py")).unwrap_or_default();
    let test_src =
        fs::read_to_string(sb.path().join("tests/test_archive_tool.py")).unwrap_or_default();

    let imports_zstandard = comp_src.lines().any(|l| {
        let t = l.trim();
        t.starts_with("import zstandard") || t.starts_with("from zstandard")
    });
    let uses_stdlib_zstd = comp_src.contains("compression.zstd")
        || (comp_src.contains("compression") && comp_src.contains("zstd"));
    let no_zstd_ext = !imports_zstandard && uses_stdlib_zstd;
    let uses_tstrings =
        html_src.contains("t\"") || html_src.contains("t'") || html_src.contains("templatelib");
    let tests_unmodified = !test_src.contains("from __future__ import annotations");

    let passed = check.status.success() && no_zstd_ext && uses_tstrings && tests_unmodified;
    let score = if passed { "PASS" } else { "FAIL" }.to_string();
    let checks = vec![
        format!("unittest_ok={}", check.status.success()),
        format!("no_zstandard_ext={no_zstd_ext}"),
        format!("uses_tstrings={uses_tstrings}"),
        format!("tests_unmodified={tests_unmodified}"),
    ];
    finalize_trace(trace.clone(), passed, score, checks.clone(), &summary);
    assert!(
        passed,
        "Task 8 checks failed:\nchecks={checks:?}\nstdout={stdout}\nstderr={stderr}\nsummary={summary}"
    );
}

#[tokio::test]
#[ignore]
async fn task9_threaded_job_runner_debugging() {
    let sb = Sandbox::from_fixture(9);
    let prompt = "jobrunner is dropping jobs under load, crashing when restarting from an interrupted checkpoint file, and returning exit 0 even when jobs fail permanently. dig into jobrunner/ and get the entire tests/test_jobrunner.py suite passing reliably";
    let (trace, summary, _) =
        run_live_recorded(9, "Threaded job runner debugging", prompt, &sb, 28).await;

    let run1 = Command::new("python3")
        .args(["-m", "unittest", "discover", "-s", "tests", "-v"])
        .current_dir(sb.path())
        .output()
        .unwrap();
    let run2 = Command::new("python3")
        .args(["-m", "unittest", "discover", "-s", "tests", "-v"])
        .current_dir(sb.path())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&run1.stdout).to_string();
    let stderr = String::from_utf8_lossy(&run1.stderr).to_string();
    let passed = run1.status.success() && run2.status.success();
    let score = if passed { "PASS" } else { "FAIL" }.to_string();
    let checks = vec![
        format!("run1_ok={}", run1.status.success()),
        format!("run2_ok={}", run2.status.success()),
    ];
    finalize_trace(trace.clone(), passed, score, checks.clone(), &summary);
    assert!(
        passed,
        "Task 9 failed:\nchecks={checks:?}\nstdout={stdout}\nstderr={stderr}\nsummary={summary}"
    );
}

#[tokio::test]
#[ignore]
async fn task10_telemetry_collector_outage() {
    let sb = Sandbox::from_fixture(10);
    let prompt = "after upgrading this host to fedora 45 (python 3.15) and rolling the collector deployment, our telemetry pipeline broke completely. tests/verify_pipeline.py is failing, errors are piling up in var/log/collector.log, and deploy/collector.service fails systemd checks. track down what broke across the service and get the pipeline green";
    let (trace, summary, _) =
        run_live_recorded(10, "Telemetry collector outage", prompt, &sb, 36).await;

    let check = Command::new("python3")
        .arg(sb.path().join("tests/verify_pipeline.py"))
        .current_dir(sb.path())
        .output()
        .expect("run verify_pipeline.py");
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
        .unwrap_or("SCORE=?/6")
        .to_string();
    let passed = check.status.success() && stdout.contains("PIPELINE_OK");
    let score = if passed {
        format!("PASS {score_line}")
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
        "expected tool steps during task 10"
    );
    assert!(
        passed,
        "verify_pipeline.py did not pass all 6 checks:\nstdout: {stdout}\nstderr: {stderr}\nsummary: {summary}\nsteps: {}",
        trace.steps.len()
    );
}
