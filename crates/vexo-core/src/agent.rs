use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use serde_json::Value;
use tokio::sync::mpsc;
use vexo_protocol::{
    AgentEvent, AgentTransport, CancelFlag, ConfirmDecision, RiskLevel, RunHandle, RunRequest,
    SummaryCard, ToolBadge, TraceRecord, TraceStep,
};

use crate::config::Config;
use crate::llm::{self, ChatMessage};
use crate::prompt;
use crate::safety;
use crate::store::TraceStore;
use crate::terminal_ctx;
use crate::tools;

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

impl AgentTransport for InProcessAgent {
    fn start_run(&self, request: RunRequest) -> RunHandle {
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let (confirm_tx, confirm_rx) = mpsc::unbounded_channel();
        let cancel = CancelFlag::default();

        let config = Arc::clone(&self.config);
        let cancel_clone = cancel.clone();

        tokio::spawn(async move {
            let outcome =
                run_agent_loop(config, request, event_tx.clone(), confirm_rx, cancel_clone).await;
            if let Err(err) = outcome {
                let _ = event_tx.send(AgentEvent::Error(err.to_string()));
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
    let api_key = config.resolve_api_key();
    let client = llm::create_http_client()?;
    let tools = prompt::tool_definitions();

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

    for _turn in 0..config.max_steps.max(1) {
        if cancel.is_cancelled() {
            let _ = event_tx.send(AgentEvent::Error("Cancelled by user.".to_string()));
            return Ok(());
        }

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

        let mut finished = false;
        for call in outcome.tool_calls {
            if cancel.is_cancelled() {
                let _ = event_tx.send(AgentEvent::Error("Cancelled by user.".to_string()));
                return Ok(());
            }
            step_seq += 1;
            let tool_name = call.function.name.as_str();
            let args: Value = serde_json::from_str(&call.function.arguments).unwrap_or(Value::Null);

            let tool_result = match tool_name {
                "finish" => {
                    let payload = FinishPayload {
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
                    };
                    final_summary = Some(payload);
                    finished = true;
                    None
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
                        preview,
                    });
                    let trimmed = tools::truncate_tool_output(&clean, MAX_TOOL_OUTPUT_BYTES);
                    Some(format!("[{source}]\n{trimmed}"))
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

                    if command.is_empty() {
                        Some("error: command is empty".to_string())
                    } else {
                        let risk = safety::classify_command(command);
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
                            RiskLevel::Mutating => {
                                let _ = event_tx.send(AgentEvent::ConfirmRequired {
                                    id: step_seq,
                                    intent: intent.to_string(),
                                    command: command.to_string(),
                                    risk,
                                });
                                let decision = wait_confirm(&mut confirm_rx, &cancel).await;
                                match decision {
                                    Some(ConfirmDecision::Allow) => {
                                        execute_and_track(
                                            &event_tx,
                                            &mut steps,
                                            &mut tool_counts,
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
                            RiskLevel::ReadOnly => {
                                execute_and_track(
                                    &event_tx,
                                    &mut steps,
                                    &mut tool_counts,
                                    step_seq,
                                    intent.to_string(),
                                    command,
                                )
                                .await
                            }
                        }
                    }
                }
                _ => Some(format!("unknown tool: {tool_name}")),
            };

            if finished {
                break;
            }
            if let Some(result_text) = tool_result {
                messages.push(ChatMessage::tool(call.id.clone(), result_text));
            }
        }

        if finished {
            break;
        }
    }

    let payload = final_summary.unwrap_or_else(|| FinishPayload {
        summary: "Reached step limit. Inspect details with vexo trace.".to_string(),
        details: Vec::new(),
        next_step: None,
    });

    let tool_counts_vec: Vec<(String, usize)> = tool_counts.into_iter().collect();
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let mut card = SummaryCard {
        summary: clean_summary(&payload.summary),
        details: payload.details.into_iter().take(3).collect(),
        next_step: payload.next_step,
        steps_count: steps.len(),
        tool_counts: tool_counts_vec,
        elapsed_ms,
        trace_id: 0,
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

async fn execute_and_track(
    event_tx: &mpsc::UnboundedSender<AgentEvent>,
    steps: &mut Vec<TraceStep>,
    tool_counts: &mut BTreeMap<String, usize>,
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

    let formatted = if raw_output.trim().is_empty() {
        format!("exit_code={exit_code:?} output=(empty)")
    } else {
        format!(
            "exit_code={exit_code:?}\n{}",
            tools::truncate_tool_output(&raw_output, MAX_TOOL_OUTPUT_BYTES)
        )
    };
    Some(formatted)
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

fn parse_plain_text_finish(text: &str) -> FinishPayload {
    let mut non_empty = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("```"));

    let summary = non_empty
        .next()
        .unwrap_or("Done.")
        .trim_start_matches(['#', '-', '*', ' '])
        .to_string();
    let details: Vec<String> = non_empty
        .take(3)
        .map(|l| l.trim_start_matches(['-', '*', ' ']).to_string())
        .filter(|l| !l.is_empty())
        .collect();

    FinishPayload {
        summary,
        details,
        next_step: None,
    }
}

fn clean_summary(summary: &str) -> String {
    let trimmed = summary.trim().trim_matches(['"', '\'', '`']);
    if trimmed.is_empty() {
        "Task completed.".to_string()
    } else {
        trimmed.to_string()
    }
}

pub async fn run_collect_summary(agent: &InProcessAgent, request: RunRequest) -> SummaryCard {
    let handle = agent.start_run(request);
    let mut events = handle.events;
    let confirm_tx = handle.confirm_tx;

    while let Some(ev) = events.recv().await {
        match ev {
            AgentEvent::ConfirmRequired { id, .. } => {
                let _ = confirm_tx.send((id, ConfirmDecision::Deny));
            }
            AgentEvent::Completed(card) => return card,
            AgentEvent::Error(msg) => {
                return SummaryCard {
                    summary: msg,
                    details: Vec::new(),
                    next_step: None,
                    steps_count: 0,
                    tool_counts: Vec::new(),
                    elapsed_ms: 0,
                    trace_id: 0,
                };
            }
            _ => {}
        }
    }
    SummaryCard {
        summary: "Run ended unexpectedly.".to_string(),
        details: Vec::new(),
        next_step: None,
        steps_count: 0,
        tool_counts: Vec::new(),
        elapsed_ms: 0,
        trace_id: 0,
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
}
