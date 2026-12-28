use std::fs;
use std::path::PathBuf;
use std::process::Command;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

const MAX_RING_LINES: usize = 80;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShellRingEntry {
    pub ts: u64,
    pub cwd: String,
    pub cmd: String,
    pub exit_code: i32,
}

pub fn cache_dir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("vexo")
}

pub fn ring_path() -> PathBuf {
    cache_dir().join("shell_ring.jsonl")
}

pub fn detect_terminal_source() -> &'static str {
    if std::env::var_os("TMUX").is_some() {
        return "tmux";
    }
    if std::env::var_os("KITTY_LISTEN_ON").is_some() {
        return "kitty";
    }
    if std::env::var_os("WEZTERM_PANE").is_some() {
        return "wezterm";
    }
    let ring = ring_path();
    if ring.exists() && fs::metadata(&ring).map(|m| m.len() > 0).unwrap_or(false) {
        return "shell_ring";
    }
    "history"
}

pub fn read_terminal_context(lines: usize) -> (String, String) {
    let limit = lines.clamp(5, 200);

    if std::env::var_os("TMUX").is_some()
        && let Some(out) = run_capture(
            "tmux",
            &["capture-pane", "-p", "-J", "-S", &format!("-{limit}")],
        )
        && !out.trim().is_empty()
    {
        return ("tmux".to_string(), tail_lines(&out, limit));
    }

    if std::env::var_os("KITTY_LISTEN_ON").is_some()
        && let Some(out) = run_capture("kitty", &["@", "get-text", "--extent=all"])
        && !out.trim().is_empty()
    {
        return ("kitty".to_string(), tail_lines(&out, limit));
    }

    if std::env::var_os("WEZTERM_PANE").is_some()
        && let Some(out) = run_capture("wezterm", &["cli", "get-text"])
        && !out.trim().is_empty()
    {
        return ("wezterm".to_string(), tail_lines(&out, limit));
    }

    let ring = ring_path();
    if let Ok(raw) = fs::read_to_string(&ring) {
        let entries: Vec<&str> = raw.lines().filter(|l| !l.trim().is_empty()).collect();
        if !entries.is_empty() {
            let tail = entries
                .iter()
                .rev()
                .take(limit.min(25))
                .rev()
                .copied()
                .collect::<Vec<_>>()
                .join("\n");
            return ("shell_ring".to_string(), tail);
        }
    }

    let hist = read_shell_history(limit);
    let cwd = std::env::current_dir()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "?".to_string());
    let body = format!("cwd: {cwd}\nrecent shell history:\n{hist}");
    ("history".to_string(), body)
}

fn run_capture(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn tail_lines(text: &str, limit: usize) -> String {
    let all: Vec<&str> = text.lines().collect();
    let start = all.len().saturating_sub(limit);
    all[start..].join("\n")
}

fn read_shell_history(limit: usize) -> String {
    let candidates = [
        std::env::var_os("HISTFILE").map(PathBuf::from),
        dirs::home_dir().map(|h| h.join(".bash_history")),
        dirs::home_dir().map(|h| h.join(".zsh_history")),
    ];
    for path in candidates.into_iter().flatten() {
        if let Ok(raw) = fs::read_to_string(&path) {
            let cleaned: Vec<String> = raw
                .lines()
                .filter(|l| !l.trim().is_empty())
                .map(|l| {
                    if let Some((_, cmd)) = l.split_once(';') {
                        cmd.to_string()
                    } else {
                        l.to_string()
                    }
                })
                .collect();
            if !cleaned.is_empty() {
                let start = cleaned.len().saturating_sub(limit.min(30));
                return cleaned[start..].join("\n");
            }
        }
    }
    "(no shell history found)".to_string()
}

pub fn exclude_ring_from_lines(raw: &str, lines: usize) -> String {
    let out: Vec<&str> = raw.lines().filter(|l| !l.contains("vexo")).collect();
    let start = out.len().saturating_sub(lines);
    out[start..].join("\n")
}

pub fn shell_init_script(shell: &str) -> Result<&'static str> {
    match shell {
        "bash" => Ok(BASH_INIT),
        "zsh" => Ok(ZSH_INIT),
        "fish" => Ok(FISH_INIT),
        other => anyhow::bail!("unsupported shell '{other}': use bash, zsh, or fish"),
    }
}

pub fn append_shell_ring(cwd: &str, cmd: &str, exit_code: i32) -> Result<()> {
    let path = ring_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let entry = ShellRingEntry {
        ts: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        cwd: cwd.to_string(),
        cmd: cmd.to_string(),
        exit_code,
    };
    let mut lines: Vec<String> = fs::read_to_string(&path)
        .unwrap_or_default()
        .lines()
        .map(ToString::to_string)
        .collect();
    lines.push(serde_json::to_string(&entry)?);
    if lines.len() > MAX_RING_LINES {
        let drop_n = lines.len() - MAX_RING_LINES;
        lines.drain(0..drop_n);
    }
    let body = format!("{}\n", lines.join("\n"));
    fs::write(&path, body).context("failed to write shell ring")?;
    Ok(())
}

const BASH_INIT: &str = r#"# Add to ~/.bashrc for vexo terminal context
__vexo_preexec() { __vexo_cmd="$BASH_COMMAND"; }
__vexo_precmd() {
  local code=$?
  if [ -n "$__vexo_cmd" ] && [ "$__vexo_cmd" != "vexo" ] && [[ "$__vexo_cmd" != vexo\ * ]]; then
    vexo _ring "$PWD" "$code" "$__vexo_cmd" >/dev/null 2>&1 || true
  fi
  __vexo_cmd=""
}
trap '__vexo_preexec' DEBUG
PROMPT_COMMAND="__vexo_precmd${PROMPT_COMMAND:+;$PROMPT_COMMAND}"
"#;

const ZSH_INIT: &str = r#"# Add to ~/.zshrc for vexo terminal context
autoload -Uz add-zsh-hook
__vexo_preexec() { __vexo_cmd="$1"; }
__vexo_precmd() {
  local code=$?
  if [[ -n "$__vexo_cmd" && "$__vexo_cmd" != vexo && "$__vexo_cmd" != vexo\ * ]]; then
    vexo _ring "$PWD" "$code" "$__vexo_cmd" >/dev/null 2>&1 || true
  fi
  __vexo_cmd=""
}
add-zsh-hook preexec __vexo_preexec
add-zsh-hook precmd __vexo_precmd
"#;

const FISH_INIT: &str = r#"# Add to ~/.config/fish/config.fish for vexo terminal context
function __vexo_postexec --on-event fish_postexec
  set -l code $status
  if test "$argv[1]" != "vexo"
    vexo _ring "$PWD" "$code" "$argv[1]" >/dev/null 2>&1
  end
end
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supports_bash_zsh_fish_and_rejects_other() {
        assert!(shell_init_script("bash").is_ok());
        assert!(shell_init_script("zsh").is_ok());
        assert!(shell_init_script("fish").is_ok());
        assert!(shell_init_script("tcsh").is_err());
    }

    #[test]
    fn tail_lines_returns_last_entries() {
        assert_eq!(tail_lines("a\nb\nc\nd", 2), "c\nd");
        assert_eq!(tail_lines("only", 5), "only");
    }
}
