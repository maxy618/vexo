use std::time::Duration;

use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use vexo_core::agent::InProcessAgent;
use vexo_core::config::Config;
use vexo_core::updater;
use vexo_protocol::{
    AgentEvent, AgentTransport, ConfirmDecision, ConfirmMode, RunHandle, RunRequest, SummaryCard,
    UpdateInfo,
};

use crate::inline::{InlineTerminal, restore_terminal};
use crate::theme::Theme;
use crate::ui::{
    ApiKeyView, ConfirmView, InputView, StepStatus, StepView, UpdatePromptView, UpdateView,
    WorkingView, error_summary_lines, render_api_key, render_confirm, render_input, render_update,
    render_working, summary_lines, wrap_with_cursor,
};

pub struct TuiOptions {
    pub initial_prompt: Option<String>,
    pub model_override: Option<String>,
    pub confirm_mode_override: Option<ConfirmMode>,
    pub update_info: Option<UpdateInfo>,
}

pub async fn run_inline_tui(mut config: Config, options: TuiOptions) -> Result<()> {
    let theme = Theme::dark();

    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        prev_hook(info);
    }));

    let mut term = InlineTerminal::enter()?;
    let mut input = InputView {
        text: options.initial_prompt.clone().unwrap_or_default(),
        cursor: options
            .initial_prompt
            .as_ref()
            .map(|s| s.chars().count())
            .unwrap_or(0),
    };
    let mut api_key_view: Option<ApiKeyView> = None;
    let update_view = options.update_info.map(|info| UpdateView {
        info,
        installing: false,
        result: None,
        tick: 0,
    });

    if let Some(mut uv) = update_view {
        run_update_prompt(&mut term, &mut uv, theme).await?;
    }

    let mut pending_prompt: Option<String> = if input.text.trim().is_empty() {
        None
    } else {
        Some(std::mem::take(&mut input.text))
    };
    input.cursor = 0;

    while !config.has_required_credentials() {
        let view = api_key_view.get_or_insert_with(|| ApiKeyView {
            input: String::new(),
            cursor: 0,
            error: None,
        });
        let term_w = InlineTerminal::terminal_size().0 as usize;
        let cursor_pos = (2 + view.cursor.min(term_w.saturating_sub(2)) as u16, 1);
        let snapshot = view.clone();
        term.draw(3, Some(cursor_pos), |buf| {
            render_api_key(buf.area, buf, &snapshot, theme);
        })?;

        let key = read_key()?;
        let v = api_key_view.as_mut().unwrap();
        match key.code {
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                term.commit_and_collapse(&[])?;
                return Ok(());
            }
            KeyCode::Esc => {
                if v.input.is_empty() {
                    term.commit_and_collapse(&[])?;
                    return Ok(());
                }
                v.input.clear();
                v.cursor = 0;
                v.error = None;
            }
            KeyCode::Enter => {
                let entered = v.input.trim().to_string();
                if entered.is_empty() {
                    v.error = Some("API key cannot be empty".to_string());
                } else {
                    config.api_key = Some(entered);
                    config.save()?;
                    api_key_view = None;
                }
            }
            KeyCode::Backspace => {
                if v.cursor > 0 {
                    v.cursor -= 1;
                    remove_char_at(&mut v.input, v.cursor);
                    v.error = None;
                }
            }
            KeyCode::Delete => {
                if v.cursor < v.input.chars().count() {
                    remove_char_at(&mut v.input, v.cursor);
                    v.error = None;
                }
            }
            KeyCode::Left => v.cursor = v.cursor.saturating_sub(1),
            KeyCode::Right => {
                if v.cursor < v.input.chars().count() {
                    v.cursor += 1;
                }
            }
            KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                insert_char_at(&mut v.input, v.cursor, ch);
                v.cursor += 1;
                v.error = None;
            }
            _ => {}
        }
    }

    let prompt_text = if let Some(p) = pending_prompt.take() {
        p
    } else {
        loop {
            let term_w = InlineTerminal::terminal_size().0;
            let inner_w = (term_w as usize).saturating_sub(4).max(8);
            let wrapped = wrap_with_cursor(&input.text, input.cursor, inner_w);
            let desired_h = (wrapped.lines.len() as u16 + 1).clamp(2, 5);
            let cursor_pos = (4 + wrapped.cursor_col as u16, wrapped.cursor_row as u16);
            let snap = input.clone();
            term.draw(desired_h, Some(cursor_pos), |buf| {
                render_input(buf.area, buf, &snap, theme);
            })?;

            match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press => match key.code {
                    KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        if !input.text.is_empty() {
                            input.text.clear();
                            input.cursor = 0;
                        } else {
                            term.commit_and_collapse(&[])?;
                            return Ok(());
                        }
                    }
                    KeyCode::Esc => {
                        if !input.text.is_empty() {
                            input.text.clear();
                            input.cursor = 0;
                        } else {
                            term.commit_and_collapse(&[])?;
                            return Ok(());
                        }
                    }
                    KeyCode::Enter => {
                        let trimmed = input.text.trim().to_string();
                        if !trimmed.is_empty() {
                            break trimmed;
                        }
                    }
                    KeyCode::Backspace => {
                        if input.cursor > 0 {
                            input.cursor -= 1;
                            remove_char_at(&mut input.text, input.cursor);
                        }
                    }
                    KeyCode::Delete => {
                        if input.cursor < input.text.chars().count() {
                            remove_char_at(&mut input.text, input.cursor);
                        }
                    }
                    KeyCode::Left => input.cursor = input.cursor.saturating_sub(1),
                    KeyCode::Right => {
                        if input.cursor < input.text.chars().count() {
                            input.cursor += 1;
                        }
                    }
                    KeyCode::Home => input.cursor = 0,
                    KeyCode::End => input.cursor = input.text.chars().count(),
                    KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                        insert_char_at(&mut input.text, input.cursor, ch);
                        input.cursor += 1;
                    }
                    _ => {}
                },
                Event::Paste(text) => {
                    for ch in text.chars() {
                        if ch != '\r' {
                            insert_char_at(&mut input.text, input.cursor, ch);
                            input.cursor += 1;
                        }
                    }
                }
                _ => {}
            }
        }
    };

    let agent = InProcessAgent::new(config);
    let handle = agent.start_run(RunRequest {
        prompt: prompt_text.clone(),
        model_override: options.model_override,
        confirm_mode_override: options.confirm_mode_override,
    });

    let outcome = drive_working_phase(&mut term, handle, prompt_text, theme).await;
    let width = InlineTerminal::terminal_size().0;

    match outcome {
        WorkingOutcome::Completed(card) => {
            let lines = summary_lines(&card, width);
            term.commit_and_collapse(&lines)?;
        }
        WorkingOutcome::Cancelled => {
            let lines = error_summary_lines("Cancelled.", width);
            term.commit_and_collapse(&lines)?;
        }
        WorkingOutcome::Error(msg) => {
            let lines = error_summary_lines(&msg, width);
            term.commit_and_collapse(&lines)?;
        }
    }

    Ok(())
}

async fn run_update_prompt(
    term: &mut InlineTerminal,
    uv: &mut UpdateView,
    theme: Theme,
) -> Result<()> {
    loop {
        let h = if uv.installing || uv.result.is_some() {
            3
        } else {
            2
        };
        let snapshot = uv.clone();
        term.draw(h, None, |buf| {
            render_update(buf.area, buf, &UpdatePromptView { update: snapshot }, theme);
        })?;

        if uv.result.is_some() {
            if poll_key(Duration::from_millis(80))?.is_some() {
                return Ok(());
            }
            continue;
        }

        if uv.installing {
            uv.tick = uv.tick.wrapping_add(1);
            continue;
        }

        if event::poll(Duration::from_millis(50))?
            && let Event::Key(key) = event::read()?
        {
            if key.kind != KeyEventKind::Press {
                continue;
            }
            match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') => {
                    uv.installing = true;
                    let info = uv.info.clone();
                    let snap = uv.clone();
                    term.draw(3, None, |buf| {
                        render_update(buf.area, buf, &UpdatePromptView { update: snap }, theme);
                    })?;

                    let mut fut = Box::pin(updater::install_update(&info));
                    let result = loop {
                        tokio::select! {
                            res = &mut fut => break res.map_err(|e| e.to_string()),
                            _ = tokio::time::sleep(Duration::from_millis(90)) => {
                                uv.tick = uv.tick.wrapping_add(1);
                                let snap = uv.clone();
                                term.draw(3, None, |buf| {
                                    render_update(
                                        buf.area,
                                        buf,
                                        &UpdatePromptView { update: snap },
                                        theme,
                                    );
                                })?;
                            }
                        }
                    };
                    uv.installing = false;
                    uv.result = Some(result);
                }
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                    let _ = updater::skip_this_session();
                    return Ok(());
                }
                _ => {}
            }
        }
    }
}

enum WorkingOutcome {
    Completed(SummaryCard),
    Cancelled,
    Error(String),
}

async fn drive_working_phase(
    term: &mut InlineTerminal,
    mut handle: RunHandle,
    prompt: String,
    theme: Theme,
) -> WorkingOutcome {
    let mut view = WorkingView::new(prompt);
    let mut pending_confirm: Option<(usize, ConfirmView)> = None;

    draw_working(term, &view, theme);

    loop {
        let mut progressed = false;
        while let Ok(ev) = handle.events.try_recv() {
            progressed = true;
            match ev {
                AgentEvent::ThinkingDelta(chunk) => {
                    view.thinking_active = true;
                    view.thinking.push_str(&chunk);
                }
                AgentEvent::ThinkingDone => {
                    view.thinking_active = false;
                }
                AgentEvent::TodoUpdated(items) => {
                    view.todos = items;
                }
                AgentEvent::TextDelta(chunk) => {
                    view.thinking_active = false;
                    if !chunk.trim().is_empty() {
                        view.thinking.push_str(&chunk);
                    }
                }
                AgentEvent::StepStarted {
                    id,
                    tool,
                    intent,
                    command,
                } => {
                    if let Some(existing) = view.steps.iter_mut().find(|s| s.id == id) {
                        existing.tool = tool;
                        existing.intent = intent;
                        existing.command = command;
                        existing.status = StepStatus::Running;
                    } else {
                        view.steps.push(StepView {
                            id,
                            tool,
                            intent,
                            command,
                            status: StepStatus::Running,
                        });
                    }
                }
                AgentEvent::StepFinished {
                    id,
                    tool,
                    intent,
                    ok,
                    preview,
                } => {
                    if let Some(existing) = view.steps.iter_mut().find(|s| s.id == id) {
                        existing.tool = tool;
                        existing.intent = intent;
                        existing.status = StepStatus::Done { ok, preview };
                    } else {
                        view.steps.push(StepView {
                            id,
                            tool,
                            intent,
                            command: None,
                            status: StepStatus::Done { ok, preview },
                        });
                    }
                }
                AgentEvent::ConfirmRequired {
                    id,
                    intent,
                    command,
                    risk,
                    diff_preview,
                } => {
                    pending_confirm = Some((
                        id,
                        ConfirmView {
                            intent,
                            command,
                            diff_preview,
                            show_command: false,
                            risk,
                        },
                    ));
                }
                AgentEvent::Completed(card) => return WorkingOutcome::Completed(card),
                AgentEvent::Error(msg) => return WorkingOutcome::Error(msg),
            }
        }

        if progressed {
            draw_working(term, &view, theme);
        } else {
            view.tick = view.tick.wrapping_add(1);
            draw_working(term, &view, theme);
        }

        if let Some((step_id, confirm)) = pending_confirm.as_mut() {
            draw_confirm(term, confirm, theme);
            match poll_key(Duration::from_millis(250)) {
                Ok(Some(k)) => match k.code {
                    KeyCode::Char('y') | KeyCode::Char('Y') => {
                        let id = *step_id;
                        pending_confirm = None;
                        let _ = handle.confirm_tx.send((id, ConfirmDecision::Allow));
                    }
                    KeyCode::Char('s') | KeyCode::Char('S') => {
                        confirm.show_command = !confirm.show_command;
                    }
                    KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                        let id = *step_id;
                        pending_confirm = None;
                        let _ = handle.confirm_tx.send((id, ConfirmDecision::Deny));
                    }
                    KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                        handle.cancel.cancel();
                        return WorkingOutcome::Cancelled;
                    }
                    _ => {}
                },
                Ok(None) => {}
                Err(_) => return WorkingOutcome::Error("terminal input error".to_string()),
            }
            continue;
        }

        match poll_key(Duration::from_millis(90)) {
            Ok(Some(k)) => match k.code {
                KeyCode::Esc => {
                    handle.cancel.cancel();
                    let _ = handle.confirm_tx.send((0, ConfirmDecision::Deny));
                    return WorkingOutcome::Cancelled;
                }
                KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                    handle.cancel.cancel();
                    let _ = handle.confirm_tx.send((0, ConfirmDecision::Deny));
                    return WorkingOutcome::Cancelled;
                }
                KeyCode::Char('o') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                    view.show_details = !view.show_details;
                }
                _ => {}
            },
            Ok(None) => {}
            Err(_) => return WorkingOutcome::Error("terminal input error".to_string()),
        }
    }
}

fn draw_working(term: &mut InlineTerminal, view: &WorkingView, theme: Theme) {
    let (_, term_rows) = InlineTerminal::terminal_size();
    let max_h = term_rows.saturating_sub(2).clamp(4, 8);
    let steps_rows = view.steps.len().min(3) as u16;
    let thought_rows = if view.thinking.trim().is_empty() {
        0
    } else {
        1
    };
    let todo_rows = if view.todos.is_empty() {
        0
    } else if view.show_details {
        1 + view.todos.len().min(4) as u16
    } else {
        1
    };
    let desired = (2 + thought_rows + todo_rows + steps_rows).clamp(3, max_h);
    let v = view.clone();
    let _ = term.draw(desired, None, |buf| {
        render_working(buf.area, buf, &v, theme);
    });
}

fn draw_confirm(term: &mut InlineTerminal, confirm: &ConfirmView, theme: Theme) {
    let h = if confirm.show_command { 7 } else { 5 };
    let c = confirm.clone();
    let _ = term.draw(h, None, |buf| {
        render_confirm(buf.area, buf, &c, theme);
    });
}

fn poll_key(timeout: Duration) -> std::io::Result<Option<KeyEvent>> {
    if event::poll(timeout)?
        && let Event::Key(k) = event::read()?
        && k.kind == KeyEventKind::Press
    {
        return Ok(Some(k));
    }
    Ok(None)
}

fn read_key() -> Result<KeyEvent> {
    loop {
        if let Event::Key(k) = event::read()?
            && k.kind == KeyEventKind::Press
        {
            return Ok(k);
        }
    }
}

fn insert_char_at(text: &mut String, char_idx: usize, ch: char) {
    let byte_idx = char_to_byte_idx(text, char_idx);
    text.insert(byte_idx, ch);
}

fn remove_char_at(text: &mut String, char_idx: usize) {
    if char_idx < text.chars().count() {
        let byte_idx = char_to_byte_idx(text, char_idx);
        text.remove(byte_idx);
    }
}

fn char_to_byte_idx(text: &str, char_idx: usize) -> usize {
    text.char_indices()
        .nth(char_idx)
        .map(|(i, _)| i)
        .unwrap_or(text.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_and_remove_handles_multibyte_utf8() {
        let mut s = String::from("Привет мир");
        insert_char_at(&mut s, 6, '!');
        assert_eq!(s, "Привет! мир");
        remove_char_at(&mut s, 6);
        assert_eq!(s, "Привет мир");
        remove_char_at(&mut s, 0);
        assert_eq!(s, "ривет мир");
        remove_char_at(&mut s, 0);
        assert_eq!(s, "ивет мир");
    }

    #[test]
    fn remove_char_at_ignores_out_of_bounds() {
        let mut s = String::from("abc");
        remove_char_at(&mut s, 10);
        assert_eq!(s, "abc");
    }
}
