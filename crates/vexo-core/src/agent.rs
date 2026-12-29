use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use vexo_protocol::{
    AgentEvent, AgentTransport, CancelFlag, ConfirmDecision, ModelRisk, RiskLevel, RunHandle,
    RunRequest, SteeringMessage, SummaryCard, TodoItem, TodoStatus, ToolBadge, TraceRecord,
    TraceStep,
};

use crate::code_mode::{self, CodeLanguage, CodeModeContext};
use crate::config::Config;
use crate::config_patch::{self, ConfigPatchOp};
use crate::contract::{self, VerificationContract};
use crate::ctx_store::CtxStore;
use crate::desktop::{self, DesktopActRequest};
use crate::files;
use crate::host_memory::HostMemory;
use crate::llm::{self, ChatMessage};
use crate::prompt;
use crate::safety;
use crate::skills::SkillRegistry;
use crate::store::TraceStore;
use crate::sys_search;
use crate::terminal_ctx;
use crate::tools;
use crate::undo::{PreStepSnapshot, UndoStore};
use crate::watchdog::{AgentWatchdog, WatchdogAction};
use crate::web;

const MAX_TOOL_OUTPUT_BYTES: usize = 2048;
const FAILURE_RECOVERY_NUDGE: &str = "The previous command or edit failed. Do not stop yet: inspect the error, search ArchWiki or official docs with web_search if syntax or version behavior is unfamiliar, fix the issue, and re-run verification. Only stop if you have concrete proof the environment blocks it.";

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
        let (steer_tx, steer_rx) = mpsc::unbounded_channel();
        let cancel = CancelFlag::default();

        let config = Arc::clone(&self.config);
        let cancel_clone = cancel.clone();
        let tx_clone = event_tx.clone();

        tokio::spawn(async move {
            let outcome = run_agent_loop(
                config,
                request,
                tx_clone.clone(),
                confirm_rx,
                steer_rx,
                cancel_clone,
            )
            .await;
            if let Err(err) = outcome {
                let _ = tx_clone.send(AgentEvent::Error(err.to_string()));
            }
        });

        RunHandle {
            events: event_rx,
            confirm_tx,
            steer_tx,
            cancel,
        }
    }
}

pub(crate) fn drain_steering_nonblocking(
    steer_rx: &mut mpsc::UnboundedReceiver<SteeringMessage>,
    queued: &mut Vec<String>,
    event_tx: &mpsc::UnboundedSender<AgentEvent>,
) -> bool {
    let mut interrupted = false;
    while let Ok(msg) = steer_rx.try_recv() {
        match msg {
            SteeringMessage::Queue(text) => {
                let t = text.trim();
                if !t.is_empty() {
                    queued.push(t.to_string());
                }
            }
            SteeringMessage::Interrupt(text) => {
                let t = text.trim();
                if !t.is_empty() {
                    queued.push(t.to_string());
                }
                interrupted = true;
            }
            SteeringMessage::InterruptQueuedNow => {
                interrupted = true;
            }
        }
    }
    if !queued.is_empty() || interrupted {
        let _ = event_tx.send(AgentEvent::QueueUpdated(queued.clone()));
    }
    interrupted
}

fn take_drained_user_message(
    queued: &mut Vec<String>,
    header: &str,
    event_tx: &mpsc::UnboundedSender<AgentEvent>,
) -> Option<String> {
    if queued.is_empty() {
        return None;
    }
    let joined = std::mem::take(queued).join("\n");
    let _ = event_tx.send(AgentEvent::QueueUpdated(Vec::new()));
    Some(format!("{header}: {joined}"))
}

async fn run_agent_loop(
    config: Arc<Config>,
    request: RunRequest,
    event_tx: mpsc::UnboundedSender<AgentEvent>,
    mut confirm_rx: mpsc::UnboundedReceiver<(usize, ConfirmDecision)>,
    mut steer_rx: mpsc::UnboundedReceiver<SteeringMessage>,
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
    let mut watchdog = AgentWatchdog::new();
    let mut active_contract: Option<VerificationContract> = None;
    let mut contract_attempts: usize = 0;
    let mut use_escalation_once = false;
    let skill_registry = SkillRegistry::load_default();
    let mut loaded_skills: Vec<String> = Vec::new();
    let mut pending_images: Vec<String> = Vec::new();
    let vision_on = config.supports_vision(&model);
    let cwd_now = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let undo_store = UndoStore::open_default().ok();
    let undo_session_id = if let Some(ref store) = undo_store {
        store.begin_session(&cwd_now, &request.prompt).ok()
    } else {
        None
    };

    // Byte-identical KV-cache prefix: messages[0] stays static across sessions.
    let mut host_mem = HostMemory::open_default().ok();
    if let Some(hm) = host_mem.as_mut() {
        hm.warm_and_load();
        hm.validate_stale_facts();
    }
    let host_line = host_mem
        .as_ref()
        .map(|h| h.format_compact_header())
        .unwrap_or_default();
    let env_hdr = prompt::environment_header();
    let mut skill_directives = String::new();
    let mut auto_matched_skill: Option<String> = None;
    for m in skill_registry.detect_relevant_skills(&request.prompt) {
        if m.explicit {
            if !loaded_skills.iter().any(|s| s == &m.name) {
                loaded_skills.push(m.name.clone());
            }
            if let Some(pack) = skill_registry.get(&m.name) {
                let _ = event_tx.send(AgentEvent::SkillLoading {
                    name: pack.name.clone(),
                    title: pack.title.clone(),
                });
                skill_directives.push('\n');
                skill_directives.push_str(&skill_registry.format_loaded_skill(pack, vision_on));
                let _ = event_tx.send(AgentEvent::SkillLoaded {
                    name: pack.name.clone(),
                    title: pack.title.clone(),
                });
            }
        } else if auto_matched_skill.is_none() {
            auto_matched_skill = Some(m.name.clone());
            skill_directives.push_str(&format!(
                "\n[Skill match: @{} ({}) - {}. Call skill(action=\"load\", query=\"{}\") first before acting.]",
                m.name, m.title, m.reason, m.name
            ));
        }
    }
    let mut user_msg = if host_line.is_empty() {
        format!("[{env_hdr}]\n\n{}{skill_directives}", request.prompt)
    } else {
        format!(
            "[{env_hdr} | {host_line}]\n\n{}{skill_directives}",
            request.prompt
        )
    };
    let mut turn0_images: Vec<String> = Vec::new();
    if let Some(screen_target) = desktop::detect_screen_mentions(&request.prompt) {
        if let Ok(map_out) = desktop::desktop_map(None, 40) {
            user_msg.push_str(&format!("\n[GUI map ({screen_target})]:\n{map_out}"));
        }
        if vision_on
            && let Ok(shot) = desktop::desktop_screenshot(screen_target)
            && let Ok(uri) = llm::encode_image_data_uri(&shot.path)
        {
            turn0_images.push(uri);
        }
    }
    let first_msg = if turn0_images.is_empty() {
        ChatMessage::user(user_msg)
    } else {
        ChatMessage::user_with_images(user_msg, turn0_images)
    };
    let msg = build_initial_messages(&request.prior_turns, first_msg);

    let mut messages = msg;
    let mut thinking_all = String::new();
    let mut steps: Vec<TraceStep> = Vec::new();
    let mut tool_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut prompt_tokens: Option<u64> = None;
    let mut completion_tokens: Option<u64> = None;
    let mut step_seq: usize = 0;
    let mut final_summary: Option<FinishPayload> = None;
    let mut no_tool_nudges: usize = 0;
    let mut empty_turn_nudges: usize = 0;
    let mut todo_nudges: usize = 0;
    let mut todo_plan_nudges: usize = 0;
    let mut fail_nudges: usize = 0;
    let mut web_doc_nudges: usize = 0;
    let mut skill_nudges: usize = 0;
    let mut queued_steering: Vec<String> = Vec::new();
    let mut last_turn_failed = false;
    let prompt_looks_actionable = looks_actionable(&request.prompt);
    let prompt_looks_multi_step = looks_multi_step(&request.prompt);

    for turn in 0..config.max_steps.max(64) {
        let effective_max = watchdog.effective_max_steps(config.max_steps, &todos);
        if turn >= effective_max {
            break;
        }
        if cancel.is_cancelled() {
            let _ = event_tx.send(AgentEvent::Error("Cancelled by user.".to_string()));
            return Ok(());
        }

        drain_steering_nonblocking(&mut steer_rx, &mut queued_steering, &event_tx);
        if let Some(user_followup) =
            take_drained_user_message(&mut queued_steering, "[User follow-up]", &event_tx)
        {
            messages.push(ChatMessage::user(user_followup));
        }

        compact_old_tool_messages(&mut messages);
        compact_contract_tool_calls(&mut messages);

        let turn_model = if use_escalation_once && config.escalation_model.is_some() {
            use_escalation_once = false;
            config.escalation_model.as_deref().unwrap_or(model.as_str())
        } else {
            model.as_str()
        };

        let tx_stream = event_tx.clone();
        let mut interrupted_stream = false;
        let outcome = {
            let stream_fut = llm::stream_chat_completion(
                &client,
                &config.api_base,
                api_key.as_deref(),
                turn_model,
                &messages,
                &tools,
                move |chunk| llm::notify_thinking(&tx_stream, chunk),
            );
            let mut stream_fut = std::pin::pin!(stream_fut);
            loop {
                tokio::select! {
                    res = &mut stream_fut => {
                        break match res {
                            Ok(o) => Some(o),
                            Err(err) => {
                                let _ = event_tx.send(AgentEvent::Error(err.to_string()));
                                return Ok(());
                            }
                        };
                    }
                    steer_msg = steer_rx.recv() => {
                        match steer_msg {
                            Some(SteeringMessage::Queue(text)) => {
                                let t = text.trim();
                                if !t.is_empty() {
                                    queued_steering.push(t.to_string());
                                    let _ = event_tx.send(AgentEvent::QueueUpdated(queued_steering.clone()));
                                }
                            }
                            Some(SteeringMessage::Interrupt(text)) => {
                                let t = text.trim();
                                if !t.is_empty() {
                                    queued_steering.push(t.to_string());
                                }
                                interrupted_stream = true;
                                break None;
                            }
                            Some(SteeringMessage::InterruptQueuedNow) => {
                                interrupted_stream = true;
                                break None;
                            }
                            None => {}
                        }
                    }
                }
            }
        };

        let _ = event_tx.send(AgentEvent::ThinkingDone);

        if interrupted_stream {
            if let Some(user_interrupt) = take_drained_user_message(
                &mut queued_steering,
                "[User interrupted immediately - prioritize this now]",
                &event_tx,
            ) {
                messages.push(ChatMessage::user(user_interrupt));
            }
            continue;
        }
        let outcome = outcome.unwrap_or_default();

        accumulate_tokens(&mut prompt_tokens, outcome.prompt_tokens);
        accumulate_tokens(&mut completion_tokens, outcome.completion_tokens);
        if !outcome.reasoning_content.is_empty() {
            if !thinking_all.is_empty() {
                thinking_all.push('\n');
            }
            thinking_all.push_str(&outcome.reasoning_content);
        }

        if outcome.tool_calls.is_empty() {
            drain_steering_nonblocking(&mut steer_rx, &mut queued_steering, &event_tx);
            if let Some(user_followup) = take_drained_user_message(
                &mut queued_steering,
                "[User interrupted immediately - prioritize this now]",
                &event_tx,
            ) {
                messages.push(ChatMessage::user(user_followup));
                continue;
            }
            let text = outcome.content.trim();
            if text.is_empty() && empty_turn_nudges < 3 {
                empty_turn_nudges += 1;
                messages.push(ChatMessage::user(
                    "Your previous response was empty. Continue solving the task with tools, or call finish() with a verified summary once done.",
                ));
                continue;
            }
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
            if last_turn_failed && fail_nudges < 2 {
                fail_nudges += 1;
                last_turn_failed = false;
                if !text.is_empty() {
                    messages.push(ChatMessage::assistant(Some(text.to_string()), None, None));
                }
                messages.push(ChatMessage::user(FAILURE_RECOVERY_NUDGE));
                continue;
            }
            if has_unfinished_todos(&todos) && todo_nudges < 3 {
                todo_nudges += 1;
                if !text.is_empty() {
                    messages.push(ChatMessage::assistant(Some(text.to_string()), None, None));
                }
                messages.push(ChatMessage::user(
                    "Unfinished todo items remain. Keep working until every item is verified done, or prove an environment blocker and update todo() before finishing.",
                ));
                continue;
            }
            if let Some(ref c) = active_contract
                && contract_attempts < 3
            {
                contract_attempts += 1;
                let report = contract::run_contract(c).await;
                if !report.all_passed {
                    if !text.is_empty() {
                        messages.push(ChatMessage::assistant(Some(text.to_string()), None, None));
                    }
                    messages.push(ChatMessage::user(format!(
                        "Cannot finish yet: verification contract failed (attempt {contract_attempts}/3). Fix remaining criteria and verify again:\n{}",
                        report.formatted_comparison
                    )));
                    continue;
                }
                let _ = event_tx.send(AgentEvent::StepFinished {
                    id: step_seq,
                    tool: ToolBadge::Todo,
                    intent: "Verification contract passed".to_string(),
                    ok: true,
                    preview: "Contract PASS".to_string(),
                });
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
        let steps_before_turn = steps.len();
        let mut turn_bad_args = false;
        let mut web_signal_this_turn = false;
        let mut was_interrupted_in_batch = false;
        let mut call_iter = outcome.tool_calls.into_iter();
        while let Some(call) = call_iter.next() {
            if cancel.is_cancelled() {
                let _ = event_tx.send(AgentEvent::Error("Cancelled by user.".to_string()));
                return Ok(());
            }
            if drain_steering_nonblocking(&mut steer_rx, &mut queued_steering, &event_tx) {
                messages.push(ChatMessage::tool(
                    call.id.clone(),
                    "Interrupted by user follow-up.",
                ));
                for rem in call_iter.by_ref() {
                    messages.push(ChatMessage::tool(rem.id, "Interrupted by user follow-up."));
                }
                was_interrupted_in_batch = true;
                break;
            }
            step_seq += 1;
            let tool_name = call.function.name.as_str();
            let args = match parse_tool_args(&call.function.arguments) {
                Ok(v) => v,
                Err(err) => {
                    if tool_name != "finish" && tool_name != "todo" {
                        turn_bad_args = true;
                    }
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
                    let (ok, raw_out) = if path.starts_with("ctx_")
                        && !std::path::Path::new(&path).exists()
                    {
                        (
                            false,
                            format!(
                                "read_file error: '{path}' is a Context Mode FTS5 handle, not a file on disk. Call ctx_search(query=\"...\", source=\"{path}\") instead."
                            ),
                        )
                    } else {
                        match files::read_file_lines(&path, start_line, end_line) {
                            Ok(o) => (true, o),
                            Err(e) => (false, format!("read_file error: {e}")),
                        }
                    };
                    let explicit_slice = start_line.is_some() || end_line.is_some();
                    let should_ctx =
                        raw_out.len() > 12_000 && (!explicit_slice || raw_out.len() > 14_000);
                    let digested = if should_ctx {
                        ctx_store.ingest_if_large(&path, &raw_out)?.0
                    } else {
                        tools::truncate_tool_output(&raw_out, 14_000)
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
                        match files::plan_edit_smart(&files::EditRequest {
                            path,
                            target,
                            replacement,
                            replace_all,
                            create,
                            symbol: args.get("symbol").and_then(Value::as_str),
                            start_line: args
                                .get("start_line")
                                .and_then(Value::as_u64)
                                .map(|v| v as usize),
                            end_line: args
                                .get("end_line")
                                .and_then(Value::as_u64)
                                .map(|v| v as usize),
                        }) {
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
                                let mut decision = ConfirmDecision::Allow;
                                if must_confirm {
                                    let _ = event_tx.send(AgentEvent::ConfirmRequired {
                                        id: step_seq,
                                        intent: intent.to_string(),
                                        command: format!("edit_file {}", plan.path.display()),
                                        risk: RiskLevel::Mutating,
                                        diff_preview: Some(plan.diff_preview.clone()),
                                    });
                                    decision = wait_confirm(&mut confirm_rx, &cancel)
                                        .await
                                        .unwrap_or(ConfirmDecision::Deny);
                                }
                                if let ConfirmDecision::Guide(note) = decision {
                                    let note_clean = note.trim().to_string();
                                    let _ = event_tx.send(AgentEvent::StepFinished {
                                        id: step_seq,
                                        tool: ToolBadge::File,
                                        intent: intent.to_string(),
                                        ok: false,
                                        preview: format!("Guided: {note_clean}"),
                                    });
                                    Some(format!(
                                        "USER REDIRECTED THIS ACTION (do NOT run it): {note_clean}. Adjust your plan immediately to follow the user's instruction."
                                    ))
                                } else if !matches!(decision, ConfirmDecision::Allow) {
                                    let _ = event_tx.send(AgentEvent::StepFinished {
                                        id: step_seq,
                                        tool: ToolBadge::File,
                                        intent: intent.to_string(),
                                        ok: false,
                                        preview: "Cancelled by user".to_string(),
                                    });
                                    Some("edit cancelled by user".to_string())
                                } else {
                                    let before = snapshot_file_state(&plan.path);
                                    match files::apply_edit(&plan) {
                                        Ok(out) => {
                                            record_file_undo(
                                                undo_store.as_ref(),
                                                undo_session_id,
                                                step_seq,
                                                "file",
                                                intent,
                                                &plan.path,
                                                before,
                                            );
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
                "config_set" => {
                    let intent = args
                        .get("intent")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Patching config");
                    let path = args
                        .get("path")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or("");
                    let key = args
                        .get("key")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or("");
                    let section = args
                        .get("section")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    let value = args
                        .get("value")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let action_raw = args.get("action").and_then(Value::as_str).unwrap_or("set");
                    if path.is_empty() || key.is_empty() {
                        Some("config_set error: path and key are required".to_string())
                    } else {
                        let _ = event_tx.send(AgentEvent::StepStarted {
                            id: step_seq,
                            tool: ToolBadge::File,
                            intent: intent.to_string(),
                            command: Some(format!("config_set {path} {key}")),
                        });
                        let parsed_action = config_patch::ConfigAction::parse(action_raw);
                        let plan_res = parsed_action.and_then(|action| {
                            config_patch::plan_config_patch(
                                path,
                                args.get("format").and_then(Value::as_str),
                                &[ConfigPatchOp {
                                    section: section.clone(),
                                    key: key.to_string(),
                                    value,
                                    action,
                                }],
                            )
                        });
                        match plan_res {
                            Err(err) => {
                                *tool_counts.entry("file".to_string()).or_default() += 1;
                                steps.push(TraceStep {
                                    tool: "file".to_string(),
                                    intent: intent.to_string(),
                                    command: Some(format!("config_set {path} {key}")),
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
                                Some(format!("config_set error: {err}"))
                            }
                            Ok(plan) => {
                                let must_confirm =
                                    safety::needs_confirmation(RiskLevel::Mutating, confirm_mode);
                                let mut decision = ConfirmDecision::Allow;
                                if must_confirm {
                                    let _ = event_tx.send(AgentEvent::ConfirmRequired {
                                        id: step_seq,
                                        intent: intent.to_string(),
                                        command: format!(
                                            "config_set {} [{key}]",
                                            plan.path.display()
                                        ),
                                        risk: RiskLevel::Mutating,
                                        diff_preview: Some(plan.diff_preview.clone()),
                                    });
                                    decision = wait_confirm(&mut confirm_rx, &cancel)
                                        .await
                                        .unwrap_or(ConfirmDecision::Deny);
                                }
                                if let ConfirmDecision::Guide(note) = decision {
                                    let note_clean = note.trim().to_string();
                                    let _ = event_tx.send(AgentEvent::StepFinished {
                                        id: step_seq,
                                        tool: ToolBadge::File,
                                        intent: intent.to_string(),
                                        ok: false,
                                        preview: format!("Guided: {note_clean}"),
                                    });
                                    Some(format!(
                                        "USER REDIRECTED THIS ACTION (do NOT run it): {note_clean}. Adjust your plan immediately to follow the user's instruction."
                                    ))
                                } else if !matches!(decision, ConfirmDecision::Allow) {
                                    let _ = event_tx.send(AgentEvent::StepFinished {
                                        id: step_seq,
                                        tool: ToolBadge::File,
                                        intent: intent.to_string(),
                                        ok: false,
                                        preview: "Cancelled by user".to_string(),
                                    });
                                    Some("config_set cancelled by user".to_string())
                                } else {
                                    let before = snapshot_file_state(&plan.path);
                                    match files::apply_edit(&plan) {
                                        Ok(out) => {
                                            record_file_undo(
                                                undo_store.as_ref(),
                                                undo_session_id,
                                                step_seq,
                                                "file",
                                                intent,
                                                &plan.path,
                                                before,
                                            );
                                            let preview = tools::first_meaningful_line(&out);
                                            *tool_counts.entry("file".to_string()).or_default() +=
                                                1;
                                            steps.push(TraceStep {
                                                tool: "file".to_string(),
                                                intent: intent.to_string(),
                                                command: Some(format!("config_set {path} {key}")),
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
                                            Some(format!("config_set failed: {err}"))
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                "contract" => {
                    let criteria = extract_string_list(args.get("criteria"));
                    let check_cmd = args
                        .get("check_cmd")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    let check_python = args
                        .get("check_python")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    if criteria.is_empty() {
                        Some("contract error: pass non-empty criteria array".to_string())
                    } else {
                        let n = criteria.len();
                        active_contract = Some(VerificationContract {
                            criteria: criteria.clone(),
                            check_cmd,
                            check_python,
                            created_turn: turn,
                        });
                        let _ = event_tx.send(AgentEvent::ContractUpdated(criteria));
                        let preview = format!("Saved {n} contract criteria (runs on finish)");
                        let _ = event_tx.send(AgentEvent::StepFinished {
                            id: step_seq,
                            tool: ToolBadge::Todo,
                            intent: "Saving verification contract".to_string(),
                            ok: true,
                            preview,
                        });
                        Some(format!(
                            "[Contract saved outside context: {n} criteria. It will run automatically when you call finish.]"
                        ))
                    }
                }
                "skill" => {
                    let action = args
                        .get("action")
                        .and_then(Value::as_str)
                        .unwrap_or("search")
                        .trim()
                        .to_ascii_lowercase();
                    let query = args
                        .get("query")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    let intent = match action.as_str() {
                        "list" => "Listing skills".to_string(),
                        "load" => format!("Loading skill: {}", clip_str(&query, 36)),
                        _ => format!("Searching skills: {}", clip_str(&query, 36)),
                    };
                    let _ = event_tx.send(AgentEvent::StepStarted {
                        id: step_seq,
                        tool: ToolBadge::Skill,
                        intent: intent.clone(),
                        command: Some(format!("skill {action} {query}")),
                    });
                    let (ok, raw_out) = match action.as_str() {
                        "list" => (true, skill_registry.format_catalog()),
                        "search" => match skill_registry.search(&query, 6) {
                            Ok(out) => (true, out),
                            Err(e) => (false, format!("skill search error: {e}")),
                        },
                        "load" => {
                            let resolved = if let Some(p) = skill_registry.get(&query) {
                                Some(p)
                            } else if let Ok(search_out) = skill_registry.search(&query, 1) {
                                search_out
                                    .lines()
                                    .next()
                                    .and_then(|l| l.strip_prefix('@'))
                                    .and_then(|rest| rest.split_whitespace().next())
                                    .and_then(|slug| skill_registry.get(slug))
                            } else {
                                None
                            };
                            if let Some(pack) = resolved {
                                let _ = event_tx.send(AgentEvent::SkillLoading {
                                    name: pack.name.clone(),
                                    title: pack.title.clone(),
                                });
                                if !loaded_skills.iter().any(|s| s == &pack.name) {
                                    loaded_skills.push(pack.name.clone());
                                }
                                let _ = event_tx.send(AgentEvent::SkillLoaded {
                                    name: pack.name.clone(),
                                    title: pack.title.clone(),
                                });
                                (true, skill_registry.format_loaded_skill(pack, vision_on))
                            } else {
                                (
                                    false,
                                    format!(
                                        "skill error: no skill found matching '{query}'. Use action='list' to inspect."
                                    ),
                                )
                            }
                        }
                        other => (
                            false,
                            format!(
                                "skill error: unknown action '{other}' (use load, search, or list)"
                            ),
                        ),
                    };
                    let preview = tools::first_meaningful_line(&raw_out);
                    *tool_counts.entry("ctx".to_string()).or_default() += 1;
                    steps.push(TraceStep {
                        tool: "ctx".to_string(),
                        intent: intent.clone(),
                        command: Some(format!("skill {action} {query}")),
                        exit_code: if ok { Some(0) } else { Some(1) },
                        output: raw_out.clone(),
                        ok,
                    });
                    let _ = event_tx.send(AgentEvent::StepFinished {
                        id: step_seq,
                        tool: ToolBadge::Skill,
                        intent,
                        ok,
                        preview,
                    });
                    Some(raw_out)
                }
                "execute" => {
                    let intent = args
                        .get("intent")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Running code chain");
                    let lang_raw = args
                        .get("language")
                        .and_then(Value::as_str)
                        .unwrap_or("python");
                    let code = args.get("code").and_then(Value::as_str).unwrap_or("");
                    let language = code_mode::normalize_language(
                        CodeLanguage::parse(lang_raw).unwrap_or(CodeLanguage::Python),
                        code,
                    );
                    let model_risk = args
                        .get("risk")
                        .and_then(Value::as_str)
                        .and_then(ModelRisk::parse);
                    let timeout_secs = args
                        .get("timeout_secs")
                        .and_then(Value::as_u64)
                        .unwrap_or(60);

                    if code.trim().is_empty() {
                        Some("execute error: code is empty".to_string())
                    } else {
                        let risk = safety::evaluate_code(language.as_str(), code, model_risk);
                        let line_count = code.lines().count().max(1);
                        match risk {
                            RiskLevel::Blocked => {
                                steps.push(TraceStep {
                                    tool: "code".to_string(),
                                    intent: intent.to_string(),
                                    command: Some(format!(
                                        "execute {} (blocked)",
                                        language.as_str()
                                    )),
                                    exit_code: None,
                                    output: "blocked by safety policy".to_string(),
                                    ok: false,
                                });
                                let _ = event_tx.send(AgentEvent::StepFinished {
                                    id: step_seq,
                                    tool: ToolBadge::Code,
                                    intent: intent.to_string(),
                                    ok: false,
                                    preview: "Blocked dangerous code".to_string(),
                                });
                                Some(
                                    "blocked: dangerous code rejected by safety policy. Try a safe non-destructive alternative."
                                        .to_string(),
                                )
                            }
                            level if safety::needs_confirmation(level, confirm_mode) => {
                                let _ = event_tx.send(AgentEvent::ConfirmRequired {
                                    id: step_seq,
                                    intent: intent.to_string(),
                                    command: format!(
                                        "execute ({}, {line_count} lines)",
                                        language.as_str()
                                    ),
                                    risk: level,
                                    diff_preview: Some(code_mode::format_code_preview(code, 8)),
                                });
                                match wait_confirm(&mut confirm_rx, &cancel).await {
                                    Some(ConfirmDecision::Allow) => {
                                        execute_code_mode_step(
                                            &event_tx,
                                            &mut steps,
                                            &mut tool_counts,
                                            &mut ctx_store,
                                            &mut todos,
                                            &mut active_contract,
                                            &client,
                                            &config,
                                            &cancel,
                                            step_seq,
                                            intent.to_string(),
                                            language,
                                            code,
                                            timeout_secs,
                                            &model,
                                            &skill_registry,
                                            &mut loaded_skills,
                                            &mut pending_images,
                                            undo_store
                                                .as_ref()
                                                .zip(undo_session_id)
                                                .map(|(s, sid)| (s, sid, step_seq)),
                                            step_seq,
                                        )
                                        .await
                                    }
                                    Some(ConfirmDecision::Guide(note)) => {
                                        let note_clean = note.trim().to_string();
                                        let _ = event_tx.send(AgentEvent::StepFinished {
                                            id: step_seq,
                                            tool: ToolBadge::Code,
                                            intent: intent.to_string(),
                                            ok: false,
                                            preview: format!("Guided: {note_clean}"),
                                        });
                                        Some(format!(
                                            "USER REDIRECTED THIS ACTION (do NOT run it): {note_clean}. Adjust your plan immediately to follow the user's instruction."
                                        ))
                                    }
                                    _ => {
                                        let _ = event_tx.send(AgentEvent::StepFinished {
                                            id: step_seq,
                                            tool: ToolBadge::Code,
                                            intent: intent.to_string(),
                                            ok: false,
                                            preview: "Cancelled by user".to_string(),
                                        });
                                        Some("execute cancelled by user".to_string())
                                    }
                                }
                            }
                            _ => {
                                execute_code_mode_step(
                                    &event_tx,
                                    &mut steps,
                                    &mut tool_counts,
                                    &mut ctx_store,
                                    &mut todos,
                                    &mut active_contract,
                                    &client,
                                    &config,
                                    &cancel,
                                    step_seq,
                                    intent.to_string(),
                                    language,
                                    code,
                                    timeout_secs,
                                    &model,
                                    &skill_registry,
                                    &mut loaded_skills,
                                    &mut pending_images,
                                    undo_store
                                        .as_ref()
                                        .zip(undo_session_id)
                                        .map(|(s, sid)| (s, sid, step_seq)),
                                    step_seq,
                                )
                                .await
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
                                            &cwd_now,
                                            undo_store.as_ref(),
                                            undo_session_id,
                                        )
                                        .await
                                    }
                                    Some(ConfirmDecision::Guide(note)) => {
                                        let note_clean = note.trim().to_string();
                                        let _ = event_tx.send(AgentEvent::StepFinished {
                                            id: step_seq,
                                            tool: ToolBadge::Bash,
                                            intent: intent.to_string(),
                                            ok: false,
                                            preview: format!("Guided: {note_clean}"),
                                        });
                                        Some(format!(
                                            "USER REDIRECTED THIS ACTION (do NOT run it): {note_clean}. Adjust your plan immediately to follow the user's instruction."
                                        ))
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
                                    &cwd_now,
                                    undo_store.as_ref(),
                                    undo_session_id,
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
                "desktop" => {
                    let action = args
                        .get("action")
                        .and_then(Value::as_str)
                        .unwrap_or("map")
                        .trim()
                        .to_ascii_lowercase();
                    let risk = desktop::desktop_action_risk(&action);
                    let intent = format!("Desktop {action}");
                    let must_confirm = safety::needs_confirmation(risk, confirm_mode);
                    let mut decision = ConfirmDecision::Allow;
                    if must_confirm {
                        let _ = event_tx.send(AgentEvent::ConfirmRequired {
                            id: step_seq,
                            intent: intent.clone(),
                            command: format!("desktop({action})"),
                            risk,
                            diff_preview: None,
                        });
                        decision = wait_confirm(&mut confirm_rx, &cancel)
                            .await
                            .unwrap_or(ConfirmDecision::Deny);
                    }
                    if let ConfirmDecision::Guide(note) = decision {
                        let note_clean = note.trim().to_string();
                        let _ = event_tx.send(AgentEvent::StepFinished {
                            id: step_seq,
                            tool: ToolBadge::Gui,
                            intent,
                            ok: false,
                            preview: format!("Guided: {note_clean}"),
                        });
                        Some(format!(
                            "USER REDIRECTED THIS ACTION (do NOT run it): {note_clean}. Adjust your plan immediately to follow the user's instruction."
                        ))
                    } else if !matches!(decision, ConfirmDecision::Allow) {
                        let _ = event_tx.send(AgentEvent::StepFinished {
                            id: step_seq,
                            tool: ToolBadge::Gui,
                            intent,
                            ok: false,
                            preview: "Cancelled by user".to_string(),
                        });
                        Some("desktop action cancelled by user".to_string())
                    } else {
                        let _ = event_tx.send(AgentEvent::StepStarted {
                            id: step_seq,
                            tool: ToolBadge::Gui,
                            intent: intent.clone(),
                            command: Some(format!("desktop {action}")),
                        });
                        let action_c = action.clone();
                        let args_c = args.clone();
                        let res: Result<String, String> =
                            tokio::task::spawn_blocking(move || match action_c.as_str() {
                                "map" => {
                                    let app = args_c.get("app").and_then(Value::as_str);
                                    let max_el = args_c
                                        .get("max_elements")
                                        .and_then(Value::as_u64)
                                        .unwrap_or(40)
                                        as usize;
                                    desktop::desktop_map(app, max_el).map_err(|e| e.to_string())
                                }
                                "screenshot" => {
                                    let target = args_c
                                        .get("target")
                                        .and_then(Value::as_str)
                                        .unwrap_or("screen");
                                    match desktop::desktop_screenshot(target) {
                                        Ok(shot) => Ok(format!(
                                            "Saved {}x{} screenshot to {} (engine={})",
                                            shot.width.unwrap_or(0),
                                            shot.height.unwrap_or(0),
                                            shot.path.display(),
                                            shot.engine
                                        )),
                                        Err(e) => Err(e.to_string()),
                                    }
                                }
                                _ => {
                                    let req = DesktopActRequest {
                                        action: action_c.clone(),
                                        app: args_c
                                            .get("app")
                                            .and_then(Value::as_str)
                                            .map(ToString::to_string),
                                        element_id: args_c
                                            .get("element_id")
                                            .and_then(Value::as_u64),
                                        text: args_c
                                            .get("text")
                                            .and_then(Value::as_str)
                                            .map(ToString::to_string),
                                        x: args_c.get("x").and_then(Value::as_i64),
                                        y: args_c.get("y").and_then(Value::as_i64),
                                        width: args_c.get("width").and_then(Value::as_i64),
                                        height: args_c.get("height").and_then(Value::as_i64),
                                        press_enter: args_c
                                            .get("press_enter")
                                            .and_then(Value::as_bool)
                                            .unwrap_or(false),
                                    };
                                    desktop::desktop_act(&req).map_err(|e| e.to_string())
                                }
                            })
                            .await
                            .unwrap_or_else(|e| Err(format!("desktop task failed: {e}")));
                        let (ok, raw_out) = match res {
                            Ok(o) => (true, o),
                            Err(e) => (false, format!("desktop error: {e}")),
                        };
                        if ok && action == "screenshot" && vision_on {
                            let target = args
                                .get("target")
                                .and_then(Value::as_str)
                                .unwrap_or("screen");
                            if pending_images.len() < 4
                                && let Ok(shot) = desktop::desktop_screenshot(target)
                                && let Ok(uri) = llm::encode_image_data_uri(&shot.path)
                            {
                                pending_images.push(uri);
                            }
                        }
                        let preview = tools::first_meaningful_line(&raw_out);
                        *tool_counts.entry("ctx".to_string()).or_default() += 1;
                        steps.push(TraceStep {
                            tool: "ctx".to_string(),
                            intent: intent.clone(),
                            command: Some(format!("desktop {action}")),
                            exit_code: if ok { Some(0) } else { Some(1) },
                            output: raw_out.clone(),
                            ok,
                        });
                        let _ = event_tx.send(AgentEvent::StepFinished {
                            id: step_seq,
                            tool: ToolBadge::Gui,
                            intent,
                            ok,
                            preview,
                        });
                        Some(raw_out)
                    }
                }
                _ => Some(format!("unknown tool: {tool_name}")),
            };

            if let Some(result_text) = tool_result {
                if !matches!(tool_name, "web_search" | "web_fetch" | "todo" | "finish")
                    && looks_like_doc_lookup_signal(&result_text)
                {
                    web_signal_this_turn = true;
                }
                messages.push(ChatMessage::tool(call.id.clone(), result_text));
            }
        }

        if was_interrupted_in_batch {
            if let Some(user_interrupt) = take_drained_user_message(
                &mut queued_steering,
                "[User interrupted immediately - prioritize this now]",
                &event_tx,
            ) {
                messages.push(ChatMessage::user(user_interrupt));
            }
            continue;
        }

        if had_non_finish_tool {
            last_turn_failed = turn_bad_args || turn_steps_failed(&steps, steps_before_turn);
        }

        if !pending_images.is_empty() && vision_on {
            let imgs = std::mem::take(&mut pending_images);
            messages.push(ChatMessage::user_with_images(
                "Visual inspection image attached. Review layout, alignment, clipping, overlap, or visual issues and fix if needed.",
                imgs,
            ));
        }

        if turn == 0
            && skill_nudges == 0
            && let Some(ref auto_skill) = auto_matched_skill
            && !loaded_skills.iter().any(|s| s == auto_skill)
            && let Some(last_tool) = messages.iter_mut().rev().find(|m| m.role == "tool")
            && let Some(content) = last_tool.content.as_mut()
        {
            skill_nudges += 1;
            content.push_str(&format!(
                "\n[Hint: Matched skill @{auto_skill} is not loaded yet. Call skill(action=\"load\", query=\"{auto_skill}\") now.]"
            ));
        }

        if had_non_finish_tool {
            let action = watchdog.inspect_turn(
                turn,
                effective_max,
                &steps,
                steps_before_turn,
                &todos,
                tool_counts.contains_key("web"),
                config.escalation_model.is_some(),
            );
            match action {
                WatchdogAction::None => {}
                ref act @ (WatchdogAction::RealityCheck(_)
                | WatchdogAction::RealityCheckAndEscalate(_)) => {
                    let msg = match act {
                        WatchdogAction::RealityCheck(m)
                        | WatchdogAction::RealityCheckAndEscalate(m) => m,
                        WatchdogAction::None => unreachable!(),
                    };
                    if let Some(last_tool) = messages.iter_mut().rev().find(|m| m.role == "tool")
                        && let Some(content) = last_tool.content.as_mut()
                    {
                        content.push('\n');
                        content.push_str(msg);
                    }
                    if matches!(act, WatchdogAction::RealityCheckAndEscalate(_)) {
                        use_escalation_once = true;
                    }
                }
            }
        }

        if let Some((finish_id, payload)) = asked_finish {
            drain_steering_nonblocking(&mut steer_rx, &mut queued_steering, &event_tx);
            if !queued_steering.is_empty() {
                messages.push(ChatMessage::tool(
                    finish_id,
                    "finish deferred: new user follow-up message arrived.",
                ));
                if let Some(user_followup) = take_drained_user_message(
                    &mut queued_steering,
                    "[User interrupted immediately - prioritize this now]",
                    &event_tx,
                ) {
                    messages.push(ChatMessage::user(user_followup));
                }
                continue;
            }
            if had_non_finish_tool {
                messages.push(ChatMessage::tool(
                    finish_id,
                    "finish deferred: inspect the tool results from this turn before calling finish.",
                ));
                continue;
            }
            if let Some(ref c) = active_contract
                && contract_attempts < 3
            {
                contract_attempts += 1;
                let report = contract::run_contract(c).await;
                if !report.all_passed {
                    messages.push(ChatMessage::tool(
                        finish_id.clone(),
                        format!(
                            "finish blocked by verification contract (attempt {contract_attempts}/3). Fix remaining criteria and verify again:\n{}",
                            report.formatted_comparison
                        ),
                    ));
                    continue;
                }
                messages.push(ChatMessage::tool(
                    finish_id.clone(),
                    format!("Contract PASSED.\n{}", report.formatted_comparison),
                ));
                let _ = event_tx.send(AgentEvent::StepFinished {
                    id: step_seq,
                    tool: ToolBadge::Todo,
                    intent: "Verification contract passed".to_string(),
                    ok: true,
                    preview: "Contract PASS".to_string(),
                });
            }
            if last_turn_failed && fail_nudges < 2 {
                fail_nudges += 1;
                last_turn_failed = false;
                messages.push(ChatMessage::tool(finish_id, FAILURE_RECOVERY_NUDGE));
                continue;
            }
            if has_unfinished_todos(&todos) && todo_nudges < 3 {
                todo_nudges += 1;
                messages.push(ChatMessage::tool(
                    finish_id,
                    "Cannot finish yet: unfinished todo items remain. Keep working until every item is verified done, or prove an environment blocker and mark them done/skipped with todo() first.",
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

        if web_signal_this_turn
            && web_doc_nudges < 2
            && !tool_counts.contains_key("web")
            && let Some(last_tool) = messages.iter_mut().rev().find(|m| m.role == "tool")
        {
            web_doc_nudges += 1;
            if let Some(content) = last_tool.content.as_mut() {
                content.push_str(
                    "\n[Hint: Unfamiliar API, module, or flag detected. Check offline docs via search_system(mode=\"docs_local\", query=...) or online docs via web_search() instead of guessing.]",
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

    if let Some(ref store) = undo_store
        && let Some(sid) = undo_session_id
    {
        let _ = store.cleanup_if_empty(sid);
    }

    let _ = event_tx.send(AgentEvent::Completed(card));
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn execute_shell_and_track(
    event_tx: &mpsc::UnboundedSender<AgentEvent>,
    steps: &mut Vec<TraceStep>,
    tool_counts: &mut BTreeMap<String, usize>,
    ctx_store: &mut CtxStore,
    step_seq: usize,
    intent: String,
    command: &str,
    cwd: &std::path::Path,
    undo_store: Option<&UndoStore>,
    undo_session_id: Option<i64>,
) -> Option<String> {
    let _ = event_tx.send(AgentEvent::StepStarted {
        id: step_seq,
        tool: ToolBadge::Bash,
        intent: intent.clone(),
        command: Some(command.to_string()),
    });

    let tracked_undo = undo_store.zip(undo_session_id);
    let snap = tracked_undo.map(|_| PreStepSnapshot::capture(cwd));
    let step_undo_id =
        tracked_undo.and_then(|(store, sid)| store.begin_step(sid, step_seq, "bash", &intent).ok());

    let result = tools::run_shell_command(command, 30).await;
    let (ok, exit_code, raw_output) = match result {
        Ok(res) => (
            !res.timed_out && res.exit_code.unwrap_or(1) == 0,
            res.exit_code,
            res.output,
        ),
        Err(err) => (false, None, err.to_string()),
    };

    if let (Some(store), Some(sid), Some(snap), Some(step_id)) =
        (undo_store, undo_session_id, snap, step_undo_id)
    {
        let _ = snap.record_diff(store, sid, step_id);
        let _ = store.prune_empty_step(step_id);
    }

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

fn compact_contract_tool_calls(messages: &mut [ChatMessage]) {
    for msg in messages.iter_mut() {
        if let Some(calls) = msg.tool_calls.as_mut() {
            for call in calls.iter_mut() {
                if call.function.name == "contract" && call.function.arguments.len() > 40 {
                    call.function.arguments = "{}".to_string();
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn execute_code_mode_step(
    event_tx: &mpsc::UnboundedSender<AgentEvent>,
    steps: &mut Vec<TraceStep>,
    tool_counts: &mut BTreeMap<String, usize>,
    ctx_store: &mut CtxStore,
    todos: &mut Vec<TodoItem>,
    contract: &mut Option<VerificationContract>,
    client: &reqwest::Client,
    config: &Config,
    cancel: &CancelFlag,
    step_seq: usize,
    intent: String,
    language: CodeLanguage,
    code: &str,
    timeout_secs: u64,
    active_model: &str,
    skill_registry: &SkillRegistry,
    loaded_skills: &mut Vec<String>,
    pending_images: &mut Vec<String>,
    undo_ctx: Option<(&UndoStore, i64, usize)>,
    step_id: usize,
) -> Option<String> {
    let _ = event_tx.send(AgentEvent::StepStarted {
        id: step_seq,
        tool: ToolBadge::Code,
        intent: intent.clone(),
        command: Some(format!("execute {}", language.as_str())),
    });

    let mut mode_ctx = CodeModeContext {
        config,
        client,
        ctx_store,
        todos,
        contract,
        event_tx,
        cancel,
        active_model,
        skill_registry,
        loaded_skills,
        pending_images,
        undo: undo_ctx,
        step_id,
    };
    let res = match code_mode::run_code_mode(language, code, timeout_secs, &mut mode_ctx).await {
        Ok(r) => r,
        Err(err) => {
            let msg = format!("execute error: {err}");
            let _ = event_tx.send(AgentEvent::StepFinished {
                id: step_seq,
                tool: ToolBadge::Code,
                intent,
                ok: false,
                preview: msg.clone(),
            });
            return Some(msg);
        }
    };

    let raw_output = res.output;
    let ok = res.exit_code == Some(0) && !res.timed_out && !res.cancelled;
    let preview = tools::first_meaningful_line(&raw_output);
    *tool_counts.entry("code".to_string()).or_default() += 1;
    let s = &res.stats;
    if s.file_calls > 0 {
        *tool_counts.entry("file".to_string()).or_default() += s.file_calls;
    }
    if s.find_calls > 0 {
        *tool_counts.entry("find".to_string()).or_default() += s.find_calls;
    }
    if s.bash_calls > 0 {
        *tool_counts.entry("bash".to_string()).or_default() += s.bash_calls;
    }
    if s.web_calls > 0 {
        *tool_counts.entry("web".to_string()).or_default() += s.web_calls;
    }
    if s.ctx_calls > 0 {
        *tool_counts.entry("ctx".to_string()).or_default() += s.ctx_calls;
    }
    if s.logs_calls > 0 {
        *tool_counts.entry("logs".to_string()).or_default() += s.logs_calls;
    }
    if s.todo_calls > 0 {
        *tool_counts.entry("todo".to_string()).or_default() += s.todo_calls;
    }

    steps.push(TraceStep {
        tool: "code".to_string(),
        intent: intent.clone(),
        command: Some(format!("execute {}", language.as_str())),
        exit_code: res.exit_code,
        output: raw_output.clone(),
        ok,
    });
    let _ = event_tx.send(AgentEvent::StepFinished {
        id: step_seq,
        tool: ToolBadge::Code,
        intent: intent.clone(),
        ok,
        preview,
    });

    let stats_line = res.stats.summary();
    let (digested, indexed) = ctx_store
        .ingest_if_large("execute_output.txt", &raw_output)
        .unwrap_or_else(|_| (raw_output.clone(), false));

    let mut out = format!("exit_code={:?}", res.exit_code);
    if !stats_line.is_empty() {
        out.push_str(&format!(" (bridge calls: {stats_line})"));
    }
    out.push('\n');
    if raw_output.trim().is_empty() {
        out.push_str("output=(empty)");
    } else if indexed {
        out.push_str(&digested);
    } else {
        out.push_str(&tools::truncate_tool_output(
            &raw_output,
            MAX_TOOL_OUTPUT_BYTES,
        ));
    }
    Some(out)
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

fn snapshot_file_state(path: &std::path::Path) -> Option<(Vec<u8>, u32)> {
    use std::os::unix::fs::PermissionsExt;
    let meta = std::fs::metadata(path).ok()?;
    let bytes = std::fs::read(path).ok()?;
    Some((bytes, meta.permissions().mode() & 0o777))
}

#[allow(clippy::too_many_arguments)]
fn record_file_undo(
    store: Option<&UndoStore>,
    session_id: Option<i64>,
    step_seq: usize,
    tool: &str,
    intent: &str,
    path: &std::path::Path,
    before: Option<(Vec<u8>, u32)>,
) {
    let (Some(store), Some(sid)) = (store, session_id) else {
        return;
    };
    let Ok(step_id) = store.begin_step(sid, step_seq, tool, intent) else {
        return;
    };
    let after = snapshot_file_state(path);
    let b_arg = before.as_ref().map(|(b, m)| (b.as_slice(), *m));
    let a_arg = after.as_ref().map(|(b, m)| (b.as_slice(), *m));
    let _ = store.record_file_change(sid, step_id, path, b_arg, a_arg);
    let _ = store.prune_empty_step(step_id);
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

pub(crate) fn extract_todo_items(val: Option<&Value>) -> Vec<TodoItem> {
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

fn build_initial_messages(
    prior_turns: &[(String, String)],
    first_msg: ChatMessage,
) -> Vec<ChatMessage> {
    let mut messages = Vec::with_capacity(2 + prior_turns.len().min(6) * 2);
    messages.push(ChatMessage::system(prompt::system_prompt()));
    for (user_q, assistant_summary) in prior_turns.iter().rev().take(6).rev() {
        let u = user_q.trim();
        let a = assistant_summary.trim();
        if u.is_empty() || a.is_empty() {
            continue;
        }
        messages.push(ChatMessage::user(u.to_string()));
        messages.push(ChatMessage::assistant(Some(a.to_string()), None, None));
    }
    messages.push(first_msg);
    messages
}

fn accumulate_tokens(acc: &mut Option<u64>, delta: Option<u64>) {
    if let Some(d) = delta {
        *acc = Some(acc.unwrap_or(0).saturating_add(d));
    }
}

fn turn_steps_failed(steps: &[TraceStep], start: usize) -> bool {
    steps[start..].iter().any(|s| !s.ok && s.tool != "todo")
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

fn looks_like_doc_lookup_signal(text: &str) -> bool {
    let lower = text.to_lowercase();
    let cues = [
        "no module named",
        "modulenotfounderror",
        "attributeerror",
        "typeerror",
        "unknown key",
        "unknown lvalue",
        "failed to parse",
        "importerror",
        "overall exposure level",
        "unknown directive",
        "is not a service unit",
        "cannot import name",
    ];
    cues.iter().any(|c| lower.contains(c))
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

    #[test]
    fn detects_unfamiliar_api_and_config_doc_signals() {
        assert!(looks_like_doc_lookup_signal(
            "ModuleNotFoundError: No module named 'zstandard'"
        ));
        assert!(looks_like_doc_lookup_signal(
            "worker.service: Unknown key name 'RestrictAddressFamilies' in section 'Service'"
        ));
        assert!(looks_like_doc_lookup_signal(
            "TypeError: train_dict() argument order mismatch"
        ));
        assert!(looks_like_doc_lookup_signal(
            "worker.service: Failed to parse OnCalendar=every 15 min"
        ));
        assert!(looks_like_doc_lookup_signal(
            "Overall exposure level for worker.service: 9.4 UNSAFE"
        ));
        assert!(looks_like_doc_lookup_signal(
            "Unit worker.service is not a service unit, ignoring"
        ));
        assert!(looks_like_doc_lookup_signal(
            "ImportError: cannot import name 'templatelib'"
        ));
        assert!(!looks_like_doc_lookup_signal(
            "exit_code=0\nall checks passed"
        ));
    }

    #[test]
    fn accumulates_tokens_and_detects_failed_tool_steps() {
        let mut prompt_acc = None;
        accumulate_tokens(&mut prompt_acc, Some(620));
        accumulate_tokens(&mut prompt_acc, None);
        accumulate_tokens(&mut prompt_acc, Some(740));
        assert_eq!(prompt_acc, Some(1360));

        let mut comp_acc = Some(15);
        accumulate_tokens(&mut comp_acc, Some(25));
        assert_eq!(comp_acc, Some(40));

        let steps = vec![
            TraceStep {
                tool: "bash".to_string(),
                intent: "ok".to_string(),
                command: None,
                exit_code: Some(0),
                output: String::new(),
                ok: true,
            },
            TraceStep {
                tool: "file".to_string(),
                intent: "bad edit".to_string(),
                command: None,
                exit_code: Some(1),
                output: "missing".to_string(),
                ok: false,
            },
        ];
        assert!(!turn_steps_failed(&steps, 2));
        assert!(turn_steps_failed(&steps, 0));
        assert!(turn_steps_failed(&steps, 1));
    }

    #[test]
    fn steering_queue_and_interrupt_drain_cleanly() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (stx, mut srx) = mpsc::unbounded_channel();
        let mut queued = Vec::new();
        let _ = stx.send(SteeringMessage::Queue("first follow-up".to_string()));
        let interrupted = drain_steering_nonblocking(&mut srx, &mut queued, &tx);
        assert!(!interrupted);
        assert_eq!(queued, vec!["first follow-up".to_string()]);
        assert!(matches!(rx.try_recv(), Ok(AgentEvent::QueueUpdated(q)) if q.len() == 1));

        let _ = stx.send(SteeringMessage::Interrupt(
            "stop and check auth".to_string(),
        ));
        let interrupted2 = drain_steering_nonblocking(&mut srx, &mut queued, &tx);
        assert!(interrupted2);
        let msg = take_drained_user_message(&mut queued, "[User interrupted]", &tx).unwrap();
        assert_eq!(
            msg,
            "[User interrupted]: first follow-up\nstop and check auth"
        );
        assert!(queued.is_empty());
        let mut saw_clear = false;
        while let Ok(ev) = rx.try_recv() {
            if matches!(ev, AgentEvent::QueueUpdated(ref v) if v.is_empty()) {
                saw_clear = true;
            }
        }
        assert!(saw_clear);
    }

    #[test]
    fn build_initial_messages_preserves_static_prefix_and_bounds_turns() {
        let prior: Vec<(String, String)> = (0..8)
            .map(|i| (format!("question {i}"), format!("summary {i}")))
            .collect();
        let msgs = build_initial_messages(&prior, ChatMessage::user("latest follow-up"));
        assert_eq!(msgs[0].role, "system");
        assert_eq!(
            msgs[0].content.as_deref(),
            Some(prompt::system_prompt().as_str())
        );
        // 8 prior turns bounded to last 6 + 1 user + 1 system = 14.
        assert_eq!(msgs.len(), 14);
        assert_eq!(msgs[1].content.as_deref(), Some("question 2"));
        assert_eq!(msgs[2].content.as_deref(), Some("summary 2"));
        assert_eq!(
            msgs.last().unwrap().content.as_deref(),
            Some("latest follow-up")
        );
    }
}
