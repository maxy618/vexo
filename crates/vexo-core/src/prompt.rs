use std::fs;

use serde_json::{Value, json};

use crate::terminal_ctx::detect_terminal_source;

pub const MAX_BASELINE_TOKENS_EST: usize = 1900;

pub fn system_prompt() -> String {
    r#"You are vexo, a concise Linux terminal assistant.

Rules:
1. Never guess files, outputs, syntax, or new OS behavior. Inspect with tools first.
2. For 2+ steps, use todo or execute python to plan and update progress.
3. Never stop early. Fix every failed check until verified; stop blocked only with proof.
4. On unfamiliar errors, new runtimes, or unsure flags, check offline docs via search_system(mode="docs_local", ...) or web_search(deep=true) before guessing.
5. For small or huge chains, use execute(language='python'|'bash', code=...) with `import vexo` and print concise results. Use ctx_search on ctx_N handles.
6. Use edit_file (target, symbol, or start_line/end_line), config_set for structured configs, and a 3-7 word intent on every call.
7. For complex tasks, save criteria in contract() before editing so it runs automatically on finish.
8. When a skill matches or @skill is mentioned, call skill(action="load", query=...) first; its helper mounts as import vexo_skill in execute.
9. Call finish alone after verification. Keep summary to 1-2 sentences in the user's language."#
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
                "description": "Read recent terminal buffer or shell history lines.",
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
                "description": "Find files, grep, inspect Linux configs/units, os_delta causal telemetry, or docs_local offline man/stdlib docs.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "mode": { "type": "string", "enum": ["files", "grep", "system", "os_delta", "docs_local"] },
                        "query": { "type": "string", "description": "Pattern, subsystem, time window (e.g. 15m/boot), or doc query." },
                        "path": { "type": "string", "description": "Optional root path or focus filter." },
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
                "description": "Safe edit by target text, symbol, or line range with syntax check and backup.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "intent": { "type": "string" },
                        "path": { "type": "string" },
                        "target": { "type": "string", "description": "Existing text to replace." },
                        "symbol": { "type": "string", "description": "Function/class/struct to replace." },
                        "start_line": { "type": "integer" },
                        "end_line": { "type": "integer" },
                        "replacement": { "type": "string" },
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
                "name": "config_set",
                "description": "Format-preserving patch for TOML, JSON, systemd/INI, .env, sysctl.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "intent": { "type": "string" },
                        "path": { "type": "string" },
                        "section": { "type": "string" },
                        "key": { "type": "string" },
                        "value": { "type": "string" },
                        "action": { "type": "string", "enum": ["set", "delete", "append"] }
                    },
                    "required": ["intent", "path", "key", "action"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "contract",
                "description": "Save acceptance criteria and check command outside context; verifies on finish().",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "criteria": { "type": "array", "items": { "type": "string" } },
                        "check_cmd": { "type": "string" },
                        "check_python": { "type": "string" }
                    },
                    "required": ["criteria"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "skill",
                "description": "Search, list, or load an executable skill pack (@pptx, @docx, @pdf, Linux ops, or custom).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["load", "search", "list"] },
                        "query": { "type": "string", "description": "Skill name or keywords." }
                    },
                    "required": ["action"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "execute",
                "description": "Code Mode: run Python (`import vexo`) or Bash (`vexo_call`) tool chains. Helpers: read_file, edit_file, patch_config, set_contract, search_system, run_shell, web_search, web_fetch, ctx_ingest, ctx_search, todo, load_skill, inspect_os, docs_local, inspect_image, desktop_map, desktop_act, desktop_screenshot.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "intent": { "type": "string", "description": "3-7 plain words describing goal." },
                        "language": { "type": "string", "enum": ["python", "bash"] },
                        "code": { "type": "string", "description": "Script code to run." },
                        "risk": { "type": "string", "enum": ["safe", "caution", "dangerous"] },
                        "timeout_secs": { "type": "integer", "description": "Timeout 5-120s (default 60)." }
                    },
                    "required": ["intent", "language", "code", "risk"]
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
                        "risk": {
                            "type": "string",
                            "enum": ["safe", "caution", "dangerous"],
                            "description": "Command risk assessment."
                        }
                    },
                    "required": ["intent", "command", "risk"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "desktop",
                "description": "Inspect Linux desktop GUI via compact AT-SPI2 map (no vision needed), take screenshot, or click/focus/type/launch/move apps.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["map", "screenshot", "click", "focus", "type", "launch", "move"] },
                        "app": { "type": "string", "description": "App or window filter." },
                        "element_id": { "type": "integer", "description": "Element id from desktop(action='map')." },
                        "text": { "type": "string", "description": "Text for type action." },
                        "x": { "type": "integer" },
                        "y": { "type": "integer" },
                        "target": { "type": "string", "enum": ["screen", "window"] }
                    },
                    "required": ["action"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "web_search",
                "description": "Search ArchWiki, man pages, official docs, GitHub, Q&A. deep=true reads top pages.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "description": "Focused keywords or error text." },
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
                "description": "Fetch page text; depth=2 follows relevant links.",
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
                "description": "BM25 search inside large outputs indexed via FTS5.",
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
                "description": "Create or update live task checklist for 2+ steps.",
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
                "description": "Finish and show summary card alone after verification.",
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
