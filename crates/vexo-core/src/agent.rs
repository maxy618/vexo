use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use vexo_protocol::{
    AgentEvent, AgentTransport, CancelFlag, ConfirmDecision, ModelRisk, RiskLevel, RunHandle,
    RunRequest, SummaryCard, TodoItem, TodoStatus, ToolBadge, TraceRecord, TraceStep,
};

use crate::config::Config;
use crate::ctx_store::CtxStore;
use crate::files;
use crate::llm::{self, ChatMessage};
use crate::prompt;
use crate::safety;
use crate::store::TraceStore;
use crate::sys_search;
use crate::terminal_ctx;
use crate::tools;
use crate::web;

const MAX_TOOL_OUTPUT_BYTES: usize = 2048;

pub struct InProcessAgent {
    config: Arc<Config>,
}

impl InProcessAgent {
    pub fn new(config: Config) -> Self {
        Self {
            config: Arc::new(config),
        }
    }
}

pub struct CollectedRun {
    pub record: TraceRecord,
    pub todos: Vec<TodoItem>,
    pub ctx_saved_bytes: usize,
}

impl AgentTransport for InProcessAgent {
    fn start_run(&self, request: RunRequest) -> RunHandle {
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let (confirm_tx, confirm_rx) = mpsc::unbounded_channel();
        let cancel = CancelFlag::default();

        let config = Arc::clone(&self.config);
        let cancel_clone = cancel.clone();
        let tx_clone = event_tx.clone();

        tokio::spawn(async move {
            let outcome =
                run_agent_loop(config, request, tx_clone.clone(), confirm_rx, cancel_clone).await;
            if let Err(err) = outcome {
                let _ = tx_clone.send(AgentEvent::Error(err.to_string()));
            }
        });

        RunHandle {
            events: event_rx,
            confirm_tx,
            cancel,
        }
    }
}

async fn run_agent_loop(
    config: Arc<Config>,
    request: RunRequest,
    event_tx: mpsc::UnboundedSender<AgentEvent>,
    mut confirm_rx: mpsc::UnboundedReceiver<(usize, ConfirmDecision)>,
    cancel: CancelFlag,
) -> anyhow::Result<()> {
    let started = Instant::now();
    let model = request
        .model_override
        .clone()
        .unwrap_or_else(|| config.model.clone());
    let confirm_mode = request.confirm_mode_override.unwrap_or(config.confirm_mode);
    let api_key = config.resolve_api_key();
    let client = llm::create_http_client()?;
    let tools = prompt::tool_definitions();
    let mut ctx_store = CtxStore::new()?;
    let mut todos: Vec<TodoItem> = Vec::new();

    let sys = format!(
        "{}\n\n{}",
        prompt::system_prompt(),
        prompt::environment_header()
    );
    let mut messages = vec![
        ChatMessage::system(sys),
        ChatMessage::user(request.prompt.clone()),
    ];

    let mut thinking_all = String::new();
    let mut steps: Vec<TraceStep> = Vec::new();
    let mut tool_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut prompt_tokens: Option<u64> = None;
    let mut completion_tokens: Option<u64> = None;
    let mut step_seq: usize = 0;
    let mut final_summary: Option<FinishPayload> = None;
    let mut no_tool_nudges: usize = 0;
    let mut todo_nudges: usize = 0;
    let mut todo_plan_nudges: usize = 0;
    let prompt_looks_actionable = looks_actionable(&request.prompt);
    let prompt_looks_multi_step = looks_multi_step(&request.prompt);

    for turn in 0..config.max_steps.max(1) {
        if cancel.is_cancelled() {
            let _ = event_tx.send(AgentEvent::Error("Cancelled by user.".to_string()));
            return Ok(());
        }

        compact_old_tool_messages(&mut messages);

        let outcome = match llm::stream_chat_completion(
            &client,
            &config.api_base,
            api_key.as_deref(),
            &model,
            &messages,
            &tools,
            |chunk| llm::notify_thinking(&event_tx, chunk),
        )
        .await
        {
            Ok(o) => o,
            Err(err) => {
                let _ = event_tx.send(AgentEvent::Error(err.to_string()));
                return Ok(());
            }
        };

        let _ = event_tx.send(AgentEvent::ThinkingDone);

        if outcome.prompt_tokens.is_some() {
            prompt_tokens = outcome.prompt_tokens;
        }
        if outcome.completion_tokens.is_some() {
            completion_tokens = outcome.completion_tokens;
        }
        if !outcome.reasoning_content.is_empty() {
            if !thinking_all.is_empty() {
                thinking_all.push('\n');
            }
            thinking_all.push_str(&outcome.reasoning_content);
        }

        if outcome.tool_calls.is_empty() {
            let text = outcome.content.trim();
            if turn == 0 && prompt_looks_actionable && no_tool_nudges < 1 {
                no_tool_nudges += 1;
                if !text.is_empty() {
                    messages.push(ChatMessage::assistant(Some(text.to_string()), None, None));
                }
                messages.push(ChatMessage::user(
                    "Do not answer from memory. Call the available tools to inspect files, logs, system state, or search the web first.",
                ));
                continue;
            }
            if has_unfinished_todos(&todos) && todo_nudges < 2 {
                todo_nudges += 1;
                if !text.is_empty() {
                    messages.push(ChatMessage::assistant(Some(text.to_string()), None, None));
                }
                messages.push(ChatMessage::user(
                    "Unfinished todo items remain. Complete them using tools or update todo statuses before finishing.",
                ));
                continue;
            }
            if !text.is_empty() {
                final_summary = Some(parse_plain_text_finish(text));
            } else {
                final_summary = Some(FinishPayload {
                    summary: "Task completed.".to_string(),
                    details: Vec::new(),
                    next_step: None,
                });
            }
            break;
        }

        let reasoning_opt = if outcome.reasoning_content.is_empty() {
            None
        } else {
            Some(outcome.reasoning_content.clone())
        };
        messages.push(ChatMessage::assistant(
            if outcome.content.is_empty() {
                None
            } else {
                Some(outcome.content.clone())
            },
            reasoning_opt,
            Some(outcome.tool_calls.clone()),
        ));

        let mut asked_finish: Option<(String, FinishPayload)> = None;
        let mut had_non_finish_tool = false;
        for call in outcome.tool_calls {
            if cancel.is_cancelled() {
                let _ = event_tx.send(AgentEvent::Error("Cancelled by user.".to_string()));
                return Ok(());
            }
            step_seq += 1;
            let tool_name = call.function.name.as_str();
            let args = match parse_tool_args(&call.function.arguments) {
                Ok(v) => v,
                Err(err) => {
                    let msg = format!(
                        "argument parse error for {tool_name}: {err}. Retry with valid JSON."
                    );
                    let _ = event_tx.send(AgentEvent::StepFinished {
                        id: step_seq,
                        tool: ToolBadge::Bash,
                        intent: format!("Invalid arguments for {tool_name}"),
                        ok: false,
                        preview: msg.clone(),
                    });
                    messages.push(ChatMessage::tool(call.id.clone(), msg));
                    continue;
                }
            };

            if tool_name != "finish" {
                had_non_finish_tool = true;
            }

            let tool_result: Option<String> = match tool_name {
                "finish" => {
                    asked_finish = Some((
                        call.id.clone(),
                        FinishPayload {
                            summary: args
                                .get("summary")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .trim()
                                .to_string(),
                            details: extract_string_list(args.get("details")),
                            next_step: args
                                .get("next_step")
                                .and_then(Value::as_str)
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty()),
                        },
                    ));
                    None
                }
                "todo" => {
                    let intent = "Updating task checklist".to_string();
                    let _ = event_tx.send(AgentEvent::StepStarted {
                        id: step_seq,
                        tool: ToolBadge::Todo,
                        intent: intent.clone(),
                        command: None,
                    });
                    let items = extract_todo_items(args.get("items"));
                    if items.is_empty() {
                        let msg =
                            "todo error: pass a non-empty items array with id, title, and status"
                                .to_string();
                        let _ = event_tx.send(AgentEvent::StepFinished {
                            id: step_seq,
                            tool: ToolBadge::Todo,
                            intent,
                            ok: false,
                            preview: msg.clone(),
                        });
                        Some(msg)
                    } else {
                        todos = items.clone();
                        let done_n = todos
                            .iter()
                            .filter(|t| t.status == TodoStatus::Done)
                            .count();
                        let _ = event_tx.send(AgentEvent::TodoUpdated(todos.clone()));
                        *tool_counts.entry("todo".to_string()).or_default() += 1;
                        let summary_txt = format!("todo {done_n}/{} done", todos.len());
                        steps.push(TraceStep {
                            tool: "todo".to_string(),
                            intent: intent.clone(),
                            command: None,
                            exit_code: Some(0),
                            output: summary_txt.clone(),
                            ok: true,
                        });
                        let _ = event_tx.send(AgentEvent::StepFinished {
                            id: step_seq,
                            tool: ToolBadge::Todo,
                            intent,
                            ok: true,
                            preview: summary_txt.clone(),
                        });
                        Some(summary_txt)
                    }
                }
                "read_terminal" => {
                    let lines = args
                        .get("lines")
                        .and_then(Value::as_u64)
                        .unwrap_or(40)
                        .clamp(5, 120) as usize;
                    let intent = "Reading recent terminal output".to_string();
                    let _ = event_tx.send(AgentEvent::StepStarted {
                        id: step_seq,
                        tool: ToolBadge::Logs,
                        intent: intent.clone(),
                        command: None,
                    });
                    let (source, content) = terminal_ctx::read_terminal_context(lines);
                    let clean = terminal_ctx::exclude_ring_from_lines(&content, lines);
                    let (digested, indexed) = ctx_store.ingest_if_large("terminal.log", &clean)?;
                    let preview = tools::first_meaningful_line(&clean);
                    *tool_counts.entry("logs".to_string()).or_default() += 1;
                    steps.push(TraceStep {
                        tool: "logs".to_string(),
                        intent: intent.clone(),
                        command: Some(format!("source={source}, lines={lines}")),
                        exit_code: Some(0),
                        output: clean.clone(),
                        ok: true,
                    });
                    let _ = event_tx.send(AgentEvent::StepFinished {
                        id: step_seq,
                        tool: ToolBadge::Logs,
                        intent,
                        ok: true,
                        preview: if indexed {
                            "Indexed via Context Mode".to_string()
                        } else {
                            preview
                        },
                    });
                    Some(format!("[{source}]\n{digested}"))
                }
                "search_system" => {
                    let mode = args
                        .get("mode")
                        .and_then(Value::as_str)
                        .unwrap_or("files")
                        .to_string();
                    let query = args
                        .get("query")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let path = args
                        .get("path")
                        .and_then(Value::as_str)
                        .map(ToString::to_string);
                    let max_results = args
                        .get("max_results")
                        .and_then(Value::as_u64)
                        .unwrap_or(25)
                        .clamp(1, 80) as usize;
                    let intent = format!("Searching {mode}: {query}");
                    let _ = event_tx.send(AgentEvent::StepStarted {
                        id: step_seq,
                        tool: ToolBadge::Find,
                        intent: intent.clone(),
                        command: Some(format!("{mode} {query}")),
                    });
                    let mode_c = mode.clone();
                    let q_c = query.clone();
                    let p_c = path.clone();
                    let res = tokio::task::spawn_blocking(move || {
                        sys_search::search_system(&mode_c, &q_c, p_c.as_deref(), max_results)
                    })
                    .await
                    .unwrap_or_else(|e| Err(anyhow::anyhow!("search task failed: {e}")));
                    let (ok, raw_out) = match res {
                        Ok(o) => (true, o),
                        Err(e) => (false, format!("search_system error: {e}")),
                    };
                    let (digested, _) =
                        ctx_store.ingest_if_large(&format!("search_{mode}.txt"), &raw_out)?;
                    let preview = tools::first_meaningful_line(&raw_out);
                    *tool_counts.entry("find".to_string()).or_default() += 1;
                    steps.push(TraceStep {
                        tool: "find".to_string(),
                        intent: intent.clone(),
                        command: path
                            .map(|p| format!("{mode} {query} in {p}"))
                            .or(Some(format!("{mode} {query}"))),
                        exit_code: if ok { Some(0) } else { Some(1) },
                        output: raw_out,
                        ok,
                    });
                    let _ = event_tx.send(AgentEvent::StepFinished {
                        id: step_seq,
                        tool: ToolBadge::Find,
                        intent,
                        ok,
                        preview,
                    });
                    Some(digested)
                }
                "read_file" => {
                    let path = args
                        .get("path")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let start_line = args
                        .get("start_line")
                        .and_then(Value::as_u64)
                        .map(|v| v as usize);
                    let end_line = args
                        .get("end_line")
                        .and_then(Value::as_u64)
                        .map(|v| v as usize);
                    let intent = format!("Reading {}", short_path(&path));
                    let _ = event_tx.send(AgentEvent::StepStarted {
                        id: step_seq,
                        tool: ToolBadge::File,
                        intent: intent.clone(),
                        command: Some(path.clone()),
                    });
                    let res = files::read_file_lines(&path, start_line, end_line);
                    let (ok, raw_out) = match res {
                        Ok(o) => (true, o),
                        Err(e) => (false, format!("read_file error: {e}")),
                    };
                    let explicit_slice = start_line.is_some() || end_line.is_some();
                    let should_ctx =
                        raw_out.len() > 10_000 && (!explicit_slice || raw_out.len() > 12_000);
                    let digested = if should_ctx {
                        ctx_store.ingest_if_large(&path, &raw_out)?.0
                    } else {
                        tools::truncate_tool_output(&raw_out, MAX_TOOL_OUTPUT_BYTES.max(6000))
                    };
                    let preview = tools::first_meaningful_line(&raw_out);
                    *tool_counts.entry("file".to_string()).or_default() += 1;
                    steps.push(TraceStep {
                        tool: "file".to_string(),
                        intent: intent.clone(),
                        command: Some(path.clone()),
                        exit_code: if ok { Some(0) } else { Some(1) },
                        output: raw_out,
                        ok,
                    });
                    let _ = event_tx.send(AgentEvent::StepFinished {
                        id: step_seq,
                        tool: ToolBadge::File,
                        intent,
                        ok,
                        preview,
                    });
                    Some(digested)
                }
                "edit_file" => {
                    let intent = args
                        .get("intent")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Editing file");
                    let path = args
                        .get("path")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or("");
                    let target = args.get("target").and_then(Value::as_str);
                    let replacement = args
                        .get("replacement")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let replace_all = args
                        .get("replace_all")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let create = args.get("create").and_then(Value::as_bool).unwrap_or(false);

                    if path.is_empty() {
                        Some("edit_file error: path is empty".to_string())
                    } else {
                        let _ = event_tx.send(AgentEvent::StepStarted {
                            id: step_seq,
                            tool: ToolBadge::File,
                            intent: intent.to_string(),
                            command: Some(format!("edit {path}")),
                        });
                        match files::plan_edit(path, target, replacement, replace_all, create) {
                            Err(err) => {
                                *tool_counts.entry("file".to_string()).or_default() += 1;
                                steps.push(TraceStep {
                                    tool: "file".to_string(),
                                    intent: intent.to_string(),
                                    command: Some(format!("edit {path}")),
                                    exit_code: Some(1),
                                    output: err.to_string(),
                                    ok: false,
                                });
                                let _ = event_tx.send(AgentEvent::StepFinished {
                                    id: step_seq,
                                    tool: ToolBadge::File,
                                    intent: intent.to_string(),
                                    ok: false,
                                    preview: err.to_string(),
                                });
                                Some(format!("edit_file error: {err}"))
                            }
                            Ok(plan) => {
                                let must_confirm =
                                    safety::needs_confirmation(RiskLevel::Mutating, confirm_mode);
                                let mut allowed = true;
                                if must_confirm {
                                    let _ = event_tx.send(AgentEvent::ConfirmRequired {
                                        id: step_seq,
                                        intent: intent.to_string(),
                                        command: format!("edit_file {}", plan.path.display()),
                                        risk: RiskLevel::Mutating,
                                        diff_preview: Some(plan.diff_preview.clone()),
                                    });
                                    allowed = matches!(
                                        wait_confirm(&mut confirm_rx, &cancel).await,
                                        Some(ConfirmDecision::Allow)
                                    );
                                }
                                if !allowed {
                                    let _ = event_tx.send(AgentEvent::StepFinished {
                                        id: step_seq,
                                        tool: ToolBadge::File,
                                        intent: intent.to_string(),
                                        ok: false,
                                        preview: "Cancelled by user".to_string(),
                                    });
                                    Some("edit cancelled by user".to_string())
                                } else {
                                    let _ = event_tx.send(AgentEvent::StepStarted {
                                        id: step_seq,
                                        tool: ToolBadge::File,
                                        intent: intent.to_string(),
                                        command: Some(format!(
                                            "{} {}",
                                            if plan.existed { "edit" } else { "create" },
                                            plan.path.display()
                                        )),
                                    });
                                    match files::apply_edit(&plan) {
                                        Ok(out) => {
                                            let preview = tools::first_meaningful_line(&out);
                                            *tool_counts.entry("file".to_string()).or_default() +=
                                                1;
                                            steps.push(TraceStep {
                                                tool: "file".to_string(),
                                                intent: intent.to_string(),
                                                command: Some(format!(
                                                    "edit {}",
                                                    plan.path.display()
                                                )),
                                                exit_code: Some(0),
                                                output: out.clone(),
                                                ok: true,
                                            });
                                            let _ = event_tx.send(AgentEvent::StepFinished {
                                                id: step_seq,
                                                tool: ToolBadge::File,
                                                intent: intent.to_string(),
                                                ok: true,
                                                preview,
                                            });
                                            Some(tools::truncate_tool_output(
                                                &out,
                                                MAX_TOOL_OUTPUT_BYTES,
                                            ))
                                        }
                                        Err(err) => {
                                            let _ = event_tx.send(AgentEvent::StepFinished {
                                                id: step_seq,
                                                tool: ToolBadge::File,
                                                intent: intent.to_string(),
                                                ok: false,
                                                preview: err.to_string(),
                                            });
                                            Some(format!("edit_file failed: {err}"))
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                "run_shell" => {
                    let intent = args
                        .get("intent")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Running command");
                    let command = args
                        .get("command")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or("");
                    let model_risk = args
                        .get("risk")
                        .and_then(Value::as_str)
                        .and_then(ModelRisk::parse);

                    if command.is_empty() {
                        Some("error: command is empty".to_string())
                    } else {
                        let risk = safety::evaluate_command(command, model_risk);
                        match risk {
                            RiskLevel::Blocked => {
                                steps.push(TraceStep {
                                    tool: "bash".to_string(),
                                    intent: intent.to_string(),
                                    command: Some(command.to_string()),
                                    exit_code: None,
                                    output: "blocked by safety policy".to_string(),
                                    ok: false,
                                });
                                let _ = event_tx.send(AgentEvent::StepFinished {
                                    id: step_seq,
                                    tool: ToolBadge::Bash,
                                    intent: intent.to_string(),
                                    ok: false,
                                    preview: "Blocked dangerous command".to_string(),
                                });
                                Some(
                                    "blocked: dangerous command rejected by safety policy. Try a safe non-destructive alternative."
                                        .to_string(),
                                )
                            }
                            level if safety::needs_confirmation(level, confirm_mode) => {
                                let _ = event_tx.send(AgentEvent::ConfirmRequired {
                                    id: step_seq,
                                    intent: intent.to_string(),
                                    command: command.to_string(),
                                    risk: level,
                                    diff_preview: None,
                                });
                                match wait_confirm(&mut confirm_rx, &cancel).await {
                                    Some(ConfirmDecision::Allow) => {
                                        execute_shell_and_track(
                                            &event_tx,
                                            &mut steps,
                                            &mut tool_counts,
                                            &mut ctx_store,
                                            step_seq,
                                            intent.to_string(),
                                            command,
                                        )
                                        .await
                                    }
                                    _ => {
                                        let _ = event_tx.send(AgentEvent::StepFinished {
                                            id: step_seq,
                                            tool: ToolBadge::Bash,
                                            intent: intent.to_string(),
                                            ok: false,
                                            preview: "Cancelled by user".to_string(),
                                        });
                                        Some("cancelled by user".to_string())
                                    }
                                }
                            }
                            _ => {
                                execute_shell_and_track(
                                    &event_tx,
                                    &mut steps,
                                    &mut tool_counts,
                                    &mut ctx_store,
                                    step_seq,
                                    intent.to_string(),
                                    command,
                                )
                                .await
                            }
                        }
                    }
                }
                "web_search" => {
                    let query = args
                        .get("query")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or("");
                    let deep = args.get("deep").and_then(Value::as_bool).unwrap_or(false);
                    let limit = args
                        .get("limit")
                        .and_then(Value::as_u64)
                        .unwrap_or(6)
                        .clamp(3, 10) as usize;
                    let intent = format!("Searching web: {}", clip_str(query, 48));
                    let _ = event_tx.send(AgentEvent::StepStarted {
                        id: step_seq,
                        tool: ToolBadge::Web,
                        intent: intent.clone(),
                        command: Some(format!("web_search {query}")),
                    });
                    match web::web_search(&client, &config, query, deep, limit).await {
                        Ok(outcome) => {
                            let raw_out = outcome.corpus;
                            let (digested, _) =
                                ctx_store.ingest_if_large("web_search.txt", &raw_out)?;
                            let preview = tools::first_meaningful_line(&raw_out);
                            *tool_counts.entry("web".to_string()).or_default() += 1;
                            steps.push(TraceStep {
                                tool: "web".to_string(),
                                intent: intent.clone(),
                                command: Some(format!("web_search {query} deep={deep}")),
                                exit_code: Some(0),
                                output: raw_out,
                                ok: true,
                            });
                            let _ = event_tx.send(AgentEvent::StepFinished {
                                id: step_seq,
                                tool: ToolBadge::Web,
                                intent,
                                ok: true,
                                preview,
                            });
                            Some(digested)
                        }
                        Err(err) => {
                            let msg = format!("web_search error: {err}");
                            steps.push(TraceStep {
                                tool: "web".to_string(),
                                intent: intent.clone(),
                                command: Some(format!("web_search {query}")),
                                exit_code: Some(1),
                                output: msg.clone(),
                                ok: false,
                            });
                            let _ = event_tx.send(AgentEvent::StepFinished {
                                id: step_seq,
                                tool: ToolBadge::Web,
                                intent,
                                ok: false,
                                preview: msg.clone(),
                            });
                            Some(msg)
                        }
                    }
                }
                "web_fetch" => {
                    let url = args
                        .get("url")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or("");
                    let focus = args.get("query").and_then(Value::as_str);
                    let depth = args
                        .get("depth")
                        .and_then(Value::as_u64)
                        .unwrap_or(1)
                        .clamp(1, 2) as usize;
                    let intent = format!("Fetching {}", clip_str(url, 48));
                    let _ = event_tx.send(AgentEvent::StepStarted {
                        id: step_seq,
                        tool: ToolBadge::Web,
                        intent: intent.clone(),
                        command: Some(format!("web_fetch {url} depth={depth}")),
                    });
                    match web::web_fetch(&client, url, focus, depth).await {
                        Ok(raw_out) => {
                            let (digested, _) =
                                ctx_store.ingest_if_large("web_page.txt", &raw_out)?;
                            let preview = tools::first_meaningful_line(&raw_out);
                            *tool_counts.entry("web".to_string()).or_default() += 1;
                            steps.push(TraceStep {
                                tool: "web".to_string(),
                                intent: intent.clone(),
                                command: Some(format!("web_fetch {url} depth={depth}")),
                                exit_code: Some(0),
                                output: raw_out,
                                ok: true,
                            });
                            let _ = event_tx.send(AgentEvent::StepFinished {
                                id: step_seq,
                                tool: ToolBadge::Web,
                                intent,
                                ok: true,
                                preview,
                            });
                            Some(digested)
                        }
                        Err(err) => {
                            let msg = format!("web_fetch error: {err}");
                            steps.push(TraceStep {
                                tool: "web".to_string(),
                                intent: intent.clone(),
                                command: Some(format!("web_fetch {url}")),
                                exit_code: Some(1),
                                output: msg.clone(),
                                ok: false,
                            });
                            let _ = event_tx.send(AgentEvent::StepFinished {
                                id: step_seq,
                                tool: ToolBadge::Web,
                                intent,
                                ok: false,
                                preview: msg.clone(),
                            });
                            Some(msg)
                        }
                    }
                }
                "ctx_search" => {
                    let query = args
                        .get("query")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or("");
                    let source = args.get("source").and_then(Value::as_str);
                    let limit = args
                        .get("limit")
                        .and_then(Value::as_u64)
                        .unwrap_or(4)
                        .clamp(1, 8) as usize;
                    let intent = format!("Searching indexed context: {}", clip_str(query, 40));
                    let _ = event_tx.send(AgentEvent::StepStarted {
                        id: step_seq,
                        tool: ToolBadge::Ctx,
                        intent: intent.clone(),
                        command: Some(format!("ctx_search {query}")),
                    });
                    match ctx_store.search(query, source, limit) {
                        Ok(raw_out) => {
                            let preview = tools::first_meaningful_line(&raw_out);
                            *tool_counts.entry("ctx".to_string()).or_default() += 1;
                            steps.push(TraceStep {
                                tool: "ctx".to_string(),
                                intent: intent.clone(),
                                command: Some(format!("ctx_search {query}")),
                                exit_code: Some(0),
                                output: raw_out.clone(),
                                ok: true,
                            });
                            let _ = event_tx.send(AgentEvent::StepFinished {
                                id: step_seq,
                                tool: ToolBadge::Ctx,
                                intent,
                                ok: true,
                                preview,
                            });
                            Some(tools::truncate_tool_output(&raw_out, MAX_TOOL_OUTPUT_BYTES))
                        }
                        Err(err) => {
                            let msg = format!("ctx_search error: {err}");
                            let _ = event_tx.send(AgentEvent::StepFinished {
                                id: step_seq,
                                tool: ToolBadge::Ctx,
                                intent,
                                ok: false,
                                preview: msg.clone(),
                            });
                            Some(msg)
                        }
                    }
                }
                _ => Some(format!("unknown tool: {tool_name}")),
            };

            if let Some(result_text) = tool_result {
                messages.push(ChatMessage::tool(call.id.clone(), result_text));
            }
        }

        if let Some((finish_id, payload)) = asked_finish {
            if had_non_finish_tool {
                messages.push(ChatMessage::tool(
                    finish_id,
                    "finish deferred: inspect the tool results from this turn before calling finish.",
                ));
                continue;
            }
            if has_unfinished_todos(&todos) && todo_nudges < 2 {
                todo_nudges += 1;
                messages.push(ChatMessage::tool(
                    finish_id,
                    "Cannot finish yet: unfinished todo items remain. Complete them or mark them done/skipped with todo() first.",
                ));
                continue;
            }
            final_summary = Some(payload);
            break;
        }

        if turn == 0
            && todos.is_empty()
            && prompt_looks_multi_step
            && todo_plan_nudges < 1
            && let Some(last_tool) = messages.iter_mut().rev().find(|m| m.role == "tool")
        {
            todo_plan_nudges += 1;
            if let Some(content) = last_tool.content.as_mut() {
                content.push_str(
                    "\n[Note: Multi-step task detected. Call todo() next to track steps.]",
                );
            }
        }
    }

    let payload = final_summary.unwrap_or_else(|| FinishPayload {
        summary: "Reached step limit. Inspect details with vexo trace.".to_string(),
        details: Vec::new(),
        next_step: None,
    });

    let tool_counts_vec: Vec<(String, usize)> = tool_counts.into_iter().collect();
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let ctx_saved_bytes = ctx_store.saved_bytes();
    let mut card = SummaryCard {
        summary: clean_summary(&payload.summary),
        details: payload.details.into_iter().take(3).collect(),
        next_step: payload.next_step,
        steps_count: steps.len(),
        tool_counts: tool_counts_vec,
        elapsed_ms,
        trace_id: 0,
        ctx_saved_bytes,
    };

    let record = TraceRecord {
        id: 0,
        created_at: Utc::now().to_rfc3339(),
        model,
        prompt: request.prompt,
        thinking: thinking_all,
        steps,
        summary: card.clone(),
        prompt_tokens,
        completion_tokens,
    };

    if let Ok(store) = TraceStore::open_default()
        && let Ok(id) = store.insert_record(&record)
    {
        card.trace_id = id;
    }

    let _ = event_tx.send(AgentEvent::Completed(card));
    Ok(())
}

async fn execute_shell_and_track(
    event_tx: &mpsc::UnboundedSender<AgentEvent>,
    steps: &mut Vec<TraceStep>,
    tool_counts: &mut BTreeMap<String, usize>,
    ctx_store: &mut CtxStore,
    step_seq: usize,
    intent: String,
    command: &str,
) -> Option<String> {
    let _ = event_tx.send(AgentEvent::StepStarted {
        id: step_seq,
        tool: ToolBadge::Bash,
        intent: intent.clone(),
        command: Some(command.to_string()),
    });

    let result = tools::run_shell_command(command, 30).await;
    let (ok, exit_code, raw_output) = match result {
        Ok(res) => (
            !res.timed_out && res.exit_code.unwrap_or(1) == 0,
            res.exit_code,
            res.output,
        ),
        Err(err) => (false, None, err.to_string()),
    };

    let preview = tools::first_meaningful_line(&raw_output);
    *tool_counts.entry("bash".to_string()).or_default() += 1;
    steps.push(TraceStep {
        tool: "bash".to_string(),
        intent: intent.clone(),
        command: Some(command.to_string()),
        exit_code,
        output: raw_output.clone(),
        ok,
    });
    let _ = event_tx.send(AgentEvent::StepFinished {
        id: step_seq,
        tool: ToolBadge::Bash,
        intent,
        ok,
        preview,
    });

    let (digested, indexed) = ctx_store
        .ingest_if_large("shell_output.txt", &raw_output)
        .unwrap_or_else(|_| (raw_output.clone(), false));
    if raw_output.trim().is_empty() {
        Some(format!("exit_code={exit_code:?} output=(empty)"))
    } else if indexed {
        Some(format!("exit_code={exit_code:?}\n{digested}"))
    } else {
        Some(format!(
            "exit_code={exit_code:?}\n{}",
            tools::truncate_tool_output(&raw_output, MAX_TOOL_OUTPUT_BYTES)
        ))
    }
}

async fn wait_confirm(
    confirm_rx: &mut mpsc::UnboundedReceiver<(usize, ConfirmDecision)>,
    cancel: &CancelFlag,
) -> Option<ConfirmDecision> {
    loop {
        if cancel.is_cancelled() {
            return Some(ConfirmDecision::Deny);
        }
        let (_, decision) = tokio::select! {
            msg = confirm_rx.recv() => msg?,
            _ = tokio::time::sleep(Duration::from_millis(60)) => continue,
        };
        return Some(decision);
    }
}

struct FinishPayload {
    summary: String,
    details: Vec<String>,
    next_step: Option<String>,
}

fn extract_string_list(val: Option<&Value>) -> Vec<String> {
    let Some(arr) = val.and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .take(3)
        .collect()
}

fn extract_todo_items(val: Option<&Value>) -> Vec<TodoItem> {
    let Some(arr) = val.and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .enumerate()
        .take(12)
        .filter_map(|(i, v)| {
            let title = v.get("title").and_then(Value::as_str)?.trim().to_string();
            if title.is_empty() {
                return None;
            }
            let id = v
                .get("id")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| (i + 1).to_string());
            let status = match v.get("status").and_then(Value::as_str).unwrap_or("pending") {
                "in_progress" | "in-progress" | "active" => TodoStatus::InProgress,
                "done" | "completed" => TodoStatus::Done,
                "skipped" => TodoStatus::Skipped,
                _ => TodoStatus::Pending,
            };
            Some(TodoItem { id, title, status })
        })
        .collect()
}

fn has_unfinished_todos(todos: &[TodoItem]) -> bool {
    !todos.is_empty()
        && todos
            .iter()
            .any(|t| matches!(t.status, TodoStatus::Pending | TodoStatus::InProgress))
}

fn parse_tool_args(raw: &str) -> Result<Value, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(json!({}));
    }
    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        return Ok(val);
    }
    let unwrapped = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```JSON"))
        .or_else(|| trimmed.strip_prefix("```"))
        .and_then(|s| s.strip_suffix("```"))
        .map(str::trim)
        .unwrap_or(trimmed);
    serde_json::from_str::<Value>(unwrapped).map_err(|e| format!("invalid JSON ({e})"))
}

fn compact_old_tool_messages(messages: &mut [ChatMessage]) {
    let len = messages.len();
    if len <= 8 {
        return;
    }
    let cutoff = len.saturating_sub(6);
    for msg in &mut messages[..cutoff] {
        if msg.role != "tool" {
            continue;
        }
        let Some(content) = msg.content.as_ref() else {
            continue;
        };
        if content.len() <= 320 {
            continue;
        }
        let first_line = content
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("tool output");
        let handle = content
            .split_whitespace()
            .find(|tok| tok.starts_with("ctx_"))
            .map(|t| t.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_'))
            .unwrap_or("");
        let mut condensed = String::new();
        if let Some(exit_part) = content
            .lines()
            .find(|l| l.trim_start().starts_with("exit_code="))
        {
            condensed.push_str(exit_part.trim());
            condensed.push('\n');
        }
        condensed.push_str(first_line);
        if !handle.is_empty() && !condensed.contains(handle) {
            condensed.push_str(&format!(" [{handle}]"));
        }
        condensed
            .push_str("\n[compacted earlier tool output; use ctx_search or re-read if needed]");
        msg.content = Some(condensed);
    }
}

fn looks_actionable(prompt: &str) -> bool {
    let lower = prompt.to_lowercase();
    let cues = [
        "fix",
        "check",
        "find",
        "search",
        "read",
        "edit",
        "create",
        "delete",
        "error",
        "log",
        "file",
        "config",
        "service",
        "port",
        "web",
        "browse",
        "why",
        "how",
        "run",
        "test",
        "latest",
        "version",
        "release",
        "install",
        "update",
        "compare",
        "what is",
        "explain",
        "docs",
        "debug",
        "почини",
        "проверь",
        "найди",
        "посмотри",
        "исправь",
        "ошибк",
        "лог",
        "файл",
        "конфиг",
        "сервис",
        "порт",
        "интернет",
        "веб",
        "почему",
        "как",
        "версия",
        "установи",
        "обнови",
        "что такое",
        "объясни",
        "документац",
        "туду",
        "todo",
        "план",
        "погугли",
        "загугли",
    ];
    cues.iter().any(|c| lower.contains(c))
}

fn looks_multi_step(prompt: &str) -> bool {
    let lower = prompt.to_lowercase();
    let cues = [
        "todo",
        "plan",
        "step",
        "then ",
        "after ",
        "and fix",
        "and update",
        "and verify",
        "and check",
        "refactor",
        "debug",
        "investigate",
        "migrate",
        "compare",
        "research",
        "почини",
        "исправь",
        "обнови",
        "сделай",
        "настрой",
        "исследуй",
        "разберись",
        "туду",
        "план",
        "шаг",
        "подряд",
        "сравни",
    ];
    cues.iter().any(|c| lower.contains(c)) || prompt.matches(';').count() >= 1
}

fn short_path(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_string()
}

fn clip_str(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn parse_plain_text_finish(text: &str) -> FinishPayload {
    let raw_lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("```"))
        .collect();
    if raw_lines.is_empty() {
        return FinishPayload {
            summary: "Done.".to_string(),
            details: Vec::new(),
            next_step: None,
        };
    }

    let clean_one = |l: &str| -> String { l.trim_start_matches(['#', '-', '*', ' ']).to_string() };
    let first = clean_one(raw_lines[0]);
    let (summary, detail_start) = if first.ends_with(':')
        || (first.chars().count() < 16 && !first.ends_with('.') && raw_lines.len() > 1)
    {
        let second = raw_lines[1]
            .trim_start_matches([
                '#', '-', '*', ' ', '>', '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', '.', ')',
            ])
            .trim();
        (format!("{first} {second}"), 2usize)
    } else {
        (first, 1usize)
    };
    let details: Vec<String> = raw_lines
        .into_iter()
        .skip(detail_start)
        .take(3)
        .map(clean_one)
        .filter(|l| !l.is_empty())
        .collect();

    FinishPayload {
        summary,
        details,
        next_step: None,
    }
}

fn clean_summary(summary: &str) -> String {
    let trimmed = summary.trim().trim_matches(['"', '\'']);
    if trimmed.is_empty() {
        "Task completed.".to_string()
    } else {
        trimmed.to_string()
    }
}

pub async fn run_collect_trace(agent: &InProcessAgent, request: RunRequest) -> CollectedRun {
    let handle = agent.start_run(request);
    let mut events = handle.events;
    let confirm_tx = handle.confirm_tx;
    let mut todos = Vec::new();
    let mut card: Option<SummaryCard> = None;

    while let Some(ev) = events.recv().await {
        match ev {
            AgentEvent::ConfirmRequired { id, .. } => {
                let _ = confirm_tx.send((id, ConfirmDecision::Deny));
            }
            AgentEvent::TodoUpdated(items) => {
                todos = items;
            }
            AgentEvent::Completed(c) => {
                card = Some(c);
                break;
            }
            AgentEvent::Error(msg) => {
                card = Some(SummaryCard {
                    summary: msg,
                    details: Vec::new(),
                    next_step: None,
                    steps_count: 0,
                    tool_counts: Vec::new(),
                    elapsed_ms: 0,
                    trace_id: 0,
                    ctx_saved_bytes: 0,
                });
                break;
            }
            _ => {}
        }
    }

    let card = card.unwrap_or(SummaryCard {
        summary: "Run ended unexpectedly.".to_string(),
        details: Vec::new(),
        next_step: None,
        steps_count: 0,
        tool_counts: Vec::new(),
        elapsed_ms: 0,
        trace_id: 0,
        ctx_saved_bytes: 0,
    });

    let record = if card.trace_id > 0
        && let Ok(store) = TraceStore::open_default()
        && let Ok(Some(rec)) = store.get_trace(card.trace_id)
    {
        rec
    } else {
        TraceRecord {
            id: card.trace_id,
            created_at: Utc::now().to_rfc3339(),
            model: String::new(),
            prompt: String::new(),
            thinking: String::new(),
            steps: Vec::new(),
            summary: card.clone(),
            prompt_tokens: None,
            completion_tokens: None,
        }
    };

    CollectedRun {
        record,
        todos,
        ctx_saved_bytes: card.ctx_saved_bytes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_plain_text_into_structured_finish_payload() {
        let payload = parse_plain_text_finish(
            "Fixed nginx config.\n- Removed stray semicolon on line 14\n- Restarted nginx",
        );
        assert_eq!(payload.summary, "Fixed nginx config.");
        assert_eq!(payload.details.len(), 2);
    }

    #[test]
    fn rejects_excess_details_over_three() {
        let val = serde_json::json!(["a", "b", "c", "d"]);
        assert_eq!(extract_string_list(Some(&val)).len(), 3);
    }

    #[test]
    fn tracks_unfinished_todos_and_extracts_items() {
        let val = serde_json::json!([
            {"id": "1", "title": "Read log", "status": "done"},
            {"id": "2", "title": "Patch config", "status": "in_progress"}
        ]);
        let items = extract_todo_items(Some(&val));
        assert_eq!(items.len(), 2);
        assert!(has_unfinished_todos(&items));
    }

    #[test]
    fn parses_tool_args_direct_empty_fenced_and_invalid() {
        assert_eq!(parse_tool_args("").unwrap(), json!({}));
        assert_eq!(parse_tool_args("  ").unwrap(), json!({}));
        assert_eq!(parse_tool_args(r#"{"a":1}"#).unwrap(), json!({"a": 1}));
        assert_eq!(
            parse_tool_args("```json\n{\"path\":\"a.txt\"}\n```").unwrap(),
            json!({"path": "a.txt"})
        );
        assert!(parse_tool_args("{broken json").is_err());
    }

    #[test]
    fn compacts_old_large_tool_messages_while_keeping_recent_and_handles() {
        let mut msgs = vec![
            ChatMessage::system("sys"),
            ChatMessage::user("u1"),
            ChatMessage::assistant(None, None, None),
            ChatMessage::tool(
                "c1",
                format!(
                    "[Context Mode indexed big.log as ctx_7: 500 lines, 40.0 KB]\nexit_code=Some(1)\n{}",
                    "x".repeat(600)
                ),
            ),
            ChatMessage::user("u2"),
            ChatMessage::assistant(None, None, None),
            ChatMessage::tool("c2", "recent small"),
            ChatMessage::assistant(None, None, None),
            ChatMessage::tool("c3", "y".repeat(500)),
            ChatMessage::assistant(None, None, None),
        ];
        compact_old_tool_messages(&mut msgs);
        let old = msgs[3].content.as_deref().unwrap();
        assert!(old.len() < 250);
        assert!(old.contains("ctx_7"));
        assert!(old.contains("exit_code=Some(1)"));
        assert!(old.contains("compacted earlier tool output"));
        // Recent message (index 8 >= len-6) remains untouched.
        assert_eq!(msgs[8].content.as_deref().unwrap().len(), 500);
    }

    #[test]
    fn matches_capitalized_russian_and_multi_step_prompts() {
        assert!(looks_actionable("Почини nginx и проверь конфиг"));
        assert!(looks_actionable("Найди последнюю версию ratatui"));
        assert!(looks_multi_step("Почини сервис и обнови конфиг"));
        assert!(looks_multi_step(
            "Inspect directory, fix bugs, and verify tests"
        ));
        assert!(!looks_actionable("Привет"));
    }
}
