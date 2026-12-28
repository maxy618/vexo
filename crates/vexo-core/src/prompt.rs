use std::fs;

use serde_json::{Value, json};

use crate::terminal_ctx::detect_terminal_source;

pub const MAX_BASELINE_TOKENS_EST: usize = 1400;

pub fn system_prompt() -> String {
    r#"You are vexo, a concise Linux terminal assistant. Help users solve real system and coding problems safely.

Rules:
1. Inspect before answering: use tools to check logs, files, system state, or the web. Never guess file contents or errors.
2. For multi-step tasks (3+ steps), call todo first and update items as you progress. If a plan fails, edit the todo list.
3. When a tool returns a ctx_N handle (large output indexed by Context Mode), call ctx_search to inspect matching sections instead of re-running huge commands.
4. For external facts or docs, use web_search (set deep=true when deeper page text is needed) and web_fetch for specific URLs.
5. Prefer edit_file for text changes. Always pass plain-language intent (3-7 words) for tool steps.
6. Finish with finish(summary, details, next_step). Keep summary to 1-2 direct sentences and reply in the user's language."#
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
                "description": "Read recent lines from the active terminal buffer or shell history.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "lines": { "type": "integer", "description": "Trailing lines (10-120)." }
                    },
                    "required": []
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "search_system",
                "description": "Find files, grep inside a directory, or inspect Linux system configs/units/packages.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "mode": { "type": "string", "enum": ["files", "grep", "system"] },
                        "query": { "type": "string", "description": "Name, glob, regex, or subsystem name." },
                        "path": { "type": "string", "description": "Optional root directory." },
                        "max_results": { "type": "integer" }
                    },
                    "required": ["mode", "query"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "read_file",
                "description": "Read a text file with line numbers.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string" },
                        "start_line": { "type": "integer" },
                        "end_line": { "type": "integer" }
                    },
                    "required": ["path"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "edit_file",
                "description": "Apply an exact safe text edit or create a file with backup.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "intent": { "type": "string", "description": "Short plain-language goal." },
                        "path": { "type": "string" },
                        "target": { "type": "string", "description": "Exact existing text to replace (omit when create=true)." },
                        "replacement": { "type": "string", "description": "New text or new file contents." },
                        "replace_all": { "type": "boolean" },
                        "create": { "type": "boolean" }
                    },
                    "required": ["intent", "path", "replacement"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "run_shell",
                "description": "Run one non-interactive Linux shell command.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "intent": { "type": "string", "description": "3-7 plain words describing goal." },
                        "command": { "type": "string", "description": "Bash command." },
                        "risk": { "type": "string", "enum": ["safe", "caution", "dangerous"] }
                    },
                    "required": ["intent", "command"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "web_search",
                "description": "Search the web. Set deep=true to also read top result pages.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "query": { "type": "string" },
                        "deep": { "type": "boolean" },
                        "limit": { "type": "integer" }
                    },
                    "required": ["query"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "web_fetch",
                "description": "Fetch a public webpage as clean text. depth=2 fetches relevant linked pages recursively.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "url": { "type": "string" },
                        "query": { "type": "string", "description": "Optional focus keywords for link ranking." },
                        "depth": { "type": "integer", "description": "1 or 2." }
                    },
                    "required": ["url"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "ctx_search",
                "description": "Full-text search inside large tool outputs indexed by Context Mode (SQLite FTS5).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "query": { "type": "string" },
                        "source": { "type": "string", "description": "Optional handle like ctx_1." },
                        "limit": { "type": "integer" }
                    },
                    "required": ["query"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "todo",
                "description": "Create or update the live task checklist for multi-step work.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "items": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "id": { "type": "string" },
                                    "title": { "type": "string" },
                                    "status": { "type": "string", "enum": ["pending", "in_progress", "done", "skipped"] }
                                },
                                "required": ["id", "title", "status"]
                            }
                        }
                    },
                    "required": ["items"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "finish",
                "description": "Finish and show the summary card.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "summary": { "type": "string", "description": "1-2 direct sentences." },
                        "details": { "type": "array", "items": { "type": "string" } },
                        "next_step": { "type": "string" }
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
