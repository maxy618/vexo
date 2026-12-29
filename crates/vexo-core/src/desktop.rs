use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use vexo_protocol::RiskLevel;

const DESKTOP_BRIDGE_PY: &str = include_str!("desktop_bridge.py");
const BRIDGE_TIMEOUT: Duration = Duration::from_secs(10);
static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Default)]
pub struct DesktopActRequest {
    pub action: String,
    pub app: Option<String>,
    pub element_id: Option<u64>,
    pub text: Option<String>,
    pub x: Option<i64>,
    pub y: Option<i64>,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub press_enter: bool,
}

#[derive(Debug, Clone)]
pub struct ScreenshotResult {
    pub path: PathBuf,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub engine: String,
}

struct TempScript(PathBuf);

impl Drop for TempScript {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn write_bridge_script() -> Result<TempScript> {
    let path = std::env::temp_dir().join(format!(
        "vexo-desktop-bridge-{}-{}.py",
        std::process::id(),
        TMP_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    fs::write(&path, DESKTOP_BRIDGE_PY).context("failed to write desktop bridge script")?;
    Ok(TempScript(path))
}

fn run_bridge_json(args: &[String]) -> Result<Value> {
    let script = write_bridge_script()?;
    let mut child = Command::new("python3")
        .arg(&script.0)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("failed to spawn python3 for desktop bridge")?;

    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() >= BRIDGE_TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                bail!(
                    "desktop bridge timed out after {}s",
                    BRIDGE_TIMEOUT.as_secs()
                );
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(40)),
            Err(e) => {
                let _ = child.kill();
                return Err(e).context("desktop bridge wait error");
            }
        }
    }

    let output = child
        .wait_with_output()
        .context("failed to collect desktop bridge output")?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        let err = String::from_utf8_lossy(&output.stderr);
        bail!("desktop bridge returned empty output: {}", err.trim());
    }
    serde_json::from_str::<Value>(trimmed).context("invalid JSON from desktop bridge")
}

pub fn desktop_action_risk(action: &str) -> RiskLevel {
    match action.trim().to_ascii_lowercase().as_str() {
        "map" | "screenshot" => RiskLevel::ReadOnly,
        _ => RiskLevel::Mutating,
    }
}

pub fn detect_screen_mentions(prompt: &str) -> Option<&'static str> {
    let chars: Vec<char> = prompt.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '@' {
            let prev_ok = i == 0 || !chars[i - 1].is_ascii_alphanumeric();
            if prev_ok {
                let mut j = i + 1;
                while j < chars.len() && chars[j].is_ascii_alphanumeric() {
                    j += 1;
                }
                if j > i + 1 {
                    let word: String = chars[i + 1..j]
                        .iter()
                        .collect::<String>()
                        .to_ascii_lowercase();
                    let trailing_dot = j + 1 < chars.len()
                        && chars[j] == '.'
                        && chars[j + 1].is_ascii_alphabetic();
                    if !trailing_dot {
                        if word == "screen" {
                            return Some("screen");
                        }
                        if word == "window" {
                            return Some("window");
                        }
                    }
                    i = j;
                    continue;
                }
            }
        }
        i += 1;
    }
    None
}

pub fn desktop_map(app: Option<&str>, max_elements: usize) -> Result<String> {
    let cap = max_elements.clamp(1, 50);
    let mut args = vec!["map".to_string(), "--max".to_string(), cap.to_string()];
    if let Some(a) = app.map(str::trim).filter(|s| !s.is_empty()) {
        args.push("--app".to_string());
        args.push(a.to_string());
    }
    let val = run_bridge_json(&args)?;
    if !val.get("ok").and_then(Value::as_bool).unwrap_or(false) {
        bail!(
            "{}",
            val.get("error")
                .and_then(Value::as_str)
                .unwrap_or("desktop_map failed")
        );
    }

    let apps: Vec<String> = val
        .get("apps")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(ToString::to_string)
                .take(10)
                .collect()
        })
        .unwrap_or_default();

    let mut lines = Vec::new();
    if !apps.is_empty() {
        lines.push(format!("Active apps: {}", apps.join(", ")));
    }
    if let Some(elements) = val.get("elements").and_then(Value::as_array) {
        for el in elements.iter().take(cap) {
            let id = el.get("id").and_then(Value::as_u64).unwrap_or(0);
            let app_n = el.get("app").and_then(Value::as_str).unwrap_or("app");
            let role = el.get("role").and_then(Value::as_str).unwrap_or("elem");
            let name = clip(el.get("name").and_then(Value::as_str).unwrap_or(""), 40);
            let x = el.get("x").and_then(Value::as_i64).unwrap_or(0);
            let y = el.get("y").and_then(Value::as_i64).unwrap_or(0);
            let acts: Vec<&str> = el
                .get("actions")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).take(3).collect())
                .unwrap_or_default();
            let act_str = if acts.is_empty() {
                String::new()
            } else {
                format!(" [{}]", acts.join(","))
            };
            lines.push(format!(
                "#{id} [{app_n}] {role} \"{name}\" @({x},{y}){act_str}"
            ));
        }
    }
    if let Some(hint) = val.get("a11y_hint").and_then(Value::as_str)
        && !hint.is_empty()
    {
        lines.push(format!("Hint: {hint}"));
    }
    if lines.is_empty() {
        Ok("Desktop AT-SPI2 map is empty: no visible interactive widgets found.".to_string())
    } else {
        Ok(lines.join("\n"))
    }
}

pub fn desktop_act(req: &DesktopActRequest) -> Result<String> {
    let mut map = serde_json::Map::new();
    map.insert("action".to_string(), json!(req.action));
    if let Some(ref a) = req.app {
        map.insert("app".to_string(), json!(a));
    }
    if let Some(id) = req.element_id {
        map.insert("element_id".to_string(), json!(id));
    }
    if let Some(ref t) = req.text {
        map.insert("text".to_string(), json!(t));
    }
    if let Some(x) = req.x {
        map.insert("x".to_string(), json!(x));
    }
    if let Some(y) = req.y {
        map.insert("y".to_string(), json!(y));
    }
    if let Some(w) = req.width {
        map.insert("width".to_string(), json!(w));
    }
    if let Some(h) = req.height {
        map.insert("height".to_string(), json!(h));
    }
    if req.press_enter {
        map.insert("press_enter".to_string(), json!(true));
    }

    let payload = Value::Object(map).to_string();
    let val = run_bridge_json(&["act".to_string(), payload])?;
    if val.get("ok").and_then(Value::as_bool).unwrap_or(false) {
        Ok(val
            .get("result")
            .and_then(Value::as_str)
            .unwrap_or("Desktop action completed.")
            .to_string())
    } else {
        bail!(
            "{}",
            val.get("error")
                .and_then(Value::as_str)
                .unwrap_or("desktop action failed")
        )
    }
}

pub fn desktop_screenshot(target: &str) -> Result<ScreenshotResult> {
    let tgt = match target.trim().to_ascii_lowercase().as_str() {
        "window" => "window",
        _ => "screen",
    };
    let val = run_bridge_json(&[
        "screenshot".to_string(),
        "--target".to_string(),
        tgt.to_string(),
    ])?;
    if !val.get("ok").and_then(Value::as_bool).unwrap_or(false) {
        bail!(
            "{}",
            val.get("error")
                .and_then(Value::as_str)
                .unwrap_or("desktop_screenshot failed")
        );
    }
    let path = val
        .get("path")
        .and_then(Value::as_str)
        .context("screenshot returned no path")?;
    if !Path::new(path).exists() {
        bail!("screenshot file missing at {path}");
    }
    Ok(ScreenshotResult {
        path: PathBuf::from(path),
        width: val.get("width").and_then(Value::as_u64).map(|v| v as u32),
        height: val.get("height").and_then(Value::as_u64).map(|v| v as u32),
        engine: val
            .get("engine")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string(),
    })
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(3)).collect();
    out.push_str("...");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_bridge_py_compiles_cleanly() {
        let script = write_bridge_script().unwrap();
        let status = Command::new("python3")
            .args(["-m", "py_compile"])
            .arg(&script.0)
            .status()
            .unwrap();
        assert!(status.success(), "desktop_bridge.py failed py_compile");
        let pycache = script.0.parent().unwrap().join("__pycache__");
        let _ = fs::remove_dir_all(pycache);
    }

    #[test]
    fn desktop_risk_separates_readonly_and_mutating() {
        assert_eq!(desktop_action_risk("map"), RiskLevel::ReadOnly);
        assert_eq!(desktop_action_risk("screenshot"), RiskLevel::ReadOnly);
        assert_eq!(desktop_action_risk("click"), RiskLevel::Mutating);
        assert_eq!(desktop_action_risk("type"), RiskLevel::Mutating);
        assert_eq!(desktop_action_risk("launch"), RiskLevel::Mutating);
        assert_eq!(desktop_action_risk("unknown"), RiskLevel::Mutating);
    }

    #[test]
    fn detects_screen_and_window_mentions_and_ignores_emails() {
        assert_eq!(
            detect_screen_mentions("look at @screen please"),
            Some("screen")
        );
        assert_eq!(
            detect_screen_mentions("inspect @window now"),
            Some("window")
        );
        assert_eq!(detect_screen_mentions("email user@screen.org"), None);
        assert_eq!(detect_screen_mentions("plain text"), None);
    }

    #[test]
    fn desktop_map_returns_bounded_output_on_host() {
        match desktop_map(None, 25) {
            Ok(out) => {
                let lines: Vec<&str> = out.lines().collect();
                assert!(
                    lines.len() <= 60,
                    "desktop map output too large: {} lines",
                    lines.len()
                );
                assert!(!out.trim().is_empty());
            }
            Err(e) => {
                let msg = e.to_string().to_ascii_lowercase();
                assert!(
                    msg.contains("pyatspi") || msg.contains("at-spi") || msg.contains("desktop"),
                    "unexpected desktop_map error on headless host: {e}"
                );
            }
        }
    }
}
