use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;
use tokio::process::Command;
use tokio::sync::mpsc;

use vexo_protocol::{AgentEvent, CancelFlag, TodoItem};

use crate::agent::extract_todo_items;
use crate::config::Config;
use crate::config_patch::{self, ConfigAction, ConfigPatchOp};
use crate::contract::VerificationContract;
use crate::ctx_store::CtxStore;
use crate::desktop::{self, DesktopActRequest};
use crate::files;
use crate::llm;
use crate::local_docs;
use crate::os_telemetry;
use crate::skills::SkillRegistry;
use crate::sys_search;
use crate::terminal_ctx;
use crate::tools;
use crate::undo::UndoStore;
use crate::web;

const MAX_BRIDGE_CALLS: usize = 500;
const MAX_PIPE_BYTES: usize = 4 * 1024 * 1024;

static BRIDGE_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeLanguage {
    Python,
    Bash,
}

impl CodeLanguage {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "python" | "py" | "python3" => Some(Self::Python),
            "bash" | "sh" | "shell" => Some(Self::Bash),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Python => "python",
            Self::Bash => "bash",
        }
    }
}

pub fn normalize_language(language: CodeLanguage, code: &str) -> CodeLanguage {
    if language != CodeLanguage::Bash {
        return language;
    }
    let first = code
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'));
    let Some(line) = first else {
        return language;
    };
    let is_py_import = (line.starts_with("from ") && line.contains(" import "))
        || line
            .strip_prefix("import ")
            .and_then(|rest| {
                rest.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                    .next()
            })
            .is_some_and(|tok| {
                !tok.is_empty() && !tok.chars().next().unwrap_or('0').is_ascii_digit()
            });
    if is_py_import {
        CodeLanguage::Python
    } else {
        language
    }
}

fn kill_process_group(pid: Option<u32>) {
    if let Some(p) = pid
        && p > 0
    {
        unsafe {
            libc::kill(-(p as i32), libc::SIGKILL);
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct CodeBridgeStats {
    pub total_calls: usize,
    pub file_calls: usize,
    pub find_calls: usize,
    pub bash_calls: usize,
    pub web_calls: usize,
    pub ctx_calls: usize,
    pub logs_calls: usize,
    pub todo_calls: usize,
    pub modified_files: Vec<vexo_protocol::FileChange>,
}

impl CodeBridgeStats {
    pub fn summary(&self) -> String {
        if self.total_calls == 0 {
            return String::new();
        }
        let mut parts = Vec::new();
        if self.file_calls > 0 {
            parts.push(format!("file×{}", self.file_calls));
        }
        if self.find_calls > 0 {
            parts.push(format!("find×{}", self.find_calls));
        }
        if self.bash_calls > 0 {
            parts.push(format!("bash×{}", self.bash_calls));
        }
        if self.web_calls > 0 {
            parts.push(format!("web×{}", self.web_calls));
        }
        if self.ctx_calls > 0 {
            parts.push(format!("ctx×{}", self.ctx_calls));
        }
        if self.logs_calls > 0 {
            parts.push(format!("logs×{}", self.logs_calls));
        }
        if self.todo_calls > 0 {
            parts.push(format!("todo×{}", self.todo_calls));
        }
        parts.join(", ")
    }
}

#[derive(Debug, Clone)]
pub struct CodeExecResult {
    pub exit_code: Option<i32>,
    pub output: String,
    pub timed_out: bool,
    pub cancelled: bool,
    pub stats: CodeBridgeStats,
}

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn format_code_preview(code: &str, max_lines: usize) -> String {
    let mut lines: Vec<String> = code
        .lines()
        .take(max_lines)
        .enumerate()
        .map(|(idx, line)| format!("{:>3} | {}", idx + 1, line))
        .collect();
    let total = code.lines().count();
    if total > max_lines {
        lines.push(format!("... ({} more lines)", total - max_lines));
    }
    lines.join("\n")
}

pub struct CodeModeContext<'a> {
    pub config: &'a Config,
    pub client: &'a reqwest::Client,
    pub ctx_store: &'a mut CtxStore,
    pub todos: &'a mut Vec<TodoItem>,
    pub contract: &'a mut Option<VerificationContract>,
    pub event_tx: &'a mpsc::UnboundedSender<AgentEvent>,
    pub cancel: &'a CancelFlag,
    pub active_model: &'a str,
    pub skill_registry: &'a SkillRegistry,
    pub loaded_skills: &'a mut Vec<String>,
    pub pending_images: &'a mut Vec<String>,
    pub undo: Option<(&'a UndoStore, i64, usize)>,
    pub step_id: usize,
    pub guard_approved: bool,
}

pub async fn run_code_mode(
    language: CodeLanguage,
    code: &str,
    timeout_secs: u64,
    ctx: &mut CodeModeContext<'_>,
) -> Result<CodeExecResult> {
    let language = normalize_language(language, code);
    let work_dir = create_bridge_dir()?;
    let _guard = TempDirGuard(work_dir.clone());

    let token = generate_token();
    let sock_path = work_dir.join("bridge.sock");
    let listener =
        UnixListener::bind(&sock_path).context("failed to bind code-mode bridge socket")?;
    let _ = std::fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o600));

    let env_script = work_dir.join("vexo_env.sh");
    std::fs::write(&env_script, VEXO_ENV_SH).context("failed to write bash bridge helper")?;

    if language == CodeLanguage::Python {
        let py_helper = work_dir.join("vexo.py");
        std::fs::write(&py_helper, VEXO_PY).context("failed to write python bridge SDK")?;
        mount_skills(&work_dir, ctx.skill_registry, ctx.loaded_skills);
    }

    let script_path = match language {
        CodeLanguage::Python => work_dir.join("script.py"),
        CodeLanguage::Bash => work_dir.join("script.sh"),
    };
    std::fs::write(&script_path, code).context("failed to write execute script")?;

    let mut cmd = match language {
        CodeLanguage::Python => {
            let mut c = Command::new("python3");
            c.arg("-u").arg(&script_path);
            let mut paths: Vec<String> = vec![work_dir.display().to_string()];
            if let Ok(cwd) = std::env::current_dir() {
                paths.push(cwd.display().to_string());
            }
            for slug in ctx.loaded_skills.iter() {
                if let Some(sp) = SkillRegistry::skill_venv_site_packages(slug) {
                    paths.push(sp.display().to_string());
                }
            }
            if let Ok(existing) = std::env::var("PYTHONPATH")
                && !existing.is_empty()
            {
                paths.push(existing);
            }
            c.env("PYTHONPATH", paths.join(":"));
            c.env("PYTHONDONTWRITEBYTECODE", "1");
            c.env("PYTHONUNBUFFERED", "1");
            c
        }
        CodeLanguage::Bash => {
            let mut c = Command::new("bash");
            c.arg(&script_path);
            c.env("BASH_ENV", &env_script);
            c
        }
    };

    cmd.env("VEXO_BRIDGE_SOCK", &sock_path)
        .env("VEXO_BRIDGE_TOKEN", &token)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);

    let mut child = cmd.spawn().context("failed to spawn execute script")?;
    let child_pid = child.id();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let out_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(s) = stdout {
            let mut reader = BufReader::new(s);
            let mut chunk = [0u8; 4096];
            loop {
                match tokio::io::AsyncReadExt::read(&mut reader, &mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if buf.len() < MAX_PIPE_BYTES {
                            let take = n.min(MAX_PIPE_BYTES - buf.len());
                            buf.extend_from_slice(&chunk[..take]);
                        }
                    }
                }
            }
        }
        String::from_utf8_lossy(&buf).to_string()
    });

    let err_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(s) = stderr {
            let mut reader = BufReader::new(s);
            let mut chunk = [0u8; 4096];
            loop {
                match tokio::io::AsyncReadExt::read(&mut reader, &mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if buf.len() < MAX_PIPE_BYTES {
                            let take = n.min(MAX_PIPE_BYTES - buf.len());
                            buf.extend_from_slice(&chunk[..take]);
                        }
                    }
                }
            }
        }
        String::from_utf8_lossy(&buf).to_string()
    });

    let timeout_s = timeout_secs.clamp(5, 600);
    let deadline = Instant::now() + Duration::from_secs(timeout_s);
    let mut stats = CodeBridgeStats::default();
    let mut exit_code: Option<i32> = None;
    let mut timed_out = false;
    let mut cancelled = false;
    let mut cancel_tick = tokio::time::interval(Duration::from_millis(150));
    cancel_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            res = child.wait() => {
                if let Ok(status) = res {
                    exit_code = status.code();
                }
                break;
            }
            conn = listener.accept() => {
                if let Ok((stream, _)) = conn {
                    let response = handle_bridge_connection(
                        stream,
                        &token,
                        &work_dir,
                        &mut stats,
                        ctx,
                    ).await;
                    let _ = response;
                }
            }
            _ = cancel_tick.tick() => {
                if ctx.cancel.is_cancelled() {
                    cancelled = true;
                    kill_process_group(child_pid);
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    break;
                }
                if Instant::now() >= deadline {
                    timed_out = true;
                    kill_process_group(child_pid);
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    break;
                }
            }
        }
    }

    if timed_out || cancelled {
        kill_process_group(child_pid);
    }

    let stdout_text = match tokio::time::timeout(Duration::from_secs(2), out_task).await {
        Ok(Ok(s)) => s,
        Ok(Err(_)) => String::new(),
        Err(_) => String::new(),
    };
    let stderr_text = match tokio::time::timeout(Duration::from_secs(2), err_task).await {
        Ok(Ok(s)) => s,
        Ok(Err(_)) => String::new(),
        Err(_) => String::new(),
    };
    let mut output = stdout_text;
    if !stderr_text.is_empty() {
        if !output.is_empty() && !output.ends_with('\n') {
            output.push('\n');
        }
        output.push_str(&stderr_text);
    }
    if timed_out {
        if !output.is_empty() && !output.ends_with('\n') {
            output.push('\n');
        }
        output.push_str(&format!("execute timed out after {timeout_s}s\n"));
    } else if cancelled {
        if !output.is_empty() && !output.ends_with('\n') {
            output.push('\n');
        }
        output.push_str("execute cancelled by user\n");
    }

    Ok(CodeExecResult {
        exit_code,
        output,
        timed_out,
        cancelled,
        stats,
    })
}

async fn handle_bridge_connection(
    stream: tokio::net::UnixStream,
    expected_token: &str,
    work_dir: &Path,
    stats: &mut CodeBridgeStats,
    ctx: &mut CodeModeContext<'_>,
) -> Result<()> {
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    let req: Value = match serde_json::from_str(line.trim()) {
        Ok(v) => v,
        Err(e) => {
            write_json_line(
                &mut write_half,
                &json!({"ok": false, "error": format!("invalid bridge JSON: {e}")}),
            )
            .await?;
            return Ok(());
        }
    };

    let token = req.get("token").and_then(Value::as_str).unwrap_or("");
    if token != expected_token {
        write_json_line(
            &mut write_half,
            &json!({"ok": false, "error": "unauthorized bridge call"}),
        )
        .await?;
        return Ok(());
    }

    if stats.total_calls >= MAX_BRIDGE_CALLS {
        write_json_line(
            &mut write_half,
            &json!({"ok": false, "error": format!("bridge call limit ({MAX_BRIDGE_CALLS}) exceeded")}),
        )
        .await?;
        return Ok(());
    }

    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
    let resp = dispatch_bridge_call(method, &params, work_dir, stats, ctx).await;
    let _ = ctx.event_tx.send(AgentEvent::BridgeProgress {
        step_id: ctx.step_id,
        summary: format!("{method} ({})", stats.summary()),
    });
    write_json_line(&mut write_half, &resp).await?;
    Ok(())
}

async fn write_json_line(
    writer: &mut tokio::net::unix::OwnedWriteHalf,
    value: &Value,
) -> Result<()> {
    let mut s = serde_json::to_string(value)?;
    s.push('\n');
    writer.write_all(s.as_bytes()).await?;
    writer.flush().await?;
    Ok(())
}

async fn dispatch_bridge_call(
    method: &str,
    params: &Value,
    work_dir: &Path,
    stats: &mut CodeBridgeStats,
    ctx: &mut CodeModeContext<'_>,
) -> Value {
    match method {
        "read_file" => {
            stats.total_calls += 1;
            stats.file_calls += 1;
            let path = params.get("path").and_then(Value::as_str).unwrap_or("");
            if !ctx.guard_approved {
                let guard_ctx = crate::guard::GuardContext::from_env();
                let candidate =
                    crate::guard::policy::expand_path(path, &guard_ctx.cwd, &guard_ctx.home);
                let resolved = crate::guard::policy::resolve_symlinks_best_effort(&candidate);
                if crate::guard::policy::is_secret_path(&crate::guard::policy::path_to_string(
                    &resolved,
                )) {
                    return json!({"ok": false, "error": "read_file blocked: confirmation required for secret path"});
                }
            }
            let start_line = params
                .get("start_line")
                .and_then(Value::as_u64)
                .map(|v| v as usize);
            let end_line = params
                .get("end_line")
                .and_then(Value::as_u64)
                .map(|v| v as usize);
            let numbered = params
                .get("numbered")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let res = if numbered {
                files::read_file_lines(path, start_line, end_line)
            } else {
                files::read_file_raw(path, start_line, end_line)
            };
            match res {
                Ok(text) => json!({"ok": true, "result": text}),
                Err(e) => json!({"ok": false, "error": e.to_string()}),
            }
        }
        "edit_file" => {
            stats.total_calls += 1;
            stats.file_calls += 1;
            let path = params.get("path").and_then(Value::as_str).unwrap_or("");
            let target = params.get("target").and_then(Value::as_str);
            let replacement = match params.get("replacement").or_else(|| params.get("content")) {
                Some(Value::String(s)) => s.clone(),
                Some(v @ (Value::Object(_) | Value::Array(_))) => {
                    format!("{}\n", serde_json::to_string_pretty(v).unwrap_or_default())
                }
                Some(Value::Null) | None => {
                    return json!({"ok": false, "error": "edit_file error: missing 'replacement' string"});
                }
                Some(v) => v.to_string(),
            };
            let replace_all = params
                .get("replace_all")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let create = params
                .get("create")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                || params
                    .get("overwrite")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
            let symbol = params.get("symbol").and_then(Value::as_str);
            let start_line = params
                .get("start_line")
                .and_then(Value::as_u64)
                .map(|v| v as usize);
            let end_line = params
                .get("end_line")
                .and_then(Value::as_u64)
                .map(|v| v as usize);
            if path.is_empty() {
                return json!({"ok": false, "error": "edit_file error: path is empty"});
            }
            if !ctx.guard_approved {
                let guard_ctx = crate::guard::GuardContext::from_env();
                if crate::guard::policy::path_requires_confirmation(
                    path,
                    &guard_ctx.cwd,
                    &guard_ctx.home,
                ) {
                    return json!({"ok": false, "error": format!("edit_file blocked: confirmation required for {path}")});
                }
            }
            let req = files::EditRequest {
                path,
                target,
                replacement: &replacement,
                replace_all,
                create,
                symbol,
                start_line,
                end_line,
            };
            match files::plan_edit_smart(&req) {
                Ok(plan) => {
                    let existed = plan.existed;
                    let changes_count = plan.changes_count;
                    let diff_preview = plan.diff_preview.clone();
                    let path_disp = plan.path.display().to_string();
                    let before = snapshot_file(&plan.path);
                    match files::apply_edit(&plan) {
                        Ok(out) => {
                            record_undo_change(ctx.undo, &plan.path, before, &out);
                            let mut added = 0usize;
                            let mut removed = 0usize;
                            let mut diff_lines = Vec::new();
                            for line in diff_preview.lines() {
                                let t = line.trim_start();
                                if t.starts_with('+') {
                                    added += 1;
                                } else if t.starts_with('-') {
                                    removed += 1;
                                }
                                if diff_lines.len() < 4
                                    && (t.starts_with('+') || t.starts_with('-'))
                                {
                                    diff_lines.push(line.to_string());
                                }
                            }
                            if added == 0 && removed == 0 {
                                added = changes_count;
                            }
                            stats.modified_files.push(vexo_protocol::FileChange {
                                path: path_disp,
                                added,
                                removed,
                                created: !existed,
                                diff_lines,
                            });
                            json!({"ok": true, "result": out})
                        }
                        Err(e) => json!({"ok": false, "error": format!("edit_file error: {e}")}),
                    }
                }
                Err(e) => json!({"ok": false, "error": format!("edit_file error: {e}")}),
            }
        }
        "patch_config" => {
            stats.total_calls += 1;
            stats.file_calls += 1;
            let path = params.get("path").and_then(Value::as_str).unwrap_or("");
            if !path.is_empty() && !ctx.guard_approved {
                let guard_ctx = crate::guard::GuardContext::from_env();
                if crate::guard::policy::path_requires_confirmation(
                    path,
                    &guard_ctx.cwd,
                    &guard_ctx.home,
                ) {
                    return json!({"ok": false, "error": format!("patch_config blocked: confirmation required for {path}")});
                }
            }
            let format = params.get("format").and_then(Value::as_str);
            let ops_arr = params
                .get("ops")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let mut ops = Vec::new();
            for o in ops_arr {
                let key = o
                    .get("key")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let action = match ConfigAction::parse(
                    o.get("action").and_then(Value::as_str).unwrap_or("set"),
                ) {
                    Ok(a) => a,
                    Err(e) => return json!({"ok": false, "error": e.to_string()}),
                };
                ops.push(ConfigPatchOp {
                    section: o.get("section").and_then(Value::as_str).map(str::to_string),
                    key,
                    value: o.get("value").and_then(Value::as_str).map(str::to_string),
                    action,
                });
            }
            match config_patch::plan_config_patch(path, format, &ops) {
                Ok(plan) => {
                    let existed = plan.existed;
                    let changes_count = plan.changes_count;
                    let diff_preview = plan.diff_preview.clone();
                    let path_disp = plan.path.display().to_string();
                    let before = snapshot_file(&plan.path);
                    match files::apply_edit(&plan) {
                        Ok(out) => {
                            record_undo_change(ctx.undo, &plan.path, before, &out);
                            let mut added = 0usize;
                            let mut removed = 0usize;
                            let mut diff_lines = Vec::new();
                            for line in diff_preview.lines() {
                                let t = line.trim_start();
                                if t.starts_with('+') {
                                    added += 1;
                                } else if t.starts_with('-') {
                                    removed += 1;
                                }
                                if diff_lines.len() < 4
                                    && (t.starts_with('+') || t.starts_with('-'))
                                {
                                    diff_lines.push(line.to_string());
                                }
                            }
                            if added == 0 && removed == 0 {
                                added = changes_count;
                            }
                            stats.modified_files.push(vexo_protocol::FileChange {
                                path: path_disp,
                                added,
                                removed,
                                created: !existed,
                                diff_lines,
                            });
                            json!({"ok": true, "result": out})
                        }
                        Err(e) => json!({"ok": false, "error": format!("patch_config error: {e}")}),
                    }
                }
                Err(e) => json!({"ok": false, "error": format!("patch_config error: {e}")}),
            }
        }
        "set_contract" => {
            stats.total_calls += 1;
            let criteria = params
                .get("criteria")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let check_cmd = params
                .get("check_cmd")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let check_python = params
                .get("check_python")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            if criteria.is_empty() {
                return json!({"ok": false, "error": "set_contract requires non-empty criteria"});
            }
            *ctx.contract = Some(VerificationContract {
                criteria,
                check_cmd,
                check_python,
                created_turn: 0,
            });
            json!({"ok": true, "result": "Contract saved outside context; runs on finish."})
        }
        "search_system" => {
            stats.total_calls += 1;
            stats.find_calls += 1;
            let mode = params
                .get("mode")
                .and_then(Value::as_str)
                .unwrap_or("files");
            let query = params.get("query").and_then(Value::as_str).unwrap_or("");
            let path = params.get("path").and_then(Value::as_str);
            let max_results = params
                .get("max_results")
                .and_then(Value::as_u64)
                .unwrap_or(20) as usize;
            match sys_search::search_system(mode, query, path, max_results) {
                Ok(text) => json!({"ok": true, "result": text}),
                Err(e) => json!({"ok": false, "error": e.to_string()}),
            }
        }
        "read_terminal" => {
            stats.total_calls += 1;
            stats.logs_calls += 1;
            let lines = params.get("lines").and_then(Value::as_u64).unwrap_or(40) as usize;
            let (source, text) = terminal_ctx::read_terminal_context(lines);
            json!({"ok": true, "result": format!("[source={source}]\n{text}")})
        }
        "run_shell" => {
            stats.total_calls += 1;
            stats.bash_calls += 1;
            let command = params
                .get("command")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if command.is_empty() {
                return json!({"ok": false, "error": "run_shell error: command is empty"});
            }
            if ctx.cancel.is_cancelled() {
                return json!({"ok": false, "error": "cancelled by user"});
            }
            let timeout = params
                .get("timeout_secs")
                .and_then(Value::as_u64)
                .unwrap_or(30);
            let guard_ctx = crate::guard::GuardContext::from_env();
            let decision = crate::guard::classify_command(command, &guard_ctx);
            if decision.verdict == crate::guard::Verdict::Block {
                return json!({
                    "ok": false,
                    "exit_code": Value::Null,
                    "timed_out": false,
                    "error": "blocked: dangerous command rejected by safety policy"
                });
            }
            if decision.verdict == crate::guard::Verdict::Confirm && !ctx.guard_approved {
                return json!({
                    "ok": false,
                    "exit_code": Value::Null,
                    "timed_out": false,
                    "error": "blocked: command requires explicit confirmation"
                });
            }
            match tools::run_shell_command(command, timeout.clamp(5, 600)).await {
                Ok(res) => json!({
                    "ok": res.exit_code == Some(0) && !res.timed_out,
                    "exit_code": res.exit_code,
                    "timed_out": res.timed_out,
                    "result": res.output,
                    "output": res.output,
                }),
                Err(e) => json!({"ok": false, "error": e.to_string()}),
            }
        }
        "web_search" => {
            stats.total_calls += 1;
            stats.web_calls += 1;
            let query = params.get("query").and_then(Value::as_str).unwrap_or("");
            let deep = params.get("deep").and_then(Value::as_bool).unwrap_or(false);
            let limit = params.get("limit").and_then(Value::as_u64).unwrap_or(6) as usize;
            match web::web_search(ctx.client, ctx.config, query, deep, limit).await {
                Ok(outcome) => json!({"ok": true, "result": outcome.corpus}),
                Err(e) => json!({"ok": false, "error": e.to_string()}),
            }
        }
        "web_fetch" => {
            stats.total_calls += 1;
            stats.web_calls += 1;
            let url = params.get("url").and_then(Value::as_str).unwrap_or("");
            let query = params.get("query").and_then(Value::as_str);
            let depth = params.get("depth").and_then(Value::as_u64).unwrap_or(1) as usize;
            match web::web_fetch(ctx.client, url, query, depth).await {
                Ok(text) => json!({"ok": true, "result": text}),
                Err(e) => json!({"ok": false, "error": e.to_string()}),
            }
        }
        "ctx_ingest" => {
            stats.total_calls += 1;
            stats.ctx_calls += 1;
            let label = params
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or("code_output.txt");
            let text = params.get("text").and_then(Value::as_str).unwrap_or("");
            match ctx.ctx_store.ingest_if_large(label, text) {
                Ok((digest, indexed)) => json!({"ok": true, "result": digest, "indexed": indexed}),
                Err(e) => json!({"ok": false, "error": e.to_string()}),
            }
        }
        "ctx_search" => {
            stats.total_calls += 1;
            stats.ctx_calls += 1;
            let query = params.get("query").and_then(Value::as_str).unwrap_or("");
            let source = params.get("source").and_then(Value::as_str);
            let limit = params.get("limit").and_then(Value::as_u64).unwrap_or(6) as usize;
            match ctx.ctx_store.search(query, source, limit) {
                Ok(text) => json!({"ok": true, "result": text}),
                Err(e) => json!({"ok": false, "error": e.to_string()}),
            }
        }
        "todo" => {
            stats.total_calls += 1;
            stats.todo_calls += 1;
            let items = extract_todo_items(params.get("items"));
            if items.is_empty() {
                return json!({"ok": false, "error": "todo error: pass non-empty items array"});
            }
            let done_n = items
                .iter()
                .filter(|t| t.status == vexo_protocol::TodoStatus::Done)
                .count();
            let total_n = items.len();
            *ctx.todos = items.clone();
            let _ = ctx.event_tx.send(AgentEvent::TodoUpdated(items));
            json!({"ok": true, "result": format!("todo {done_n}/{total_n} done")})
        }
        "load_skill" => {
            stats.total_calls += 1;
            let raw_name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if raw_name.is_empty() {
                return json!({"ok": false, "error": "load_skill error: name is required"});
            }
            let skill = ctx.skill_registry.get(raw_name).or_else(|| {
                let first_hit = ctx
                    .skill_registry
                    .search(raw_name, 1)
                    .ok()?
                    .lines()
                    .next()?
                    .strip_prefix('@')?
                    .split_whitespace()
                    .next()?
                    .to_string();
                ctx.skill_registry.get(&first_hit)
            });
            let Some(skill) = skill else {
                return json!({"ok": false, "error": format!("unknown skill '{raw_name}'")});
            };
            if !ctx.loaded_skills.iter().any(|s| s == &skill.name) {
                ctx.loaded_skills.push(skill.name.clone());
            }
            mount_skills(work_dir, ctx.skill_registry, ctx.loaded_skills);
            let text = ctx
                .skill_registry
                .format_loaded_skill(skill, ctx.config.supports_vision(ctx.active_model));
            json!({"ok": true, "result": text})
        }
        "inspect_os" => {
            stats.total_calls += 1;
            let since = params.get("since").and_then(Value::as_str).unwrap_or("15m");
            let focus = params.get("focus").and_then(Value::as_str);
            json!({
                "ok": true,
                "result": os_telemetry::inspect_os_delta(since, focus)
            })
        }
        "docs_local" => {
            stats.total_calls += 1;
            stats.find_calls += 1;
            let query = params.get("query").and_then(Value::as_str).unwrap_or("");
            let limit = params.get("limit").and_then(Value::as_u64).unwrap_or(8) as usize;
            match local_docs::search_local_docs(query, limit) {
                Ok(text) => json!({"ok": true, "result": text}),
                Err(e) => json!({"ok": false, "error": e.to_string()}),
            }
        }
        "inspect_image" => {
            stats.total_calls += 1;
            let path_str = params
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if path_str.is_empty() {
                return json!({"ok": false, "error": "inspect_image error: path is required"});
            }
            if !ctx.config.supports_vision(ctx.active_model) {
                return json!({
                    "ok": false,
                    "error": "Vision is not enabled for active model; rely on deterministic verify_* geometry/pixel telemetry."
                });
            }
            if ctx.pending_images.len() >= 4 {
                return json!({"ok": false, "error": "inspect_image limit (4 images per turn) reached"});
            }
            match llm::encode_image_data_uri(Path::new(path_str)) {
                Ok(uri) => {
                    ctx.pending_images.push(uri);
                    json!({"ok": true, "result": format!("Queued image {path_str} for visual inspection on next turn.")})
                }
                Err(e) => json!({"ok": false, "error": e.to_string()}),
            }
        }
        "desktop_map" => {
            stats.total_calls += 1;
            let app = params.get("app").and_then(Value::as_str);
            let max_elements = params
                .get("max_elements")
                .and_then(Value::as_u64)
                .unwrap_or(40) as usize;
            match desktop::desktop_map(app, max_elements) {
                Ok(text) => json!({"ok": true, "result": text}),
                Err(e) => json!({"ok": false, "error": e.to_string()}),
            }
        }
        "desktop_act" => {
            stats.total_calls += 1;
            let req = DesktopActRequest {
                action: params
                    .get("action")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                app: params
                    .get("app")
                    .and_then(Value::as_str)
                    .map(ToString::to_string),
                element_id: params.get("element_id").and_then(Value::as_u64),
                text: params
                    .get("text")
                    .and_then(Value::as_str)
                    .map(ToString::to_string),
                x: params.get("x").and_then(Value::as_i64),
                y: params.get("y").and_then(Value::as_i64),
                width: params.get("width").and_then(Value::as_i64),
                height: params.get("height").and_then(Value::as_i64),
                press_enter: params
                    .get("press_enter")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            };
            match desktop::desktop_act(&req) {
                Ok(text) => json!({"ok": true, "result": text}),
                Err(e) => json!({"ok": false, "error": e.to_string()}),
            }
        }
        "desktop_screenshot" => {
            stats.total_calls += 1;
            let target = params
                .get("target")
                .and_then(Value::as_str)
                .unwrap_or("screen");
            match desktop::desktop_screenshot(target) {
                Ok(shot) => {
                    let mut queued = false;
                    if ctx.config.supports_vision(ctx.active_model)
                        && ctx.pending_images.len() < 4
                        && let Ok(uri) = llm::encode_image_data_uri(&shot.path)
                    {
                        ctx.pending_images.push(uri);
                        queued = true;
                    }
                    json!({
                        "ok": true,
                        "result": format!(
                            "Saved {}x{} screenshot to {} (engine={}, vision_queued={queued}).",
                            shot.width.unwrap_or(0),
                            shot.height.unwrap_or(0),
                            shot.path.display(),
                            shot.engine
                        ),
                        "path": shot.path.display().to_string(),
                        "width": shot.width,
                        "height": shot.height,
                        "vision_queued": queued,
                    })
                }
                Err(e) => json!({"ok": false, "error": e.to_string()}),
            }
        }
        other => json!({"ok": false, "error": format!("unknown bridge method: {other}")}),
    }
}

fn snapshot_file(path: &Path) -> Option<(Vec<u8>, u32)> {
    use std::os::unix::fs::PermissionsExt;
    let meta = std::fs::metadata(path).ok()?;
    let bytes = std::fs::read(path).ok()?;
    Some((bytes, meta.permissions().mode() & 0o777))
}

fn record_undo_change(
    undo: Option<(&UndoStore, i64, usize)>,
    path: &Path,
    before: Option<(Vec<u8>, u32)>,
    _out: &str,
) {
    let Some((store, session_id, step_seq)) = undo else {
        return;
    };
    let after = snapshot_file(path);
    if let Ok(step_id) = store.begin_step(session_id, step_seq, "code", "Code Mode file edit") {
        let b_arg = before.as_ref().map(|(b, m)| (b.as_slice(), *m));
        let a_arg = after.as_ref().map(|(b, m)| (b.as_slice(), *m));
        let _ = store.record_file_change(session_id, step_id, path, b_arg, a_arg);
        let _ = store.prune_empty_step(step_id);
    }
}

fn mount_skills(work_dir: &Path, registry: &SkillRegistry, loaded_skills: &[String]) {
    for slug in loaded_skills {
        let Some(skill) = registry.get(slug) else {
            continue;
        };
        let safe: String = skill
            .name
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        if let Some(ref helper) = skill.helper_py {
            let _ = std::fs::write(work_dir.join(format!("vexo_skill_{safe}.py")), helper);
            let _ = std::fs::write(work_dir.join("vexo_skill.py"), helper);
        }
        if let Some(ref verify) = skill.verify_py {
            let _ = std::fs::write(work_dir.join("vexo_verify.py"), verify);
        }
    }
}

fn create_bridge_dir() -> Result<PathBuf> {
    let seq = BRIDGE_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let base = std::env::temp_dir().join(format!(
        "vexo-code-{}-{}-{}",
        std::process::id(),
        seq,
        nanos
    ));
    std::fs::create_dir_all(&base).context("failed to create code-mode temp dir")?;
    let _ = std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o700));
    Ok(base)
}

fn generate_token() -> String {
    let mut hasher = Sha256::new();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = BRIDGE_SEQ.fetch_add(1, Ordering::Relaxed);
    hasher.update(std::process::id().to_le_bytes());
    hasher.update(nanos.to_le_bytes());
    hasher.update(seq.to_le_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(32);
    for b in &digest[..16] {
        hex.push_str(&format!("{b:02x}"));
    }
    hex
}

const VEXO_ENV_SH: &str = r#"vexo_call() {
  local method="$1"
  local params="$2"
  if [ -z "$params" ]; then
    params="{}"
  fi
  python3 -c '
import json, os, socket, sys
method = sys.argv[1]
params = json.loads(sys.argv[2])
s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.connect(os.environ["VEXO_BRIDGE_SOCK"])
payload = json.dumps({"token": os.environ["VEXO_BRIDGE_TOKEN"], "method": method, "params": params}) + "\n"
s.sendall(payload.encode())
f = s.makefile("r", encoding="utf-8")
line = f.readline()
s.close()
print(line.rstrip("\n"))
' "$method" "$params"
}
"#;

const VEXO_PY: &str = r##"import json
import os
import socket


def _call(method, **params):
    sock_path = os.environ["VEXO_BRIDGE_SOCK"]
    token = os.environ["VEXO_BRIDGE_TOKEN"]
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.connect(sock_path)
    payload = json.dumps({"token": token, "method": method, "params": params}) + "\n"
    s.sendall(payload.encode("utf-8"))
    chunks = []
    while True:
        data = s.recv(65536)
        if not data:
            break
        chunks.append(data)
        if b"\n" in data:
            break
    s.close()
    line = b"".join(chunks).decode("utf-8", errors="replace").splitlines()[0]
    return json.loads(line)


def _require(resp):
    if not resp.get("ok"):
        raise RuntimeError(resp.get("error") or f"bridge call failed: {resp}")
    return resp.get("result", "")


def help():
    return (
        "vexo code-mode helpers:\n"
        "  read_file(path, start_line=None, end_line=None, numbered=False) -> str\n"
        "  list_dir(path='.') -> str  # lists files/subdirs (read_file on directory also lists)\n"
        "  read_files(paths, numbered=False) -> dict[str, str]\n"
        "  edit_file(path, target=None, replacement='', replace_all=False, create=False, overwrite=False, symbol=None, start_line=None, end_line=None) -> str  # old_string/new_string aliases accepted\n"
        "  write_file(path, content) -> str  # create or overwrite entire file\n"
        "  patch_config(path, ops, format=None) -> str\n"
        "  set_contract(criteria, check_cmd=None, check_python=None) -> str\n"
        "  search_system(mode, query, path=None, max_results=20) -> str  # mode: files|grep|system|os_delta|docs_local\n"
        "  read_terminal(lines=40) -> str\n"
        "  run_shell(command, timeout_secs=60) -> {'ok','exit_code','timed_out','result','output'}\n"
        "  web_search(query, deep=False, limit=6) -> str\n"
        "  web_fetch(url, query=None, depth=1) -> str\n"
        "  ctx_ingest(label, text) -> str\n"
        "  ctx_search(query, source=None, limit=6) -> str\n"
        "  todo([{'id':'1','title':'...','status':'in_progress'}]) -> str\n"
        "  load_skill(name) -> str  # also mounts helper as `import vexo_skill`\n"
        "  inspect_os(since='15m', focus=None) -> str\n"
        "  docs_local(query, limit=8) -> str\n"
        "  inspect_image(path) -> str\n"
        "  desktop_map(app=None, max_elements=40) -> str\n"
        "  desktop_act(action, app=None, element_id=None, text=None, x=None, y=None, press_enter=False) -> str\n"
        "  desktop_screenshot(target='screen') -> dict\n"
    )


def read_file(path, start_line=None, end_line=None, numbered=False):
    params = {"path": str(path), "numbered": bool(numbered)}
    if start_line is not None:
        params["start_line"] = int(start_line)
    if end_line is not None:
        params["end_line"] = int(end_line)
    return _require(_call("read_file", **params))


def list_dir(path="."):
    return read_file(path)


def read_files(paths, numbered=False):
    return {str(p): read_file(p, numbered=numbered) for p in paths}


def edit_file(path, target=None, replacement="", replace_all=False, create=False, overwrite=False, symbol=None, start_line=None, end_line=None, old_string=None, new_string=None):
    if target is None and old_string is not None:
        target = old_string
    if (replacement is None or replacement == "") and new_string is not None:
        replacement = new_string
    params = {
        "path": str(path),
        "replacement": replacement,
        "replace_all": bool(replace_all),
        "create": bool(create or overwrite),
    }
    if target is not None:
        params["target"] = target
    if symbol is not None:
        params["symbol"] = str(symbol)
    if start_line is not None:
        params["start_line"] = int(start_line)
    if end_line is not None:
        params["end_line"] = int(end_line)
    return _require(_call("edit_file", **params))


def write_file(path, content):
    return edit_file(path, replacement=content, create=True)


def patch_config(path, ops, format=None):
    params = {"path": str(path), "ops": ops}
    if format is not None:
        params["format"] = str(format)
    return _require(_call("patch_config", **params))


def set_contract(criteria, check_cmd=None, check_python=None):
    params = {"criteria": list(criteria)}
    if check_cmd is not None:
        params["check_cmd"] = str(check_cmd)
    if check_python is not None:
        params["check_python"] = str(check_python)
    return _require(_call("set_contract", **params))


def search_system(mode, query, path=None, max_results=20):
    params = {"mode": str(mode), "query": str(query), "max_results": int(max_results)}
    if path is not None:
        params["path"] = str(path)
    return _require(_call("search_system", **params))


def read_terminal(lines=40):
    return _require(_call("read_terminal", lines=int(lines)))


def run_shell(command, timeout_secs=60):
    return _call("run_shell", command=str(command), timeout_secs=int(timeout_secs))


def web_search(query, deep=False, limit=6):
    return _require(_call("web_search", query=str(query), deep=bool(deep), limit=int(limit)))


def web_fetch(url, query=None, depth=1):
    params = {"url": str(url), "depth": int(depth)}
    if query is not None:
        params["query"] = str(query)
    return _require(_call("web_fetch", **params))


def ctx_ingest(label, text):
    return _require(_call("ctx_ingest", label=str(label), text=str(text)))


def ctx_search(query, source=None, limit=6):
    params = {"query": str(query), "limit": int(limit)}
    if source is not None:
        params["source"] = str(source)
    return _require(_call("ctx_search", **params))


def todo(items):
    return _require(_call("todo", items=items))


def load_skill(name):
    return _require(_call("load_skill", name=str(name)))


def inspect_os(since="15m", focus=None):
    params = {"since": str(since)}
    if focus is not None:
        params["focus"] = str(focus)
    return _require(_call("inspect_os", **params))


def docs_local(query, limit=8):
    return _require(_call("docs_local", query=str(query), limit=int(limit)))


def inspect_image(path):
    return _require(_call("inspect_image", path=str(path)))


def desktop_map(app=None, max_elements=40):
    params = {"max_elements": int(max_elements)}
    if app is not None:
        params["app"] = str(app)
    return _require(_call("desktop_map", **params))


def desktop_act(action, app=None, element_id=None, text=None, x=None, y=None, press_enter=False):
    params = {"action": str(action), "press_enter": bool(press_enter)}
    if app is not None:
        params["app"] = str(app)
    if element_id is not None:
        params["element_id"] = int(element_id)
    if text is not None:
        params["text"] = str(text)
    if x is not None:
        params["x"] = int(x)
    if y is not None:
        params["y"] = int(y)
    return _require(_call("desktop_act", **params))


def desktop_screenshot(target="screen"):
    return _call("desktop_screenshot", target=str(target))
"##;

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs as stdfs;

    fn test_config() -> Config {
        Config::default()
    }

    #[tokio::test]
    async fn python_small_chain_reads_edits_and_runs_shell() {
        let dir = create_bridge_dir().unwrap();
        let file = dir.join("note.txt");
        stdfs::write(&file, "hello old world\n").unwrap();
        let file_s = file.to_str().unwrap();

        let cfg = test_config();
        let client = reqwest::Client::new();
        let mut ctx_store = CtxStore::new().unwrap();
        let mut todos = Vec::new();
        let mut contract = None;
        let (tx, _rx) = mpsc::unbounded_channel();
        let cancel = CancelFlag::default();
        let skills = SkillRegistry::load_default();
        let mut loaded_skills = Vec::new();
        let mut pending_images = Vec::new();

        let code = format!(
            r#"import vexo
text = vexo.read_file({file_s:?})
vexo.edit_file({file_s:?}, target="old", replacement="new")
after = vexo.read_file({file_s:?})
res = vexo.run_shell("echo shell-ok")
print("BEFORE:", text.strip())
print("AFTER:", after.strip())
print("SHELL:", res["ok"], res["result"].strip())
"#
        );

        let mut mode_ctx = CodeModeContext {
            config: &cfg,
            client: &client,
            ctx_store: &mut ctx_store,
            todos: &mut todos,
            contract: &mut contract,
            event_tx: &tx,
            cancel: &cancel,
            active_model: "test-model",
            skill_registry: &skills,
            loaded_skills: &mut loaded_skills,
            pending_images: &mut pending_images,
            undo: None,
            step_id: 1,
            guard_approved: false,
        };
        let res = run_code_mode(CodeLanguage::Python, &code, 15, &mut mode_ctx)
            .await
            .unwrap();
        assert_eq!(res.exit_code, Some(0), "output: {}", res.output);
        assert!(res.output.contains("BEFORE: hello old world"));
        assert!(res.output.contains("AFTER: hello new world"));
        assert!(res.output.contains("SHELL: True shell-ok"));
        assert_eq!(res.stats.file_calls, 3);
        assert_eq!(res.stats.bash_calls, 1);
        assert_eq!(res.stats.total_calls, 4);

        let _ = stdfs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn python_large_chain_ingests_500kb_fts5_updates_todos_and_batches_edits() {
        let dir = create_bridge_dir().unwrap();
        let target_dir = dir.join("batch_files");
        stdfs::create_dir_all(&target_dir).unwrap();
        for i in 0..5 {
            stdfs::write(target_dir.join(format!("f{i}.txt")), "status=OLD\n").unwrap();
        }

        let cfg = test_config();
        let client = reqwest::Client::new();
        let mut ctx_store = CtxStore::new().unwrap();
        let mut todos = Vec::new();
        let mut contract = None;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let cancel = CancelFlag::default();
        let skills = SkillRegistry::load_default();
        let mut loaded_skills = Vec::new();
        let mut pending_images = Vec::new();

        let code = format!(
            r#"import vexo
log_lines = [f"INFO seq={{i}} noise padding payload" for i in range(9000)]
log_lines[5432] = "CRITICAL buried_token_xyz_999 disk failure"
big = "\n".join(log_lines)
vexo.todo([
    {{"id": "1", "title": "Index log into FTS5", "status": "done"}},
    {{"id": "2", "title": "Search buried token", "status": "in_progress"}},
    {{"id": "3", "title": "Patch 5 files", "status": "pending"}},
])
digest = vexo.ctx_ingest("huge.log", big)
hits = vexo.ctx_search("buried_token_xyz_999")
for i in range(5):
    vexo.edit_file(f"{dir}/f{{i}}.txt", target="status=OLD", replacement="status=NEW")
vexo.todo([
    {{"id": "1", "title": "Index log into FTS5", "status": "done"}},
    {{"id": "2", "title": "Search buried token", "status": "done"}},
    {{"id": "3", "title": "Patch 5 files", "status": "done"}},
])
print("INDEXED:", "huge.log" in digest)
print("FOUND:", "buried_token_xyz_999" in hits)
"#,
            dir = target_dir.display()
        );

        let mut mode_ctx = CodeModeContext {
            config: &cfg,
            client: &client,
            ctx_store: &mut ctx_store,
            todos: &mut todos,
            contract: &mut contract,
            event_tx: &tx,
            cancel: &cancel,
            active_model: "test-model",
            skill_registry: &skills,
            loaded_skills: &mut loaded_skills,
            pending_images: &mut pending_images,
            undo: None,
            step_id: 1,
            guard_approved: false,
        };
        let res = run_code_mode(CodeLanguage::Python, &code, 20, &mut mode_ctx)
            .await
            .unwrap();
        assert_eq!(res.exit_code, Some(0), "output: {}", res.output);
        assert!(
            res.output.contains("INDEXED: True"),
            "output: {}",
            res.output
        );
        assert!(res.output.contains("FOUND: True"), "output: {}", res.output);
        assert_eq!(res.stats.file_calls, 5);
        assert_eq!(res.stats.ctx_calls, 2);
        assert_eq!(res.stats.todo_calls, 2);
        assert!(ctx_store.saved_bytes() > 300_000);

        let mut todo_events = 0usize;
        while let Ok(ev) = rx.try_recv() {
            if matches!(ev, AgentEvent::TodoUpdated(_)) {
                todo_events += 1;
            }
        }
        assert_eq!(todo_events, 2);
        assert_eq!(todos.len(), 3);
        assert_eq!(todos[2].status, vexo_protocol::TodoStatus::Done);

        for i in 0..5 {
            let content = stdfs::read_to_string(target_dir.join(format!("f{i}.txt"))).unwrap();
            assert_eq!(content, "status=NEW\n");
        }

        let _ = stdfs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn bash_chain_and_vexo_call_helper_work() {
        let dir = create_bridge_dir().unwrap();
        let file = dir.join("bash_note.txt");
        stdfs::write(&file, "alpha\nbeta\n").unwrap();

        let cfg = test_config();
        let client = reqwest::Client::new();
        let mut ctx_store = CtxStore::new().unwrap();
        let mut todos = Vec::new();
        let mut contract = None;
        let (tx, _rx) = mpsc::unbounded_channel();
        let cancel = CancelFlag::default();
        let skills = SkillRegistry::load_default();
        let mut loaded_skills = Vec::new();
        let mut pending_images = Vec::new();

        let code = format!(
            r#"set -euo pipefail
OUT="$(vexo_call read_file '{{"path":"{path}"}}')"
echo "$OUT" | grep -q "alpha"
echo "BASH_CHAIN_OK"
"#,
            path = file.to_str().unwrap()
        );

        let mut mode_ctx = CodeModeContext {
            config: &cfg,
            client: &client,
            ctx_store: &mut ctx_store,
            todos: &mut todos,
            contract: &mut contract,
            event_tx: &tx,
            cancel: &cancel,
            active_model: "test-model",
            skill_registry: &skills,
            loaded_skills: &mut loaded_skills,
            pending_images: &mut pending_images,
            undo: None,
            step_id: 1,
            guard_approved: false,
        };
        let res = run_code_mode(CodeLanguage::Bash, &code, 15, &mut mode_ctx)
            .await
            .unwrap();
        assert_eq!(res.exit_code, Some(0), "output: {}", res.output);
        assert!(res.output.contains("BASH_CHAIN_OK"));
        assert_eq!(res.stats.file_calls, 1);

        let _ = stdfs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn bridge_blocks_dangerous_shell_and_sensitive_paths() {
        let cfg = test_config();
        let client = reqwest::Client::new();
        let mut ctx_store = CtxStore::new().unwrap();
        let mut todos = Vec::new();
        let mut contract = None;
        let (tx, _rx) = mpsc::unbounded_channel();
        let cancel = CancelFlag::default();
        let skills = SkillRegistry::load_default();
        let mut loaded_skills = Vec::new();
        let mut pending_images = Vec::new();

        let code = r#"import vexo
r1 = vexo.run_shell("rm -rf /")
try:
    vexo.edit_file("/etc/shadow", target="root", replacement="x")
    edit_blocked = False
except Exception:
    edit_blocked = True
print("SHELL_OK:", r1["ok"])
print("EDIT_BLOCKED:", edit_blocked)
"#;
        let mut mode_ctx = CodeModeContext {
            config: &cfg,
            client: &client,
            ctx_store: &mut ctx_store,
            todos: &mut todos,
            contract: &mut contract,
            event_tx: &tx,
            cancel: &cancel,
            active_model: "test-model",
            skill_registry: &skills,
            loaded_skills: &mut loaded_skills,
            pending_images: &mut pending_images,
            undo: None,
            step_id: 1,
            guard_approved: false,
        };
        let res = run_code_mode(CodeLanguage::Python, code, 15, &mut mode_ctx)
            .await
            .unwrap();
        assert_eq!(res.exit_code, Some(0), "output: {}", res.output);
        assert!(
            res.output.contains("SHELL_OK: False"),
            "output: {}",
            res.output
        );
        assert!(
            res.output.contains("EDIT_BLOCKED: True"),
            "output: {}",
            res.output
        );
    }

    #[tokio::test]
    async fn enforces_timeout_and_cleans_up_socket_dir() {
        let cfg = test_config();
        let client = reqwest::Client::new();
        let mut ctx_store = CtxStore::new().unwrap();
        let mut todos = Vec::new();
        let mut contract = None;
        let (tx, _rx) = mpsc::unbounded_channel();
        let cancel = CancelFlag::default();
        let skills = SkillRegistry::load_default();
        let mut loaded_skills = Vec::new();
        let mut pending_images = Vec::new();

        let code = "import time\nprint('started', flush=True)\ntime.sleep(30)\n";
        let mut mode_ctx = CodeModeContext {
            config: &cfg,
            client: &client,
            ctx_store: &mut ctx_store,
            todos: &mut todos,
            contract: &mut contract,
            event_tx: &tx,
            cancel: &cancel,
            active_model: "test-model",
            skill_registry: &skills,
            loaded_skills: &mut loaded_skills,
            pending_images: &mut pending_images,
            undo: None,
            step_id: 1,
            guard_approved: false,
        };
        let started = Instant::now();
        let res = run_code_mode(CodeLanguage::Python, code, 5, &mut mode_ctx)
            .await
            .unwrap();
        assert!(res.timed_out, "expected timeout");
        assert!(
            started.elapsed() < Duration::from_secs(12),
            "elapsed {:?}",
            started.elapsed()
        );
        assert!(res.output.contains("started"), "output: {}", res.output);
        assert!(res.output.contains("timed out"), "output: {}", res.output);
    }

    #[tokio::test]
    async fn python_read_files_and_write_file_overwrite_work() {
        let dir = create_bridge_dir().unwrap();
        let f1 = dir.join("a.txt");
        let f2 = dir.join("b.txt");
        stdfs::write(&f1, "alpha\n").unwrap();
        stdfs::write(&f2, "beta\n").unwrap();

        let cfg = test_config();
        let client = reqwest::Client::new();
        let mut ctx_store = CtxStore::new().unwrap();
        let mut todos = Vec::new();
        let mut contract = None;
        let (tx, _rx) = mpsc::unbounded_channel();
        let cancel = CancelFlag::default();
        let skills = SkillRegistry::load_default();
        let mut loaded_skills = Vec::new();
        let mut pending_images = Vec::new();

        let code = format!(
            r#"import vexo
files = vexo.read_files([{f1:?}, {f2:?}])
vexo.write_file({f2:?}, "gamma\n")
vexo.edit_file({f1:?}, replacement="delta\n", overwrite=True)
after2 = vexo.read_file({f2:?})
after1 = vexo.read_file({f1:?})
print("BEFORE_A:", files[{f1:?}].strip())
print("AFTER_1:", after1.strip())
print("AFTER_2:", after2.strip())
"#
        );

        let mut mode_ctx = CodeModeContext {
            config: &cfg,
            client: &client,
            ctx_store: &mut ctx_store,
            todos: &mut todos,
            contract: &mut contract,
            event_tx: &tx,
            cancel: &cancel,
            active_model: "test-model",
            skill_registry: &skills,
            loaded_skills: &mut loaded_skills,
            pending_images: &mut pending_images,
            undo: None,
            step_id: 1,
            guard_approved: false,
        };
        let res = run_code_mode(CodeLanguage::Python, &code, 15, &mut mode_ctx)
            .await
            .unwrap();
        assert_eq!(res.exit_code, Some(0), "output: {}", res.output);
        assert!(
            res.output.contains("BEFORE_A: alpha"),
            "output: {}",
            res.output
        );
        assert!(
            res.output.contains("AFTER_1: delta"),
            "output: {}",
            res.output
        );
        assert!(
            res.output.contains("AFTER_2: gamma"),
            "output: {}",
            res.output
        );
        assert_eq!(res.stats.file_calls, 6);

        let _ = stdfs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn python_code_mode_loads_skill_and_mounts_vexo_skill() {
        let cfg = test_config();
        let client = reqwest::Client::new();
        let mut ctx_store = CtxStore::new().unwrap();
        let mut todos = Vec::new();
        let mut contract = None;
        let (tx, _rx) = mpsc::unbounded_channel();
        let cancel = CancelFlag::default();
        let skills = SkillRegistry::load_default();
        let mut loaded_skills = Vec::new();
        let mut pending_images = Vec::new();

        let code = r#"import vexo
vexo.load_skill("systemd-ops")
import vexo_skill
print("HAS_UNIT:", hasattr(vexo_skill, "check_systemd_unit"))
print("HAS_GEN:", hasattr(vexo_skill, "generate_hardened_service"))
"#;
        let mut mode_ctx = CodeModeContext {
            config: &cfg,
            client: &client,
            ctx_store: &mut ctx_store,
            todos: &mut todos,
            contract: &mut contract,
            event_tx: &tx,
            cancel: &cancel,
            active_model: "test-model",
            skill_registry: &skills,
            loaded_skills: &mut loaded_skills,
            pending_images: &mut pending_images,
            undo: None,
            step_id: 1,
            guard_approved: false,
        };
        let res = run_code_mode(CodeLanguage::Python, code, 15, &mut mode_ctx)
            .await
            .unwrap();
        assert_eq!(res.exit_code, Some(0), "output: {}", res.output);
        assert!(
            res.output.contains("HAS_UNIT: True"),
            "output: {}",
            res.output
        );
        assert!(
            res.output.contains("HAS_GEN: True"),
            "output: {}",
            res.output
        );
        assert!(loaded_skills.iter().any(|s| s == "systemd-ops"));
    }

    #[tokio::test]
    async fn python_code_mode_records_edits_into_undo_store() {
        let dir = create_bridge_dir().unwrap();
        let undo_dir = dir.join("undo_store");
        let file = dir.join("cfg.txt");
        stdfs::write(&file, "before=1\n").unwrap();

        let store = UndoStore::open_at(&undo_dir).unwrap();
        let sid = store.begin_session(&dir, "Code mode undo test").unwrap();

        let cfg = test_config();
        let client = reqwest::Client::new();
        let mut ctx_store = CtxStore::new().unwrap();
        let mut todos = Vec::new();
        let mut contract = None;
        let (tx, _rx) = mpsc::unbounded_channel();
        let cancel = CancelFlag::default();
        let skills = SkillRegistry::load_default();
        let mut loaded_skills = Vec::new();
        let mut pending_images = Vec::new();

        let code = format!(
            "import vexo\nvexo.edit_file({path:?}, target='before=1', replacement='before=2')\n",
            path = file.to_str().unwrap()
        );

        let mut mode_ctx = CodeModeContext {
            config: &cfg,
            client: &client,
            ctx_store: &mut ctx_store,
            todos: &mut todos,
            contract: &mut contract,
            event_tx: &tx,
            cancel: &cancel,
            active_model: "test-model",
            skill_registry: &skills,
            loaded_skills: &mut loaded_skills,
            pending_images: &mut pending_images,
            undo: Some((&store, sid, 1)),
            step_id: 1,
            guard_approved: false,
        };
        let res = run_code_mode(CodeLanguage::Python, &code, 15, &mut mode_ctx)
            .await
            .unwrap();
        assert_eq!(res.exit_code, Some(0), "output: {}", res.output);
        assert_eq!(stdfs::read_to_string(&file).unwrap(), "before=2\n");

        let preview = store
            .preview_restore(crate::undo::UndoTarget::Session(sid))
            .unwrap();
        assert_eq!(preview.actions.len(), 1);
        store
            .apply_restore(crate::undo::UndoTarget::Session(sid))
            .unwrap();
        assert_eq!(stdfs::read_to_string(&file).unwrap(), "before=1\n");

        let _ = stdfs::remove_dir_all(&dir);
    }

    #[test]
    fn normalizes_python_import_sent_as_bash() {
        assert_eq!(
            normalize_language(CodeLanguage::Bash, "import subprocess\nprint('hi')\n"),
            CodeLanguage::Python
        );
        assert_eq!(
            normalize_language(
                CodeLanguage::Bash,
                "# comment\nfrom __future__ import annotations\n"
            ),
            CodeLanguage::Python
        );
        assert_eq!(
            normalize_language(CodeLanguage::Bash, "import -window root out.png\n"),
            CodeLanguage::Bash
        );
        assert_eq!(
            normalize_language(CodeLanguage::Bash, "echo hi\n"),
            CodeLanguage::Bash
        );
    }

    #[tokio::test]
    async fn timeout_kills_spawned_background_descendant_without_hanging() {
        let cfg = test_config();
        let client = reqwest::Client::new();
        let mut ctx_store = CtxStore::new().unwrap();
        let mut todos = Vec::new();
        let mut contract = None;
        let (tx, _rx) = mpsc::unbounded_channel();
        let cancel = CancelFlag::default();
        let skills = SkillRegistry::load_default();
        let mut loaded_skills = Vec::new();
        let mut pending_images = Vec::new();

        let code = "sleep 60 & echo started; wait\n";
        let mut mode_ctx = CodeModeContext {
            config: &cfg,
            client: &client,
            ctx_store: &mut ctx_store,
            todos: &mut todos,
            contract: &mut contract,
            event_tx: &tx,
            cancel: &cancel,
            active_model: "test-model",
            skill_registry: &skills,
            loaded_skills: &mut loaded_skills,
            pending_images: &mut pending_images,
            undo: None,
            step_id: 1,
            guard_approved: false,
        };
        let started = Instant::now();
        let res = run_code_mode(CodeLanguage::Bash, code, 2, &mut mode_ctx)
            .await
            .unwrap();
        assert!(res.timed_out, "expected timeout");
        assert!(
            started.elapsed() < Duration::from_secs(6),
            "timed out test hung: {:?}",
            started.elapsed()
        );
        assert!(res.output.contains("started"), "output: {}", res.output);
    }
}
