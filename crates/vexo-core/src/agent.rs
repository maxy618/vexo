use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use futures_util::future::join_all;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use vexo_protocol::{
    AgentEvent, AgentTransport, CancelFlag, ConfirmDecision, ConfirmMode, EffortLevel, FileChange,
    ModelRisk, RiskLevel, RunHandle, RunRequest, SteeringMessage, SummaryCard, TodoItem,
    TodoStatus, ToolBadge, TraceRecord, TraceStep,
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
use crate::local_docs;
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

const MAX_TOOL_OUTPUT_BYTES: usize = 4800;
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
    active_effort: &mut EffortLevel,
    active_confirm_mode: &mut ConfirmMode,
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
            SteeringMessage::SetEffort(effort) => {
                *active_effort = effort;
            }
            SteeringMessage::SetConfirmMode(mode) => {
                *active_confirm_mode = mode;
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
    let mut active_confirm_mode = request.confirm_mode_override.unwrap_or(config.confirm_mode);
    let mut active_effort = request.effort_override.unwrap_or(config.effort);
    let mut file_changes: Vec<FileChange> = Vec::new();
    let api_key = config.resolve_api_key();
    let client = llm::create_http_client()?;
    let tools = prompt::tool_definitions();
    let mut ctx_store = CtxStore::new()?;
    let mut todos: Vec<TodoItem> = Vec::new();
    let mut watchdog = AgentWatchdog::new();
    let mut active_contract: Option<VerificationContract> = None;
    let mut contract_attempts: usize = 0;
    let mut contract_last_failure: Option<String> = None;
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
            if let Some(pack) = skill_registry.get(&m.name) {
                loaded_skills.push(pack.name.clone());
                let _ = event_tx.send(AgentEvent::SkillLoading {
                    name: pack.name.clone(),
                    title: pack.title.clone(),
                });
                skill_directives.push_str(&format!(
                    "\n[Auto-loaded skill: @{} ({}) - {}]\n",
                    pack.name, pack.title, m.reason
                ));
                skill_directives.push_str(&skill_registry.format_loaded_skill(pack, vision_on));
                let _ = event_tx.send(AgentEvent::SkillLoaded {
                    name: pack.name.clone(),
                    title: pack.title.clone(),
                });
            }
            auto_matched_skill = Some(m.name.clone());
        }
    }
    let project_instructions = load_project_instructions(&cwd_now);
    let spec_hint = prompt::spec_documents_hint(&cwd_now);
    let instruction_block = if project_instructions.is_empty() && spec_hint.is_empty() {
        String::new()
    } else {
        format!("{spec_hint}{project_instructions}\n\n")
    };
    let mut user_msg = if host_line.is_empty() {
        format!(
            "[{env_hdr}]\n\n{instruction_block}{}{skill_directives}",
            request.prompt
        )
    } else {
        format!(
            "[{env_hdr} | {host_line}]\n\n{instruction_block}{}{skill_directives}",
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
    let mut reactive_doc_nudges: usize = 0;
    let mut dirty_edits = false;
    let mut verified_after_edit = false;
    let mut verify_nudges: usize = 0;
    let mut queued_steering: Vec<String> = Vec::new();
    let mut last_turn_failed = false;
    let prompt_looks_actionable = looks_actionable(&request.prompt);
    let prompt_looks_multi_step = looks_multi_step(&request.prompt);
    let prompt_needs_runtime_docs = prompt_has_runtime_upgrade_signal(&request.prompt);
    let mut used_docs_lookup = false;
    let mut auto_docs_seen: HashSet<String> = HashSet::new();
    let mut auto_docs_injected: usize = 0;
    let mut private_hint_seen: HashSet<String> = HashSet::new();

    for turn in 0..config.max_steps.max(64) {
        let effective_max = watchdog.effective_max_steps(config.max_steps, &todos);
        if turn >= effective_max {
            break;
        }
        if cancel.is_cancelled() {
            let _ = event_tx.send(AgentEvent::Error("Cancelled by user.".to_string()));
            return Ok(());
        }

        drain_steering_nonblocking(
            &mut steer_rx,
            &mut queued_steering,
            &mut active_effort,
            &mut active_confirm_mode,
            &event_tx,
        );
        if let Some(user_followup) =
            take_drained_user_message(&mut queued_steering, "[User follow-up]", &event_tx)
        {
            messages.push(ChatMessage::user(user_followup));
        }

        compact_old_tool_messages(&mut messages, &mut ctx_store);
        compact_old_assistant_tool_calls(&mut messages);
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
                llm::RequestOptions {
                    provider: &config.provider,
                    effort: active_effort,
                },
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
                            Some(SteeringMessage::SetEffort(effort)) => {
                                active_effort = effort;
                            }
                            Some(SteeringMessage::SetConfirmMode(mode)) => {
                                active_confirm_mode = mode;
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
            drain_steering_nonblocking(
                &mut steer_rx,
                &mut queued_steering,
                &mut active_effort,
                &mut active_confirm_mode,
                &event_tx,
            );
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
            if text.is_empty() {
                let _ = event_tx.send(AgentEvent::Error(
                    "Model returned an empty response repeatedly.".to_string(),
                ));
                return Ok(());
            }
            if turn == 0
                && no_tool_nudges < 1
                && (prompt_looks_actionable || !looks_conversational(&request.prompt))
            {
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
            if active_contract.is_none() && dirty_edits && !verified_after_edit && verify_nudges < 1
            {
                verify_nudges += 1;
                if !text.is_empty() {
                    messages.push(ChatMessage::assistant(Some(text.to_string()), None, None));
                }
                messages.push(ChatMessage::user(
                    "Files changed since the last successful verification. Run the project's tests, build, linter, or a concrete validation command now, fix any failures, and only then finish.",
                ));
                continue;
            }
            if let Some(ref c) = active_contract {
                if contract_attempts < 3 {
                    contract_attempts += 1;
                    let report = contract::run_contract(c).await;
                    if !report.all_passed {
                        contract_last_failure = Some(report.formatted_comparison.clone());
                        if !text.is_empty() {
                            messages.push(ChatMessage::assistant(
                                Some(text.to_string()),
                                None,
                                None,
                            ));
                        }
                        messages.push(ChatMessage::user(format!(
                            "Cannot finish yet: verification contract failed (attempt {contract_attempts}/3). Fix remaining criteria and verify again:\n{}",
                            report.formatted_comparison
                        )));
                        continue;
                    }
                    contract_last_failure = None;
                    let _ = event_tx.send(AgentEvent::StepFinished {
                        id: step_seq,
                        tool: ToolBadge::Todo,
                        intent: "Verification contract passed".to_string(),
                        ok: true,
                        preview: "Contract PASS".to_string(),
                    });
                } else if contract_last_failure.is_some() {
                    let _ = event_tx.send(AgentEvent::StepFinished {
                        id: step_seq,
                        tool: ToolBadge::Todo,
                        intent: "Verification contract still failing".to_string(),
                        ok: false,
                        preview: "Contract FAIL".to_string(),
                    });
                }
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

        let mut assistant_msg = ChatMessage::assistant(
            if outcome.content.is_empty() {
                None
            } else {
                Some(outcome.content.clone())
            },
            None,
            Some(outcome.tool_calls.clone()),
        );
        assistant_msg.extra_content = outcome.extra_content.clone();
        if !outcome.thinking_blocks.is_empty() {
            assistant_msg = assistant_msg.with_thinking_blocks(outcome.thinking_blocks.clone());
        }
        messages.push(assistant_msg);

        let mut asked_finish: Option<(String, FinishPayload)> = None;
        let mut had_non_finish_tool = false;
        let steps_before_turn = steps.len();
        let changes_before_turn = file_changes.len();
        let mut turn_bad_args = false;
        let mut web_signal_this_turn = false;
        let mut was_interrupted_in_batch = false;
        let mut call_queue: VecDeque<_> = outcome.tool_calls.into_iter().collect();
        while !call_queue.is_empty() {
            let batch_len = contiguous_readonly_batch_len(&call_queue);
            if batch_len >= 2 {
                if cancel.is_cancelled() {
                    let _ = event_tx.send(AgentEvent::Error("Cancelled by user.".to_string()));
                    return Ok(());
                }
                if drain_steering_nonblocking(
                    &mut steer_rx,
                    &mut queued_steering,
                    &mut active_effort,
                    &mut active_confirm_mode,
                    &event_tx,
                ) {
                    for rem in call_queue.drain(..) {
                        messages.push(ChatMessage::tool(rem.id, "Interrupted by user follow-up."));
                    }
                    was_interrupted_in_batch = true;
                    break;
                }
                let batch: Vec<_> = call_queue.drain(..batch_len).collect();
                had_non_finish_tool = true;
                let mut prepared = Vec::with_capacity(batch.len());
                for call in batch {
                    step_seq += 1;
                    let tool_name = call.function.name.clone();
                    let args = parse_tool_args(&call.function.arguments)
                        .expect("batch_len guarantees valid args");
                    prepared.push(prepare_readonly_item(step_seq, call.id, tool_name, args));
                }
                for item in &prepared {
                    let _ = event_tx.send(AgentEvent::StepStarted {
                        id: item.step_seq,
                        tool: item.badge,
                        intent: item.intent.clone(),
                        command: item.command.clone(),
                    });
                }
                let futs = prepared.into_iter().map(|item| {
                    let client_ref = &client;
                    let config_ref = &config;
                    async move {
                        let (ok, raw_out) = match item.name.as_str() {
                            "read_file" => {
                                if item.path.starts_with("ctx_")
                                    && !std::path::Path::new(&item.path).exists()
                                {
                                    (
                                        false,
                                        format!(
                                            "read_file error: '{}' is a Context Mode FTS5 handle, not a file on disk. Call ctx_search(query=\"...\", source=\"{}\") instead.",
                                            item.path, item.path
                                        ),
                                    )
                                } else {
                                    let path_c = item.path.clone();
                                    let sl = item.start_line;
                                    let el = item.end_line;
                                    match tokio::task::spawn_blocking(move || {
                                        files::read_file_lines(&path_c, sl, el)
                                    })
                                    .await
                                    {
                                        Ok(Ok(o)) => (true, o),
                                        Ok(Err(e)) => (false, format!("read_file error: {e}")),
                                        Err(e) => (false, format!("read_file error: {e}")),
                                    }
                                }
                            }
                            "search_system" => {
                                let mode_c = item.mode.clone();
                                let q_c = item.query.clone();
                                let path_c = item.search_path.clone();
                                let mr = item.max_results;
                                match tokio::task::spawn_blocking(move || {
                                    sys_search::search_system(
                                        &mode_c,
                                        &q_c,
                                        path_c.as_deref(),
                                        mr,
                                    )
                                })
                                .await
                                {
                                    Ok(Ok(o)) => (true, o),
                                    Ok(Err(e)) => {
                                        (false, format!("search_system error: {e}"))
                                    }
                                    Err(e) => (false, format!("search_system error: {e}")),
                                }
                            }
                            "web_search" => match web::web_search(
                                client_ref,
                                config_ref,
                                &item.query,
                                item.deep,
                                item.limit,
                            )
                            .await
                            {
                                Ok(outcome) => (true, outcome.corpus),
                                Err(err) => (false, format!("web_search error: {err}")),
                            },
                            "web_fetch" => match web::web_fetch(
                                client_ref,
                                &item.url,
                                item.focus.as_deref(),
                                item.depth,
                            )
                            .await
                            {
                                Ok(o) => (true, o),
                                Err(err) => (false, format!("web_fetch error: {err}")),
                            },
                            _ => (false, "unreachable".to_string()),
                        };
                        (item, ok, raw_out)
                    }
                });
                let outcomes = join_all(futs).await;
                for (item, ok, raw_out) in outcomes {
                    let digested = match item.name.as_str() {
                        "read_file" => {
                            let explicit_slice =
                                item.start_line.is_some() || item.end_line.is_some();
                            let should_ctx = raw_out.len() > 12_000
                                && (!explicit_slice || raw_out.len() > 14_000);
                            if should_ctx {
                                ctx_store.ingest_if_large(&item.path, &raw_out)?.0
                            } else {
                                tools::truncate_tool_output(&raw_out, 14_000)
                            }
                        }
                        "search_system" => {
                            ctx_store
                                .ingest_if_large(&format!("search_{}.txt", item.mode), &raw_out)?
                                .0
                        }
                        "web_search" => ctx_store.ingest_if_large("web_search.txt", &raw_out)?.0,
                        "web_fetch" => ctx_store.ingest_if_large("web_page.txt", &raw_out)?.0,
                        _ => raw_out.clone(),
                    };
                    let preview = tools::first_meaningful_line(&raw_out);
                    *tool_counts.entry(item.count_key.to_string()).or_default() += 1;
                    steps.push(TraceStep {
                        tool: item.count_key.to_string(),
                        intent: item.intent.clone(),
                        command: item.command.clone(),
                        exit_code: if ok { Some(0) } else { Some(1) },
                        output: raw_out,
                        ok,
                    });
                    let _ = event_tx.send(AgentEvent::StepFinished {
                        id: item.step_seq,
                        tool: item.badge,
                        intent: item.intent,
                        ok,
                        preview,
                    });
                    if !matches!(item.name.as_str(), "web_search" | "web_fetch")
                        && looks_like_doc_lookup_signal(&digested)
                    {
                        web_signal_this_turn = true;
                    }
                    messages.push(ChatMessage::tool(item.call_id, digested));
                }
                continue;
            }
            let Some(call) = call_queue.pop_front() else {
                break;
            };
            if cancel.is_cancelled() {
                let _ = event_tx.send(AgentEvent::Error("Cancelled by user.".to_string()));
                return Ok(());
            }
            if drain_steering_nonblocking(
                &mut steer_rx,
                &mut queued_steering,
                &mut active_effort,
                &mut active_confirm_mode,
                &event_tx,
            ) {
                messages.push(ChatMessage::tool(
                    call.id.clone(),
                    "Interrupted by user follow-up.",
                ));
                for rem in call_queue.drain(..) {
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
                    if asked_finish.is_some() {
                        messages.push(ChatMessage::tool(
                            call.id.clone(),
                            "duplicate finish ignored; only the first finish in this turn counts.",
                        ));
                        continue;
                    }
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
                    if mode == "docs_local" {
                        used_docs_lookup = true;
                    }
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
                    let parsed_edit = (|| -> Result<(Option<String>, String), String> {
                        let target = extract_edit_target(&args)?;
                        let replacement = extract_edit_replacement(&args)?;
                        Ok((target, replacement))
                    })();
                    let (target_owned, replacement) = match parsed_edit {
                        Ok(v) => v,
                        Err(err) => {
                            *tool_counts.entry("file".to_string()).or_default() += 1;
                            steps.push(TraceStep {
                                tool: "file".to_string(),
                                intent: intent.to_string(),
                                command: Some(format!("edit {path}")),
                                exit_code: Some(1),
                                output: err.clone(),
                                ok: false,
                            });
                            let _ = event_tx.send(AgentEvent::StepFinished {
                                id: step_seq,
                                tool: ToolBadge::File,
                                intent: intent.to_string(),
                                ok: false,
                                preview: err.clone(),
                            });
                            messages.push(ChatMessage::tool(call.id.clone(), err));
                            continue;
                        }
                    };
                    let target = target_owned.as_deref();
                    let replace_all = args
                        .get("replace_all")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let create = args.get("create").and_then(Value::as_bool).unwrap_or(false)
                        || args
                            .get("overwrite")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);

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
                            replacement: &replacement,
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
                                let edit_risk = safety::path_risk(&plan.path.to_string_lossy());
                                let must_confirm =
                                    safety::needs_confirmation(edit_risk, active_confirm_mode);
                                let mut decision = ConfirmDecision::Allow;
                                if must_confirm {
                                    let _ = event_tx.send(AgentEvent::ConfirmRequired {
                                        id: step_seq,
                                        intent: intent.to_string(),
                                        command: format!("edit_file {}", plan.path.display()),
                                        risk: edit_risk,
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
                                            push_file_change(
                                                &mut file_changes,
                                                &plan.path,
                                                !plan.existed,
                                                &plan.diff_preview,
                                                plan.changes_count,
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
                                let config_risk = safety::path_risk(&plan.path.to_string_lossy());
                                let must_confirm =
                                    safety::needs_confirmation(config_risk, active_confirm_mode);
                                let mut decision = ConfirmDecision::Allow;
                                if must_confirm {
                                    let _ = event_tx.send(AgentEvent::ConfirmRequired {
                                        id: step_seq,
                                        intent: intent.to_string(),
                                        command: format!(
                                            "config_set {} [{key}]",
                                            plan.path.display()
                                        ),
                                        risk: config_risk,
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
                                            push_file_change(
                                                &mut file_changes,
                                                &plan.path,
                                                !plan.existed,
                                                &plan.diff_preview,
                                                plan.changes_count,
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
                    let contract_intent = "Saving verification contract".to_string();
                    let _ = event_tx.send(AgentEvent::StepStarted {
                        id: step_seq,
                        tool: ToolBadge::Todo,
                        intent: contract_intent.clone(),
                        command: None,
                    });
                    if criteria.is_empty() {
                        let msg = "contract error: pass non-empty criteria array".to_string();
                        let _ = event_tx.send(AgentEvent::StepFinished {
                            id: step_seq,
                            tool: ToolBadge::Todo,
                            intent: contract_intent,
                            ok: false,
                            preview: msg.clone(),
                        });
                        Some(msg)
                    } else if check_cmd.is_none() && check_python.is_none() {
                        let msg = "contract error: pass check_cmd and/or check_python so the contract can actually be verified. A criteria-only contract is rejected.".to_string();
                        let _ = event_tx.send(AgentEvent::StepFinished {
                            id: step_seq,
                            tool: ToolBadge::Todo,
                            intent: contract_intent,
                            ok: false,
                            preview: msg.clone(),
                        });
                        Some(msg)
                    } else {
                        let n = criteria.len();
                        active_contract = Some(VerificationContract {
                            criteria: criteria.clone(),
                            check_cmd,
                            check_python,
                            created_turn: turn,
                        });
                        contract_last_failure = None;
                        contract_attempts = 0;
                        let _ = event_tx.send(AgentEvent::ContractUpdated(criteria));
                        let preview = format!("Saved {n} contract criteria (runs on finish)");
                        let _ = event_tx.send(AgentEvent::StepFinished {
                            id: step_seq,
                            tool: ToolBadge::Todo,
                            intent: contract_intent,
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
                        .unwrap_or(60)
                        .clamp(5, 600);

                    let _ = event_tx.send(AgentEvent::StepStarted {
                        id: step_seq,
                        tool: ToolBadge::Code,
                        intent: intent.to_string(),
                        command: Some(format!("execute {}", language.as_str())),
                    });
                    if code.trim().is_empty() {
                        let _ = event_tx.send(AgentEvent::StepFinished {
                            id: step_seq,
                            tool: ToolBadge::Code,
                            intent: intent.to_string(),
                            ok: false,
                            preview: "Code is empty".to_string(),
                        });
                        Some("execute error: code is empty".to_string())
                    } else {
                        let risk = safety::evaluate_code(language.as_str(), code, model_risk);
                        let line_count = code.lines().count().max(1);
                        let mut step_file_changes: Vec<FileChange> = Vec::new();
                        let res = match risk {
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
                            level if safety::needs_confirmation(level, active_confirm_mode) => {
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
                                            true,
                                            &mut step_file_changes,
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
                                    risk == RiskLevel::Mutating,
                                    &mut step_file_changes,
                                )
                                .await
                            }
                        };
                        if !step_file_changes.is_empty() {
                            merge_file_changes(&mut file_changes, step_file_changes);
                        }
                        res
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
                    let timeout_secs = args
                        .get("timeout_secs")
                        .and_then(Value::as_u64)
                        .unwrap_or(60)
                        .clamp(5, 600);

                    let _ = event_tx.send(AgentEvent::StepStarted {
                        id: step_seq,
                        tool: ToolBadge::Bash,
                        intent: intent.to_string(),
                        command: Some(command.to_string()),
                    });
                    if command.is_empty() {
                        let _ = event_tx.send(AgentEvent::StepFinished {
                            id: step_seq,
                            tool: ToolBadge::Bash,
                            intent: intent.to_string(),
                            ok: false,
                            preview: "Command is empty".to_string(),
                        });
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
                            level if safety::needs_confirmation(level, active_confirm_mode) => {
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
                                            timeout_secs,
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
                                    timeout_secs,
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
                    let _ = event_tx.send(AgentEvent::StepStarted {
                        id: step_seq,
                        tool: ToolBadge::Gui,
                        intent: intent.clone(),
                        command: Some(format!("desktop {action}")),
                    });
                    let must_confirm = safety::needs_confirmation(risk, active_confirm_mode);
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

            if let Some(mut result_text) = tool_result {
                if matches!(tool_name, "run_shell" | "execute") {
                    if auto_docs_injected < 6
                        && let Some((mod_key, doc_block)) =
                            local_docs::auto_docs_for_error(&result_text)
                    {
                        if auto_docs_seen.insert(mod_key.clone()) {
                            auto_docs_injected += 1;
                            used_docs_lookup = true;
                            result_text.push_str("\n\n[Auto-loaded offline host docs]\n");
                            result_text.push_str(&doc_block);
                        } else if private_hint_seen.insert(mod_key.clone()) {
                            result_text.push_str(&format!(
                                "\n\n[Note: use the public stdlib module documented above (see [python-runtime] {mod_key}) instead of private C extensions.]"
                            ));
                        }
                    } else if let Some((mod_key, hint)) =
                        local_docs::private_stdlib_hint_for_error(&result_text, &auto_docs_seen)
                        && private_hint_seen.insert(mod_key)
                    {
                        result_text.push_str("\n\n");
                        result_text.push_str(&hint);
                    }
                }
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

        let turn_changed_files = file_changes.len() > changes_before_turn;
        if turn_changed_files {
            dirty_edits = true;
            verified_after_edit = false;
            verify_nudges = 0;
        }
        for step in &steps[steps_before_turn..] {
            let direct_edit = step.tool == "file"
                && step.ok
                && step
                    .command
                    .as_deref()
                    .is_some_and(|c| c.starts_with("edit ") || c.starts_with("config_set "));
            if direct_edit {
                dirty_edits = true;
                verified_after_edit = false;
                verify_nudges = 0;
            } else if step.ok
                && (step.tool == "bash" || step.tool == "code")
                && dirty_edits
                && (step.tool != "code" || !turn_changed_files || step.output.contains("bash×"))
            {
                verified_after_edit = true;
            }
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

        if had_non_finish_tool {
            let web_this_turn =
                web_signal_this_turn || steps[steps_before_turn..].iter().any(|s| s.tool == "web");
            let action = watchdog.inspect_turn(
                turn,
                effective_max,
                &steps,
                steps_before_turn,
                &todos,
                web_this_turn,
                turn_changed_files,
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
            drain_steering_nonblocking(
                &mut steer_rx,
                &mut queued_steering,
                &mut active_effort,
                &mut active_confirm_mode,
                &event_tx,
            );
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
            if active_contract.is_none() && dirty_edits && !verified_after_edit && verify_nudges < 1
            {
                verify_nudges += 1;
                messages.push(ChatMessage::tool(
                    finish_id,
                    "finish deferred: files changed since the last successful verification. Run the project's tests, build, linter, or a concrete validation command now, fix failures, then finish again.",
                ));
                continue;
            }
            if let Some(ref c) = active_contract {
                if contract_attempts < 3 {
                    contract_attempts += 1;
                    let report = contract::run_contract(c).await;
                    if !report.all_passed {
                        contract_last_failure = Some(report.formatted_comparison.clone());
                        messages.push(ChatMessage::tool(
                            finish_id.clone(),
                            format!(
                                "finish blocked by verification contract (attempt {contract_attempts}/3). Fix remaining criteria and verify again:\n{}",
                                report.formatted_comparison
                            ),
                        ));
                        continue;
                    }
                    contract_last_failure = None;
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
                } else if contract_last_failure.is_some() {
                    let _ = event_tx.send(AgentEvent::StepFinished {
                        id: step_seq,
                        tool: ToolBadge::Todo,
                        intent: "Verification contract still failing".to_string(),
                        ok: false,
                        preview: "Contract FAIL".to_string(),
                    });
                }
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

        if turn == 1
            && todos.is_empty()
            && prompt_looks_multi_step
            && steps.len() >= 3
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
            && reactive_doc_nudges < 3
            && !tool_counts.contains_key("web")
            && let Some(last_tool) = messages.iter_mut().rev().find(|m| m.role == "tool")
        {
            reactive_doc_nudges += 1;
            if let Some(content) = last_tool.content.as_mut() {
                content.push_str(
                    "\n[Hint: Unfamiliar runtime or API error. Call search_system(mode=\"docs_local\", query=...) for the failing module/feature (or web_search) instead of blind probing.]",
                );
            }
        } else if prompt_needs_runtime_docs
            && !used_docs_lookup
            && web_doc_nudges < 1
            && !tool_counts.contains_key("web")
            && (turn <= 2 || last_turn_failed)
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

    let mut payload = final_summary.unwrap_or_else(|| FinishPayload {
        summary: "Reached step limit before verified completion. Inspect details with vexo trace."
            .to_string(),
        details: Vec::new(),
        next_step: None,
    });
    if let Some(failure) = contract_last_failure {
        payload.summary = format!(
            "UNVERIFIED — verification contract still failing after {contract_attempts} attempts. {}",
            payload.summary
        );
        payload.details.insert(0, clip_str(failure.trim(), 300));
    }

    let tool_counts_vec: Vec<(String, usize)> = tool_counts.into_iter().collect();
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let ctx_saved_bytes = ctx_store.saved_bytes();
    let mut card = SummaryCard {
        summary: clean_summary(&payload.summary),
        details: payload
            .details
            .into_iter()
            .take(3)
            .map(|d| clean_summary(&d))
            .collect(),
        next_step: payload.next_step.map(|n| clean_summary(&n)),
        steps_count: steps.len(),
        tool_counts: tool_counts_vec,
        elapsed_ms,
        trace_id: 0,
        ctx_saved_bytes,
        file_changes: file_changes.clone(),
        undo_session_id: if file_changes.is_empty() {
            None
        } else {
            undo_session_id
        },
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
    timeout_secs: u64,
) -> Option<String> {
    let tracked_undo = undo_store.zip(undo_session_id);
    let snap = tracked_undo.map(|_| PreStepSnapshot::capture(cwd));
    let step_undo_id =
        tracked_undo.and_then(|(store, sid)| store.begin_step(sid, step_seq, "bash", &intent).ok());

    let result = tools::run_shell_command(command, timeout_secs).await;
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

fn compact_old_assistant_tool_calls(messages: &mut [ChatMessage]) {
    let len = messages.len();
    if len <= 18 {
        return;
    }
    let cutoff = len.saturating_sub(14);
    for msg in &mut messages[..cutoff] {
        if msg.role != "assistant" {
            continue;
        }
        if let Some(calls) = msg.tool_calls.as_mut() {
            for call in calls.iter_mut() {
                if call.function.arguments.len() > 5000 && call.function.name != "finish" {
                    call.function.arguments = "{\"_compacted\":true}".to_string();
                }
            }
        }
        if let Some(content) = msg.content.as_mut()
            && content.len() > 3000
        {
            let tail: String = content
                .chars()
                .rev()
                .take(600)
                .collect::<String>()
                .chars()
                .rev()
                .collect();
            *content = format!("[... earlier assistant text compacted ...]\n{tail}");
        }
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
    guard_approved: bool,
    out_file_changes: &mut Vec<FileChange>,
) -> Option<String> {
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
        guard_approved,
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
    out_file_changes.extend(res.stats.modified_files.iter().cloned());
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
    fn normalize(val: Value) -> Result<Value, String> {
        match val {
            Value::String(inner) => {
                let nested: Value = serde_json::from_str(inner.trim())
                    .map_err(|e| format!("invalid JSON string arguments ({e})"))?;
                normalize(nested)
            }
            Value::Object(_) => Ok(val),
            Value::Null => Ok(json!({})),
            _ => Err("tool arguments must be a JSON object".to_string()),
        }
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(json!({}));
    }
    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        return normalize(val);
    }
    let unwrapped = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```JSON"))
        .or_else(|| trimmed.strip_prefix("```"))
        .and_then(|s| s.strip_suffix("```"))
        .map(str::trim)
        .unwrap_or(trimmed);
    let val =
        serde_json::from_str::<Value>(unwrapped).map_err(|e| format!("invalid JSON ({e})"))?;
    normalize(val)
}

fn alias_string(args: &Value, keys: &[&str], label: &str) -> Result<Option<String>, String> {
    let mut found: Vec<(String, String)> = Vec::new();
    for key in keys {
        let Some(val) = args.get(*key) else {
            continue;
        };
        if val.is_null() {
            continue;
        }
        let s = match val {
            Value::String(s) => s.clone(),
            v @ (Value::Object(_) | Value::Array(_)) => {
                format!("{}\n", serde_json::to_string_pretty(v).unwrap_or_default())
            }
            v => v.to_string(),
        };
        found.push((key.to_string(), s));
    }
    if let Some((first_key, first)) = found.first() {
        if let Some((other_key, _)) = found.iter().skip(1).find(|(_, v)| v != first) {
            return Err(format!(
                "edit_file error: conflicting {label} fields '{first_key}' and '{other_key}'. Pass only one."
            ));
        }
        return Ok(Some(first.clone()));
    }
    Ok(None)
}

fn extract_edit_target(args: &Value) -> Result<Option<String>, String> {
    Ok(alias_string(
        args,
        &["target", "old_string", "old_str", "old_text"],
        "target",
    )?
    .filter(|s| !s.trim().is_empty()))
}

fn extract_edit_replacement(args: &Value) -> Result<String, String> {
    alias_string(
        args,
        &[
            "replacement",
            "new_string",
            "new_str",
            "new_text",
            "content",
        ],
        "replacement",
    )?
    .ok_or_else(|| "edit_file error: missing 'replacement' string".to_string())
}

fn is_parallel_readonly_tool(name: &str) -> bool {
    matches!(
        name,
        "read_file" | "search_system" | "web_search" | "web_fetch"
    )
}

fn contiguous_readonly_batch_len(queue: &VecDeque<crate::llm::OpenAiToolCall>) -> usize {
    let mut count = 0usize;
    for call in queue {
        if !is_parallel_readonly_tool(&call.function.name) {
            break;
        }
        if parse_tool_args(&call.function.arguments).is_err() {
            break;
        }
        count += 1;
    }
    count
}

struct ReadonlyItem {
    step_seq: usize,
    call_id: String,
    name: String,
    badge: ToolBadge,
    count_key: &'static str,
    intent: String,
    command: Option<String>,
    path: String,
    start_line: Option<usize>,
    end_line: Option<usize>,
    mode: String,
    query: String,
    search_path: Option<String>,
    max_results: usize,
    deep: bool,
    limit: usize,
    url: String,
    focus: Option<String>,
    depth: usize,
}

fn prepare_readonly_item(
    step_seq: usize,
    call_id: String,
    name: String,
    args: Value,
) -> ReadonlyItem {
    let mut item = ReadonlyItem {
        step_seq,
        call_id,
        name: name.clone(),
        badge: ToolBadge::File,
        count_key: "file",
        intent: String::new(),
        command: None,
        path: String::new(),
        start_line: None,
        end_line: None,
        mode: String::new(),
        query: String::new(),
        search_path: None,
        max_results: 25,
        deep: false,
        limit: 6,
        url: String::new(),
        focus: None,
        depth: 1,
    };
    match name.as_str() {
        "read_file" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            item.intent = format!("Reading {}", short_path(&path));
            item.command = Some(path.clone());
            item.path = path;
            item.start_line = args
                .get("start_line")
                .and_then(Value::as_u64)
                .map(|v| v as usize);
            item.end_line = args
                .get("end_line")
                .and_then(Value::as_u64)
                .map(|v| v as usize);
            item.badge = ToolBadge::File;
            item.count_key = "file";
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
            item.intent = format!("Searching {mode}: {query}");
            item.command = path
                .as_ref()
                .map(|p| format!("{mode} {query} in {p}"))
                .or_else(|| Some(format!("{mode} {query}")));
            item.mode = mode;
            item.query = query;
            item.search_path = path;
            item.max_results = max_results;
            item.badge = ToolBadge::Find;
            item.count_key = "find";
        }
        "web_search" => {
            let query = args
                .get("query")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("")
                .to_string();
            item.deep = args.get("deep").and_then(Value::as_bool).unwrap_or(false);
            item.limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(6)
                .clamp(3, 10) as usize;
            item.intent = format!("Searching web: {}", clip_str(&query, 48));
            item.command = Some(format!("web_search {query}"));
            item.query = query;
            item.badge = ToolBadge::Web;
            item.count_key = "web";
        }
        "web_fetch" => {
            let url = args
                .get("url")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("")
                .to_string();
            item.focus = args
                .get("query")
                .and_then(Value::as_str)
                .map(ToString::to_string);
            item.depth = args
                .get("depth")
                .and_then(Value::as_u64)
                .unwrap_or(1)
                .clamp(1, 2) as usize;
            item.intent = format!("Fetching {}", clip_str(&url, 48));
            item.command = Some(format!("web_fetch {url} depth={}", item.depth));
            item.url = url;
            item.badge = ToolBadge::Web;
            item.count_key = "web";
        }
        _ => {}
    }
    item
}

fn load_project_instructions(cwd: &std::path::Path) -> String {
    const MAX_INSTRUCTION_CHARS: usize = 8000;
    let candidates = ["AGENTS.md", "CLAUDE.md", ".vexo/instructions.md"];
    let mut found: Vec<(std::path::PathBuf, String)> = Vec::new();
    let mut dirs: Vec<&std::path::Path> = Vec::new();
    let mut cur = Some(cwd);
    while let Some(d) = cur {
        dirs.push(d);
        cur = d.parent();
    }
    for filename in candidates {
        for dir in &dirs {
            let path = dir.join(filename);
            if path.is_file()
                && let Ok(text) = std::fs::read_to_string(&path)
                && !text.trim().is_empty()
            {
                found.push((path, text));
                break;
            }
        }
    }
    let mut out = String::new();
    let mut used = 0usize;
    for (path, text) in found {
        let remaining = MAX_INSTRUCTION_CHARS.saturating_sub(used);
        if remaining < 32 {
            break;
        }
        let trimmed = text.trim();
        let snippet: String = trimmed.chars().take(remaining).collect();
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(&format!(
            "[Project instructions from {}]\n{}",
            path.display(),
            snippet
        ));
        used += snippet.chars().count();
        if used >= MAX_INSTRUCTION_CHARS {
            out.push_str("\n[project instructions truncated]");
            break;
        }
    }
    out
}

fn compact_old_tool_messages(messages: &mut [ChatMessage], ctx_store: &mut CtxStore) {
    let len = messages.len();
    if len <= 18 {
        return;
    }
    let cutoff = len.saturating_sub(14);
    for msg in &mut messages[..cutoff] {
        if msg.role != "tool" {
            continue;
        }
        let Some(content) = msg.content.as_ref() else {
            continue;
        };
        if content.contains("[python-runtime]")
            || content.contains("[Auto-loaded offline host docs]")
        {
            continue;
        }
        if content.len() <= 2400 {
            continue;
        }
        let non_empty: Vec<&str> = content
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        let first_line = non_empty.first().copied().unwrap_or("tool output");
        let mut handle = content
            .split_whitespace()
            .find(|tok| tok.starts_with("ctx_"))
            .map(|t| t.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_'))
            .unwrap_or("")
            .to_string();
        if handle.is_empty()
            && let Ok((digest, true)) = ctx_store.ingest_if_large("compacted_output.txt", content)
            && let Some(tok) = digest.split_whitespace().find(|t| t.starts_with("ctx_"))
        {
            handle = tok
                .trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .to_string();
        }
        let mut condensed = String::new();
        if let Some(exit_part) = content
            .lines()
            .find(|l| l.trim_start().starts_with("exit_code="))
        {
            condensed.push_str(exit_part.trim());
            condensed.push('\n');
        }
        condensed.push_str(&clip_str(first_line, 140));
        if !handle.is_empty() && !condensed.contains(&handle) {
            condensed.push_str(&format!(" [{handle}]"));
        }
        if non_empty.len() > 1 {
            let tail_start = non_empty.len().saturating_sub(2);
            for tail_line in &non_empty[tail_start..] {
                if tail_line.starts_with("exit_code=") {
                    continue;
                }
                condensed.push('\n');
                condensed.push_str(&clip_str(tail_line, 140));
            }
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
        "nameerror",
        "__annotate__",
        "__annotate_func__",
        "notimplementederror",
        "syntaxerror",
    ];
    cues.iter().any(|c| lower.contains(c))
}

fn prompt_has_runtime_upgrade_signal(prompt: &str) -> bool {
    let lower = prompt.to_lowercase();
    let cues = [
        "upgraded",
        "migrate",
        "python 3.1",
        "stdlib",
        "native template",
        "systemd",
        "hardening",
        "openssl",
    ];
    cues.iter().any(|c| lower.contains(c))
}

fn looks_conversational(prompt: &str) -> bool {
    let p = prompt.trim().to_ascii_lowercase();
    if p.is_empty() {
        return true;
    }
    let greetings = [
        "hi",
        "hello",
        "hey",
        "thanks",
        "thank you",
        "привет",
        "спасибо",
        "здравствуй",
    ];
    if greetings
        .iter()
        .any(|g| p == *g || p.starts_with(&format!("{g} ")))
        && !p.contains('/')
        && !p.contains(".py")
        && !p.contains(".conf")
        && !p.contains(".json")
    {
        return true;
    }
    (p.starts_with("what is ") || p.starts_with("who are you") || p.starts_with("what can you do"))
        && !p.contains('/')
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

    fn strip_list_prefix(line: &str) -> String {
        let t = line.trim();
        let t = t
            .strip_prefix("- ")
            .or_else(|| t.strip_prefix("* "))
            .or_else(|| t.strip_prefix("• "))
            .or_else(|| t.strip_prefix("> "))
            .unwrap_or(t);
        let digits = t.chars().take_while(|c| c.is_ascii_digit()).count();
        if digits > 0 {
            let rest = &t[digits..];
            if let Some(r) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
                return r.trim().to_string();
            }
        }
        t.trim_start_matches(['#', ' ']).to_string()
    }
    let first = strip_list_prefix(raw_lines[0]);
    let (summary, detail_start) = if first.ends_with(':')
        || (first.chars().count() < 16 && !first.ends_with('.') && raw_lines.len() > 1)
    {
        let second = strip_list_prefix(raw_lines[1]);
        (format!("{first} {second}"), 2usize)
    } else {
        (first, 1usize)
    };
    let details: Vec<String> = raw_lines
        .into_iter()
        .skip(detail_start)
        .take(200)
        .map(strip_list_prefix)
        .filter(|l| !l.is_empty())
        .collect();

    FinishPayload {
        summary,
        details,
        next_step: None,
    }
}

fn clean_summary(summary: &str) -> String {
    let cleaned = summary
        .trim()
        .trim_matches(['"', '\''])
        .replace("**", "")
        .replace("__", "");
    if cleaned.trim().is_empty() {
        "Task completed.".to_string()
    } else {
        cleaned
    }
}

fn push_file_change(
    changes: &mut Vec<FileChange>,
    path: &std::path::Path,
    created: bool,
    diff_preview: &str,
    changes_count: usize,
) {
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
            && (t.starts_with('+')
                || t.starts_with('-')
                || t.starts_with("L")
                || t.starts_with("  "))
        {
            diff_lines.push(line.to_string());
        }
    }
    if added == 0 && removed == 0 {
        added = changes_count;
    }
    if created && !diff_preview.is_empty() && diff_preview != "no textual change" {
        let total_lines = diff_preview
            .lines()
            .filter(|l| !l.trim().is_empty())
            .count();
        if total_lines > added {
            added = total_lines;
        }
    }
    let path_str = path.display().to_string();
    if let Some(existing) = changes.iter_mut().find(|c| c.path == path_str) {
        existing.added += added;
        existing.removed += removed;
        existing.created &= created;
        for l in diff_lines {
            if existing.diff_lines.len() < 4 && !existing.diff_lines.contains(&l) {
                existing.diff_lines.push(l);
            }
        }
    } else {
        changes.push(FileChange {
            path: path_str,
            added,
            removed,
            created,
            diff_lines,
        });
    }
}

fn merge_file_changes(dest: &mut Vec<FileChange>, src: Vec<FileChange>) {
    for fc in src {
        if let Some(existing) = dest.iter_mut().find(|c| c.path == fc.path) {
            existing.added += fc.added;
            existing.removed += fc.removed;
            existing.created &= fc.created;
            for l in fc.diff_lines {
                if existing.diff_lines.len() < 4 && !existing.diff_lines.contains(&l) {
                    existing.diff_lines.push(l);
                }
            }
        } else {
            dest.push(fc);
        }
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
                    file_changes: Vec::new(),
                    undo_session_id: None,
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
        file_changes: Vec::new(),
        undo_session_id: None,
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
        assert_eq!(
            parse_tool_args("\"{\\\"path\\\":\\\"a.txt\\\"}\"").unwrap(),
            json!({"path": "a.txt"})
        );
        assert!(parse_tool_args("[1,2]").is_err());
    }

    #[test]
    fn extracts_edit_replacement_from_string_object_and_content_alias() {
        assert_eq!(
            extract_edit_replacement(&json!({"replacement": "hello"})).unwrap(),
            "hello"
        );
        assert_eq!(
            extract_edit_replacement(&json!({"content": "from_content"})).unwrap(),
            "from_content"
        );
        let obj = extract_edit_replacement(&json!({"replacement": {"a": 1}})).unwrap();
        assert!(obj.contains("\"a\": 1"));
        assert!(extract_edit_replacement(&json!({"path": "x"})).is_err());
        assert!(extract_edit_replacement(&json!({"replacement": null})).is_err());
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
                    "[Context Mode indexed big.log as ctx_7: 500 lines, 40.0 KB]\nexit_code=Some(1)\n{}\nFinal summary line: 1.5 OK",
                    "x".repeat(2500)
                ),
            ),
            ChatMessage::user("u2"),
            ChatMessage::assistant(None, None, None),
            ChatMessage::tool("c2", "recent small"),
            ChatMessage::assistant(None, None, None),
            ChatMessage::tool("c3", "y".repeat(500)),
            ChatMessage::assistant(None, None, None),
            ChatMessage::user("u3"),
            ChatMessage::assistant(None, None, None),
            ChatMessage::tool("c4", "z"),
            ChatMessage::user("u4"),
            ChatMessage::assistant(None, None, None),
            ChatMessage::tool("c5", "last"),
            ChatMessage::user("u5"),
            ChatMessage::assistant(None, None, None),
            ChatMessage::tool("c6", "recent big"),
            ChatMessage::assistant(None, None, None),
        ];
        assert_eq!(msgs.len(), 20);
        let mut ctx_store = CtxStore::new().unwrap();
        compact_old_tool_messages(&mut msgs, &mut ctx_store);
        let old = msgs[3].content.as_deref().unwrap();
        assert!(old.len() < 450, "old len={}", old.len());
        assert!(old.contains("ctx_7"));
        assert!(old.contains("exit_code=Some(1)"));
        assert!(old.contains("Final summary line: 1.5 OK"));
        assert!(old.contains("compacted earlier tool output"));
        // Small file message (index 8, 500 bytes) stays intact; recent message (index 18 >= len-14) stays untouched.
        assert_eq!(msgs[8].content.as_deref().unwrap().len(), 500);
        assert!(msgs[8].content.as_deref().unwrap().starts_with("yyy"));
        assert_eq!(msgs[18].content.as_deref().unwrap(), "recent big");
    }

    #[test]
    fn preserves_auto_loaded_runtime_docs_during_compaction() {
        let docs_msg = format!(
            "Traceback (most recent call last):\nModuleNotFoundError: No module named 'zstandard'\n\n[Auto-loaded offline host docs]\n[python-runtime] compression.zstd (Python 3.15.3)\n  usage: import compression.zstd\n{}",
            "x".repeat(2600)
        );
        let mut msgs = vec![
            ChatMessage::system("sys"),
            ChatMessage::user("u1"),
            ChatMessage::assistant(None, None, None),
            ChatMessage::tool("c0", docs_msg.clone()),
        ];
        for i in 0..16 {
            msgs.push(ChatMessage::user(format!("u{i}")));
            msgs.push(ChatMessage::assistant(None, None, None));
            msgs.push(ChatMessage::tool(format!("c{i}"), "z".to_string()));
        }
        assert!(msgs.len() > 18);
        let mut ctx_store = CtxStore::new().unwrap();
        compact_old_tool_messages(&mut msgs, &mut ctx_store);
        assert_eq!(msgs[3].content.as_deref(), Some(docs_msg.as_str()));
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
        assert!(prompt_has_runtime_upgrade_signal(
            "we upgraded this server to python 3.15 and migrated archive_tool to stdlib"
        ));
        assert!(prompt_has_runtime_upgrade_signal(
            "harden worker.service with systemd and openssl configs"
        ));
        assert!(!prompt_has_runtime_upgrade_signal(
            "summarize the tasks from tasks.md"
        ));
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
        let mut eff = EffortLevel::Medium;
        let mut mode = ConfirmMode::Auto;
        let _ = stx.send(SteeringMessage::Queue("first follow-up".to_string()));
        let interrupted =
            drain_steering_nonblocking(&mut srx, &mut queued, &mut eff, &mut mode, &tx);
        assert!(!interrupted);
        assert_eq!(queued, vec!["first follow-up".to_string()]);
        assert!(matches!(rx.try_recv(), Ok(AgentEvent::QueueUpdated(q)) if q.len() == 1));

        let _ = stx.send(SteeringMessage::Interrupt(
            "stop and check auth".to_string(),
        ));
        let interrupted2 =
            drain_steering_nonblocking(&mut srx, &mut queued, &mut eff, &mut mode, &tx);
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
    #[test]
    fn edit_args_support_aliases_and_reject_conflicts() {
        let aliased = json!({"old_string": "a", "new_string": "b"});
        assert_eq!(extract_edit_target(&aliased).unwrap().as_deref(), Some("a"));
        assert_eq!(extract_edit_replacement(&aliased).unwrap(), "b");
        let conflict = json!({"target": "a", "old_string": "b", "replacement": "c"});
        assert!(extract_edit_target(&conflict).is_err());
        let conflict2 = json!({"replacement": "x", "new_string": "y"});
        assert!(extract_edit_replacement(&conflict2).is_err());
        assert!(extract_edit_replacement(&json!({"replacement": "x"})).is_ok());
    }

    #[test]
    fn project_instruction_files_are_discovered_and_bounded() {
        let dir = std::env::temp_dir().join(format!("vexo-instr-test-{}", std::process::id()));
        let nested = dir.join("a/b");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(dir.join("AGENTS.md"), "root rules\n").unwrap();
        std::fs::write(nested.join("CLAUDE.md"), "nested rules\n").unwrap();
        let found = load_project_instructions(&nested);
        assert!(found.contains("root rules"));
        assert!(found.contains("nested rules"));
        assert!(found.contains("AGENTS.md"));
        assert!(found.chars().count() < 9000);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
