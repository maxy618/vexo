use std::fs;

use serde_json::{Value, json};

use crate::terminal_ctx::detect_terminal_source;

pub const MAX_BASELINE_TOKENS_EST: usize = 700;

pub fn system_prompt() -> String {
    r#"You are vexo, a concise Linux terminal assistant. Help users without Linux expertise solve real problems safely.

Rules:
1. Use read_terminal only when the user mentions a recent error, command, or terminal output.
2. Use run_shell to inspect or fix the system. Set intent to 3-7 plain words describing the goal (no bash syntax). Set command to one non-interactive shell command.
3. Never run interactive editors or long-running servers. Always pass non-interactive flags.
4. When the task is resolved or answered, call finish. Keep summary to 1-2 direct sentences. Add up to 3 short details and at most one next_step.
5. Reply in the same language as the user's request."#
        .to_string()
}

pub fn environment_header() -> String {
    let distro = read_os_pretty_name();
    let shell = std::env::var("SHELL")
        .ok()
        .and_then(|s| s.rsplit('/').next().map(ToString::to_string))
        .unwrap_or_else(|| "sh".to_string());
    let cwd = std::env::current_dir()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "?".to_string());
    let is_root = unsafe { libc::geteuid() == 0 };
    let term_ctx = detect_terminal_source();
    format!(
        "env: os=Linux distro=\"{distro}\" shell={shell} cwd=\"{cwd}\" root={is_root} term_ctx={term_ctx}"
    )
}

fn read_os_pretty_name() -> String {
    let raw = fs::read_to_string("/etc/os-release").unwrap_or_default();
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("PRETTY_NAME=") {
            return rest.trim().trim_matches('"').to_string();
        }
    }
    "Linux".to_string()
}

pub fn tool_definitions() -> Value {
    json!([
        {
            "type": "function",
            "function": {
                "name": "read_terminal",
                "description": "Read recent lines from the user's active terminal buffer or shell history.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "lines": {
                            "type": "integer",
                            "description": "Number of trailing lines to read (10-120)."
                        }
                    },
                    "required": []
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "run_shell",
                "description": "Run a single non-interactive Linux shell command.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "intent": {
                            "type": "string",
                            "description": "Short plain-language summary of what this command checks or fixes."
                        },
                        "command": {
                            "type": "string",
                            "description": "Exact bash command to execute."
                        }
                    },
                    "required": ["intent", "command"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "finish",
                "description": "Finish the task and show the final summary card.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "summary": {
                            "type": "string",
                            "description": "1-2 direct sentences explaining the result or answer."
                        },
                        "details": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "Optional up to 3 short facts."
                        },
                        "next_step": {
                            "type": "string",
                            "description": "Optional one-line suggestion."
                        }
                    },
                    "required": ["summary"]
                }
            }
        }
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn baseline_prompt_and_tools_stay_under_budget() {
        let sys = system_prompt();
        let tools = serde_json::to_string(&tool_definitions()).unwrap();
        let est_tokens = (sys.len() + tools.len()) / 4;
        assert!(
            est_tokens < MAX_BASELINE_TOKENS_EST,
            "baseline estimate {est_tokens} exceeded {MAX_BASELINE_TOKENS_EST}"
        );
    }
}
