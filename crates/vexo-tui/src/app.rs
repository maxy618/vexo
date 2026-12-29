use std::time::{Duration, Instant};

use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use vexo_core::agent::InProcessAgent;
use vexo_core::config::Config;
use vexo_core::updater;
use vexo_fx::{FxPalette, MascotMood, MascotTier, VexEngine, tier_for_width};
use vexo_protocol::{
    AgentEvent, AgentTransport, ConfirmDecision, ConfirmMode, RunHandle, RunRequest, SummaryCard,
    UpdateInfo,
};

use crate::inline::{InlineTerminal, restore_terminal};
use crate::text::short_model_name;
use crate::theme::Theme;
use crate::ui::{
    ApiKeyView, ConfirmView, InputView, StepStatus, StepView, UpdatePromptView, UpdateView,
    WorkingView, compute_input_layout, error_summary_lines, render_api_key, render_confirm,
    render_input, render_update, render_working, summary_lines,
};

const TICK_MS: u64 = 33;

pub struct TuiOptions {
    pub initial_prompt: Option<String>,
    pub model_override: Option<String>,
    pub confirm_mode_override: Option<ConfirmMode>,
    pub update_info: Option<UpdateInfo>,
}

pub async fn run_inline_tui(mut config: Config, options: TuiOptions) -> Result<()> {
    let theme = Theme::dark();
    let pal = theme.fx_palette();
    let model_label = short_model_name(options.model_override.as_deref().unwrap_or(&config.model));

    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        prev_hook(info);
    }));

    let mut term = InlineTerminal::enter()?;
    let mut vex = VexEngine::new();
    let mut input = InputView {
        text: options.initial_prompt.clone().unwrap_or_default(),
        cursor: options
            .initial_prompt
            .as_ref()
            .map(|s| s.chars().count())
            .unwrap_or(0),
        model_label,
        tick: 0,
        time: 0.0,
        keystroke_glow: 0.0,
    };
    let mut api_key_view: Option<ApiKeyView> = None;
    let update_view = options.update_info.map(|info| UpdateView {
        info,
        installing: false,
        result: None,
        tick: 0,
        time: 0.0,
    });

    if let Some(mut uv) = update_view {
        run_update_prompt(&mut term, &mut uv, &mut vex, pal, theme).await?;
    }

    let mut pending_prompt: Option<String> = if input.text.trim().is_empty() {
        None
    } else {
        Some(std::mem::take(&mut input.text))
    };
    input.cursor = 0;

    let mut last_frame = Instant::now();
    while !config.has_required_credentials() {
        let dt = last_frame.elapsed().as_secs_f32().clamp(0.001, 0.05);
        last_frame = Instant::now();

        let view = api_key_view.get_or_insert_with(|| ApiKeyView {
            input: String::new(),
            cursor: 0,
            error: None,
            tick: 0,
            time: vex.time,
            keystroke_glow: 0.0,
        });
        let ratio = if view.input.is_empty() {
            0.0
        } else {
            view.cursor as f32 / view.input.chars().count() as f32
        };
        let mood = vex.compute_input_mood(ratio);
        vex.steer_mood(mood, pal);
        view.tick = (vex.time / 0.08) as u64;
        view.time = vex.time;
        view.keystroke_glow = vex.keystroke_glow();

        let (term_w, term_h) = InlineTerminal::terminal_size();
        let tier = tier_for_width(term_w);
        let min_h = match tier {
            MascotTier::Full => 12.min(term_h.saturating_sub(2).max(3)),
            MascotTier::Compact => 6.min(term_h.saturating_sub(2).max(3)),
            MascotTier::Hidden => 3,
        };
        let layout = compute_input_layout(term_w, term_h, "", 0);
        let h = layout
            .height
            .max(min_h)
            .min(term_h.saturating_sub(2).max(3));
        let prompt_w = layout.left_w;
        let cursor_x = 2 + view.cursor.min(prompt_w.saturating_sub(2) as usize) as u16;
        let cursor_pos = (cursor_x, 1);
        let snapshot = view.clone();
        term.draw(h, Some(cursor_pos), |buf| {
            render_api_key(buf.area, buf, &snapshot, &mut vex, theme);
        })?;

        if let Some(key) = poll_key(Duration::from_millis(TICK_MS))? {
            vex.step(dt, pal);
            let mut saved = false;
            let next_ratio = {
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
                            saved = true;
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
                if v.input.is_empty() {
                    0.0
                } else {
                    v.cursor as f32 / v.input.chars().count() as f32
                }
            };
            if saved {
                api_key_view = None;
            } else if !matches!(key.code, KeyCode::Left | KeyCode::Right) {
                vex.on_keystroke(next_ratio);
            }
        } else {
            vex.step(dt, pal);
        }
    }

    let prompt_text = if let Some(p) = pending_prompt.take() {
        p
    } else {
        loop {
            let dt = last_frame.elapsed().as_secs_f32().clamp(0.001, 0.05);
            last_frame = Instant::now();
            vex.step(dt, pal);

            let (term_w, term_h) = InlineTerminal::terminal_size();
            let layout = compute_input_layout(term_w, term_h, &input.text, input.cursor);
            let ratio = if input.text.is_empty() {
                0.0
            } else {
                input.cursor as f32 / input.text.chars().count() as f32
            };
            let mood = vex.compute_input_mood(ratio);
            vex.steer_mood(mood, pal);
            input.tick = (vex.time / 0.075) as u64;
            input.time = vex.time;
            input.keystroke_glow = vex.keystroke_glow();
            let cursor_pos = (layout.cursor_x, layout.cursor_y);
            let snap = input.clone();
            term.draw(layout.height, Some(cursor_pos), |buf| {
                render_input(buf.area, buf, &snap, &mut vex, theme);
            })?;

            match poll_event(Duration::from_millis(TICK_MS))? {
                Some(Event::Key(key)) if key.kind == KeyEventKind::Press => {
                    match key.code {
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
                    }
                    if !matches!(key.code, KeyCode::Left | KeyCode::Right) {
                        let ratio = if input.text.is_empty() {
                            0.0
                        } else {
                            input.cursor as f32 / input.text.chars().count() as f32
                        };
                        vex.on_keystroke(ratio);
                    }
                }
                Some(Event::Paste(text)) => {
                    for ch in text.chars() {
                        if ch != '\r' {
                            insert_char_at(&mut input.text, input.cursor, ch);
                            input.cursor += 1;
                        }
                    }
                    let ratio = if input.text.is_empty() {
                        0.0
                    } else {
                        input.cursor as f32 / input.text.chars().count() as f32
                    };
                    vex.on_keystroke(ratio);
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

    let outcome = drive_working_phase(&mut term, handle, prompt_text, &mut vex, pal, theme).await;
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
    vex: &mut VexEngine,
    pal: FxPalette,
    theme: Theme,
) -> Result<()> {
    let mut last_frame = Instant::now();
    loop {
        let dt = last_frame.elapsed().as_secs_f32().clamp(0.001, 0.05);
        last_frame = Instant::now();
        vex.step(dt, pal);

        let mood = match &uv.result {
            Some(Ok(_)) => MascotMood::Celebrate,
            Some(Err(_)) => MascotMood::Error,
            None if uv.installing => MascotMood::Updating,
            None => MascotMood::Idle,
        };
        vex.steer_mood(mood, pal);

        let (term_w, term_h) = InlineTerminal::terminal_size();
        let tier = tier_for_width(term_w);
        let base_h = if uv.installing || uv.result.is_some() {
            3
        } else {
            2
        };
        let min_h = match tier {
            MascotTier::Full => 12.min(term_h.saturating_sub(2).max(3)),
            MascotTier::Compact => 6.min(term_h.saturating_sub(2).max(3)),
            MascotTier::Hidden => base_h,
        };
        let h = base_h.max(min_h).min(term_h.saturating_sub(2).max(2));
        uv.tick = (vex.time / 0.08) as u64;
        uv.time = vex.time;
        let snapshot = uv.clone();
        term.draw(h, None, |buf| {
            render_update(
                buf.area,
                buf,
                &UpdatePromptView { update: snapshot },
                vex,
                theme,
            );
        })?;

        if uv.result.is_some() {
            if poll_key(Duration::from_millis(80))?.is_some() {
                return Ok(());
            }
            continue;
        }

        if uv.installing {
            continue;
        }

        if let Some(key) = poll_key(Duration::from_millis(TICK_MS))? {
            match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') => {
                    uv.installing = true;
                    vex.set_mood(MascotMood::Updating, pal);
                    uv.tick = (vex.time / 0.08) as u64;
                    uv.time = vex.time;
                    let snap = uv.clone();
                    term.draw(h, None, |buf| {
                        render_update(
                            buf.area,
                            buf,
                            &UpdatePromptView { update: snap },
                            vex,
                            theme,
                        );
                    })?;

                    let mut fut = Box::pin(updater::install_update(&uv.info));
                    let result = loop {
                        tokio::select! {
                            res = &mut fut => break res.map_err(|e| e.to_string()),
                            _ = tokio::time::sleep(Duration::from_millis(TICK_MS)) => {
                                let dt = last_frame.elapsed().as_secs_f32().clamp(0.001, 0.05);
                                last_frame = Instant::now();
                                vex.step(dt, pal);
                                uv.tick = (vex.time / 0.08) as u64;
                                uv.time = vex.time;
                                let snap = uv.clone();
                                term.draw(h, None, |buf| {
                                    render_update(
                                        buf.area,
                                        buf,
                                        &UpdatePromptView { update: snap },
                                        vex,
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
    vex: &mut VexEngine,
    pal: FxPalette,
    theme: Theme,
) -> WorkingOutcome {
    let started = Instant::now();
    let mut last_frame = Instant::now();
    let mut view = WorkingView::new(prompt);
    let mut pending_confirm: Option<(usize, ConfirmView)> = None;

    vex.set_mood(MascotMood::Thinking, pal);
    view.time = vex.time;
    view.mascot_mood = vex.mood;
    draw_working(term, &view, vex, theme);

    loop {
        let dt = last_frame.elapsed().as_secs_f32().clamp(0.001, 0.05);
        last_frame = Instant::now();
        let now = Instant::now();
        view.elapsed_ms = started.elapsed().as_millis() as u64;
        for step in &mut view.steps {
            if let Some(done_at) = step.completed_at {
                step.completed_age_ms =
                    Some(now.saturating_duration_since(done_at).as_millis() as u64);
            }
        }

        while let Ok(ev) = handle.events.try_recv() {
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
                    vex.notify_todo();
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
                        existing.completed_age_ms = None;
                        existing.completed_at = None;
                    } else {
                        view.steps.push(StepView {
                            id,
                            tool,
                            intent,
                            command,
                            status: StepStatus::Running,
                            completed_age_ms: None,
                            completed_at: None,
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
                        existing.completed_age_ms = Some(0);
                        existing.completed_at = Some(Instant::now());
                    } else {
                        view.steps.push(StepView {
                            id,
                            tool,
                            intent,
                            command: None,
                            status: StepStatus::Done { ok, preview },
                            completed_age_ms: Some(0),
                            completed_at: Some(Instant::now()),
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
                    vex.set_mood(MascotMood::Confirm, pal);
                    pending_confirm = Some((
                        id,
                        ConfirmView {
                            intent,
                            command,
                            diff_preview,
                            show_command: false,
                            risk,
                            tick: (vex.time / 0.08) as u64,
                            time: vex.time,
                        },
                    ));
                }
                AgentEvent::Completed(card) => {
                    vex.set_mood(MascotMood::Celebrate, pal);
                    animate_ending(term, &mut view, vex, pal, theme, MascotMood::Celebrate, 18)
                        .await;
                    return WorkingOutcome::Completed(card);
                }
                AgentEvent::Error(msg) => {
                    vex.set_mood(MascotMood::Error, pal);
                    animate_ending(term, &mut view, vex, pal, theme, MascotMood::Error, 11).await;
                    return WorkingOutcome::Error(msg);
                }
            }
        }

        if pending_confirm.is_none() {
            let running_tool = view
                .steps
                .iter()
                .rev()
                .find(|s| matches!(s.status, StepStatus::Running))
                .map(|s| s.tool);
            let next_mood = vex.compute_working_mood(running_tool);
            vex.steer_mood(next_mood, pal);
        }
        vex.step(dt, pal);
        view.tick = (vex.time / 0.08) as u64;
        view.time = vex.time;
        view.mascot_mood = vex.mood;
        draw_working(term, &view, vex, theme);

        if let Some((step_id, confirm)) = pending_confirm.as_mut() {
            confirm.tick = (vex.time / 0.08) as u64;
            confirm.time = vex.time;
            draw_confirm(term, confirm, vex, theme);
            match poll_key(Duration::from_millis(TICK_MS)) {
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

        match poll_key(Duration::from_millis(TICK_MS)) {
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

async fn animate_ending(
    term: &mut InlineTerminal,
    view: &mut WorkingView,
    vex: &mut VexEngine,
    pal: FxPalette,
    theme: Theme,
    mood: MascotMood,
    frames: usize,
) {
    let started = Instant::now();
    let base_ms = view.elapsed_ms;
    let mut last_step = Instant::now();
    for _ in 0..frames {
        tokio::time::sleep(Duration::from_millis(TICK_MS)).await;
        let dt = last_step.elapsed().as_secs_f32().clamp(0.001, 0.05);
        last_step = Instant::now();
        vex.steer_mood(mood, pal);
        vex.step(dt, pal);
        view.tick = (vex.time / 0.08) as u64;
        view.time = vex.time;
        view.elapsed_ms = base_ms.saturating_add(started.elapsed().as_millis() as u64);
        view.mascot_mood = mood;
        draw_working(term, view, vex, theme);
    }
}

fn draw_working(term: &mut InlineTerminal, view: &WorkingView, vex: &mut VexEngine, theme: Theme) {
    let (term_w, term_rows) = InlineTerminal::terminal_size();
    let tier = tier_for_width(term_w);
    let max_hard = term_rows.saturating_sub(2).clamp(4, 14);
    let min_h = match tier {
        MascotTier::Full => 12.min(max_hard),
        MascotTier::Compact => 6.min(max_hard),
        MascotTier::Hidden => 3.min(max_hard),
    };
    let steps_rows = view.steps.len().min(3) as u16;
    let thought_rows = u16::from(!view.thinking.trim().is_empty());
    let todo_rows = if view.todos.is_empty() {
        0
    } else if view.show_details {
        1 + view.todos.len().min(5) as u16
    } else if tier == MascotTier::Full && max_hard >= 9 {
        3
    } else {
        1
    };
    let desired = (2 + thought_rows + todo_rows + steps_rows).clamp(min_h, max_hard);
    let v = view.clone();
    let _ = term.draw(desired, None, |buf| {
        render_working(buf.area, buf, &v, vex, theme);
    });
}

fn draw_confirm(
    term: &mut InlineTerminal,
    confirm: &ConfirmView,
    vex: &mut VexEngine,
    theme: Theme,
) {
    let (term_w, term_rows) = InlineTerminal::terminal_size();
    let tier = tier_for_width(term_w);
    let min_h = match tier {
        MascotTier::Full => 12,
        MascotTier::Compact => 6,
        MascotTier::Hidden => 3,
    };
    let base_h = if confirm.show_command {
        if confirm.diff_preview.is_some() { 6 } else { 5 }
    } else {
        4
    };
    let h = base_h.max(min_h).min(term_rows.saturating_sub(2).max(3));
    let c = confirm.clone();
    let _ = term.draw(h, None, |buf| {
        render_confirm(buf.area, buf, &c, vex, theme);
    });
}

fn poll_event(timeout: Duration) -> std::io::Result<Option<Event>> {
    if event::poll(timeout)? {
        Ok(Some(event::read()?))
    } else {
        Ok(None)
    }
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
