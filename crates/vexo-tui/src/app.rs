use std::time::{Duration, Instant};

use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use vexo_core::agent::InProcessAgent;
use vexo_core::config::Config;
use vexo_core::skills::SkillRegistry;
use vexo_core::updater;
use vexo_fx::{ConfirmBias, FxPalette, MascotMood, MascotTier, VexEngine, tier_for_size};
use vexo_protocol::{
    AgentEvent, AgentTransport, ConfirmDecision, ConfirmMode, EffortLevel, RunHandle, RunRequest,
    SteeringMessage, SummaryCard, ToolBadge, UpdateInfo,
};

use crate::inline::{InlineTerminal, restore_terminal};
use crate::keys::{Action, matches_action};
use crate::settings::{SettingsState, settings_panel_height};
use crate::text::{clean_inline_markdown, short_model_name};
use crate::theme::{Theme, mascot_palette};
use crate::ui::{
    ApiKeyView, AtCandidate, AtPopupState, ConfirmChoice, ConfirmView, InputView, SessionSummary,
    StepStatus, StepView, TraceEntry, UpdatePromptView, UpdateView, WorkingView,
    api_key_cursor_pos, api_key_height, chat_max_scroll, compute_followup_input_layout,
    compute_input_layout_with_popup, compute_working_height, error_summary_lines,
    inspector_max_scroll, render_api_key, render_input, render_update, render_working,
    session_summary_lines, working_composer_cursor,
};

const TICK_MS: u64 = 40;
const SPINNER_DIV: f32 = 0.36;
const POPUP_WINDOW_INPUT: usize = 4;
const POPUP_WINDOW_WORKING: usize = 3;
const NOTICE_TTL: Duration = Duration::from_millis(2500);

pub struct TuiOptions {
    pub initial_prompt: Option<String>,
    pub model_override: Option<String>,
    pub confirm_mode_override: Option<ConfirmMode>,
    pub effort_override: Option<EffortLevel>,
    pub update_info: Option<UpdateInfo>,
}

fn build_at_candidates() -> (Vec<AtCandidate>, Vec<String>) {
    let reg = SkillRegistry::load_default();
    let mut items = Vec::new();
    let mut known = Vec::new();
    for sk in reg.list() {
        known.push(sk.name.clone());
        items.push(AtCandidate {
            mention: format!("@{}", sk.name),
            title: sk.title.clone(),
            kind: "skill",
        });
    }
    for (slug, title) in [
        ("screen", "Attach desktop screenshot and UI map"),
        ("window", "Attach active window screenshot and UI map"),
    ] {
        known.push(slug.to_string());
        items.push(AtCandidate {
            mention: format!("@{slug}"),
            title: title.to_string(),
            kind: "desktop",
        });
    }
    (items, known)
}

fn active_at_token(text: &str, cursor: usize) -> Option<(usize, String)> {
    let chars: Vec<char> = text.chars().collect();
    let c = cursor.min(chars.len());
    let mut start = c;
    while start > 0 {
        let ch = chars[start - 1];
        if ch == '@' {
            let prev_ok = start == 1 || !chars[start - 1 - 1].is_ascii_alphanumeric();
            if !prev_ok {
                return None;
            }
            let prefix: String = chars[start..c].iter().collect();
            if prefix
                .chars()
                .all(|x| x.is_ascii_alphanumeric() || x == '-' || x == '_')
            {
                return Some((start - 1, prefix.to_ascii_lowercase()));
            }
            return None;
        }
        if !(ch.is_ascii_alphanumeric() || ch == '-' || ch == '_') {
            return None;
        }
        start -= 1;
    }
    None
}

fn refresh_at_popup(
    text: &str,
    cursor: usize,
    all: &[AtCandidate],
    popup: &mut AtPopupState,
    visible_rows: usize,
) {
    let Some((_at_idx, prefix)) = active_at_token(text, cursor) else {
        popup.items.clear();
        popup.selected = 0;
        popup.scroll = 0;
        return;
    };
    let mut exact = Vec::new();
    let mut prefixed = Vec::new();
    let mut contains = Vec::new();
    for item in all {
        let slug = item.mention.trim_start_matches('@').to_ascii_lowercase();
        if slug == prefix {
            exact.push(item.clone());
        } else if slug.starts_with(&prefix) {
            prefixed.push(item.clone());
        } else if prefix.len() >= 2 && item.title.to_ascii_lowercase().contains(&prefix) {
            contains.push(item.clone());
        }
    }
    let mut items = Vec::new();
    items.extend(exact);
    items.extend(prefixed);
    items.extend(contains);

    if items.is_empty() {
        popup.items.clear();
        popup.selected = 0;
        popup.scroll = 0;
        return;
    }
    popup.items = items;
    popup.selected = popup.selected.min(popup.items.len() - 1);
    let vis = visible_rows.max(1);
    if popup.selected < popup.scroll {
        popup.scroll = popup.selected;
    } else if popup.selected >= popup.scroll + vis {
        popup.scroll = popup.selected + 1 - vis;
    }
    let max_scroll = popup.items.len().saturating_sub(vis);
    popup.scroll = popup.scroll.min(max_scroll);
}

fn move_popup_selection(popup: &mut AtPopupState, delta: isize, visible_rows: usize) {
    if popup.items.is_empty() {
        return;
    }
    let len = popup.items.len() as isize;
    let next = (popup.selected as isize + delta).clamp(0, len - 1) as usize;
    popup.selected = next;
    let vis = visible_rows.max(1);
    if popup.selected < popup.scroll {
        popup.scroll = popup.selected;
    } else if popup.selected >= popup.scroll + vis {
        popup.scroll = popup.selected + 1 - vis;
    }
    let max_scroll = popup.items.len().saturating_sub(vis);
    popup.scroll = popup.scroll.min(max_scroll);
}

fn accept_at_popup(text: &mut String, cursor: &mut usize, popup: &mut AtPopupState) -> bool {
    if popup.items.is_empty() {
        return false;
    }
    let Some((at_idx, _)) = active_at_token(text, *cursor) else {
        popup.items.clear();
        return false;
    };
    let chosen = popup.items[popup.selected].mention.clone();
    let chars: Vec<char> = text.chars().collect();
    let head: String = chars[..at_idx].iter().collect();
    let tail: String = chars[(*cursor).min(chars.len())..].iter().collect();
    let needs_space = !tail.starts_with(' ') && !tail.starts_with('\t');
    let inserted = if needs_space {
        format!("{chosen} ")
    } else {
        chosen
    };
    *cursor = at_idx + inserted.chars().count();
    *text = format!("{head}{inserted}{tail}");
    popup.items.clear();
    popup.selected = 0;
    popup.scroll = 0;
    true
}

fn agent_config_for_turn(config: &Config, options: &TuiOptions) -> Config {
    let mut c = config.clone();
    if let Some(ref m) = options.model_override {
        c.model = m.clone();
    }
    if let Some(mode) = options.confirm_mode_override {
        c.confirm_mode = mode;
    }
    if let Some(eff) = options.effort_override {
        c.effort = eff;
    }
    c
}

fn short_cwd_label() -> String {
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let raw = cwd.to_string_lossy().to_string();
    let home = dirs_home();
    let shortened = if let Some(ref h) = home {
        if raw == *h {
            "~".to_string()
        } else if let Some(rest) = raw.strip_prefix(&format!("{h}/")) {
            format!("~/{rest}")
        } else {
            raw
        }
    } else {
        raw
    };
    if shortened.chars().count() > 30 {
        let mut out: String = shortened.chars().take(27).collect();
        out.push_str("...");
        out
    } else {
        shortened
    }
}

fn dirs_home() -> Option<String> {
    std::env::var("HOME").ok().filter(|s| !s.is_empty())
}

fn short_provider_label(cfg: &Config) -> String {
    cfg.active_provider().name.to_string()
}

fn active_notice_text(notice: &Option<(String, Instant)>) -> Option<String> {
    notice.as_ref().and_then(|(msg, at)| {
        if at.elapsed() < NOTICE_TTL {
            Some(msg.clone())
        } else {
            None
        }
    })
}

pub async fn run_inline_tui(mut config: Config, mut options: TuiOptions) -> Result<()> {
    let mut theme = Theme::by_name(&config.theme);
    let mut pal = mascot_palette();
    let model_label = short_model_name(options.model_override.as_deref().unwrap_or(&config.model));
    let (all_candidates, known_mentions) = build_at_candidates();

    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        prev_hook(info);
    }));

    let mut term = InlineTerminal::enter()?;
    let mut vex = VexEngine::new();
    let mut notice: Option<(String, Instant)> = None;
    let mut input = InputView {
        text: options.initial_prompt.clone().unwrap_or_default(),
        cursor: options
            .initial_prompt
            .as_ref()
            .map(|s| s.chars().count())
            .unwrap_or(0),
        model_label: model_label.clone(),
        tick: 0,
        time: 0.0,
        keystroke_glow: 0.0,
        popup: AtPopupState::default(),
        known_mentions: known_mentions.clone(),
        is_followup: false,
        mode: options.confirm_mode_override.unwrap_or(config.confirm_mode),
        effort: options.effort_override.unwrap_or(config.effort),
        last_steps: Vec::new(),
        last_answer: Vec::new(),
        chat_history: Vec::new(),
        chat_cache: std::cell::RefCell::new(None),
        last_elapsed_ms: None,
        total_turns: 0,
        show_details: false,
        inspector_scroll: None,
        all_session_steps: Vec::new(),
        chat_scroll: None,
        status_notice: None,
        cwd_label: short_cwd_label(),
        provider_label: short_provider_label(&config),
    };
    refresh_at_popup(
        &input.text,
        input.cursor,
        &all_candidates,
        &mut input.popup,
        POPUP_WINDOW_INPUT,
    );
    let mut api_key_view: Option<ApiKeyView> = None;
    let update_view = options.update_info.clone().map(|info| UpdateView {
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
    input.popup = AtPopupState::default();

    let mut last_frame = Instant::now();
    while !config.has_required_credentials() {
        let dt = last_frame.elapsed().as_secs_f32().clamp(0.001, 0.05);
        last_frame = Instant::now();
        let provider_name = config.active_provider().name.to_string();

        let view = api_key_view.get_or_insert_with(|| ApiKeyView {
            input: String::new(),
            cursor: 0,
            error: None,
            tick: 0,
            time: vex.time,
            keystroke_glow: 0.0,
            provider_name: provider_name.clone(),
        });
        view.provider_name = provider_name.clone();
        let ratio = if view.input.is_empty() {
            0.0
        } else {
            view.cursor as f32 / view.input.chars().count() as f32
        };
        let mood = vex.compute_input_mood(ratio);
        vex.steer_mood(mood, pal);
        view.tick = (vex.time / SPINNER_DIV) as u64;
        view.time = vex.time;
        view.keystroke_glow = vex.keystroke_glow();

        let (term_w, term_h) = InlineTerminal::terminal_size();
        let h = api_key_height(term_w, term_h);
        let cursor_pos =
            api_key_cursor_pos(term_w, term_h, view.input.chars().count(), view.cursor);
        let snapshot = view.clone();
        term.draw(h, Some(cursor_pos), |buf| {
            render_api_key(buf.area, buf, &snapshot, &mut vex, theme);
        })?;

        let Some(ev) = poll_event_coalesced(&mut term, Duration::from_millis(TICK_MS))? else {
            vex.step(dt, pal);
            continue;
        };
        vex.step(dt, pal);
        let mut saved = false;
        match ev {
            Event::Key(key) if key.kind == KeyEventKind::Press => {
                if matches_action(&key, Action::OpenSettings) {
                    if let Some(new_cfg) =
                        run_settings_overlay(&mut term, &config, &mut vex).await?
                    {
                        let old = config.clone();
                        config = new_cfg;
                        if config.model != old.model {
                            options.model_override = None;
                        }
                        if config.effort != old.effort {
                            options.effort_override = None;
                        }
                        if config.confirm_mode != old.confirm_mode {
                            options.confirm_mode_override = None;
                        }
                        theme = Theme::by_name(&config.theme);
                        pal = mascot_palette();
                        if config.has_required_credentials() {
                            api_key_view = None;
                        }
                    }
                } else if matches_action(&key, Action::SmartCtrlC) {
                    term.commit_and_collapse(&[])?;
                    return Ok(());
                } else {
                    let code = key.code;
                    let next_ratio = {
                        let v = api_key_view.as_mut().unwrap();
                        match code {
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
                                    config.set_active_api_key(Some(entered));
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
                            KeyCode::Home => v.cursor = 0,
                            KeyCode::End => v.cursor = v.input.chars().count(),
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
                    } else if !matches!(code, KeyCode::Left | KeyCode::Right) {
                        vex.on_keystroke(next_ratio);
                    }
                }
            }
            Event::Paste(text) => {
                if let Some(v) = api_key_view.as_mut() {
                    for ch in text.chars() {
                        if !ch.is_control() {
                            insert_char_at(&mut v.input, v.cursor, ch);
                            v.cursor += 1;
                        }
                    }
                    v.error = None;
                }
            }
            _ => {}
        }
    }

    let mut session = SessionSummary::default();
    let mut history: Vec<(String, String)> = Vec::new();

    loop {
        let prompt_text = if let Some(p) = pending_prompt.take() {
            p
        } else {
            input.is_followup = session.has_turns();
            input.total_turns = session.turns.len();
            input.mode = options.confirm_mode_override.unwrap_or(config.confirm_mode);
            input.effort = options.effort_override.unwrap_or(config.effort);
            input.model_label =
                short_model_name(options.model_override.as_deref().unwrap_or(&config.model));
            loop {
                let dt = last_frame.elapsed().as_secs_f32().clamp(0.001, 0.05);
                last_frame = Instant::now();
                vex.step(dt, pal);
                input.status_notice = active_notice_text(&notice);

                let (term_w, term_h) = InlineTerminal::terminal_size();
                let popup_rows = input.popup.items.len().min(POPUP_WINDOW_INPUT) as u16;
                let layout = if input.is_followup {
                    compute_followup_input_layout(
                        term_w,
                        term_h,
                        &input.text,
                        input.cursor,
                        popup_rows,
                    )
                } else {
                    compute_input_layout_with_popup(
                        term_w,
                        term_h,
                        &input.text,
                        input.cursor,
                        popup_rows,
                    )
                };
                let ratio = if input.text.is_empty() {
                    0.0
                } else {
                    input.cursor as f32 / input.text.chars().count() as f32
                };
                let mood = vex.compute_input_mood(ratio);
                vex.steer_mood(mood, pal);
                input.tick = (vex.time / SPINNER_DIV) as u64;
                input.time = vex.time;
                input.keystroke_glow = vex.keystroke_glow();
                let cursor_pos = (layout.cursor_x, layout.cursor_y);
                let cur_theme = theme;
                term.draw(layout.height, Some(cursor_pos), |buf| {
                    render_input(buf.area, buf, &input, &mut vex, cur_theme);
                })?;

                let Some(ev) = poll_event_coalesced(&mut term, Duration::from_millis(TICK_MS))?
                else {
                    continue;
                };
                match ev {
                    Event::Key(key) if key.kind == KeyEventKind::Press => {
                        // Global conflict-free hotkeys (work in idle & follow-up).
                        if matches_action(&key, Action::OpenSettings) {
                            if let Some(new_cfg) =
                                run_settings_overlay(&mut term, &config, &mut vex).await?
                            {
                                let old = config.clone();
                                config = new_cfg;
                                let settings_changed = config != old;
                                if config.model != old.model {
                                    options.model_override = None;
                                }
                                if config.effort != old.effort {
                                    options.effort_override = None;
                                }
                                if config.confirm_mode != old.confirm_mode {
                                    options.confirm_mode_override = None;
                                }
                                theme = Theme::by_name(&config.theme);
                                pal = mascot_palette();
                                if settings_changed {
                                    notice = Some(("settings saved".to_string(), Instant::now()));
                                }
                                input.model_label = short_model_name(
                                    options.model_override.as_deref().unwrap_or(&config.model),
                                );
                                input.provider_label = short_provider_label(&config);
                                input.mode =
                                    options.confirm_mode_override.unwrap_or(config.confirm_mode);
                                input.effort = options.effort_override.unwrap_or(config.effort);
                                last_frame = Instant::now();
                            }
                            continue;
                        }
                        if matches_action(&key, Action::CycleEffort) {
                            let next = options.effort_override.unwrap_or(config.effort).next();
                            options.effort_override = None;
                            config.effort = next;
                            let _ = config.save();
                            input.effort = next;
                            notice =
                                Some((format!("effort · {}", next.short_label()), Instant::now()));
                            continue;
                        }
                        if matches_action(&key, Action::CycleMode) {
                            let next = options
                                .confirm_mode_override
                                .unwrap_or(config.confirm_mode)
                                .next();
                            options.confirm_mode_override = None;
                            config.confirm_mode = next;
                            let _ = config.save();
                            input.mode = next;
                            notice =
                                Some((format!("mode · {}", next.short_label()), Instant::now()));
                            continue;
                        }
                        if matches_action(&key, Action::ToggleInspector) && input.is_followup {
                            input.show_details = !input.show_details;
                            input.chat_scroll = None;
                            continue;
                        }

                        let mut edited = false;
                        let popup_open = !input.popup.items.is_empty();
                        match key.code {
                            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                                if !input.text.is_empty() {
                                    input.text.clear();
                                    input.cursor = 0;
                                    input.popup = AtPopupState::default();
                                } else {
                                    let width = InlineTerminal::terminal_size().0;
                                    let lines = if session.has_turns() {
                                        session_summary_lines(&session, width, theme)
                                    } else {
                                        Vec::new()
                                    };
                                    term.commit_and_collapse(&lines)?;
                                    return Ok(());
                                }
                            }
                            KeyCode::Esc => {
                                if popup_open {
                                    input.popup = AtPopupState::default();
                                } else if !input.text.is_empty() {
                                    input.text.clear();
                                    input.cursor = 0;
                                } else {
                                    let width = InlineTerminal::terminal_size().0;
                                    let lines = if session.has_turns() {
                                        session_summary_lines(&session, width, theme)
                                    } else {
                                        Vec::new()
                                    };
                                    term.commit_and_collapse(&lines)?;
                                    return Ok(());
                                }
                            }
                            KeyCode::Tab if popup_open => {
                                accept_at_popup(
                                    &mut input.text,
                                    &mut input.cursor,
                                    &mut input.popup,
                                );
                                edited = true;
                            }
                            KeyCode::BackTab if popup_open => {
                                move_popup_selection(&mut input.popup, -1, POPUP_WINDOW_INPUT);
                            }
                            KeyCode::Up if popup_open => {
                                move_popup_selection(&mut input.popup, -1, POPUP_WINDOW_INPUT);
                            }
                            KeyCode::Down if popup_open => {
                                move_popup_selection(&mut input.popup, 1, POPUP_WINDOW_INPUT);
                            }
                            KeyCode::PageUp if popup_open => {
                                move_popup_selection(&mut input.popup, -4, POPUP_WINDOW_INPUT);
                            }
                            KeyCode::PageDown if popup_open => {
                                move_popup_selection(&mut input.popup, 4, POPUP_WINDOW_INPUT);
                            }
                            KeyCode::Up if input.is_followup => {
                                let (tw, th) = InlineTerminal::terminal_size();
                                let max_s = chat_max_scroll(&input, tw, th);
                                let cur = input.chat_scroll.unwrap_or(max_s);
                                let next = cur.saturating_sub(1).min(max_s);
                                input.chat_scroll = if next >= max_s { None } else { Some(next) };
                            }
                            KeyCode::Down if input.is_followup => {
                                let (tw, th) = InlineTerminal::terminal_size();
                                let max_s = chat_max_scroll(&input, tw, th);
                                let cur = input.chat_scroll.unwrap_or(max_s);
                                let next = (cur + 1).min(max_s);
                                input.chat_scroll = if next >= max_s { None } else { Some(next) };
                            }
                            KeyCode::PageUp if input.is_followup => {
                                let (tw, th) = InlineTerminal::terminal_size();
                                let max_s = chat_max_scroll(&input, tw, th);
                                let cur = input.chat_scroll.unwrap_or(max_s);
                                let next = cur.saturating_sub(5).min(max_s);
                                input.chat_scroll = if next >= max_s { None } else { Some(next) };
                            }
                            KeyCode::PageDown if input.is_followup => {
                                let (tw, th) = InlineTerminal::terminal_size();
                                let max_s = chat_max_scroll(&input, tw, th);
                                let cur = input.chat_scroll.unwrap_or(max_s);
                                let next = (cur + 5).min(max_s);
                                input.chat_scroll = if next >= max_s { None } else { Some(next) };
                            }
                            KeyCode::Enter if popup_open => {
                                accept_at_popup(
                                    &mut input.text,
                                    &mut input.cursor,
                                    &mut input.popup,
                                );
                                edited = true;
                            }
                            KeyCode::Enter => {
                                let trimmed = input.text.trim().to_string();
                                if !trimmed.is_empty() {
                                    input.chat_scroll = None;
                                    input.show_details = false;
                                    break trimmed;
                                }
                            }
                            KeyCode::Backspace => {
                                if input.cursor > 0 {
                                    input.cursor -= 1;
                                    remove_char_at(&mut input.text, input.cursor);
                                    edited = true;
                                }
                            }
                            KeyCode::Delete => {
                                if input.cursor < input.text.chars().count() {
                                    remove_char_at(&mut input.text, input.cursor);
                                    edited = true;
                                }
                            }
                            KeyCode::Left => {
                                input.cursor = input.cursor.saturating_sub(1);
                                edited = true;
                            }
                            KeyCode::Right => {
                                if input.cursor < input.text.chars().count() {
                                    input.cursor += 1;
                                }
                                edited = true;
                            }
                            KeyCode::Home => input.cursor = 0,
                            KeyCode::End => input.cursor = input.text.chars().count(),
                            KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                                insert_char_at(&mut input.text, input.cursor, ch);
                                input.cursor += 1;
                                edited = true;
                            }
                            _ => {}
                        }
                        if edited {
                            refresh_at_popup(
                                &input.text,
                                input.cursor,
                                &all_candidates,
                                &mut input.popup,
                                POPUP_WINDOW_INPUT,
                            );
                        }
                        if !matches!(key.code, KeyCode::Left | KeyCode::Right) || edited {
                            let ratio = if input.text.is_empty() {
                                0.0
                            } else {
                                input.cursor as f32 / input.text.chars().count() as f32
                            };
                            vex.on_keystroke(ratio);
                        }
                    }
                    Event::Paste(text) => {
                        input.popup = AtPopupState::default();
                        for ch in text.chars() {
                            if ch == '\n' || !ch.is_control() {
                                insert_char_at(&mut input.text, input.cursor, ch);
                                input.cursor += 1;
                            }
                        }
                        refresh_at_popup(
                            &input.text,
                            input.cursor,
                            &all_candidates,
                            &mut input.popup,
                            POPUP_WINDOW_INPUT,
                        );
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

        input.text.clear();
        input.cursor = 0;
        input.popup = AtPopupState::default();

        let mut agent = InProcessAgent::new(agent_config_for_turn(&config, &options));
        let handle = agent.start_run(RunRequest {
            prompt: prompt_text.clone(),
            model_override: options.model_override.clone(),
            confirm_mode_override: options.confirm_mode_override,
            effort_override: options.effort_override,
            prior_turns: history.clone(),
        });

        let outcome = match Box::pin(drive_working_phase(
            &mut term,
            handle,
            prompt_text.clone(),
            &mut vex,
            &mut config,
            &mut agent,
            &mut options,
            &mut pal,
            &mut theme,
            &all_candidates,
            &known_mentions,
            &mut notice,
        ))
        .await
        {
            Ok(o) => o,
            Err(e) => return Err(e),
        };

        match outcome {
            WorkingOutcome::Completed {
                card,
                steps,
                answer_lines,
            } => {
                session.record_turn(
                    &card.summary,
                    card.steps_count,
                    &card.tool_counts,
                    &card.file_changes,
                    card.elapsed_ms,
                    card.ctx_saved_bytes,
                    card.trace_id,
                    card.undo_session_id,
                );
                history.push((prompt_text, format_turn_summary(&card)));
                if history.len() > 6 {
                    let excess = history.len() - 6;
                    history.drain(..excess);
                }
                // Keep session open inline: update scrollable chat workspace in place without dumping above.
                input.is_followup = true;
                input.total_turns = session.turns.len();
                if !input.last_steps.is_empty() || !input.last_answer.is_empty() {
                    input.chat_history.push(crate::ui::ChatTurn {
                        steps: std::mem::take(&mut input.last_steps),
                        answer: std::mem::take(&mut input.last_answer),
                    });
                    if input.chat_history.len() > 6 {
                        let excess = input.chat_history.len() - 6;
                        input.chat_history.drain(..excess);
                    }
                }
                input.last_steps = steps.clone();
                input.last_answer = answer_lines;
                input.last_elapsed_ms = Some(card.elapsed_ms);
                input.all_session_steps.extend(steps);
                if input.all_session_steps.len() > 60 {
                    let excess = input.all_session_steps.len() - 60;
                    input.all_session_steps.drain(..excess);
                }
                input.chat_scroll = None;
                input.show_details = false;
                input.inspector_scroll = None;
            }
            WorkingOutcome::Cancelled => {
                notice = Some(("cancelled".to_string(), Instant::now()));
            }
            WorkingOutcome::Error(msg) => {
                let width = InlineTerminal::terminal_size().0;
                let lines = error_summary_lines(&msg, width);
                term.commit_lines(&lines)?;
            }
        }

        vex.set_confirm_bias(ConfirmBias::Neutral, pal);
        vex.steer_mood(MascotMood::Idle, pal);
    }
}

async fn run_settings_overlay(
    term: &mut InlineTerminal,
    config: &Config,
    vex: &mut VexEngine,
) -> Result<Option<Config>> {
    let mut state = SettingsState::new(config.clone());
    let started = Instant::now();
    let mut last_frame = Instant::now();
    loop {
        let dt = last_frame.elapsed().as_secs_f32().clamp(0.001, 0.05);
        last_frame = Instant::now();
        state.tick = (started.elapsed().as_millis() / 40) as u64;
        state.time = vex.time;
        vex.step(dt, StateTheme::palette(&state.config));

        let (term_w, term_h) = InlineTerminal::terminal_size();
        let h = settings_panel_height(term_w, term_h);
        let snap_cfg = state.config.clone();
        let mut snap_state = SettingsState::new(snap_cfg);
        snap_state.sync_from(&state);
        let cursor_pos = snap_state.cursor_pos(rect_zero(term_w, h));
        term.draw(h, cursor_pos, |buf| {
            let area = rect_zero(buf.area.width, buf.area.height);
            snap_state.render_with_vex(area, buf, Some(vex));
        })?;

        if let Some(ev) = poll_event_coalesced(term, Duration::from_millis(TICK_MS))? {
            match ev {
                Event::Key(k) => {
                    if state.handle_key(k) {
                        return Ok(Some(state.config));
                    }
                }
                Event::Paste(t) => state.handle_paste(&t),
                _ => {}
            }
        }
    }
}

struct StateTheme;

impl StateTheme {
    fn palette(_cfg: &Config) -> FxPalette {
        mascot_palette()
    }
}

fn rect_zero(w: u16, h: u16) -> ratatui::layout::Rect {
    ratatui::layout::Rect::new(0, 0, w, h)
}

fn format_turn_summary(card: &SummaryCard) -> String {
    let mut parts = Vec::new();
    let summary = clean_inline_markdown(card.summary.trim());
    if !summary.is_empty() {
        parts.push(summary);
    }
    for d in card.details.iter().take(60) {
        let dt = clean_inline_markdown(d.trim());
        if !dt.is_empty() {
            parts.push(format!("- {dt}"));
        }
    }
    if let Some(next) = card.next_step.as_deref().map(str::trim)
        && !next.is_empty()
    {
        parts.push(format!("Next: {next}"));
    }
    let joined = parts.join("\n");
    if joined.chars().count() > 4000 {
        joined.chars().take(4000).collect()
    } else {
        joined
    }
}

fn answer_lines_from_card(card: &SummaryCard) -> Vec<String> {
    let mut out = Vec::new();
    let s = clean_inline_markdown(card.summary.trim());
    if !s.is_empty() {
        out.push(s);
    }
    for d in card.details.iter().take(200) {
        let clean = clean_inline_markdown(d.trim());
        if !clean.is_empty() {
            out.push(clean);
        }
    }
    out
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
        let tier = tier_for_size(term_w, term_h);
        let base_h = if uv.installing || uv.result.is_some() {
            4
        } else {
            3
        };
        let tier_h = match tier {
            MascotTier::Full => 14,
            MascotTier::Compact => 10,
            MascotTier::Mini => 8,
            MascotTier::Hidden => base_h,
        };
        let h = base_h.max(tier_h).min(term_h.saturating_sub(1).max(1));
        uv.tick = (vex.time / SPINNER_DIV) as u64;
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
            if poll_event_coalesced(term, Duration::from_millis(80))?.is_some() {
                return Ok(());
            }
            continue;
        }
        if uv.installing {
            continue;
        }

        if let Some(ev) = poll_event_coalesced(term, Duration::from_millis(TICK_MS))?
            && let Event::Key(key) = ev
            && key.kind == KeyEventKind::Press
        {
            match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') => {
                    uv.installing = true;
                    vex.set_mood(MascotMood::Updating, pal);
                    uv.tick = (vex.time / SPINNER_DIV) as u64;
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
                                uv.tick = (vex.time / SPINNER_DIV) as u64;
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
    Completed {
        card: SummaryCard,
        steps: Vec<StepView>,
        answer_lines: Vec<String>,
    },
    Cancelled,
    Error(String),
}

#[allow(clippy::too_many_arguments)]
async fn drive_working_phase(
    term: &mut InlineTerminal,
    mut handle: RunHandle,
    prompt: String,
    vex: &mut VexEngine,
    config: &mut Config,
    _agent: &mut InProcessAgent,
    options: &mut TuiOptions,
    pal: &mut FxPalette,
    theme: &mut Theme,
    all_candidates: &[AtCandidate],
    known_mentions: &[String],
    notice: &mut Option<(String, Instant)>,
) -> Result<WorkingOutcome> {
    let started = Instant::now();
    let mut last_frame = Instant::now();
    let mut view = WorkingView::new(prompt);
    view.known_mentions = known_mentions.to_vec();
    view.model_label = short_model_name(options.model_override.as_deref().unwrap_or(&config.model));
    view.mode = options.confirm_mode_override.unwrap_or(config.confirm_mode);
    view.effort = options.effort_override.unwrap_or(config.effort);
    let mut pending_confirm_id: Option<usize> = None;

    vex.set_mood(MascotMood::Thinking, *pal);
    view.time = vex.time;
    view.mascot_mood = vex.mood;
    draw_working(term, &view, vex, *theme);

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
                    view.push_thinking_chunk(&chunk);
                }
                AgentEvent::ThinkingDone => {
                    view.finish_thinking();
                }
                AgentEvent::TodoUpdated(items) => {
                    view.todos = items;
                    vex.notify_todo();
                }
                AgentEvent::TextDelta(_chunk) => {
                    view.finish_thinking();
                }
                AgentEvent::QueueUpdated(items) => {
                    if items.is_empty() {
                        view.status_flash = None;
                    }
                    view.queued = items;
                    if view.queued.len() > 16 {
                        let excess = view.queued.len() - 16;
                        view.queued.drain(..excess);
                    }
                }
                AgentEvent::BridgeProgress { step_id, summary } => {
                    view.bridge_notes.push((step_id, summary));
                    if view.bridge_notes.len() > 24 {
                        let excess = view.bridge_notes.len() - 24;
                        view.bridge_notes.drain(..excess);
                    }
                }
                AgentEvent::SkillLoading { name, .. } => {
                    vex.trigger_skill_loading(&name, *pal);
                    view.active_skill_banner = Some((name, false));
                }
                AgentEvent::SkillLoaded { name, .. } => {
                    vex.trigger_skill_loaded(&name, *pal);
                    if !view.loaded_skills.iter().any(|s| s == &name) {
                        view.loaded_skills.push(name.clone());
                    }
                    if vex.active_skill_caption(*pal).is_none() {
                        view.active_skill_banner = Some((name, true));
                    }
                }
                AgentEvent::ContractUpdated(criteria) => {
                    view.contract_criteria = criteria;
                }
                AgentEvent::StepStarted {
                    id,
                    tool,
                    intent,
                    command,
                } => {
                    view.finish_thinking();
                    view.status_flash = None;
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
                    if !view
                        .trace
                        .iter()
                        .any(|e| matches!(e, TraceEntry::Step(sid) if *sid == id))
                    {
                        view.trace.push(TraceEntry::Step(id));
                    }
                }
                AgentEvent::StepFinished {
                    id,
                    tool,
                    intent,
                    ok,
                    preview,
                } => {
                    view.status_flash = None;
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
                        if !view
                            .trace
                            .iter()
                            .any(|e| matches!(e, TraceEntry::Step(sid) if *sid == id))
                        {
                            view.trace.push(TraceEntry::Step(id));
                        }
                    }
                }
                AgentEvent::ConfirmRequired {
                    id,
                    intent,
                    command,
                    risk,
                    diff_preview,
                } => {
                    view.finish_thinking();
                    vex.set_mood(MascotMood::Confirm, *pal);
                    vex.set_confirm_bias(ConfirmBias::Approve, *pal);
                    pending_confirm_id = Some(id);
                    view.show_details = false;
                    view.inspector_scroll = None;
                    view.status_flash = None;
                    if !view.steps.iter().any(|s| s.id == id) {
                        view.steps.push(StepView {
                            id,
                            tool: ToolBadge::Bash,
                            intent: intent.clone(),
                            command: Some(command.clone()),
                            status: StepStatus::Running,
                            completed_age_ms: None,
                            completed_at: None,
                        });
                    }
                    if !view
                        .trace
                        .iter()
                        .any(|e| matches!(e, TraceEntry::Step(sid) if *sid == id))
                    {
                        view.trace.push(TraceEntry::Step(id));
                    }
                    let mut cf = ConfirmView::new(intent, command, risk, diff_preview);
                    cf.tick = (vex.time / SPINNER_DIV) as u64;
                    cf.time = vex.time;
                    view.pending_confirm = Some(cf);
                }
                AgentEvent::Completed(card) => {
                    view.finish_thinking();
                    vex.set_mood(MascotMood::Celebrate, *pal);
                    animate_ending(
                        term,
                        &mut view,
                        vex,
                        *pal,
                        *theme,
                        MascotMood::Celebrate,
                        16,
                    )
                    .await;
                    let steps = view.steps.clone();
                    let answer_lines = answer_lines_from_card(&card);
                    return Ok(WorkingOutcome::Completed {
                        card,
                        steps,
                        answer_lines,
                    });
                }
                AgentEvent::Error(msg) => {
                    view.finish_thinking();
                    vex.set_mood(MascotMood::Error, *pal);
                    animate_ending(term, &mut view, vex, *pal, *theme, MascotMood::Error, 10).await;
                    return Ok(WorkingOutcome::Error(msg));
                }
            }
        }

        view.status_notice = active_notice_text(notice);

        if view.pending_confirm.is_none() {
            let running_tool = view
                .steps
                .iter()
                .rev()
                .find(|s| matches!(s.status, StepStatus::Running))
                .map(|s| s.tool);
            let next_mood = vex.compute_working_mood(running_tool);
            vex.steer_mood(next_mood, *pal);
        }
        vex.step(dt, *pal);
        view.tick = (vex.time / SPINNER_DIV) as u64;
        view.time = vex.time;
        view.mascot_mood = vex.mood;

        if let Some((ref sk_name, _)) = view.active_skill_banner {
            if let Some((cap, _)) = vex.active_skill_caption(*pal) {
                let is_loaded = cap.starts_with("✓ @");
                view.active_skill_banner = Some((sk_name.clone(), is_loaded));
            } else {
                view.active_skill_banner = None;
            }
        }

        if view.pending_confirm.is_some() {
            if let Some(cf) = view.pending_confirm.as_mut() {
                cf.tick = (vex.time / SPINNER_DIV) as u64;
                cf.time = vex.time;
            }
            draw_working(term, &view, vex, *theme);
            if let Some(ev) = poll_event_coalesced(term, Duration::from_millis(TICK_MS))? {
                match ev {
                    Event::Key(k) if k.kind == KeyEventKind::Press => {
                        if matches_action(&k, Action::CycleEffort) {
                            let next = view.effort.next();
                            options.effort_override = None;
                            config.effort = next;
                            let _ = config.save();
                            view.effort = next;
                            let _ = handle.steer_tx.send(SteeringMessage::SetEffort(next));
                            *notice =
                                Some((format!("effort · {}", next.short_label()), Instant::now()));
                            continue;
                        }
                        if matches_action(&k, Action::CycleMode) {
                            let next = view.mode.next();
                            options.confirm_mode_override = None;
                            config.confirm_mode = next;
                            let _ = config.save();
                            view.mode = next;
                            let _ = handle.steer_tx.send(SteeringMessage::SetConfirmMode(next));
                            *notice =
                                Some((format!("mode · {}", next.short_label()), Instant::now()));
                            continue;
                        }
                        let guiding = view.pending_confirm.as_ref().is_some_and(|c| c.guiding);
                        if guiding {
                            let mut submit_guide = false;
                            let mut exit_guide = false;
                            let mut edited = false;
                            if let Some(cf) = view.pending_confirm.as_mut() {
                                match k.code {
                                    KeyCode::Enter => {
                                        if !cf.guide_input.trim().is_empty() {
                                            submit_guide = true;
                                        }
                                    }
                                    KeyCode::Esc => {
                                        cf.guiding = false;
                                        cf.guide_input.clear();
                                        cf.guide_cursor = 0;
                                        exit_guide = true;
                                    }
                                    KeyCode::Backspace => {
                                        if cf.guide_cursor > 0 {
                                            cf.guide_cursor -= 1;
                                            remove_char_at(&mut cf.guide_input, cf.guide_cursor);
                                            edited = true;
                                        }
                                    }
                                    KeyCode::Delete => {
                                        if cf.guide_cursor < cf.guide_input.chars().count() {
                                            remove_char_at(&mut cf.guide_input, cf.guide_cursor);
                                            edited = true;
                                        }
                                    }
                                    KeyCode::Left => {
                                        cf.guide_cursor = cf.guide_cursor.saturating_sub(1);
                                    }
                                    KeyCode::Right => {
                                        if cf.guide_cursor < cf.guide_input.chars().count() {
                                            cf.guide_cursor += 1;
                                        }
                                    }
                                    KeyCode::Home => cf.guide_cursor = 0,
                                    KeyCode::End => {
                                        cf.guide_cursor = cf.guide_input.chars().count()
                                    }
                                    KeyCode::Char(ch)
                                        if !k.modifiers.contains(KeyModifiers::CONTROL) =>
                                    {
                                        insert_char_at(&mut cf.guide_input, cf.guide_cursor, ch);
                                        cf.guide_cursor += 1;
                                        edited = true;
                                    }
                                    KeyCode::Char('c')
                                        if k.modifiers.contains(KeyModifiers::CONTROL) =>
                                    {
                                        handle.cancel.cancel();
                                        return Ok(WorkingOutcome::Cancelled);
                                    }
                                    _ => {}
                                }
                            }
                            if submit_guide {
                                let note = view
                                    .pending_confirm
                                    .as_ref()
                                    .map(|c| c.guide_input.trim().to_string())
                                    .unwrap_or_default();
                                if let Some(id) = pending_confirm_id.take() {
                                    let _ =
                                        handle.confirm_tx.send((id, ConfirmDecision::Guide(note)));
                                }
                                view.pending_confirm = None;
                                vex.set_confirm_bias(ConfirmBias::Neutral, *pal);
                            } else if exit_guide {
                                let bias = view
                                    .pending_confirm
                                    .as_ref()
                                    .map(|c| ConfirmBias::from(c.selected))
                                    .unwrap_or(ConfirmBias::Neutral);
                                vex.set_confirm_bias(bias, *pal);
                            } else if edited && let Some(cf) = view.pending_confirm.as_ref() {
                                let ratio = if cf.guide_input.is_empty() {
                                    0.0
                                } else {
                                    cf.guide_cursor as f32 / cf.guide_input.chars().count() as f32
                                };
                                vex.on_keystroke(ratio);
                            }
                        } else {
                            let mut decision: Option<ConfirmDecision> = None;
                            if let Some(cf) = view.pending_confirm.as_mut() {
                                match k.code {
                                    KeyCode::Left | KeyCode::Up | KeyCode::BackTab => {
                                        cf.selected = cf.selected.prev();
                                        vex.set_confirm_bias(ConfirmBias::from(cf.selected), *pal);
                                    }
                                    KeyCode::Right | KeyCode::Down | KeyCode::Tab => {
                                        cf.selected = cf.selected.next();
                                        vex.set_confirm_bias(ConfirmBias::from(cf.selected), *pal);
                                    }
                                    KeyCode::Enter => match cf.selected {
                                        ConfirmChoice::Yes => {
                                            decision = Some(ConfirmDecision::Allow);
                                        }
                                        ConfirmChoice::Guide => {
                                            cf.guiding = true;
                                            cf.guide_input.clear();
                                            cf.guide_cursor = 0;
                                            vex.set_confirm_bias(ConfirmBias::Guide, *pal);
                                        }
                                        ConfirmChoice::Cancel => {
                                            decision = Some(ConfirmDecision::Deny);
                                        }
                                    },
                                    KeyCode::Char('y') | KeyCode::Char('Y') => {
                                        decision = Some(ConfirmDecision::Allow);
                                    }
                                    KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                                        decision = Some(ConfirmDecision::Deny);
                                    }
                                    KeyCode::Char('c')
                                        if k.modifiers.contains(KeyModifiers::CONTROL) =>
                                    {
                                        handle.cancel.cancel();
                                        return Ok(WorkingOutcome::Cancelled);
                                    }
                                    _ => {}
                                }
                            }
                            if let Some(dec) = decision {
                                if let Some(id) = pending_confirm_id.take() {
                                    let _ = handle.confirm_tx.send((id, dec));
                                }
                                view.pending_confirm = None;
                                vex.set_confirm_bias(ConfirmBias::Neutral, *pal);
                            }
                        }
                    }
                    Event::Paste(text) => {
                        if let Some(cf) = view.pending_confirm.as_mut()
                            && cf.guiding
                        {
                            for ch in text.chars() {
                                if !ch.is_control() {
                                    insert_char_at(&mut cf.guide_input, cf.guide_cursor, ch);
                                    cf.guide_cursor += 1;
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            continue;
        }

        draw_working(term, &view, vex, *theme);

        if let Some(ev) = poll_event_coalesced(term, Duration::from_millis(TICK_MS))? {
            match ev {
                Event::Key(k) if k.kind == KeyEventKind::Press => {
                    if matches_action(&k, Action::OpenSettings) {
                        if let Some(new_cfg) = run_settings_overlay(term, config, vex).await? {
                            let old = config.clone();
                            *config = new_cfg;
                            let settings_changed = *config != old;
                            if config.model != old.model {
                                options.model_override = None;
                            }
                            if config.effort != old.effort {
                                options.effort_override = None;
                            }
                            if config.confirm_mode != old.confirm_mode {
                                options.confirm_mode_override = None;
                            }
                            *theme = Theme::by_name(&config.theme);
                            *pal = mascot_palette();
                            view.model_label = short_model_name(
                                options.model_override.as_deref().unwrap_or(&config.model),
                            );
                            let next_effort = options.effort_override.unwrap_or(config.effort);
                            if next_effort != view.effort {
                                view.effort = next_effort;
                                let _ = handle
                                    .steer_tx
                                    .send(SteeringMessage::SetEffort(next_effort));
                            }
                            let next_mode =
                                options.confirm_mode_override.unwrap_or(config.confirm_mode);
                            if next_mode != view.mode {
                                view.mode = next_mode;
                                let _ = handle
                                    .steer_tx
                                    .send(SteeringMessage::SetConfirmMode(next_mode));
                            }
                            if settings_changed {
                                *notice = Some(("settings saved".to_string(), Instant::now()));
                            }
                            last_frame = Instant::now();
                        }
                        continue;
                    }
                    if matches_action(&k, Action::CycleEffort) {
                        let next = view.effort.next();
                        options.effort_override = None;
                        config.effort = next;
                        let _ = config.save();
                        view.effort = next;
                        let _ = handle.steer_tx.send(SteeringMessage::SetEffort(next));
                        *notice =
                            Some((format!("effort · {}", next.short_label()), Instant::now()));
                        continue;
                    }
                    if matches_action(&k, Action::CycleMode) {
                        let next = view.mode.next();
                        options.confirm_mode_override = None;
                        config.confirm_mode = next;
                        let _ = config.save();
                        view.mode = next;
                        let _ = handle.steer_tx.send(SteeringMessage::SetConfirmMode(next));
                        *notice = Some((format!("mode · {}", next.short_label()), Instant::now()));
                        continue;
                    }
                    if matches_action(&k, Action::ToggleInspector) {
                        view.show_details = !view.show_details;
                        if view.show_details {
                            view.inspector_scroll = None;
                        }
                        continue;
                    }
                    let popup_open = !view.composer_popup.items.is_empty();
                    let mut edited = false;
                    match k.code {
                        KeyCode::Tab if popup_open => {
                            accept_at_popup(
                                &mut view.composer,
                                &mut view.composer_cursor,
                                &mut view.composer_popup,
                            );
                            edited = true;
                        }
                        KeyCode::BackTab if popup_open => {
                            move_popup_selection(
                                &mut view.composer_popup,
                                -1,
                                POPUP_WINDOW_WORKING,
                            );
                        }
                        KeyCode::Up if popup_open => {
                            move_popup_selection(
                                &mut view.composer_popup,
                                -1,
                                POPUP_WINDOW_WORKING,
                            );
                        }
                        KeyCode::Down if popup_open => {
                            move_popup_selection(&mut view.composer_popup, 1, POPUP_WINDOW_WORKING);
                        }
                        KeyCode::PageUp if popup_open => {
                            move_popup_selection(
                                &mut view.composer_popup,
                                -3,
                                POPUP_WINDOW_WORKING,
                            );
                        }
                        KeyCode::PageDown if popup_open => {
                            move_popup_selection(&mut view.composer_popup, 3, POPUP_WINDOW_WORKING);
                        }
                        KeyCode::Enter if popup_open => {
                            accept_at_popup(
                                &mut view.composer,
                                &mut view.composer_cursor,
                                &mut view.composer_popup,
                            );
                            edited = true;
                        }
                        KeyCode::Up | KeyCode::PageUp if view.show_details => {
                            let max_s = inspector_max_scroll(
                                &view,
                                InlineTerminal::terminal_size().0,
                                InlineTerminal::terminal_size().1,
                            );
                            let step = if matches!(k.code, KeyCode::PageUp) {
                                6
                            } else {
                                1
                            };
                            let cur = view.inspector_scroll.unwrap_or(max_s);
                            let next = cur.saturating_sub(step).min(max_s);
                            view.inspector_scroll = if next >= max_s { None } else { Some(next) };
                        }
                        KeyCode::Down | KeyCode::PageDown if view.show_details => {
                            let max_s = inspector_max_scroll(
                                &view,
                                InlineTerminal::terminal_size().0,
                                InlineTerminal::terminal_size().1,
                            );
                            let step = if matches!(k.code, KeyCode::PageDown) {
                                6
                            } else {
                                1
                            };
                            let cur = view.inspector_scroll.unwrap_or(max_s);
                            let next = (cur + step).min(max_s);
                            view.inspector_scroll = if next >= max_s { None } else { Some(next) };
                        }
                        KeyCode::Enter => {
                            let trimmed = view.composer.trim().to_string();
                            if !trimmed.is_empty() {
                                view.composer.clear();
                                view.composer_cursor = 0;
                                view.composer_popup = AtPopupState::default();
                                view.queued.push(trimmed.clone());
                                view.status_flash =
                                    Some("queued · press enter again to steer now".to_string());
                                let _ = handle.steer_tx.send(SteeringMessage::Queue(trimmed));
                                edited = true;
                            } else if !view.queued.is_empty() {
                                view.status_flash = Some("applying now...".to_string());
                                let _ = handle.steer_tx.send(SteeringMessage::InterruptQueuedNow);
                            }
                        }
                        KeyCode::Esc => {
                            if popup_open {
                                view.composer_popup = AtPopupState::default();
                            } else if !view.composer.is_empty() {
                                view.composer.clear();
                                view.composer_cursor = 0;
                            } else if view.show_details {
                                view.show_details = false;
                                view.inspector_scroll = None;
                            } else {
                                handle.cancel.cancel();
                                let _ = handle.confirm_tx.send((0, ConfirmDecision::Deny));
                                return Ok(WorkingOutcome::Cancelled);
                            }
                        }
                        KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                            if !view.composer.is_empty() {
                                view.composer.clear();
                                view.composer_cursor = 0;
                                view.composer_popup = AtPopupState::default();
                            } else {
                                handle.cancel.cancel();
                                let _ = handle.confirm_tx.send((0, ConfirmDecision::Deny));
                                return Ok(WorkingOutcome::Cancelled);
                            }
                        }
                        KeyCode::Backspace => {
                            if view.composer_cursor > 0 {
                                view.composer_cursor -= 1;
                                remove_char_at(&mut view.composer, view.composer_cursor);
                                edited = true;
                            }
                        }
                        KeyCode::Delete => {
                            if view.composer_cursor < view.composer.chars().count() {
                                remove_char_at(&mut view.composer, view.composer_cursor);
                                edited = true;
                            }
                        }
                        KeyCode::Left => {
                            view.composer_cursor = view.composer_cursor.saturating_sub(1);
                            edited = true;
                        }
                        KeyCode::Right => {
                            if view.composer_cursor < view.composer.chars().count() {
                                view.composer_cursor += 1;
                            }
                            edited = true;
                        }
                        KeyCode::Home => view.composer_cursor = 0,
                        KeyCode::End => view.composer_cursor = view.composer.chars().count(),
                        KeyCode::Char(ch) if !k.modifiers.contains(KeyModifiers::CONTROL) => {
                            insert_char_at(&mut view.composer, view.composer_cursor, ch);
                            view.composer_cursor += 1;
                            edited = true;
                        }
                        _ => {}
                    }
                    if edited {
                        refresh_at_popup(
                            &view.composer,
                            view.composer_cursor,
                            all_candidates,
                            &mut view.composer_popup,
                            POPUP_WINDOW_WORKING,
                        );
                        if !view.composer.is_empty() {
                            let ratio =
                                view.composer_cursor as f32 / view.composer.chars().count() as f32;
                            vex.on_keystroke(ratio);
                        }
                    }
                }
                Event::Paste(text) => {
                    view.composer_popup = AtPopupState::default();
                    for ch in text.chars() {
                        if ch == '\n' || !ch.is_control() {
                            insert_char_at(&mut view.composer, view.composer_cursor, ch);
                            view.composer_cursor += 1;
                        }
                    }
                    refresh_at_popup(
                        &view.composer,
                        view.composer_cursor,
                        all_candidates,
                        &mut view.composer_popup,
                        POPUP_WINDOW_WORKING,
                    );
                }
                _ => {}
            }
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
        view.tick = (vex.time / SPINNER_DIV) as u64;
        view.time = vex.time;
        view.elapsed_ms = base_ms.saturating_add(started.elapsed().as_millis() as u64);
        view.mascot_mood = mood;
        draw_working(term, view, vex, theme);
    }
}

fn draw_working(term: &mut InlineTerminal, view: &WorkingView, vex: &mut VexEngine, theme: Theme) {
    let (term_w, term_rows) = InlineTerminal::terminal_size();
    let h = compute_working_height(term_w, term_rows, view);
    let cursor_pos = working_composer_cursor(term_w, term_rows, view);
    let _ = term.draw(h, cursor_pos, |buf| {
        render_working(buf.area, buf, view, vex, theme);
    });
}

fn poll_event_coalesced(
    term: &mut InlineTerminal,
    timeout: Duration,
) -> std::io::Result<Option<Event>> {
    if !event::poll(timeout)? {
        return Ok(None);
    }
    let mut ev = event::read()?;
    if matches!(ev, Event::Resize(_, _)) {
        // Coalesce consecutive resize/zoom events so layout recomputes once per final dimensions.
        while event::poll(Duration::ZERO)? {
            match event::read()? {
                Event::Resize(_, _) => continue,
                other => {
                    ev = other;
                    break;
                }
            }
        }
        term.invalidate_for_resize();
    }
    Ok(Some(ev))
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

    fn sample_candidates() -> Vec<AtCandidate> {
        vec![
            AtCandidate {
                mention: "@systemd-ops".to_string(),
                title: "Systemd Units".to_string(),
                kind: "skill",
            },
            AtCandidate {
                mention: "@net-debug".to_string(),
                title: "Network Diagnostics".to_string(),
                kind: "skill",
            },
            AtCandidate {
                mention: "@linux-rescue".to_string(),
                title: "Linux Rescue".to_string(),
                kind: "skill",
            },
            AtCandidate {
                mention: "@screen".to_string(),
                title: "Desktop screen".to_string(),
                kind: "desktop",
            },
        ]
    }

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

    #[test]
    fn at_popup_navigates_and_inserts_without_sending() {
        let all = sample_candidates();
        let mut text = String::from("check @n deck");
        let mut cursor = 8usize;
        let mut popup = AtPopupState::default();

        refresh_at_popup(&text, cursor, &all, &mut popup, 3);
        assert_eq!(popup.items.len(), 1);
        assert_eq!(popup.items[0].mention, "@net-debug");

        let accepted = accept_at_popup(&mut text, &mut cursor, &mut popup);
        assert!(accepted);
        assert_eq!(text, "check @net-debug deck");
        assert_eq!(cursor, 16);
        assert!(popup.items.is_empty());

        let email = "send to user@systemd-ops";
        refresh_at_popup(email, email.len(), &all, &mut popup, 3);
        assert!(popup.items.is_empty());
    }

    #[test]
    fn at_candidates_only_include_linux_skills_and_desktop() {
        let (items, known) = build_at_candidates();
        let mentions: Vec<&str> = items.iter().map(|i| i.mention.as_str()).collect();
        assert!(mentions.contains(&"@systemd-ops"));
        assert!(mentions.contains(&"@net-debug"));
        assert!(mentions.contains(&"@linux-rescue"));
        assert!(mentions.contains(&"@sec-audit"));
        assert!(mentions.contains(&"@data"));
        assert!(mentions.contains(&"@media"));
        assert!(!mentions.contains(&"@pptx"));
        assert!(!mentions.contains(&"@docx"));
        assert!(!mentions.contains(&"@pdf"));
        assert!(known.iter().any(|k| k == "systemd-ops"));
        let _ = crate::ui::followup_input_height(120, 30, true);
    }
}
