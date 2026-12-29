use std::time::Instant;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use vexo_fx::shaders::{
    aurora_text, completion_ripple, keystroke_accent, mood_aurora, mood_color, rail_style,
    render_gradient_progress_bar,
};
use vexo_fx::{MascotMood, MascotTier, VexEngine, stage_layout};
use vexo_protocol::{RiskLevel, SummaryCard, TodoItem, TodoStatus, ToolBadge, UpdateInfo};

use crate::text::{ellipsis_frame, spinner_frame, str_width, truncate_width, wrap_text};
use crate::theme::Theme;

pub const PLACEHOLDER_INPUT: &str = "Describe a Linux problem or ask anything...";
pub const INPUT_HINT: &str = "enter send · esc exit";
pub const INPUT_HINT_NARROW: &str = "enter · esc";
pub const WORKING_HINT: &str = "ctrl+o details · esc cancel";
pub const WORKING_HINT_NARROW: &str = "esc cancel";
pub const CONFIRM_TITLE: &str = "Confirmation required";
pub const CONFIRM_HINT: &str = "[y] run  [s] command  [n] cancel";
pub const UPDATE_HINT: &str = "[y] update  [n] skip";
pub const UPDATE_FAILED: &str = "Update failed";
pub const UPDATE_INSTALLING: &str = "Downloading and verifying SHA256...";
pub const API_KEY_TITLE: &str = "API key missing";
pub const API_KEY_HINT: &str =
    "Paste your API key (OpenRouter or OpenAI-compatible) and press enter";

#[derive(Debug, Clone)]
pub enum StepStatus {
    Running,
    Done { ok: bool, preview: String },
}

#[derive(Debug, Clone)]
pub struct StepView {
    pub id: usize,
    pub tool: ToolBadge,
    pub intent: String,
    pub command: Option<String>,
    pub status: StepStatus,
    pub completed_age_ms: Option<u64>,
    pub completed_at: Option<Instant>,
}

#[derive(Debug, Clone)]
pub struct WorkingView {
    pub prompt: String,
    pub thinking: String,
    pub thinking_active: bool,
    pub todos: Vec<TodoItem>,
    pub steps: Vec<StepView>,
    pub show_details: bool,
    pub tick: u64,
    pub elapsed_ms: u64,
    pub time: f32,
    pub mascot_mood: MascotMood,
}

impl WorkingView {
    pub fn new(prompt: String) -> Self {
        Self {
            prompt,
            thinking: String::new(),
            thinking_active: true,
            todos: Vec::new(),
            steps: Vec::new(),
            show_details: false,
            tick: 0,
            elapsed_ms: 0,
            time: 0.0,
            mascot_mood: MascotMood::Thinking,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ConfirmView {
    pub intent: String,
    pub command: String,
    pub diff_preview: Option<String>,
    pub show_command: bool,
    pub risk: RiskLevel,
    pub tick: u64,
    pub time: f32,
}

#[derive(Debug, Clone)]
pub struct UpdateView {
    pub info: UpdateInfo,
    pub installing: bool,
    pub result: Option<Result<String, String>>,
    pub tick: u64,
    pub time: f32,
}

#[derive(Debug, Clone)]
pub struct ApiKeyView {
    pub input: String,
    pub cursor: usize,
    pub error: Option<String>,
    pub tick: u64,
    pub time: f32,
    pub keystroke_glow: f32,
}

#[derive(Debug, Clone)]
pub struct InputView {
    pub text: String,
    pub cursor: usize,
    pub model_label: String,
    pub tick: u64,
    pub time: f32,
    pub keystroke_glow: f32,
}

#[derive(Debug, Clone)]
pub struct UpdatePromptView {
    pub update: UpdateView,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputLayout {
    pub height: u16,
    pub cursor_x: u16,
    pub cursor_y: u16,
    pub left_w: u16,
    pub input_start_row: u16,
    pub tier: MascotTier,
    pub has_header: bool,
}

pub fn compute_input_layout(term_w: u16, term_h: u16, text: &str, cursor: usize) -> InputLayout {
    let w = term_w.max(20);
    let h_avail = term_h.max(6);
    let probe = Rect::new(0, 0, w, h_avail);
    let (left, right, tier) = stage_layout(probe);
    let left_w = left.width;
    let inner_w = (left_w as usize).saturating_sub(4).max(8);
    let wrapped = wrap_with_cursor(text, cursor, inner_w);
    let has_header = tier == MascotTier::Full && right.is_some();
    let input_start_row = if has_header { 1 } else { 0 };
    let max_h = h_avail.saturating_sub(2).max(2);
    let desired = if has_header {
        (wrapped.lines.len() as u16 + 3).clamp(12, 13)
    } else {
        let min_compact = if tier == MascotTier::Compact { 6 } else { 2 };
        (wrapped.lines.len() as u16 + 1).clamp(min_compact, 6)
    };
    let height = desired.min(max_h);
    let cursor_x = 4 + wrapped.cursor_col as u16;
    let cursor_y = (input_start_row + wrapped.cursor_row as u16).min(height.saturating_sub(2));
    InputLayout {
        height,
        cursor_x,
        cursor_y,
        left_w,
        input_start_row,
        tier,
        has_header,
    }
}

pub fn render_input(
    area: Rect,
    buf: &mut Buffer,
    view: &InputView,
    vex: &mut VexEngine,
    theme: Theme,
) -> u16 {
    let pal = theme.fx_palette();
    let (left, right, tier) = stage_layout(area);
    let lw = left.width as usize;
    let inner_w = lw.saturating_sub(4).max(8);
    let wrapped = wrap_with_cursor(&view.text, view.cursor, inner_w);
    let lines = &wrapped.lines;

    let has_header = tier == MascotTier::Full && right.is_some();
    let input_start = if has_header { 1u16 } else { 0u16 };
    let min_compact = if tier == MascotTier::Compact { 6 } else { 2 };
    let h = if has_header {
        (lines.len() as u16 + 3)
            .clamp(12, 13)
            .min(area.height.max(2))
    } else {
        (lines.len() as u16 + 1)
            .clamp(min_compact, 6)
            .min(area.height.max(2))
    };

    let style = theme.text_style();
    buf.set_style(Rect::new(area.x, area.y, area.width, h), style);

    if has_header {
        buf.set_stringn(left.x, left.y, "◆ ", 2, theme.accent_style());
        aurora_text(
            buf,
            (left.x + 2, left.y),
            "vexo",
            lw.saturating_sub(2),
            [pal.accent, pal.web, pal.file],
            view.time,
            true,
        );
        let model_clean = truncate_width(&view.model_label, lw.saturating_sub(10));
        if !model_clean.is_empty() {
            buf.set_stringn(left.x + 7, left.y, "· ", 2, theme.muted_style());
            buf.set_stringn(
                left.x + 9,
                left.y,
                &model_clean,
                lw.saturating_sub(9),
                theme.muted_style(),
            );
        }
    }

    let max_input_lines = h.saturating_sub(input_start + 1).max(1) as usize;
    let rail_mood = vex.mood;
    for (i, chunk) in lines.iter().enumerate().take(max_input_lines) {
        let row_y = input_start + i as u16;
        let y = left.y + row_y;
        let r_st = rail_style(row_y, max_input_lines as u16, view.time, rail_mood, pal);
        buf.set_stringn(left.x, y, "┃ ", 2, r_st);
        if i == 0 {
            let chev_col = keystroke_accent(pal.accent, view.keystroke_glow);
            let chev_st = Style::default()
                .fg(chev_col)
                .bg(Color::Reset)
                .add_modifier(Modifier::BOLD);
            buf.set_stringn(left.x + 2, y, "› ", 2, chev_st);
        }
        if view.text.is_empty() && i == 0 {
            buf.set_stringn(
                left.x + 4,
                y,
                truncate_width(PLACEHOLDER_INPUT, inner_w),
                inner_w,
                theme.dim_style(),
            );
        } else {
            buf.set_stringn(left.x + 4, y, chunk, inner_w, style);
        }
    }

    let hint_y = area.y + h - 1;
    let hint = if lw >= 52 {
        INPUT_HINT
    } else if lw >= 24 {
        INPUT_HINT_NARROW
    } else {
        ""
    };
    if !hint.is_empty() {
        buf.set_stringn(
            left.x + 2,
            hint_y,
            truncate_width(hint, lw.saturating_sub(2)),
            lw.saturating_sub(2),
            theme.muted_style(),
        );
    }

    if let Some(right_rect) = right {
        vex.render(right_rect, buf, tier, pal);
    }

    h
}

pub fn render_update(
    area: Rect,
    buf: &mut Buffer,
    view: &UpdatePromptView,
    vex: &mut VexEngine,
    theme: Theme,
) -> u16 {
    let pal = theme.fx_palette();
    let (left, right, tier) = stage_layout(area);
    let lw = left.width as usize;
    let u = &view.update;
    let base_h: u16 = if u.installing || u.result.is_some() {
        3
    } else {
        2
    };
    let min_stage_h = if tier == MascotTier::Full && right.is_some() {
        12.min(area.height.max(2))
    } else if tier == MascotTier::Compact && right.is_some() {
        6.min(area.height.max(2))
    } else {
        base_h
    };
    let h = base_h.max(min_stage_h);
    buf.set_style(Rect::new(area.x, area.y, area.width, h), theme.text_style());

    buf.set_stringn(left.x, left.y, "◆ ", 2, theme.accent_style());
    let title = format!("v{} available (current v{})", u.info.latest, u.info.current);
    aurora_text(
        buf,
        (left.x + 2, left.y),
        &truncate_width(&title, lw.saturating_sub(2)),
        lw.saturating_sub(2),
        [pal.accent, pal.find, pal.success],
        u.time,
        true,
    );

    if let Some(res) = &u.result {
        let (icon, msg, st) = match res {
            Ok(v) => ("✓ ", format!("Updated to v{v}."), theme.success_style()),
            Err(e) => ("✗ ", format!("{UPDATE_FAILED}: {e}"), theme.error_style()),
        };
        buf.set_stringn(left.x, left.y + 1, icon, 2, st);
        buf.set_stringn(
            left.x + 2,
            left.y + 1,
            truncate_width(&msg, lw.saturating_sub(2)),
            lw.saturating_sub(2),
            st,
        );
        if h >= 4 {
            buf.set_stringn(
                left.x + 2,
                left.y + 2,
                truncate_width("enter continue", lw.saturating_sub(2)),
                lw.saturating_sub(2),
                theme.muted_style(),
            );
        }
    } else if u.installing {
        let sp = spinner_frame(u.tick);
        let msg = format!("{sp} {UPDATE_INSTALLING}");
        buf.set_stringn(
            left.x + 2,
            left.y + 1,
            truncate_width(&msg, lw.saturating_sub(2)),
            lw.saturating_sub(2),
            theme.warning_style(),
        );
    } else {
        buf.set_stringn(
            left.x + 2,
            left.y + 1,
            truncate_width(UPDATE_HINT, lw.saturating_sub(2)),
            lw.saturating_sub(2),
            theme.muted_style(),
        );
    }

    if let Some(right_rect) = right {
        vex.render(right_rect, buf, tier, pal);
    }

    h
}

pub fn render_api_key(
    area: Rect,
    buf: &mut Buffer,
    view: &ApiKeyView,
    vex: &mut VexEngine,
    theme: Theme,
) -> u16 {
    let pal = theme.fx_palette();
    let (left, right, tier) = stage_layout(area);
    let lw = left.width as usize;
    let min_stage_h = if tier == MascotTier::Full && right.is_some() {
        12.min(area.height.max(2))
    } else if tier == MascotTier::Compact && right.is_some() {
        6.min(area.height.max(2))
    } else {
        3
    };
    let h = 3u16.max(min_stage_h);
    buf.set_style(Rect::new(area.x, area.y, area.width, h), theme.text_style());

    buf.set_stringn(left.x, left.y, "◇ ", 2, theme.warning_style());
    buf.set_stringn(
        left.x + 2,
        left.y,
        truncate_width(API_KEY_TITLE, lw.saturating_sub(2)),
        lw.saturating_sub(2),
        theme.warning_style(),
    );

    let masked: String = "•".repeat(view.input.chars().count());
    let r_st = rail_style(1, 3, view.time, vex.mood, pal);
    buf.set_stringn(left.x, left.y + 1, "┃ ", 2, r_st);
    if view.input.is_empty() {
        buf.set_stringn(
            left.x + 2,
            left.y + 1,
            truncate_width(API_KEY_HINT, lw.saturating_sub(2)),
            lw.saturating_sub(2),
            theme.dim_style(),
        );
    } else {
        buf.set_stringn(
            left.x + 2,
            left.y + 1,
            &masked,
            lw.saturating_sub(2),
            theme.text_style(),
        );
    }

    if let Some(err) = &view.error {
        buf.set_stringn(
            left.x + 2,
            left.y + 2,
            truncate_width(err, lw.saturating_sub(2)),
            lw.saturating_sub(2),
            theme.error_style(),
        );
    } else {
        let hint = truncate_width(API_KEY_HINT, lw.saturating_sub(2));
        buf.set_stringn(
            left.x + 2,
            left.y + 2,
            &hint,
            lw.saturating_sub(2),
            theme.muted_style(),
        );
    }

    if let Some(right_rect) = right {
        vex.render(right_rect, buf, tier, pal);
    }

    h
}

pub fn render_working(
    area: Rect,
    buf: &mut Buffer,
    view: &WorkingView,
    vex: &mut VexEngine,
    theme: Theme,
) -> u16 {
    let pal = theme.fx_palette();
    let max_h = area.height.max(1);
    let (left, right, tier) = stage_layout(area);
    let lw = left.width as usize;

    buf.set_style(
        Rect::new(area.x, area.y, area.width, max_h),
        theme.text_style(),
    );

    let mut row: u16 = 0;
    let reserved_hint_row: u16 = 1;
    let body_limit = max_h.saturating_sub(reserved_hint_row);

    let ellip = ellipsis_frame(view.tick);
    let lead = if view.thinking_active {
        spinner_frame(view.tick)
    } else {
        "●"
    };
    let secs = format!(" · {:.1}s", view.elapsed_ms as f64 / 1000.0);
    let head_text = if view.thinking_active {
        format!("{lead} thinking{ellip}")
    } else {
        format!("{lead} vexo")
    };

    buf.set_stringn(
        left.x,
        left.y,
        "┃ ",
        2,
        rail_style(0, body_limit.max(1), view.time, view.mascot_mood, pal),
    );
    let head_avail = lw.saturating_sub(2);
    aurora_text(
        buf,
        (left.x + 2, left.y),
        &head_text,
        head_avail,
        mood_aurora(view.mascot_mood, pal),
        view.time,
        true,
    );
    let sec_col = str_width(&head_text).min(head_avail);
    if sec_col < head_avail {
        buf.set_stringn(
            left.x + 2 + sec_col as u16,
            left.y,
            truncate_width(&secs, head_avail - sec_col),
            head_avail - sec_col,
            theme.muted_style(),
        );
    }
    row += 1;

    // Live todo strip with truecolor gradient progress bar
    if !view.todos.is_empty() && row < body_limit {
        let done_n = view
            .todos
            .iter()
            .filter(|t| matches!(t.status, TodoStatus::Done | TodoStatus::Skipped))
            .count();
        let active = view
            .todos
            .iter()
            .find(|t| t.status == TodoStatus::InProgress)
            .or_else(|| view.todos.iter().find(|t| t.status == TodoStatus::Pending));
        buf.set_stringn(
            left.x,
            left.y + row,
            "┃ ",
            2,
            rail_style(row, body_limit.max(1), view.time, view.mascot_mood, pal),
        );
        buf.set_stringn(left.x + 2, left.y + row, "todo ", 5, theme.muted_style());
        render_gradient_progress_bar(
            buf,
            (left.x + 7, left.y + row),
            done_n,
            view.todos.len(),
            6,
            view.time,
            pal,
        );
        let suffix = format!(" {}/{} · ", done_n, view.todos.len());
        buf.set_stringn(left.x + 13, left.y + row, &suffix, 8, theme.muted_style());
        let prefix_w = 13 + suffix.chars().count();
        let avail = lw.saturating_sub(prefix_w);
        let tail = match active {
            Some(item) => truncate_width(&item.title, avail),
            None => truncate_width("complete", avail),
        };
        if active.is_some() {
            aurora_text(
                buf,
                (left.x + prefix_w as u16, left.y + row),
                &tail,
                avail,
                mood_aurora(view.mascot_mood, pal),
                view.time,
                false,
            );
        } else {
            buf.set_stringn(
                left.x + prefix_w as u16,
                left.y + row,
                &tail,
                avail,
                theme.success_style(),
            );
        }
        row += 1;

        let mut items_left = if view.show_details {
            5usize
        } else if tier == MascotTier::Full && body_limit >= 10 {
            2usize
        } else {
            0usize
        };
        if items_left > 0 {
            let preview_items: Vec<&TodoItem> = if view.show_details {
                view.todos.iter().take(items_left).collect()
            } else {
                let mut picked: Vec<&TodoItem> = Vec::new();
                if let Some(active_item) = view
                    .todos
                    .iter()
                    .find(|t| t.status == TodoStatus::InProgress)
                {
                    picked.push(active_item);
                } else if let Some(pending) =
                    view.todos.iter().find(|t| t.status == TodoStatus::Pending)
                {
                    picked.push(pending);
                }
                if let Some(next_pending) = view
                    .todos
                    .iter()
                    .filter(|t| t.status == TodoStatus::Pending)
                    .find(|t| picked.first().is_none_or(|p| p.id != t.id))
                {
                    picked.push(next_pending);
                }
                if picked.len() < 2 {
                    for item in view.todos.iter().rev() {
                        if picked.len() >= 2 {
                            break;
                        }
                        if picked.iter().all(|p| p.id != item.id) {
                            picked.push(item);
                        }
                    }
                }
                picked
            };
            for item in preview_items {
                if items_left == 0 || row >= body_limit {
                    break;
                }
                let (sym, st) = match item.status {
                    TodoStatus::Done => ("✓", theme.success_style()),
                    TodoStatus::InProgress => ("●", theme.accent_style()),
                    TodoStatus::Pending => ("○", theme.muted_style()),
                    TodoStatus::Skipped => ("·", theme.dim_style()),
                };
                buf.set_stringn(
                    left.x,
                    left.y + row,
                    "┃ ",
                    2,
                    rail_style(row, body_limit.max(1), view.time, view.mascot_mood, pal),
                );
                buf.set_stringn(left.x + 4, left.y + row, sym, 2, st);
                buf.set_stringn(
                    left.x + 6,
                    left.y + row,
                    truncate_width(&item.title, lw.saturating_sub(8)),
                    lw.saturating_sub(8),
                    st,
                );
                row += 1;
                items_left -= 1;
            }
        }
    }

    let thought_raw = view
        .thinking
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("");
    let thought = truncate_width(thought_raw.trim(), lw.saturating_sub(4));
    if !thought.is_empty() && row < body_limit {
        buf.set_stringn(
            left.x,
            left.y + row,
            "┃ ",
            2,
            rail_style(row, body_limit.max(1), view.time, view.mascot_mood, pal),
        );
        buf.set_stringn(
            left.x + 4,
            left.y + row,
            &thought,
            lw.saturating_sub(4),
            theme.dim_style(),
        );
        row += 1;
    }

    let visible_steps: Vec<&StepView> = view
        .steps
        .iter()
        .rev()
        .take(3)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();

    let remaining = body_limit.saturating_sub(row);

    for step in &visible_steps {
        if row >= body_limit {
            break;
        }
        let is_running = matches!(step.status, StepStatus::Running);
        let mut rail_st = rail_style(row, body_limit.max(1), view.time, view.mascot_mood, pal);
        if let Some(age_ms) = step.completed_age_ms {
            let ok = matches!(step.status, StepStatus::Done { ok: true, .. });
            if let Some(rip) = completion_ripple(age_ms as f32 / 1000.0, ok, pal) {
                rail_st = Style::default()
                    .fg(rip.to_color())
                    .bg(Color::Reset)
                    .add_modifier(Modifier::BOLD);
            }
        }
        let (mark, mark_style) = match &step.status {
            StepStatus::Running => (spinner_frame(view.tick), theme.warning_style()),
            StepStatus::Done { ok: true, .. } => {
                if let Some(age_ms) = step.completed_age_ms
                    && let Some(rip) = completion_ripple(age_ms as f32 / 1000.0, true, pal)
                {
                    (
                        "✓",
                        Style::default()
                            .fg(rip.to_color())
                            .bg(Color::Reset)
                            .add_modifier(Modifier::BOLD),
                    )
                } else {
                    ("✓", theme.success_style())
                }
            }
            StepStatus::Done { ok: false, .. } => ("✗", theme.error_style()),
        };
        buf.set_stringn(left.x, left.y + row, "┃ ", 2, rail_st);
        buf.set_stringn(left.x + 2, left.y + row, mark, 2, mark_style);
        let badge = step.tool.label();
        let badge_col = format!("{badge:<4}");
        buf.set_stringn(
            left.x + 4,
            left.y + row,
            &badge_col,
            4,
            theme.badge_style(step.tool),
        );
        let intent_x = 9usize;
        let avail = lw.saturating_sub(intent_x);
        if is_running {
            let bcol = theme.badge_style(step.tool).fg.unwrap_or(theme.accent);
            let base_rgb = vexo_fx::Rgba::from_color(bcol);
            let stops = [
                base_rgb,
                base_rgb.lerp(pal.shell_hi, 0.42),
                mood_color(view.mascot_mood, pal),
            ];
            aurora_text(
                buf,
                (left.x + intent_x as u16, left.y + row),
                &truncate_width(&step.intent, avail),
                avail,
                stops,
                view.time,
                false,
            );
        } else {
            let intent = truncate_width(&step.intent, avail);
            buf.set_stringn(
                left.x + intent_x as u16,
                left.y + row,
                &intent,
                avail,
                theme.text_style(),
            );
        }
        row += 1;

        if view.show_details
            && remaining > visible_steps.len() as u16 + 1
            && let Some(cmd) = &step.command
            && row < body_limit
        {
            let cmd_text = truncate_width(cmd, lw.saturating_sub(6));
            buf.set_stringn(left.x + 4, left.y + row, "$ ", 2, theme.muted_style());
            buf.set_stringn(
                left.x + 6,
                left.y + row,
                &cmd_text,
                lw.saturating_sub(6),
                theme.muted_style(),
            );
            row += 1;
        }
    }

    let hint_y = left.y + body_limit.min(max_h.saturating_sub(1));
    let hint = if lw >= 44 {
        WORKING_HINT
    } else if lw >= 18 {
        WORKING_HINT_NARROW
    } else {
        ""
    };
    if !hint.is_empty() {
        buf.set_stringn(
            left.x + 2,
            hint_y,
            truncate_width(hint, lw.saturating_sub(2)),
            lw.saturating_sub(2),
            theme.muted_style(),
        );
    }

    if let Some(right_rect) = right {
        vex.render(right_rect, buf, tier, pal);
    }

    (row + 1).clamp(1, max_h)
}

pub fn render_confirm(
    area: Rect,
    buf: &mut Buffer,
    view: &ConfirmView,
    vex: &mut VexEngine,
    theme: Theme,
) -> u16 {
    let pal = theme.fx_palette();
    let max_h = area.height.max(1);
    let (left, right, tier) = stage_layout(area);
    let lw = left.width as usize;
    buf.set_style(
        Rect::new(area.x, area.y, area.width, max_h),
        theme.text_style(),
    );

    let mut lines: Vec<Line<'static>> = Vec::new();
    let _ = view.risk;
    let pulse = 0.65 + 0.35 * (view.time * 4.5).sin().abs();
    let warn_col = pal
        .warning
        .lerp(vexo_fx::Rgba::WHITE, pulse * 0.45)
        .to_color();
    lines.push(Line::from(vec![
        Span::styled("⚠ ", theme.warning_style()),
        Span::styled(
            CONFIRM_TITLE.to_string(),
            Style::default()
                .fg(warn_col)
                .bg(Color::Reset)
                .add_modifier(Modifier::BOLD),
        ),
    ]));

    let intent_wrapped = wrap_text(&view.intent, lw.saturating_sub(4));
    for l in intent_wrapped.into_iter().take(2) {
        lines.push(Line::from(vec![
            Span::styled("│ ", theme.accent_style()),
            Span::styled(l, theme.text_style()),
        ]));
    }

    if view.show_command {
        if let Some(diff) = &view.diff_preview {
            for l in diff.lines().take(3) {
                let st = if l.starts_with('+') {
                    theme.success_style()
                } else if l.starts_with('-') {
                    theme.error_style()
                } else {
                    theme.muted_style()
                };
                lines.push(Line::from(vec![
                    Span::styled("│ ", theme.accent_style()),
                    Span::styled(truncate_width(l, lw.saturating_sub(4)), st),
                ]));
            }
        } else {
            let cmd_wrapped = wrap_text(&view.command, lw.saturating_sub(6));
            for l in cmd_wrapped.into_iter().take(2) {
                lines.push(Line::from(vec![
                    Span::styled("│ ", theme.accent_style()),
                    Span::styled("$ ", theme.muted_style()),
                    Span::styled(l, theme.muted_style()),
                ]));
            }
        }
    }

    let hint = truncate_width(CONFIRM_HINT, lw.saturating_sub(2));
    lines.push(Line::from(vec![
        Span::raw("  "),
        Span::styled(hint, theme.accent_style()),
    ]));

    let min_stage_h = if tier == MascotTier::Full && right.is_some() {
        12.min(max_h as usize)
    } else if tier == MascotTier::Compact && right.is_some() {
        6.min(max_h as usize)
    } else {
        0
    };
    let total = lines.len().min(max_h as usize).max(min_stage_h);
    for (i, line) in lines.into_iter().take(total).enumerate() {
        buf.set_line(left.x, left.y + i as u16, &line, left.width);
    }

    if let Some(right_rect) = right {
        vex.render(right_rect, buf, tier, pal);
    }

    (total as u16).max(1)
}

fn steps_label(n: usize) -> &'static str {
    if n == 1 { "step" } else { "steps" }
}

pub fn summary_lines(card: &SummaryCard, width: u16) -> Vec<Line<'static>> {
    let theme = Theme::dark();
    let w = width.max(24) as usize;
    let mut lines = Vec::new();

    let secs = format!("{:.1}s", card.elapsed_ms as f64 / 1000.0);
    let grad_chars: Vec<char> = "vexo".chars().collect();
    let stops = [
        theme.fx_palette().accent,
        theme.fx_palette().web,
        theme.fx_palette().success,
    ];
    let mut brand_spans = vec![Span::styled("◆ ", theme.accent_style())];
    for (i, ch) in grad_chars.into_iter().enumerate() {
        let t = i as f32 / 3.0;
        let c = if t < 0.5 {
            stops[0].lerp(stops[1], t * 2.0)
        } else {
            stops[1].lerp(stops[2], (t - 0.5) * 2.0)
        };
        brand_spans.push(Span::styled(
            ch.to_string(),
            Style::default()
                .fg(c.to_color())
                .bg(Color::Reset)
                .add_modifier(Modifier::BOLD),
        ));
    }
    brand_spans.push(Span::styled(
        format!(" · done ({secs})"),
        theme.muted_style(),
    ));
    lines.push(Line::from(brand_spans));

    for l in wrap_text(&card.summary, w.saturating_sub(2))
        .into_iter()
        .take(3)
    {
        lines.push(Line::from(vec![
            Span::raw("  "),
            Span::styled(l, theme.text_style()),
        ]));
    }

    for d in card.details.iter().take(3) {
        let item = truncate_width(d, w.saturating_sub(4));
        lines.push(Line::from(vec![
            Span::styled("  · ", theme.accent_style()),
            Span::styled(item, theme.text_style()),
        ]));
    }

    if let Some(next) = &card.next_step {
        let next_clean = truncate_width(next, w.saturating_sub(10));
        lines.push(Line::from(vec![
            Span::raw("  "),
            Span::styled("Next: ", theme.muted_style()),
            Span::styled(next_clean, theme.text_style()),
        ]));
    }

    let tools_part = if card.tool_counts.is_empty() {
        String::new()
    } else {
        let items: Vec<String> = card
            .tool_counts
            .iter()
            .map(|(name, n)| {
                if *n > 1 {
                    format!("{name} ×{n}")
                } else {
                    name.clone()
                }
            })
            .collect();
        format!(" ({})", items.join(", "))
    };
    let ctx_part = if card.ctx_saved_bytes >= 1024 {
        let kb = card.ctx_saved_bytes / 1024;
        format!(" · saved {kb} KB ctx")
    } else {
        String::new()
    };
    let trace_part = if card.trace_id > 0 {
        format!(" · vexo trace #{}", card.trace_id)
    } else {
        String::new()
    };
    let meta = truncate_width(
        &format!(
            "  · {} {}{}{}{}",
            card.steps_count,
            steps_label(card.steps_count),
            tools_part,
            ctx_part,
            trace_part
        ),
        w,
    );
    lines.push(Line::from(Span::styled(meta, theme.muted_style())));

    lines
}

pub fn error_summary_lines(err: &str, width: u16) -> Vec<Line<'static>> {
    let theme = Theme::dark();
    let w = width.max(24) as usize;
    let mut lines = vec![Line::from(vec![
        Span::styled("✗ ", theme.error_style()),
        Span::styled("vexo", theme.error_style()),
        Span::styled(" · Error", theme.muted_style()),
    ])];
    for l in wrap_text(err, w.saturating_sub(2)).into_iter().take(3) {
        lines.push(Line::from(vec![
            Span::raw("  "),
            Span::styled(l, theme.text_style()),
        ]));
    }
    lines
}

pub struct WrappedPrompt {
    pub lines: Vec<String>,
    pub cursor_row: usize,
    pub cursor_col: usize,
}

pub fn wrap_with_cursor(text: &str, cursor_char: usize, max_width: usize) -> WrappedPrompt {
    let max_w = max_width.max(4);
    let mut lines: Vec<String> = vec![String::new()];
    let mut col_widths: Vec<usize> = vec![0];
    let mut cursor_row = 0usize;
    let mut cursor_col = 0usize;
    let mut char_idx = 0usize;
    let mut placed_cursor = false;

    if cursor_char == 0 {
        placed_cursor = true;
    }

    for ch in text.chars() {
        if ch == '\n' {
            char_idx += 1;
            if !placed_cursor && char_idx == cursor_char {
                cursor_row = lines.len() - 1;
                cursor_col = *col_widths.last().unwrap_or(&0);
                placed_cursor = true;
            }
            lines.push(String::new());
            col_widths.push(0);
            continue;
        }
        let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        let cur_w = *col_widths.last().unwrap_or(&0);
        if cur_w + cw > max_w {
            lines.push(String::new());
            col_widths.push(0);
        }
        if !placed_cursor && char_idx == cursor_char {
            cursor_row = lines.len() - 1;
            cursor_col = *col_widths.last().unwrap_or(&0);
            placed_cursor = true;
        }
        lines.last_mut().unwrap().push(ch);
        *col_widths.last_mut().unwrap() += cw;
        char_idx += 1;
    }

    if !placed_cursor {
        cursor_row = lines.len() - 1;
        cursor_col = *col_widths.last().unwrap_or(&0);
    }

    WrappedPrompt {
        lines,
        cursor_row,
        cursor_col,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use vexo_fx::tier_for_width;

    const SIZES: &[(u16, u16)] = &[
        (34, 9),
        (48, 14),
        (56, 16),
        (74, 20),
        (80, 24),
        (100, 30),
        (160, 45),
    ];

    fn buffer_text(buf: &Buffer) -> String {
        let area = buf.area;
        let mut out = String::new();
        for y in 0..area.height {
            for x in 0..area.width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    fn right_slice_text(buf: &Buffer) -> String {
        let area = buf.area;
        let (_, right, _) = stage_layout(area);
        let Some(r) = right else {
            return String::new();
        };
        let mut out = String::new();
        for y in 0..area.height.min(r.y + r.height) {
            for x in r.x..(r.x + r.width).min(area.width) {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn renders_all_phases_cleanly_across_terminal_sizes() {
        let theme = Theme::dark();
        let pal = theme.fx_palette();
        for &(w, h) in SIZES {
            let tier = tier_for_width(w);
            let mut vex = VexEngine::new();

            // Update prompt (strictly 2 choices)
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            let update = UpdatePromptView {
                update: UpdateView {
                    info: UpdateInfo {
                        current: "0.0.4".to_string(),
                        latest: "0.0.5".to_string(),
                        release_url: "https://github.com/maxy618/vexo/releases/tag/v0.0.5"
                            .to_string(),
                        asset_url: None,
                        checksums_url: None,
                    },
                    installing: false,
                    result: None,
                    tick: 1,
                    time: 0.5,
                },
            };
            term.draw(|f| {
                let area = f.area();
                let uh = render_update(area, f.buffer_mut(), &update, &mut vex, theme);
                assert!(uh >= 2 && uh <= area.height);
            })
            .unwrap();
            let text = buffer_text(term.backend().buffer());
            assert!(text.contains("0.0.5"), "size {w}x{h}: missing version");
            assert!(text.contains("[y] update"), "size {w}x{h}: missing [y]");
            assert!(text.contains("[n] skip"), "size {w}x{h}: missing [n]");
            assert!(!text.contains("[t]"), "size {w}x{h}: hide-today forbidden");

            // Empty input composer
            let mut vex = VexEngine::new();
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            let empty_input = InputView {
                text: String::new(),
                cursor: 0,
                model_label: "nemotron-3.5-super-vl".to_string(),
                tick: 0,
                time: 0.4,
                keystroke_glow: 0.0,
            };
            let layout = compute_input_layout(w, h, "", 0);
            assert_eq!(layout.tier, tier);
            term.draw(|f| {
                let area = Rect::new(0, 0, w, layout.height.min(h));
                let ih = render_input(area, f.buffer_mut(), &empty_input, &mut vex, theme);
                assert!(ih >= 2 && ih <= h);
            })
            .unwrap();
            let text = buffer_text(term.backend().buffer());
            assert!(
                text.contains("Describe a Linux"),
                "size {w}x{h}: placeholder"
            );
            let right = right_slice_text(term.backend().buffer());
            if tier == MascotTier::Full && h >= 11 {
                assert!(text.contains("nemotron-3.5-super-vl"));
                assert!(
                    right.contains("ready"),
                    "size {w}x{h}: full caption missing"
                );
            } else if tier == MascotTier::Compact && h >= 5 {
                assert!(
                    right.contains('▀') || right.contains('▄') || right.contains('█'),
                    "size {w}x{h}: compact half-block ink missing"
                );
            }

            // Working phase with live todo gradient bar + semantic badges + Vex 2.0
            let mut vex = VexEngine::new();
            vex.set_mood(MascotMood::Thinking, pal);
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            let mut working = WorkingView::new("fix nginx".to_string());
            working.thinking = "checking recent terminal logs and nginx config".to_string();
            working.elapsed_ms = 1800;
            working.time = 1.8;
            working.mascot_mood = MascotMood::Thinking;
            working.todos = vec![
                TodoItem {
                    id: "1".to_string(),
                    title: "Inspect config".to_string(),
                    status: TodoStatus::Done,
                },
                TodoItem {
                    id: "2".to_string(),
                    title: "Patch syntax".to_string(),
                    status: TodoStatus::InProgress,
                },
            ];
            working.steps.push(StepView {
                id: 1,
                tool: ToolBadge::Logs,
                intent: "Reading recent terminal output".to_string(),
                command: None,
                status: StepStatus::Done {
                    ok: true,
                    preview: String::new(),
                },
                completed_age_ms: Some(120),
                completed_at: None,
            });
            working.steps.push(StepView {
                id: 2,
                tool: ToolBadge::Bash,
                intent: "Checking nginx syntax".to_string(),
                command: Some("nginx -t".to_string()),
                status: StepStatus::Running,
                completed_age_ms: None,
                completed_at: None,
            });
            let draw_h = match tier {
                MascotTier::Full => h.min(12),
                MascotTier::Compact => h.min(6),
                MascotTier::Hidden => h.min(6),
            };
            term.draw(|f| {
                let area = Rect::new(0, 0, w, draw_h);
                let wh = render_working(area, f.buffer_mut(), &working, &mut vex, theme);
                assert!(wh >= 3 && wh <= draw_h);
            })
            .unwrap();
            let text = buffer_text(term.backend().buffer());
            assert!(text.contains("todo ━"), "size {w}x{h}: todo bar missing");
            assert!(text.contains("1/2"), "size {w}x{h}: todo ratio");
            assert!(text.contains("logs"), "size {w}x{h}: logs step");
            assert!(text.contains("bash"), "size {w}x{h}: bash step");

            let right = right_slice_text(term.backend().buffer());
            if tier == MascotTier::Full && draw_h >= 11 {
                assert!(right.contains("thinking"), "size {w}x{h}: caption missing");
            }

            // Confirm phase with diff preview
            let mut vex = VexEngine::new();
            vex.set_mood(MascotMood::Confirm, pal);
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            let confirm = ConfirmView {
                intent: "Remove stray semicolon in nginx.conf".to_string(),
                command: "edit_file /etc/nginx/nginx.conf".to_string(),
                diff_preview: Some("- L14: server_name foo;;\n+ L14: server_name foo;".to_string()),
                show_command: true,
                risk: RiskLevel::Mutating,
                tick: 2,
                time: 0.7,
            };
            term.draw(|f| {
                let area = f.area();
                let ch = render_confirm(area, f.buffer_mut(), &confirm, &mut vex, theme);
                assert!(ch >= 1 && ch <= h);
            })
            .unwrap();
            let text = buffer_text(term.backend().buffer());
            assert!(text.contains("[y] run"), "size {w}x{h}: confirm [y]");
            assert!(text.contains("[n] cancel"), "size {w}x{h}: confirm [n]");

            // Summary card
            let card = SummaryCard {
                summary: "Fixed nginx start: removed stray semicolon in config.".to_string(),
                details: vec!["Restarted nginx.service.".to_string()],
                next_step: None,
                steps_count: 3,
                tool_counts: vec![("logs".to_string(), 1), ("bash".to_string(), 2)],
                elapsed_ms: 4200,
                trace_id: 12,
                ctx_saved_bytes: 49_152,
            };
            let lines = summary_lines(&card, w);
            assert!(lines.len() >= 3 && lines.len() <= 8);
        }
    }
}
