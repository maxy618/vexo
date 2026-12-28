use std::time::Duration;

use anyhow::{Context, Result};
use tokio::process::Command;

pub struct ShellResult {
    pub exit_code: Option<i32>,
    pub output: String,
    pub timed_out: bool,
}

pub async fn run_shell_command(command: &str, timeout_secs: u64) -> Result<ShellResult> {
    let fut = Command::new("bash").arg("-lc").arg(command).output();

    match tokio::time::timeout(Duration::from_secs(timeout_secs), fut).await {
        Ok(Ok(output)) => {
            let exit_code = output.status.code();
            let mut combined = String::new();
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            combined.push_str(&stdout);
            if !stderr.is_empty() {
                if !combined.is_empty() && !combined.ends_with('\n') {
                    combined.push('\n');
                }
                combined.push_str(&stderr);
            }
            Ok(ShellResult {
                exit_code,
                output: combined,
                timed_out: false,
            })
        }
        Ok(Err(err)) => Err(err).context("failed to spawn bash"),
        Err(_) => Ok(ShellResult {
            exit_code: None,
            output: format!("command timed out after {timeout_secs}s"),
            timed_out: true,
        }),
    }
}

pub fn truncate_tool_output(raw: &str, max_bytes: usize) -> String {
    if raw.len() <= max_bytes {
        return raw.to_string();
    }

    let lines: Vec<&str> = raw.lines().collect();
    if lines.is_empty() {
        return String::new();
    }

    let head_n = 8.min(lines.len());
    let tail_n = 10.min(lines.len().saturating_sub(head_n));
    let mid_end = lines.len().saturating_sub(tail_n);

    let error_lines: Vec<&str> = lines[head_n..mid_end]
        .iter()
        .copied()
        .filter(|line| contains_error_marker(line))
        .take(6)
        .collect();

    let head_text = lines[..head_n].join("\n");
    let tail_text = if tail_n > 0 {
        lines[mid_end..].join("\n")
    } else {
        String::new()
    };
    let err_text = error_lines.join("\n");

    let suffix = format!(
        "\n...[truncated {} lines, {} bytes total]",
        lines
            .len()
            .saturating_sub(head_n + tail_n + error_lines.len()),
        raw.len()
    );
    let suffix_len = suffix.len();
    let avail = max_bytes.saturating_sub(suffix_len);

    // Always preserve tail first, then head, then matching error lines if budget allows.
    let tail_used = tail_text.len().min(avail);
    let tail_part = &tail_text[..floor_char_boundary(&tail_text, tail_used)];
    let rem = avail.saturating_sub(tail_part.len());

    let head_used = head_text.len().min(rem);
    let head_part = &head_text[..floor_char_boundary(&head_text, head_used)];
    let rem = rem.saturating_sub(head_part.len());

    let err_used = err_text.len().min(rem);
    let err_part = &err_text[..floor_char_boundary(&err_text, err_used)];

    let mut out = String::new();
    if !head_part.is_empty() {
        out.push_str(head_part);
    }
    if !err_part.is_empty() {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(err_part);
    }
    out.push_str(&suffix);
    if !tail_part.is_empty() {
        out.push('\n');
        out.push_str(tail_part);
    }
    out
}

fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    if idx > s.len() {
        idx = s.len();
    }
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn contains_error_marker(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.contains("error")
        || lower.contains("failed")
        || lower.contains("denied")
        || lower.contains("fatal")
        || lower.contains("panic")
        || lower.contains("not found")
}

pub fn first_meaningful_line(raw: &str) -> String {
    raw.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(|l| truncate_chars(l, 72))
        .unwrap_or_default()
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_output_passes_through_unchanged() {
        assert_eq!(truncate_tool_output("ok\n", 128), "ok\n");
    }

    #[test]
    fn keeps_head_tail_and_error_lines_when_truncating() {
        let mut text = String::new();
        text.push_str("first-line\n");
        for i in 0..80 {
            if i == 40 {
                text.push_str("FATAL: permission denied on /var/log/nginx\n");
            } else {
                text.push_str(&format!("noise line {i} padding padding padding\n"));
            }
        }
        text.push_str("last-line\n");

        let cut = truncate_tool_output(&text, 900);
        assert!(cut.contains("first-line"));
        assert!(cut.contains("FATAL: permission denied"));
        assert!(cut.contains("last-line"));
        assert!(cut.contains("truncated"));
    }

    #[tokio::test]
    async fn runs_simple_bash_command() {
        let res = run_shell_command("echo hello-vexo", 5).await.unwrap();
        assert_eq!(res.exit_code, Some(0));
        assert!(res.output.contains("hello-vexo"));
    }
}
