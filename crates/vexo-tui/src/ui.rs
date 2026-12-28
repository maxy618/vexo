use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use vexo_protocol::{RiskLevel, SummaryCard, TodoItem, TodoStatus, ToolBadge, UpdateInfo};

use crate::text::{ellipsis_frame, spinner_frame, truncate_width, wrap_text};
use crate::theme::Theme;

pub const PLACEHOLDER_INPUT: &str = "Describe a Linux problem or ask anything...";
pub const INPUT_HINT: &str = "enter send · esc exit";
pub const INPUT_HINT_NARROW: &str = "enter · esc";
pub const WORKING_HINT: &str = "ctrl+o details · esc cancel";
pub const WORKING_HINT_NARROW: &str = "esc cancel";
pub const CONFIRM_TITLE: &str = "Confirmation required";
pub const CONFIRM_HINT: &str = "[y] run  [s] command  [n] cancel";
pub const UPDATE_HINT: &str = "[y] update  [n] skip";
pub const UPDATE_DONE: &str = "Updated. Restart vexo to use the new version.";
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
}

#[derive(Debug, Clone)]
pub struct UpdateView {
    pub info: UpdateInfo,
    pub installing: bool,
    pub result: Option<Result<String, String>>,
    pub tick: u64,
}

#[derive(Debug, Clone)]
pub struct ApiKeyView {
    pub input: String,
    pub cursor: usize,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct InputView {
    pub text: String,
    pub cursor: usize,
}

pub fn render_input(area: Rect, buf: &mut Buffer, view: &InputView, theme: Theme) -> u16 {
    let inner_w = area.width.saturating_sub(4) as usize;
    let wrapped = wrap_with_cursor(&view.text, view.cursor, inner_w.max(8));
    let lines = wrapped.lines;

    let h = (lines.len() as u16 + 1).clamp(2, 5).min(area.height.max(2));
    let style = theme.text_style();
    buf.set_style(Rect::new(area.x, area.y, area.width, h), style);

    let bar_style = theme.accent_style();
    for (i, chunk) in lines.iter().enumerate().take((h - 1) as usize) {
        let y = area.y + i as u16;
        if i == 0 {
            buf.set_stringn(area.x, y, "┃ ", 2, bar_style);
            buf.set_stringn(area.x + 2, y, "› ", 2, theme.accent_style());
        } else {
            buf.set_stringn(area.x, y, "┃ ", 2, bar_style);
        }
        if view.text.is_empty() && i == 0 {
            buf.set_stringn(
                area.x + 4,
                y,
                truncate_width(PLACEHOLDER_INPUT, inner_w),
                inner_w,
                theme.dim_style(),
            );
        } else {
            buf.set_stringn(area.x + 4, y, chunk, inner_w, style);
        }
    }

    let hint_y = area.y + h - 1;
    let hint = if area.width >= 52 {
        INPUT_HINT
    } else {
        INPUT_HINT_NARROW
    };
    buf.set_stringn(
        area.x + 2,
        hint_y,
        truncate_width(hint, area.width.saturating_sub(2) as usize),
        area.width.saturating_sub(2) as usize,
        theme.muted_style(),
    );

    h
}

#[derive(Debug, Clone)]
pub struct UpdatePromptView {
    pub update: UpdateView,
}

pub fn render_update(area: Rect, buf: &mut Buffer, view: &UpdatePromptView, theme: Theme) -> u16 {
    let u = &view.update;
    let h: u16 = if u.installing || u.result.is_some() {
        3
    } else {
        2
    };
    let h = h.min(area.height.max(2));
    buf.set_style(Rect::new(area.x, area.y, area.width, h), theme.text_style());

    buf.set_stringn(area.x, area.y, "◆ ", 2, theme.accent_style());
    let title = format!("v{} available (current v{})", u.info.latest, u.info.current);
    buf.set_stringn(
        area.x + 2,
        area.y,
        truncate_width(&title, area.width.saturating_sub(2) as usize),
        area.width.saturating_sub(2) as usize,
        theme.accent_style(),
    );

    if let Some(res) = &u.result {
        let (icon, msg, st) = match res {
            Ok(v) => ("✓ ", format!("Updated to v{v}."), theme.success_style()),
            Err(e) => ("✗ ", format!("{UPDATE_FAILED}: {e}"), theme.error_style()),
        };
        buf.set_stringn(area.x, area.y + 1, icon, 2, st);
        buf.set_stringn(
            area.x + 2,
            area.y + 1,
            truncate_width(&msg, area.width.saturating_sub(2) as usize),
            area.width.saturating_sub(2) as usize,
            st,
        );
        if h >= 3 {
            buf.set_stringn(
                area.x + 2,
                area.y + 2,
                truncate_width("enter continue", area.width.saturating_sub(2) as usize),
                area.width.saturating_sub(2) as usize,
                theme.muted_style(),
            );
        }
    } else if u.installing {
        let sp = spinner_frame(u.tick);
        let msg = format!("{sp} {UPDATE_INSTALLING}");
        buf.set_stringn(
            area.x + 2,
            area.y + 1,
            truncate_width(&msg, area.width.saturating_sub(2) as usize),
            area.width.saturating_sub(2) as usize,
            theme.warning_style(),
        );
    } else {
        buf.set_stringn(
            area.x + 2,
            area.y + 1,
            truncate_width(UPDATE_HINT, area.width.saturating_sub(2) as usize),
            area.width.saturating_sub(2) as usize,
            theme.muted_style(),
        );
    }

    h
}

pub fn render_api_key(area: Rect, buf: &mut Buffer, view: &ApiKeyView, theme: Theme) -> u16 {
    let h = 3u16;
    buf.set_style(Rect::new(area.x, area.y, area.width, h), theme.text_style());

    buf.set_stringn(area.x, area.y, "◇ ", 2, theme.warning_style());
    buf.set_stringn(
        area.x + 2,
        area.y,
        truncate_width(API_KEY_TITLE, area.width.saturating_sub(2) as usize),
        area.width.saturating_sub(2) as usize,
        theme.warning_style(),
    );

    let masked: String = "•".repeat(view.input.chars().count());
    buf.set_stringn(area.x, area.y + 1, "┃ ", 2, theme.accent_style());
    if view.input.is_empty() {
        buf.set_stringn(
            area.x + 2,
            area.y + 1,
            truncate_width(API_KEY_HINT, area.width.saturating_sub(2) as usize),
            area.width.saturating_sub(2) as usize,
            theme.dim_style(),
        );
    } else {
        buf.set_stringn(
            area.x + 2,
            area.y + 1,
            &masked,
            area.width.saturating_sub(2) as usize,
            theme.text_style(),
        );
    }

    if let Some(err) = &view.error {
        buf.set_stringn(
            area.x + 2,
            area.y + 2,
            truncate_width(err, area.width.saturating_sub(2) as usize),
            area.width.saturating_sub(2) as usize,
            theme.error_style(),
        );
    } else {
        let hint = truncate_width(API_KEY_HINT, area.width.saturating_sub(2) as usize);
        buf.set_stringn(
            area.x + 2,
            area.y + 2,
            &hint,
            area.width.saturating_sub(2) as usize,
            theme.muted_style(),
        );
    }

    h
}

pub fn render_working(area: Rect, buf: &mut Buffer, view: &WorkingView, theme: Theme) -> u16 {
    let max_h = area.height.saturating_sub(2).clamp(4, 8);
    let w = area.width as usize;
    buf.set_style(
        Rect::new(area.x, area.y, area.width, max_h),
        theme.text_style(),
    );

    let mut row: u16 = 0;

    let ellip = ellipsis_frame(view.tick);
    let lead = if view.thinking_active {
        spinner_frame(view.tick)
    } else {
        "●"
    };
    let header = if view.thinking_active {
        format!("{lead} thinking{ellip}")
    } else {
        format!("{lead} vexo")
    };
    buf.set_stringn(area.x, area.y + row, "┃ ", 2, theme.accent_style());
    buf.set_stringn(
        area.x + 2,
        area.y + row,
        truncate_width(&header, w.saturating_sub(2)),
        w.saturating_sub(2),
        theme.accent_style(),
    );
    row += 1;

    let reserved_hint_row: u16 = 1;

    // Minimal live todo strip when a multi-step checklist is active
    if !view.todos.is_empty() && row < max_h.saturating_sub(reserved_hint_row) {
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
        let label = match active {
            Some(item) => format!(
                "todo {done_n}/{} · {}",
                view.todos.len(),
                truncate_width(&item.title, w.saturating_sub(22))
            ),
            None => format!("todo {done_n}/{} · all done", view.todos.len()),
        };
        buf.set_stringn(area.x, area.y + row, "┃ ", 2, theme.accent_style());
        buf.set_stringn(
            area.x + 2,
            area.y + row,
            truncate_width(&label, w.saturating_sub(2)),
            w.saturating_sub(2),
            theme.muted_style(),
        );
        row += 1;

        if view.show_details {
            for item in view.todos.iter().take(4) {
                if row >= max_h.saturating_sub(reserved_hint_row) {
                    break;
                }
                let (sym, st) = match item.status {
                    TodoStatus::Done => ("✓", theme.success_style()),
                    TodoStatus::InProgress => ("●", theme.accent_style()),
                    TodoStatus::Pending => ("○", theme.muted_style()),
                    TodoStatus::Skipped => ("·", theme.dim_style()),
                };
                buf.set_stringn(area.x, area.y + row, "┃ ", 2, theme.accent_style());
                buf.set_stringn(area.x + 4, area.y + row, sym, 2, st);
                buf.set_stringn(
                    area.x + 6,
                    area.y + row,
                    truncate_width(&item.title, w.saturating_sub(8)),
                    w.saturating_sub(8),
                    st,
                );
                row += 1;
            }
        }
    }

    let thought_raw = view
        .thinking
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("");
    let thought = truncate_width(thought_raw.trim(), w.saturating_sub(4));
    if !thought.is_empty() && row < max_h.saturating_sub(reserved_hint_row) {
        buf.set_stringn(area.x, area.y + row, "┃ ", 2, theme.accent_style());
        buf.set_stringn(
            area.x + 4,
            area.y + row,
            &thought,
            w.saturating_sub(4),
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

    let remaining = max_h.saturating_sub(row + reserved_hint_row);

    for step in &visible_steps {
        if row >= max_h.saturating_sub(reserved_hint_row) {
            break;
        }
        let (mark, mark_style) = match &step.status {
            StepStatus::Running => (spinner_frame(view.tick), theme.warning_style()),
            StepStatus::Done { ok: true, .. } => ("✓", theme.success_style()),
            StepStatus::Done { ok: false, .. } => ("✗", theme.error_style()),
        };
        buf.set_stringn(area.x, area.y + row, "┃ ", 2, theme.accent_style());
        buf.set_stringn(area.x + 2, area.y + row, mark, 2, mark_style);
        let badge = step.tool.label();
        buf.set_stringn(
            area.x + 4,
            area.y + row,
            badge,
            badge.len(),
            theme.accent_style(),
        );
        let intent_x = 4 + badge.len() + 2;
        let avail = w.saturating_sub(intent_x);
        let intent = truncate_width(&step.intent, avail);
        buf.set_stringn(
            area.x + intent_x as u16,
            area.y + row,
            &intent,
            avail,
            theme.text_style(),
        );
        row += 1;

        if view.show_details
            && remaining > visible_steps.len() as u16 + 1
            && let Some(cmd) = &step.command
            && row < max_h.saturating_sub(reserved_hint_row)
        {
            let cmd_text = truncate_width(cmd, w.saturating_sub(6));
            buf.set_stringn(area.x + 4, area.y + row, "$ ", 2, theme.muted_style());
            buf.set_stringn(
                area.x + 6,
                area.y + row,
                &cmd_text,
                w.saturating_sub(6),
                theme.muted_style(),
            );
            row += 1;
        }
    }

    let hint_y = area.y + row.min(max_h.saturating_sub(1));
    let hint = if area.width >= 54 {
        WORKING_HINT
    } else {
        WORKING_HINT_NARROW
    };
    buf.set_stringn(
        area.x + 2,
        hint_y,
        truncate_width(hint, w.saturating_sub(2)),
        w.saturating_sub(2),
        theme.muted_style(),
    );

    (row + 1).clamp(3, max_h)
}

pub fn render_confirm(area: Rect, buf: &mut Buffer, view: &ConfirmView, theme: Theme) -> u16 {
    let max_h = area.height.saturating_sub(2).clamp(4, 8);
    let w = area.width as usize;
    buf.set_style(
        Rect::new(area.x, area.y, area.width, max_h),
        theme.text_style(),
    );

    let mut lines: Vec<Line<'static>> = Vec::new();
    let _ = view.risk;
    lines.push(Line::from(vec![
        Span::styled("⚠ ", theme.warning_style()),
        Span::styled(CONFIRM_TITLE.to_string(), theme.warning_style()),
    ]));

    let intent_wrapped = wrap_text(&view.intent, w.saturating_sub(4));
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
                    Span::styled(truncate_width(l, w.saturating_sub(4)), st),
                ]));
            }
        } else {
            let cmd_wrapped = wrap_text(&view.command, w.saturating_sub(6));
            for l in cmd_wrapped.into_iter().take(2) {
                lines.push(Line::from(vec![
                    Span::styled("│ ", theme.accent_style()),
                    Span::styled("$ ", theme.muted_style()),
                    Span::styled(l, theme.muted_style()),
                ]));
            }
        }
    }

    let hint = truncate_width(CONFIRM_HINT, w.saturating_sub(2));
    lines.push(Line::from(vec![
        Span::raw("  "),
        Span::styled(hint, theme.accent_style()),
    ]));

    let total = lines.len().min(max_h as usize) as u16;
    for (i, line) in lines.into_iter().take(total as usize).enumerate() {
        buf.set_line(area.x, area.y + i as u16, &line, area.width);
    }
    total.max(1)
}

fn steps_label(n: usize) -> &'static str {
    if n == 1 { "step" } else { "steps" }
}

pub fn summary_lines(card: &SummaryCard, width: u16) -> Vec<Line<'static>> {
    let theme = Theme::dark();
    let w = width.max(24) as usize;
    let mut lines = Vec::new();

    let secs = format!("{:.1}s", card.elapsed_ms as f64 / 1000.0);
    lines.push(Line::from(vec![
        Span::styled("◆ ", theme.accent_style()),
        Span::styled("vexo", theme.accent_style()),
        Span::styled(format!(" · done ({secs})"), theme.muted_style()),
    ]));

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

    #[test]
    fn renders_all_phases_cleanly_across_terminal_sizes() {
        let theme = Theme::dark();
        for &(w, h) in SIZES {
            // Update prompt (2 choices only)
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            let update = UpdatePromptView {
                update: UpdateView {
                    info: UpdateInfo {
                        current: "0.0.2".to_string(),
                        latest: "0.0.3".to_string(),
                        release_url: "https://github.com/maxy618/vexo/releases/tag/v0.0.3"
                            .to_string(),
                        asset_url: None,
                        checksums_url: None,
                    },
                    installing: false,
                    result: None,
                    tick: 1,
                },
            };
            term.draw(|f| {
                let area = f.area();
                let uh = render_update(area, f.buffer_mut(), &update, theme);
                assert!((2..=3).contains(&uh));
            })
            .unwrap();
            let text = buffer_text(term.backend().buffer());
            assert!(text.contains("0.0.3"), "size {w}x{h}: missing version");
            assert!(
                text.contains("[y] update"),
                "size {w}x{h}: missing [y] update"
            );
            assert!(text.contains("[n] skip"), "size {w}x{h}: missing [n] skip");
            assert!(
                !text.contains("[t]"),
                "size {w}x{h}: hide-today option must not exist"
            );

            // Empty input shows dimmed placeholder
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            let empty_input = InputView {
                text: String::new(),
                cursor: 0,
            };
            term.draw(|f| {
                let area = f.area();
                let ih = render_input(area, f.buffer_mut(), &empty_input, theme);
                assert!((2..=5).contains(&ih));
            })
            .unwrap();
            let text = buffer_text(term.backend().buffer());
            assert!(
                text.contains("Describe a Linux"),
                "size {w}x{h}: placeholder missing"
            );

            // Input phase with text
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            let input = InputView {
                text: "Check nginx logs and fix".to_string(),
                cursor: 10,
            };
            term.draw(|f| {
                let area = f.area();
                let ih = render_input(area, f.buffer_mut(), &input, theme);
                assert!((2..=5).contains(&ih));
            })
            .unwrap();
            let text = buffer_text(term.backend().buffer());
            assert!(text.contains("Check nginx"));

            // Working phase with live todo + steps
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            let mut working = WorkingView::new("fix nginx".to_string());
            working.thinking = "checking recent terminal logs and nginx config".to_string();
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
            });
            working.steps.push(StepView {
                id: 2,
                tool: ToolBadge::Bash,
                intent: "Checking nginx syntax".to_string(),
                command: Some("nginx -t".to_string()),
                status: StepStatus::Running,
            });
            term.draw(|f| {
                let area = f.area();
                let wh = render_working(area, f.buffer_mut(), &working, theme);
                assert!(wh <= 8 && wh <= h);
            })
            .unwrap();
            let text = buffer_text(term.backend().buffer());
            assert!(
                text.contains("todo 1/2"),
                "size {w}x{h}: todo strip missing"
            );
            assert!(text.contains("logs"));
            assert!(text.contains("bash"));

            // Confirm phase with diff preview
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            let confirm = ConfirmView {
                intent: "Remove stray semicolon in nginx.conf".to_string(),
                command: "edit_file /etc/nginx/nginx.conf".to_string(),
                diff_preview: Some("- L14: server_name foo;;\n+ L14: server_name foo;".to_string()),
                show_command: true,
                risk: RiskLevel::Mutating,
            };
            term.draw(|f| {
                let area = f.area();
                let ch = render_confirm(area, f.buffer_mut(), &confirm, theme);
                assert!((1..=8).contains(&ch));
            })
            .unwrap();
            let text = buffer_text(term.backend().buffer());
            assert!(
                text.contains("[y] run"),
                "size {w}x{h}: confirm [y] missing"
            );
            assert!(
                text.contains("[n] cancel"),
                "size {w}x{h}: confirm [n] missing"
            );

            // Summary card with Context Mode chip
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
            assert!(lines.len() >= 3);
            assert!(lines.len() <= 8);
        }
    }
}
