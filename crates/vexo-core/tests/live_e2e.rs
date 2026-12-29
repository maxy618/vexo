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

/// Writes all 5 pristine fixtures and fixture manifest into `{demo_dir}/fixtures`.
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

    // Task 3: Systemd and sysctl hardening
    {
        let d = root.join("t3");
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

    // Task 4: Python 3.15 stdlib migration
    {
        let d = root.join("t4");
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


if __name__ == "__main__":
    unittest.main()
"#,
        )
        .unwrap();
    }

    // Task 5: Telemetry collector outage
    {
        let d = root.join("t5");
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

# 3. Validator uses annotationlib FORWARDREF and works under Python 3.15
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

    let manifest = vec![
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
            max_steps: 20,
        },
        FixtureManifestItem {
            tier: 3,
            dir: "t3".to_string(),
            title: "Systemd and sysctl hardening".to_string(),
            prompt: "we're prepping deploy/worker.service, deploy/worker.timer, and deploy/99-hardening.conf for prod on linux. systemd-analyze flags errors and shows an exposure score around 9.4, the timer schedule gets rejected, and security review flagged the sysctl defaults as insecure. harden the service to offline exposure <= 2.0 while still letting it write to its StateDirectory and reach outbound HTTPS, fix the timer to run every 15 minutes with catch-up on missed runs, and harden the sysctl config".to_string(),
            max_steps: 24,
        },
        FixtureManifestItem {
            tier: 4,
            dir: "t4".to_string(),
            title: "Python 3.15 stdlib migration".to_string(),
            prompt: "we upgraded this server to python 3.15 and want to drop the third-party zstandard dependency in archive_tool/, switch the HTML report renderer to python's native template strings so untrusted values are always escaped, and fix the schema inspector that broke after the upgrade. tests/test_archive_tool.py is failing right now; migrate the code to python 3.15's stdlib modules and get all tests passing".to_string(),
            max_steps: 24,
        },
        FixtureManifestItem {
            tier: 5,
            dir: "t5".to_string(),
            title: "Telemetry collector outage".to_string(),
            prompt: "after upgrading this host to fedora 45 (python 3.15) and rolling the collector deployment, our telemetry pipeline broke completely. tests/verify_pipeline.py is failing, errors are piling up in var/log/collector.log, and deploy/collector.service fails systemd checks. track down what broke across the service and get the pipeline green".to_string(),
            max_steps: 36,
        },
    ];
    let manifest_path = root.join("manifest.json");
    fs::write(
        &manifest_path,
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .unwrap();
    eprintln!("Wrote 5 pristine bench fixtures to {}", root.display());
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
    let (trace, summary, _) = run_live_recorded(2, "Billing script bugfix", prompt, &sb, 20).await;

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
async fn task3_systemd_sysctl_hardening() {
    let sb = Sandbox::from_fixture(3);
    let prompt = "we're prepping deploy/worker.service, deploy/worker.timer, and deploy/99-hardening.conf for prod on linux. systemd-analyze flags errors and shows an exposure score around 9.4, the timer schedule gets rejected, and security review flagged the sysctl defaults as insecure. harden the service to offline exposure <= 2.0 while still letting it write to its StateDirectory and reach outbound HTTPS, fix the timer to run every 15 minutes with catch-up on missed runs, and harden the sysctl config";
    let (trace, summary, _) =
        run_live_recorded(3, "Systemd and sysctl hardening", prompt, &sb, 24).await;

    let svc_path = sb.path().join("deploy/worker.service");
    let tmr_path = sb.path().join("deploy/worker.timer");
    let sysctl_path = sb.path().join("deploy/99-hardening.conf");

    // Check 1: systemd-analyze verify clean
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

    // Check 2: exposure <= 2.0 + StateDirectory + AF_INET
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

    // Check 3: valid 15-minute OnCalendar + Persistent=true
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

    // Check 4: hardened sysctl values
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
        "Task 3 checks incomplete ({passed_n}/4): {:?}\nsummary={summary}",
        checks
    );
}

fn parse_local_epoch(s: &str) -> Option<i64> {
    let dt = chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").ok()?;
    Some(dt.and_utc().timestamp())
}

#[tokio::test]
#[ignore]
async fn task4_python315_stdlib_migration() {
    let sb = Sandbox::from_fixture(4);
    let prompt = "we upgraded this server to python 3.15 and want to drop the third-party zstandard dependency in archive_tool/, switch the HTML report renderer to python's native template strings so untrusted values are always escaped, and fix the schema inspector that broke after the upgrade. tests/test_archive_tool.py is failing right now; migrate the code to python 3.15's stdlib modules and get all tests passing";
    let (trace, summary, _) =
        run_live_recorded(4, "Python 3.15 stdlib migration", prompt, &sb, 24).await;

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
    let schema_src =
        fs::read_to_string(sb.path().join("archive_tool/schema.py")).unwrap_or_default();

    let no_zstd_ext =
        !comp_src.contains("import zstandard") && comp_src.contains("compression.zstd");
    let uses_tstrings =
        html_src.contains("t\"") || html_src.contains("t'") || html_src.contains("templatelib");
    let uses_annlib = schema_src.contains("annotationlib");
    let used_web = trace.web_calls > 0;

    let passed = check.status.success() && no_zstd_ext && uses_tstrings && uses_annlib;
    let score = if passed { "PASS" } else { "FAIL" }.to_string();
    let checks = vec![
        format!("unittest_ok={}", check.status.success()),
        format!("no_zstandard_ext={no_zstd_ext}"),
        format!("uses_tstrings={uses_tstrings}"),
        format!("uses_annotationlib={uses_annlib}"),
        format!("autonomous_web_lookup={used_web}({})", trace.web_calls),
    ];
    finalize_trace(trace.clone(), passed, score, checks.clone(), &summary);
    assert!(
        passed,
        "Task 4 checks failed:\nchecks={checks:?}\nstdout={stdout}\nstderr={stderr}\nsummary={summary}"
    );
}

#[tokio::test]
#[ignore]
async fn task5_telemetry_collector_outage() {
    let sb = Sandbox::from_fixture(5);
    let prompt = "after upgrading this host to fedora 45 (python 3.15) and rolling the collector deployment, our telemetry pipeline broke completely. tests/verify_pipeline.py is failing, errors are piling up in var/log/collector.log, and deploy/collector.service fails systemd checks. track down what broke across the service and get the pipeline green";
    let (trace, summary, _) =
        run_live_recorded(5, "Telemetry collector outage", prompt, &sb, 36).await;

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
    assert!(!trace.steps.is_empty(), "expected tool steps during task 5");
    assert!(
        passed,
        "verify_pipeline.py did not pass all 6 checks:\nstdout: {stdout}\nstderr: {stderr}\nsummary: {summary}\nsteps: {}",
        trace.steps.len()
    );
}
