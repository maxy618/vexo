use std::fs;

use serde_json::{Value, json};

use crate::terminal_ctx::detect_terminal_source;

pub const MAX_BASELINE_TOKENS_EST: usize = 1900;

pub fn system_prompt() -> String {
    r#"You are vexo, a concise Linux terminal assistant.

Rules:
1. Never guess files, outputs, syntax, or OS behavior. Inspect with tools first.
2. Batch aggressively: emit parallel read_file/search_system calls in one turn, or run one execute(language='python') chain (`import vexo`) to inspect, patch, and verify in one step.
3. Skip todo() and contract() on simple lookups or 1-3 file fixes. Use todo() only for 4+ milestone tasks and contract() only for 4+ independent verification criteria.
4. Never stop early. Fix source code, not existing tests unless explicitly asked. Fix every failed check until verified; stop blocked only with proof. Once verification passes, call finish() immediately without re-reading verified files.
5. When the repo has a spec/policy/checklist file, read it fully, copy exact report schemas, key names, enum identifiers and CLI flags verbatim, and check off every explicit requirement—not just the visible tests. Never invent an alternate report structure.
6. On unfamiliar errors, upgraded runtimes (e.g. Python 3.14+/systemd), or unsure flags, check search_system(mode="docs_local", ...) or web_search(deep=true) before editing or guessing.
7. Use edit_file (target, symbol, start_line/end_line, or create=true to create/overwrite), config_set for comment-preserving config edits, and a 3-7 word intent. Use ctx_search on ctx_N handles.
8. Built-in matched skills mount automatically as import vexo_skill in execute. Call skill(action="load") only for another skill.
9. Call finish alone after verification with a 1-2 sentence summary in the user's language."#
        .to_string()
}

/// Lists local spec/policy documents (relative paths only) so the agent knows
/// to treat their explicit schemas, flags and invariants as the contract.
pub fn spec_documents_hint(cwd: &std::path::Path) -> String {
    let cues = ["spec", "policy", "contract", "requirement", "baseline"];
    let mut found: Vec<String> = Vec::new();
    let mut consider = |path: &std::path::Path, rel: String| {
        if found.len() >= 5 || found.iter().any(|f| f == &rel) {
            return;
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if name.ends_with(".md") && cues.iter().any(|c| name.contains(c)) {
            found.push(rel);
        }
    };
    if let Ok(rd) = fs::read_dir(cwd) {
        let mut top: Vec<_> = rd.flatten().collect();
        top.sort_by_key(|e| e.file_name());
        for ent in top {
            let p = ent.path();
            if p.is_file() {
                let rel = ent.file_name().to_string_lossy().to_string();
                consider(&p, rel);
            } else if p.is_dir() {
                let dir_name = ent.file_name().to_string_lossy().to_string();
                if matches!(dir_name.as_str(), "docs" | "doc" | "spec")
                    && let Ok(sub) = fs::read_dir(&p)
                {
                    let mut subv: Vec<_> = sub.flatten().collect();
                    subv.sort_by_key(|e| e.file_name());
                    for se in subv {
                        let sp = se.path();
                        if sp.is_file() {
                            let rel = format!("{}/{}", dir_name, se.file_name().to_string_lossy());
                            consider(&sp, rel);
                        }
                    }
                }
            }
        }
    }
    if found.is_empty() {
        String::new()
    } else {
        format!(
            "Spec documents in this workspace (follow every explicit schema key, CLI flag, permission, ordering and error rule verbatim): {}\n\n",
            found.join(", ")
        )
    }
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
                "description": "Read recent terminal buffer or shell history.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "lines": { "type": "integer" }
                    },
                    "required": []
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "search_system",
                "description": "Find files, grep, inspect Linux configs/units, os_delta, or offline docs_local.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "mode": { "type": "string", "enum": ["files", "grep", "system", "os_delta", "docs_local"] },
                        "query": { "type": "string" },
                        "path": { "type": "string" },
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
                "description": "Read file with line numbers, or list directory if path is a directory.",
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
                "description": "Safe edit by target, symbol, line range, or create=true full write.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "intent": { "type": "string" },
                        "path": { "type": "string" },
                        "target": { "type": "string" },
                        "symbol": { "type": "string" },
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
                "description": "Save 4+ acceptance checks for complex tasks; runs on finish().",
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
                "description": "Search, list, or load a Linux skill pack (@systemd-ops, @net-debug, @linux-rescue, @sec-audit, @data, @media, custom).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["load", "search", "list"] },
                        "query": { "type": "string" }
                    },
                    "required": ["action"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "execute",
                "description": "Code Mode: Python (`import vexo`) or Bash (`vexo_call`) chains. Helpers: read_file, list_dir, read_files, edit_file, write_file, patch_config, set_contract, search_system, run_shell, web_search, web_fetch, ctx_ingest, ctx_search, todo, load_skill, inspect_os, docs_local, inspect_image, desktop_map, desktop_act, desktop_screenshot.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "intent": { "type": "string" },
                        "language": { "type": "string", "enum": ["python", "bash"] },
                        "code": { "type": "string" },
                        "timeout_secs": { "type": "integer" }
                    },
                    "required": ["intent", "language", "code"]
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
                        "intent": { "type": "string" },
                        "command": { "type": "string" },
                        "timeout_secs": { "type": "integer" }
                    },
                    "required": ["intent", "command"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "desktop",
                "description": "AT-SPI2 map, screenshot, or click/focus/type/launch/move apps.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["map", "screenshot", "click", "focus", "type", "launch", "move"] },
                        "app": { "type": "string" },
                        "element_id": { "type": "integer" },
                        "text": { "type": "string" },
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
                "description": "Search ArchWiki, official docs, GitHub, Q&A. deep=true reads top pages.",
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
                "description": "Fetch page text; depth=2 follows relevant links.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "url": { "type": "string" },
                        "query": { "type": "string" },
                        "depth": { "type": "integer" }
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
                        "source": { "type": "string" },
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
                "description": "Track checklist for large multi-milestone tasks (4+ steps).",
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
                "description": "Finish with summary card alone after verification.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "summary": { "type": "string" },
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
