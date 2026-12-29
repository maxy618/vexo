use std::time::Instant;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use vexo_fx::shaders::{
    aurora_text, completion_ripple, keystroke_accent, mood_aurora, mood_color, rail_color,
    rail_style_on, render_gradient_progress_bar,
};
use vexo_fx::{MascotMood, MascotTier, Rgba, VexEngine, stage_layout};
use vexo_protocol::{RiskLevel, SummaryCard, TodoItem, TodoStatus, ToolBadge, UpdateInfo};

use crate::text::{
    clean_inline_markdown, ellipsis_frame, spinner_frame, str_width, truncate_width, wrap_text,
};
use crate::theme::Theme;

pub const PLACEHOLDER_INPUT: &str = "Describe a Linux problem or ask anything...";
pub const PLACEHOLDER_FOLLOWUP: &str = "Anything else? Ask a follow-up or press Esc to exit...";
pub const INPUT_HINT: &str = "←→ move · enter send · @ skills · esc exit";
pub const INPUT_HINT_NARROW: &str = "enter · @ · esc";
pub const INPUT_POPUP_HINT: &str = "↑↓ select · tab/enter insert · esc close";
pub const INPUT_POPUP_HINT_NARROW: &str = "↑↓ · tab · esc";
pub const WORKING_HINT: &str = "enter queue · 2x steer · ctrl+o inspect · esc cancel";
pub const WORKING_HINT_NARROW: &str = "ctrl+o · esc";
pub const WORKING_POPUP_HINT: &str = "↑↓ select · tab/enter insert · esc close";
pub const WORKING_INSPECT_HINT: &str = "↑↓ scroll · ctrl+o compact · esc cancel";
pub const WORKING_INSPECT_HINT_NARROW: &str = "↑↓ · ctrl+o · esc";
pub const CONFIRM_TITLE: &str = "Confirmation required";
pub const CONFIRM_HINT: &str = "←→ choose · enter confirm · esc cancel";
pub const CONFIRM_GUIDE_HINT: &str = "enter send guidance · esc back";
pub const UPDATE_HINT: &str = "[y] update  [n] skip";
pub const UPDATE_FAILED: &str = "Update failed";
pub const UPDATE_INSTALLING: &str = "Downloading and verifying SHA256...";
pub const API_KEY_TITLE: &str = "API key missing";
pub const API_KEY_HINT: &str = "sk-or-v1-... (stored locally with 0600 permissions)";
pub const API_KEY_FOOTER: &str = "enter save · esc exit";

const QUICK_SKILLS: &[(&str, &str)] = &[
    ("@pptx", "Slides"),
    ("@docx", "Word"),
    ("@pdf", "PDF"),
    ("@media", "Media"),
    ("@systemd-ops", "Systemd"),
    ("@net-debug", "Network"),
    ("@data", "Data"),
    ("@linux-rescue", "Rescue"),
    ("@sec-audit", "SecAudit"),
    ("@screen", "Desktop"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConfirmChoice {
    #[default]
    Yes,
    Guide,
    Cancel,
}

impl ConfirmChoice {
    pub fn index(self) -> u8 {
        match self {
            Self::Yes => 0,
            Self::Guide => 1,
            Self::Cancel => 2,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            Self::Yes => Self::Cancel,
            Self::Guide => Self::Yes,
            Self::Cancel => Self::Guide,
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Yes => Self::Guide,
            Self::Guide => Self::Cancel,
            Self::Cancel => Self::Yes,
        }
    }
}

impl From<ConfirmChoice> for vexo_fx::ConfirmBias {
    fn from(choice: ConfirmChoice) -> Self {
        match choice {
            ConfirmChoice::Yes => vexo_fx::ConfirmBias::Approve,
            ConfirmChoice::Guide => vexo_fx::ConfirmBias::Guide,
            ConfirmChoice::Cancel => vexo_fx::ConfirmBias::Cancel,
        }
    }
}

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AtCandidate {
    pub mention: String,
    pub title: String,
    pub kind: &'static str,
}

#[derive(Debug, Clone, Default)]
pub struct AtPopupState {
    pub items: Vec<AtCandidate>,
    pub selected: usize,
    pub scroll: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InspectorTone {
    Accent,
    Text,
    Success,
    Error,
    Muted,
    Dim,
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
    pub composer: String,
    pub composer_cursor: usize,
    pub composer_popup: AtPopupState,
    pub known_mentions: Vec<String>,
    pub queued: Vec<String>,
    pub inspector_scroll: Option<usize>,
    pub loaded_skills: Vec<String>,
    pub active_skill_banner: Option<(String, bool)>,
    pub contract_criteria: Vec<String>,
    pub bridge_notes: Vec<(usize, String)>,
    pub status_flash: Option<String>,
    pub pending_confirm: Option<ConfirmView>,
    pub model_label: String,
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
            composer: String::new(),
            composer_cursor: 0,
            composer_popup: AtPopupState::default(),
            known_mentions: Vec::new(),
            queued: Vec::new(),
            inspector_scroll: None,
            loaded_skills: Vec::new(),
            active_skill_banner: None,
            contract_criteria: Vec::new(),
            bridge_notes: Vec::new(),
            status_flash: None,
            pending_confirm: None,
            model_label: String::new(),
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
    pub selected: ConfirmChoice,
    pub guiding: bool,
    pub guide_input: String,
    pub guide_cursor: usize,
    pub tick: u64,
    pub time: f32,
}

impl ConfirmView {
    pub fn new(
        intent: String,
        command: String,
        risk: RiskLevel,
        diff_preview: Option<String>,
    ) -> Self {
        Self {
            intent,
            command,
            diff_preview,
            show_command: true,
            risk,
            selected: ConfirmChoice::Yes,
            guiding: false,
            guide_input: String::new(),
            guide_cursor: 0,
            tick: 0,
            time: 0.0,
        }
    }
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
    pub popup: AtPopupState,
    pub known_mentions: Vec<String>,
    pub is_followup: bool,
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
    pub content_x: u16,
    pub input_start_row: u16,
    pub tier: MascotTier,
    pub has_header: bool,
}

fn brand_blue_stops(pal: vexo_fx::FxPalette) -> [Rgba; 3] {
    [pal.accent, pal.web, Rgba::from_rgb(138, 226, 255)]
}

pub fn sky_bleed_rows(area_h: u16, tier: MascotTier) -> u16 {
    if tier == MascotTier::Full && area_h >= 14 {
        1
    } else {
        0
    }
}

pub fn api_key_height(term_w: u16, term_h: u16) -> u16 {
    let tier = vexo_fx::tier_for_width(term_w);
    let bleed = sky_bleed_rows(term_h, tier);
    let min_stage_h = match tier {
        MascotTier::Full => 12.min(term_h.saturating_sub(bleed).max(3)),
        MascotTier::Compact => 7.min(term_h.saturating_sub(bleed).max(3)),
        _ => 4,
    };
    let ch = 4u16
        .max(min_stage_h)
        .min(term_h.saturating_sub(bleed).max(3));
    (ch + bleed).min(term_h.max(3))
}

pub fn api_key_cursor_pos(term_w: u16, term_h: u16, cursor: usize) -> (u16, u16) {
    let w = term_w.max(20);
    let h = term_h.max(6);
    let probe = Rect::new(0, 0, w, h);
    let (content, _, tier) = stage_layout(probe);
    let bleed = sky_bleed_rows(h, tier);
    let cx = (content.x + 4 + cursor.min(content.width.saturating_sub(6) as usize) as u16)
        .min(content.x + content.width.saturating_sub(2));
    (cx, bleed + 2)
}

pub fn split_mentions_for_pill(
    line: &str,
    known_mentions: &[String],
) -> Vec<(String, Option<String>)> {
    if known_mentions.is_empty() || !line.contains('@') {
        return vec![(line.to_string(), None)];
    }
    let mut out: Vec<(String, Option<String>)> = Vec::new();
    let mut buf = String::new();
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '@' {
            let prev_ok = i == 0 || !chars[i - 1].is_ascii_alphanumeric();
            if prev_ok {
                let mut j = i + 1;
                while j < chars.len()
                    && (chars[j].is_ascii_alphanumeric() || chars[j] == '-' || chars[j] == '_')
                {
                    j += 1;
                }
                if j > i + 1 {
                    let token: String = chars[i..j].iter().collect();
                    let slug = token.trim_start_matches('@').to_ascii_lowercase();
                    let trailing_email = j + 1 < chars.len()
                        && chars[j] == '.'
                        && chars[j + 1].is_ascii_alphabetic();
                    if !trailing_email
                        && known_mentions.iter().any(|k| k.eq_ignore_ascii_case(&slug))
                    {
                        if !buf.is_empty() {
                            out.push((std::mem::take(&mut buf), None));
                        }
                        out.push((token, Some(slug)));
                        i = j;
                        continue;
                    }
                }
            }
        }
        buf.push(chars[i]);
        i += 1;
    }
    if !buf.is_empty() {
        out.push((buf, None));
    }
    if out.is_empty() {
        out.push((String::new(), None));
    }
    out
}

pub fn render_input_line_with_pills(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    line: &str,
    max_w: usize,
    known_mentions: &[String],
    theme: Theme,
) {
    render_input_line_with_pills_on_bg(buf, x, y, line, max_w, known_mentions, theme, Color::Reset);
}

#[allow(clippy::too_many_arguments)]
fn render_input_line_with_pills_on_bg(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    line: &str,
    max_w: usize,
    known_mentions: &[String],
    theme: Theme,
    base_bg: Color,
) {
    let segments = split_mentions_for_pill(line, known_mentions);
    let mut col = 0usize;
    for (seg, maybe_mention) in segments {
        if col >= max_w {
            break;
        }
        let rem = max_w - col;
        let seg_w = str_width(&seg);
        if seg_w == 0 {
            continue;
        }
        let st = match maybe_mention {
            Some(slug) => theme.mention_pill_style(&slug),
            None => theme.text_style().bg(base_bg),
        };
        buf.set_stringn(x + col as u16, y, &seg, rem, st);
        col += seg_w.min(rem);
    }
}

pub fn render_at_popup(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    width: u16,
    max_rows: u16,
    popup: &AtPopupState,
    theme: Theme,
) -> u16 {
    if popup.items.is_empty() || max_rows == 0 || width < 8 {
        return 0;
    }
    let visible = (max_rows as usize).min(popup.items.len());
    let start = popup.scroll.min(popup.items.len().saturating_sub(visible));
    let scrollable = popup.items.len() > visible;
    let has_bar = scrollable && width >= 14;
    let row_w = if has_bar {
        width.saturating_sub(2).max(6)
    } else {
        width
    } as usize;
    let bar_x = x + width.saturating_sub(1);
    let total_rows = visible as u16;

    for (vi, item) in popup.items.iter().enumerate().skip(start).take(visible) {
        let row = (vi - start) as u16;
        let ry = y + row;
        let selected = vi == popup.selected;
        let marker = if selected { "▸ " } else { "  " };
        let row_style = if selected {
            theme.popup_selected_style()
        } else {
            theme.popup_row_style()
        };
        for cx in 0..width {
            buf[(x + cx, ry)].set_symbol(" ").set_style(row_style);
        }
        let mention_w = str_width(&item.mention).min(row_w.saturating_sub(2));
        buf.set_stringn(x, ry, marker, 2, row_style);
        let mention_st = if selected {
            row_style
        } else {
            theme
                .mention_pill_style(item.mention.trim_start_matches('@'))
                .bg(theme.surface_elevated)
        };
        buf.set_stringn(x + 2, ry, &item.mention, mention_w, mention_st);
        let meta_x = 2 + mention_w + 1;
        if meta_x + 4 < row_w {
            let desc = if item.title.is_empty() {
                item.kind.to_string()
            } else {
                format!("· {}", item.title)
            };
            let avail = row_w.saturating_sub(meta_x);
            let st = if selected {
                row_style
            } else {
                theme.popup_meta_style()
            };
            buf.set_stringn(
                x + meta_x as u16,
                ry,
                truncate_width(&desc, avail),
                avail,
                st,
            );
        }
        if has_bar {
            let max_start = popup.items.len().saturating_sub(visible).max(1);
            let thumb_row = if total_rows <= 1 {
                0u16
            } else {
                ((start * (total_rows as usize - 1) + max_start / 2) / max_start) as u16
            };
            let (glyph, st) = if row == thumb_row {
                ("┃", theme.accent_style().bg(theme.surface_elevated))
            } else {
                ("│", theme.dim_style().bg(theme.surface_elevated))
            };
            buf.set_stringn(bar_x, ry, glyph, 1, st);
        }
    }
    total_rows
}

fn panel_cell_bg(
    row: u16,
    body_rows: u16,
    rel_x: u16,
    mood: MascotMood,
    pal: vexo_fx::FxPalette,
) -> Color {
    let t = if body_rows <= 1 {
        0.0
    } else {
        (row as f32 / (body_rows - 1) as f32).clamp(0.0, 1.0)
    };
    let mut top = Rgba::from_rgb(19, 27, 42);
    let bot = Rgba::from_rgb(11, 16, 25);
    if rel_x <= 5 {
        let falloff = (1.0 - rel_x as f32 / 6.0).clamp(0.0, 1.0);
        top = top.lerp(mood_color(mood, pal), 0.12 * falloff);
    }
    top.lerp(bot, t).to_color()
}

fn paint_preserve_bg(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    text: &str,
    max_w: usize,
    fg: Color,
    mods: Modifier,
) {
    if max_w == 0 || text.is_empty() || y >= buf.area.y + buf.area.height {
        return;
    }
    let max_x = (buf.area.x + buf.area.width).min(x + max_w as u16);
    let mut cx = x;
    for ch in text.chars() {
        let mut b = [0u8; 4];
        let s = ch.encode_utf8(&mut b);
        let cw = str_width(s);
        if cw == 0 {
            continue;
        }
        if cx + cw as u16 > max_x {
            break;
        }
        let bg = buf[(cx, y)].bg;
        buf.set_stringn(
            cx,
            y,
            s,
            cw,
            Style::default().fg(fg).bg(bg).add_modifier(mods),
        );
        cx += cw as u16;
    }
}

fn draw_hotkey_footer(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    hint: &str,
    max_w: usize,
    bg_override: Option<Color>,
    theme: Theme,
) {
    if max_w == 0 || hint.is_empty() || y >= buf.area.y + buf.area.height {
        return;
    }
    let key_col = Color::Rgb(132, 224, 255);
    let mut cx = x;
    let max_x = (buf.area.x + buf.area.width).min(x + max_w as u16);
    let cell_bg = |buf: &Buffer, col: u16| bg_override.unwrap_or(buf[(col, y)].bg);
    for (i, seg) in hint.split(" · ").enumerate() {
        if cx >= max_x {
            break;
        }
        if i > 0 {
            let sep = " · ";
            let sw = str_width(sep) as u16;
            if cx + sw > max_x {
                break;
            }
            let bg = cell_bg(buf, cx);
            buf.set_stringn(
                cx,
                y,
                sep,
                sw as usize,
                Style::default().fg(theme.dim).bg(bg),
            );
            cx += sw;
        }
        let mut parts = seg.splitn(2, ' ');
        let key = parts.next().unwrap_or("");
        let desc = parts.next();
        let rem = max_x.saturating_sub(cx) as usize;
        if rem == 0 {
            break;
        }
        let key_s = truncate_width(key, rem);
        let kw = str_width(&key_s) as u16;
        if kw > 0 {
            let bg = cell_bg(buf, cx);
            buf.set_stringn(
                cx,
                y,
                &key_s,
                kw as usize,
                Style::default()
                    .fg(key_col)
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            );
            cx += kw;
        }
        if let Some(d) = desc {
            let rem2 = max_x.saturating_sub(cx) as usize;
            if rem2 >= 2 {
                let bg = cell_bg(buf, cx);
                buf.set_stringn(cx, y, " ", 1, Style::default().fg(theme.dim).bg(bg));
                cx += 1;
                let rem3 = max_x.saturating_sub(cx) as usize;
                let ds = truncate_width(d, rem3);
                let dw = str_width(&ds) as u16;
                if dw > 0 {
                    let bg2 = cell_bg(buf, cx);
                    buf.set_stringn(
                        cx,
                        y,
                        &ds,
                        dw as usize,
                        Style::default().fg(theme.muted).bg(bg2),
                    );
                    cx += dw;
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_card_shell(
    buf: &mut Buffer,
    panel: Rect,
    title: &str,
    title_stops: [Rgba; 3],
    right_meta: &str,
    footer_hint: &str,
    time: f32,
    mood: MascotMood,
    pal: vexo_fx::FxPalette,
    theme: Theme,
) {
    if panel.width < 6 || panel.height < 3 {
        return;
    }
    let x0 = panel.x;
    let x1 = panel.x + panel.width - 1;
    let y0 = panel.y;
    let y1 = panel.y + panel.height - 1;

    // Fill layered surfaces: header bar + vertical obsidian gradient with left aurora bloom + footer bar.
    for cx in x0 + 1..x1 {
        buf[(cx, y0)]
            .set_symbol(" ")
            .set_style(theme.header_style());
    }
    let body_rows = panel.height.saturating_sub(2);
    for y in y0 + 1..y1 {
        let r = y - (y0 + 1);
        for cx in x0 + 1..x1 {
            let bg = panel_cell_bg(r, body_rows, cx - x0, mood, pal);
            buf[(cx, y)]
                .set_symbol(" ")
                .set_style(Style::default().fg(theme.text).bg(bg));
        }
    }
    for cx in x0 + 1..x1 {
        buf[(cx, y1)]
            .set_symbol(" ")
            .set_style(theme.header_style());
    }

    // Rounded corners + animated aurora top border sheen + flowing left spine.
    let corner_tl = Style::default()
        .fg(title_stops[0].to_color())
        .bg(theme.surface_header)
        .add_modifier(Modifier::BOLD);
    let corner_bl = Style::default()
        .fg(rail_color(0, body_rows.max(1), time, mood, pal))
        .bg(theme.surface_header)
        .add_modifier(Modifier::BOLD);
    let corner_st = Style::default()
        .fg(pal.accent.to_color())
        .bg(theme.surface_header)
        .add_modifier(Modifier::BOLD);
    let top_border_st = Style::default()
        .fg(theme.border_dim)
        .bg(theme.surface_header);
    let bot_border_st = Style::default()
        .fg(theme.border_dim)
        .bg(theme.surface_header);
    buf[(x0, y0)].set_symbol("╭").set_style(corner_tl);
    buf[(x1, y0)].set_symbol("╮").set_style(top_border_st);
    buf[(x0, y1)].set_symbol("╰").set_style(corner_bl);
    buf[(x1, y1)].set_symbol("╯").set_style(bot_border_st);
    let border_base = Rgba::from_color(theme.border_dim);
    for cx in x0 + 1..x1 {
        let dist = (cx - x0) as f32;
        let edge = (-dist / 14.0).exp();
        let wave = 0.5 + 0.5 * (dist * 0.22 - time * 1.8).sin();
        let glow = (edge * 0.78 + wave * 0.18).clamp(0.0, 0.88);
        let tint = title_stops[0].lerp(title_stops[1], wave);
        let top_fg = border_base.lerp(tint, glow).to_color();
        buf[(cx, y0)]
            .set_symbol("─")
            .set_style(Style::default().fg(top_fg).bg(theme.surface_header));
        buf[(cx, y1)].set_symbol("─").set_style(bot_border_st);
    }

    for r in 0..body_rows {
        let y = y0 + 1 + r;
        let rail_bg = buf[(x0, y)].bg;
        buf[(x0, y)].set_symbol("┃").set_style(rail_style_on(
            r,
            body_rows.max(1),
            time,
            mood,
            pal,
            rail_bg,
        ));
        buf[(x1, y)].set_symbol("│").set_style(theme.border_style());
    }

    // Right-aligned metadata pill chip on top header bar (only when header has comfortable room).
    let show_meta = panel.width >= 46 && !right_meta.is_empty();
    let mut meta_w = 0usize;
    let inner_w = panel.width.saturating_sub(4) as usize;
    if inner_w > 0 && !title.is_empty() {
        buf.set_stringn(x0 + 2, y0, "◆ ", 2, corner_st);
        let max_title = inner_w.saturating_sub(2);
        meta_w = if show_meta {
            str_width(right_meta)
                .min(panel.width.saturating_sub(24) as usize)
                .min(max_title / 2 + 2)
        } else {
            0
        };
        let gap = usize::from(meta_w > 0);
        let title_budget = max_title.saturating_sub(meta_w + gap);
        if title_budget > 0 {
            aurora_text(
                buf,
                (x0 + 4, y0),
                title,
                title_budget,
                title_stops,
                time,
                true,
            );
        }
    }

    if show_meta && meta_w > 0 {
        let meta_clean = truncate_width(right_meta, meta_w);
        let chip = format!(" {meta_clean} ");
        let cw = str_width(&chip).min(panel.width.saturating_sub(4) as usize);
        if cw > 0 {
            let mx = x1.saturating_sub(cw as u16 + 1);
            let low = right_meta.to_ascii_lowercase();
            let (fg, bg) = if low.contains("confirm") {
                (theme.warning, Color::Rgb(58, 40, 14))
            } else if low.contains("follow-up") {
                (theme.accent, Color::Rgb(16, 44, 62))
            } else {
                (Color::Rgb(180, 204, 232), Color::Rgb(26, 38, 56))
            };
            buf.set_stringn(
                mx,
                y0,
                truncate_width(&chip, cw),
                cw,
                Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD),
            );
        }
    }

    // Footer hotkey strip embedded cleanly into bottom border bar.
    if panel.width >= 14 && !footer_hint.is_empty() {
        let avail = panel.width.saturating_sub(4) as usize;
        let hint = truncate_width(footer_hint, avail);
        let hw = str_width(&hint);
        if hw > 0 {
            let start = x0 + 2;
            let end = (start + hw as u16 + 2).min(x1.saturating_sub(1));
            for cx in start..end {
                buf[(cx, y1)]
                    .set_symbol(" ")
                    .set_style(Style::default().fg(theme.muted).bg(theme.surface_header));
            }
            draw_hotkey_footer(
                buf,
                start + 1,
                y1,
                &hint,
                end.saturating_sub(start + 1) as usize,
                Some(theme.surface_header),
                theme,
            );
        }
    }
}

pub fn compute_input_layout(term_w: u16, term_h: u16, text: &str, cursor: usize) -> InputLayout {
    compute_input_layout_with_popup(term_w, term_h, text, cursor, 0)
}

pub fn compute_input_layout_with_popup(
    term_w: u16,
    term_h: u16,
    text: &str,
    cursor: usize,
    popup_items: u16,
) -> InputLayout {
    let w = term_w.max(20);
    let h_avail = term_h.max(6);
    let probe = Rect::new(0, 0, w, h_avail);
    let (content, right, tier) = stage_layout(probe);
    let bleed = sky_bleed_rows(h_avail, tier);
    let left_w = content.width;
    let has_header = tier == MascotTier::Full && right.is_some();
    let inner_w = (left_w as usize).saturating_sub(6).max(8);
    let wrapped = wrap_with_cursor(text, cursor, inner_w);
    let input_start_row = bleed + 1;
    let max_h = h_avail.saturating_sub(1).max(4);
    let popup_h = popup_items.min(4);
    let desired = if has_header {
        (bleed + wrapped.lines.len() as u16 + 3 + popup_h).clamp(12, 14 + popup_h)
    } else {
        let min_compact = if tier == MascotTier::Compact { 8 } else { 4 };
        (bleed + wrapped.lines.len() as u16 + 2 + popup_h).clamp(min_compact, 8 + popup_h)
    };
    let height = desired.min(max_h);
    let cursor_x = (content.x + 4 + wrapped.cursor_col as u16)
        .min(content.x + content.width.saturating_sub(2));
    let cursor_y = (input_start_row + wrapped.cursor_row as u16).min(height.saturating_sub(2));
    InputLayout {
        height,
        cursor_x,
        cursor_y,
        left_w,
        content_x: content.x,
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
    let bleed = sky_bleed_rows(area.height, tier);
    let card_top = area.y + bleed;
    let lw = left.width as usize;
    let inner_w = lw.saturating_sub(6).max(8);
    let wrapped = wrap_with_cursor(&view.text, view.cursor, inner_w);
    let lines = &wrapped.lines;

    let has_header = tier == MascotTier::Full && right.is_some();
    let popup_rows = view.popup.items.len().min(4) as u16;
    let popup_open = popup_rows > 0;
    let desired = if has_header {
        let base = 12u16.max(bleed + lines.len() as u16 + 3);
        if popup_open {
            (base + popup_rows).min(14 + popup_rows)
        } else {
            base.clamp(12, 13)
        }
    } else {
        let min_h = if tier == MascotTier::Compact { 8 } else { 3 };
        (bleed + lines.len() as u16 + 2 + popup_rows).clamp(min_h, 8 + popup_rows)
    };
    let h = desired.min(area.height.max(3));
    let ch = h.saturating_sub(bleed).max(3);
    let panel = Rect::new(left.x, card_top, left.width, ch);
    let body_rows = ch.saturating_sub(2);

    let title = if view.model_label.is_empty() {
        "vexo".to_string()
    } else {
        format!("vexo · {}", view.model_label)
    };
    let footer_hint = if popup_open {
        if lw >= 52 {
            INPUT_POPUP_HINT
        } else if lw >= 24 {
            INPUT_POPUP_HINT_NARROW
        } else {
            ""
        }
    } else if lw >= 52 {
        INPUT_HINT
    } else if lw >= 22 {
        INPUT_HINT_NARROW
    } else {
        ""
    };
    draw_card_shell(
        buf,
        panel,
        &title,
        brand_blue_stops(pal),
        if view.is_followup {
            "follow-up · esc exit"
        } else {
            "@skills"
        },
        footer_hint,
        view.time,
        vex.mood,
        pal,
        theme,
    );

    let input_start = bleed + 1;
    let popup_reserved = if popup_open {
        popup_rows.min(body_rows.saturating_sub(2))
    } else {
        0
    };
    let max_input_lines = body_rows.saturating_sub(1 + popup_reserved).max(1) as usize;
    let shown_lines = lines.len().min(max_input_lines);
    let well_x = left.x + 1;
    let well_w = left.width.saturating_sub(2) as usize;

    // Tactile input well with subtle surface_input background across input rows (plus 1 padding line if room).
    let well_extra = if has_header && !popup_open && body_rows >= 9 {
        1u16
    } else {
        0
    };
    let well_rows = (shown_lines as u16 + well_extra).min(body_rows.saturating_sub(1));
    let well_bg = theme.surface_input;
    for r in 0..well_rows {
        let y = card_top + 1 + r;
        for cx in well_x..well_x + well_w as u16 {
            buf[(cx, y)]
                .set_symbol(" ")
                .set_style(theme.input_well_style());
        }
    }

    let rail_mood = vex.mood;
    for (i, chunk) in lines.iter().enumerate().take(shown_lines) {
        let y = input_start + i as u16;
        let r_st = rail_style_on(0, body_rows.max(1), view.time, rail_mood, pal, well_bg);
        buf.set_stringn(left.x, y, "┃ ", 2, r_st);
        if i == 0 {
            let chev_col = keystroke_accent(pal.accent, view.keystroke_glow);
            let chev_st = Style::default()
                .fg(chev_col)
                .bg(well_bg)
                .add_modifier(Modifier::BOLD);
            buf.set_stringn(left.x + 2, y, "› ", 2, chev_st);
        } else {
            buf.set_stringn(
                left.x + 2,
                y,
                "  ",
                2,
                Style::default().fg(well_bg).bg(well_bg),
            );
        }
        if view.text.is_empty() && i == 0 {
            let placeholder = if view.is_followup {
                PLACEHOLDER_FOLLOWUP
            } else {
                PLACEHOLDER_INPUT
            };
            buf.set_stringn(
                left.x + 4,
                y,
                truncate_width(placeholder, inner_w),
                inner_w,
                Style::default()
                    .fg(theme.muted)
                    .bg(well_bg)
                    .add_modifier(Modifier::ITALIC),
            );
        } else {
            render_input_line_with_pills_on_bg(
                buf,
                left.x + 4,
                y,
                chunk,
                inner_w,
                &view.known_mentions,
                theme,
                well_bg,
            );
        }
    }

    let mut next_row = 1 + shown_lines as u16 + well_extra;

    if popup_open && next_row < body_rows {
        let avail_popup = (body_rows - next_row).min(4);
        if avail_popup > 0 {
            let popup_w = lw.saturating_sub(4).max(8) as u16;
            render_at_popup(
                buf,
                left.x + 2,
                card_top + next_row,
                popup_w,
                avail_popup,
                &view.popup,
                theme,
            );
            next_row += popup_rows.min(avail_popup);
        }
    } else if has_header && next_row < body_rows {
        // Thin hairline divider preserving glass gradient bg
        let div_y = card_top + next_row;
        for cx in left.x + 1..left.x + left.width.saturating_sub(1) {
            let bg = buf[(cx, div_y)].bg;
            buf[(cx, div_y)]
                .set_symbol("─")
                .set_style(Style::default().fg(theme.border_dim).bg(bg));
        }
        next_row += 1;
    }

    // Rich startup / follow-up palette: clean 2-row @skill pills + live status strip + quick tips.
    if has_header && !popup_open && next_row < body_rows {
        for (row_i, chunk) in QUICK_SKILLS.chunks(5).enumerate() {
            if next_row >= body_rows.saturating_sub(1) {
                break;
            }
            let py = card_top + next_row;
            let preserve_bg = buf[(left.x + 2, py)].bg;
            if row_i == 0 {
                buf.set_stringn(
                    left.x + 2,
                    py,
                    "skills ",
                    7,
                    Style::default()
                        .fg(theme.muted)
                        .bg(preserve_bg)
                        .add_modifier(Modifier::BOLD),
                );
            } else {
                buf.set_stringn(
                    left.x + 2,
                    py,
                    "       ",
                    7,
                    Style::default().fg(theme.muted).bg(preserve_bg),
                );
            }
            let mut cx = left.x + 9;
            let limit = left.x + left.width.saturating_sub(2);
            for &(mention, _short) in chunk {
                let slug = mention.trim_start_matches('@');
                let pill = format!(" {mention} ");
                let pw = str_width(&pill) as u16;
                if cx + pw > limit {
                    break;
                }
                buf.set_stringn(cx, py, &pill, pw as usize, theme.mention_pill_style(slug));
                cx += pw + 1;
            }
            next_row += 1;
        }

        if next_row < body_rows {
            let div_y = card_top + next_row;
            for cx in left.x + 1..left.x + left.width.saturating_sub(1) {
                let bg = buf[(cx, div_y)].bg;
                buf[(cx, div_y)]
                    .set_symbol("─")
                    .set_style(Style::default().fg(theme.border_dim).bg(bg));
            }
            next_row += 1;
        }

        if next_row < body_rows {
            let status_y = card_top + next_row;
            let dot_col = if view.is_followup {
                theme.accent
            } else {
                theme.success
            };
            buf.set_stringn(
                left.x + 2,
                status_y,
                "● ",
                2,
                Style::default()
                    .fg(dot_col)
                    .bg(buf[(left.x + 2, status_y)].bg)
                    .add_modifier(Modifier::BOLD),
            );
            let status_text = if view.is_followup {
                "session active · multi-turn context kept"
            } else if view.model_label.is_empty() {
                "ready · local default · mode: auto-safe"
            } else {
                "ready · auto-safe · v1.0.0"
            };
            paint_preserve_bg(
                buf,
                left.x + 4,
                status_y,
                status_text,
                lw.saturating_sub(6),
                theme.muted,
                Modifier::empty(),
            );
            let status_w = str_width(status_text) as u16;
            let model_x = left.x + 4 + status_w + 2;
            let model_avail =
                (left.x + left.width.saturating_sub(2)).saturating_sub(model_x) as usize;
            if !view.model_label.is_empty() && model_avail >= 14 {
                paint_preserve_bg(
                    buf,
                    model_x,
                    status_y,
                    &format!("· {}", view.model_label),
                    model_avail,
                    theme.dim,
                    Modifier::empty(),
                );
            }
            next_row += 1;
        }

        if next_row < body_rows {
            let tip_y = card_top + next_row;
            let tip_reserve = if view.is_followup {
                "press esc on empty box to exit · @ for skills"
            } else {
                "tab autocomplete · ctrl+o x-ray · 2x enter steer live"
            };
            let avail = lw.saturating_sub(4);
            buf.set_stringn(
                left.x + 2,
                tip_y,
                truncate_width(tip_reserve, avail),
                avail,
                Style::default()
                    .fg(theme.dim)
                    .bg(buf[(left.x + 2, tip_y)].bg),
            );
        }
    }

    if let Some(mut stage_rect) = right {
        stage_rect.y = area.y + bleed;
        stage_rect.height = area.height.saturating_sub(bleed);
        vex.render(stage_rect, buf, tier, pal);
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
    let bleed = sky_bleed_rows(area.height, tier);
    let u = &view.update;
    let base_h: u16 = if u.installing || u.result.is_some() {
        4
    } else {
        3
    };
    let min_stage_h = if tier == MascotTier::Full && right.is_some() {
        12.min(area.height.saturating_sub(bleed).max(3))
    } else if tier == MascotTier::Compact && right.is_some() {
        7.min(area.height.saturating_sub(bleed).max(3))
    } else {
        base_h
    };
    let ch = base_h
        .max(min_stage_h)
        .min(area.height.saturating_sub(bleed).max(3));
    let h = (ch + bleed).min(area.height.max(3));
    let panel = Rect::new(left.x, area.y + bleed, left.width, ch);
    let lw = left.width as usize;

    draw_card_shell(
        buf,
        panel,
        "update available",
        [pal.accent, pal.find, pal.success],
        &format!("v{} → v{}", u.info.current, u.info.latest),
        "y update · n skip · esc skip",
        u.time,
        vex.mood,
        pal,
        theme,
    );

    let title = format!("v{} available (current v{})", u.info.latest, u.info.current);
    aurora_text(
        buf,
        (left.x + 2, area.y + bleed + 1),
        &truncate_width(&title, lw.saturating_sub(4)),
        lw.saturating_sub(4),
        [pal.accent, pal.find, pal.success],
        u.time,
        true,
    );

    if let Some(res) = &u.result {
        let (icon, msg, st) = match res {
            Ok(v) => (
                "✓ ",
                format!("Updated to v{v}."),
                theme.success_style().bg(theme.surface_panel),
            ),
            Err(e) => (
                "✗ ",
                format!("{UPDATE_FAILED}: {e}"),
                theme.error_style().bg(theme.surface_panel),
            ),
        };
        buf.set_stringn(left.x + 2, area.y + bleed + 2, icon, 2, st);
        buf.set_stringn(
            left.x + 4,
            area.y + bleed + 2,
            truncate_width(&msg, lw.saturating_sub(6)),
            lw.saturating_sub(6),
            st,
        );
        if ch >= 5 {
            buf.set_stringn(
                left.x + 4,
                area.y + bleed + 3,
                truncate_width("enter continue", lw.saturating_sub(6)),
                lw.saturating_sub(6),
                theme.panel_muted_style(),
            );
        }
    } else if u.installing {
        let sp = spinner_frame(u.tick);
        let msg = format!("{sp} {UPDATE_INSTALLING}");
        buf.set_stringn(
            left.x + 2,
            area.y + bleed + 2,
            truncate_width(&msg, lw.saturating_sub(4)),
            lw.saturating_sub(4),
            theme.warning_style().bg(theme.surface_panel),
        );
    } else {
        let hint = truncate_width(UPDATE_HINT, lw.saturating_sub(4));
        buf.set_stringn(
            left.x + 2,
            area.y + bleed + 2,
            &hint,
            lw.saturating_sub(4),
            theme.accent_style().bg(theme.surface_panel),
        );
    }

    if let Some(mut stage_rect) = right {
        stage_rect.y = area.y + bleed;
        stage_rect.height = area.height.saturating_sub(bleed);
        vex.render(stage_rect, buf, tier, pal);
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
    let bleed = sky_bleed_rows(area.height, tier);
    let min_stage_h = if tier == MascotTier::Full && right.is_some() {
        12.min(area.height.saturating_sub(bleed).max(3))
    } else if tier == MascotTier::Compact && right.is_some() {
        7.min(area.height.saturating_sub(bleed).max(3))
    } else {
        4
    };
    let ch = 4u16
        .max(min_stage_h)
        .min(area.height.saturating_sub(bleed).max(3));
    let h = (ch + bleed).min(area.height.max(3));
    let panel = Rect::new(left.x, area.y + bleed, left.width, ch);
    let lw = left.width as usize;

    draw_card_shell(
        buf,
        panel,
        API_KEY_TITLE,
        [pal.warning, pal.coral, pal.accent],
        "first run setup",
        API_KEY_FOOTER,
        view.time,
        vex.mood,
        pal,
        theme,
    );

    // Tactile input well row
    let well_y = area.y + bleed + 1;
    let well_w = left.width.saturating_sub(2) as usize;
    for cx in left.x + 1..left.x + 1 + well_w as u16 {
        buf[(cx, well_y)]
            .set_symbol(" ")
            .set_style(theme.input_well_style());
    }
    let r_st = rail_style_on(
        0,
        ch.saturating_sub(2).max(1),
        view.time,
        vex.mood,
        pal,
        theme.surface_input,
    );
    buf.set_stringn(left.x, well_y, "┃ ", 2, r_st);
    let chev_st = Style::default()
        .fg(keystroke_accent(pal.accent, view.keystroke_glow))
        .bg(theme.surface_input)
        .add_modifier(Modifier::BOLD);
    buf.set_stringn(left.x + 2, well_y, "› ", 2, chev_st);

    let masked: String = "•".repeat(view.input.chars().count());
    if view.input.is_empty() {
        buf.set_stringn(
            left.x + 4,
            well_y,
            truncate_width(API_KEY_HINT, lw.saturating_sub(6)),
            lw.saturating_sub(6),
            Style::default()
                .fg(theme.muted)
                .bg(theme.surface_input)
                .add_modifier(Modifier::ITALIC),
        );
    } else {
        buf.set_stringn(
            left.x + 4,
            well_y,
            &masked,
            lw.saturating_sub(6),
            Style::default()
                .fg(theme.text)
                .bg(theme.surface_input)
                .add_modifier(Modifier::BOLD),
        );
    }

    if ch >= 5 {
        let sub_y = area.y + bleed + 2;
        if let Some(err) = &view.error {
            buf.set_stringn(
                left.x + 2,
                sub_y,
                truncate_width(err, lw.saturating_sub(4)),
                lw.saturating_sub(4),
                theme.error_style().bg(theme.surface_panel),
            );
        } else {
            let hint = truncate_width(API_KEY_FOOTER, lw.saturating_sub(4));
            buf.set_stringn(
                left.x + 2,
                sub_y,
                &hint,
                lw.saturating_sub(4),
                theme.panel_muted_style(),
            );
        }
    }

    if let Some(mut stage_rect) = right {
        stage_rect.y = area.y + bleed;
        stage_rect.height = area.height.saturating_sub(bleed);
        vex.render(stage_rect, buf, tier, pal);
    }

    h
}

pub fn mentions_in_line(line: &str, known_mentions: &[String]) -> Vec<String> {
    split_mentions_for_pill(line, known_mentions)
        .into_iter()
        .filter_map(|(_, m)| m)
        .collect()
}

pub fn build_inspector_lines(view: &WorkingView, width: usize) -> Vec<(String, InspectorTone)> {
    let w = width.max(16);
    let mut out: Vec<(String, InspectorTone)> = Vec::new();

    if !view.loaded_skills.is_empty() {
        let list = view
            .loaded_skills
            .iter()
            .map(|s| format!("@{s}"))
            .collect::<Vec<_>>()
            .join(" ");
        out.push((
            truncate_width(&format!("skills: {list}"), w),
            InspectorTone::Accent,
        ));
    }

    if !view.contract_criteria.is_empty() {
        out.push((
            truncate_width(
                &format!("contract: {} criteria saved", view.contract_criteria.len()),
                w,
            ),
            InspectorTone::Success,
        ));
        for (i, c) in view.contract_criteria.iter().enumerate() {
            out.push((
                truncate_width(&format!("  {}. {c}", i + 1), w),
                InspectorTone::Muted,
            ));
        }
    }

    if !view.todos.is_empty() {
        for item in &view.todos {
            let (sym, tone) = match item.status {
                TodoStatus::Done => ("✓", InspectorTone::Success),
                TodoStatus::InProgress => ("●", InspectorTone::Accent),
                TodoStatus::Pending => ("○", InspectorTone::Muted),
                TodoStatus::Skipped => ("·", InspectorTone::Dim),
            };
            out.push((truncate_width(&format!("  {sym} {}", item.title), w), tone));
        }
    }

    for step in &view.steps {
        let mark = match &step.status {
            StepStatus::Running => spinner_frame(view.tick),
            StepStatus::Done { ok: true, .. } => "✓",
            StepStatus::Done { ok: false, .. } => "✗",
        };
        let badge = step.tool.label();
        out.push((
            truncate_width(
                &format!("#{:<2} {mark} {badge:<4} {}", step.id, step.intent),
                w,
            ),
            match &step.status {
                StepStatus::Running => InspectorTone::Accent,
                StepStatus::Done { ok: true, .. } => InspectorTone::Text,
                StepStatus::Done { ok: false, .. } => InspectorTone::Error,
            },
        ));
        if let Some(cmd) = &step.command {
            out.push((
                truncate_width(&format!("   $ {cmd}"), w),
                InspectorTone::Muted,
            ));
        }
        if let StepStatus::Done { preview, .. } = &step.status
            && !preview.trim().is_empty()
        {
            out.push((
                truncate_width(&format!("   {}", preview.trim()), w),
                InspectorTone::Dim,
            ));
        }
        for (_, note) in view.bridge_notes.iter().filter(|(sid, _)| *sid == step.id) {
            out.push((
                truncate_width(&format!("   ↪ {note}"), w),
                InspectorTone::Accent,
            ));
        }
    }

    if view.loaded_skills.is_empty()
        && view.todos.is_empty()
        && view.steps.is_empty()
        && view.contract_criteria.is_empty()
    {
        out.push(("No steps yet.".to_string(), InspectorTone::Dim));
    }

    if !view.queued.is_empty() {
        for (i, q) in view.queued.iter().enumerate() {
            out.push((
                truncate_width(&format!("queued {}: {q}", i + 1), w),
                InspectorTone::Accent,
            ));
        }
    }

    out
}

pub fn compute_working_height(term_w: u16, term_h: u16, view: &WorkingView) -> u16 {
    let tier = vexo_fx::tier_for_width(term_w);
    let bleed = sky_bleed_rows(term_h, tier);
    let max_hard = term_h.saturating_sub(2).clamp(4, 15);
    let min_h = match tier {
        MascotTier::Full => 12.min(max_hard),
        MascotTier::Compact => 8.min(max_hard),
        MascotTier::Hidden => 5.min(max_hard),
    };
    if view.show_details {
        return (bleed + 14).clamp(min_h, max_hard);
    }
    if view.pending_confirm.is_some() {
        let trace_rows = view.steps.len().min(3) as u16;
        let confirm_rows = 5u16;
        let desired = bleed + 2 + trace_rows + 1 + confirm_rows;
        return desired.clamp(min_h, max_hard);
    }
    let popup_h = if view.composer_popup.items.is_empty() {
        0
    } else {
        view.composer_popup.items.len().min(3) as u16
    };
    let steps_rows = view.steps.len().min(3) as u16;
    let thought_rows = u16::from(view.thinking_active && view.steps.is_empty());
    let skill_rows = u16::from(view.active_skill_banner.is_some());
    let todo_rows = if view.todos.is_empty() {
        0
    } else if tier == MascotTier::Full && max_hard >= 11 {
        3
    } else {
        1
    };
    let desired = bleed + (3 + skill_rows + thought_rows + todo_rows + steps_rows + popup_h);
    desired.clamp(min_h, max_hard)
}

pub fn working_composer_cursor(term_w: u16, term_h: u16, view: &WorkingView) -> Option<(u16, u16)> {
    let h = compute_working_height(term_w, term_h, view);
    if h < 4 {
        return None;
    }
    let tier = vexo_fx::tier_for_width(term_w);
    let bleed = sky_bleed_rows(h, tier);
    let area = Rect::new(0, 0, term_w, h);
    let (left, right, _tier) = stage_layout(area);
    let lw = left.width as usize;
    let ch = h.saturating_sub(bleed).max(3);
    let body_rows = ch.saturating_sub(2);

    if let Some(ref confirm) = view.pending_confirm
        && confirm.guiding
    {
        let trace_rows = view.steps.len().min(3) as u16;
        let used_before_confirm = trace_rows + 1;
        let confirm_top_row = bleed + 1 + used_before_confirm;
        let guide_row_offset = 3u16; // header + command + 1 (diff/spare)
        let row_y = (confirm_top_row + guide_row_offset).min(bleed + ch.saturating_sub(3));
        let guide_inner = lw.saturating_sub(8).max(6);
        let wrapped = wrap_with_cursor(&confirm.guide_input, confirm.guide_cursor, guide_inner);
        let cx =
            (left.x + 6 + wrapped.cursor_col as u16).min(left.x + left.width.saturating_sub(3));
        return Some((cx, row_y));
    }
    if view.composer.is_empty() {
        return None;
    }
    let popup_rows = if view.composer_popup.items.is_empty() {
        0
    } else if ch >= 7 {
        view.composer_popup.items.len().min(3) as u16
    } else if ch >= 5 {
        1
    } else {
        0
    };
    let _ = body_rows;
    let composer_row = bleed + ch.saturating_sub(3 + popup_rows);
    let inner_w = lw.saturating_sub(6).max(6);
    let wrapped = wrap_with_cursor(&view.composer, view.composer_cursor, inner_w);
    let cx = (left.x + 4 + wrapped.cursor_col as u16).min(left.x + left.width.saturating_sub(2));
    let _ = right;
    Some((cx, composer_row))
}

pub fn inspector_max_scroll(view: &WorkingView, term_w: u16, term_h: u16) -> usize {
    if !view.show_details {
        return 0;
    }
    let h = compute_working_height(term_w, term_h, view);
    let tier = vexo_fx::tier_for_width(term_w);
    let bleed = sky_bleed_rows(h, tier);
    let area = Rect::new(0, 0, term_w, h);
    let (left, _right, _tier) = stage_layout(area);
    let lw = left.width as usize;
    let ch = h.saturating_sub(bleed).max(3);
    let body_rows = ch.saturating_sub(2) as usize;
    if body_rows == 0 {
        return 0;
    }
    let scroll_bar_w = 1usize;
    let lines = build_inspector_lines(view, lw.saturating_sub(6 + scroll_bar_w));
    lines.len().saturating_sub(body_rows)
}

#[allow(clippy::too_many_arguments)]
fn draw_confirm_card(
    buf: &mut Buffer,
    panel: Rect,
    y_start: u16,
    max_rows: u16,
    confirm: &ConfirmView,
    tick: u64,
    time: f32,
    pal: vexo_fx::FxPalette,
    theme: Theme,
) -> u16 {
    if max_rows == 0 || panel.width < 12 {
        return 0;
    }
    let x0 = panel.x;
    let x1 = panel.x + panel.width - 1;
    let inner_x = x0 + 2;
    let inner_w = panel.width.saturating_sub(4) as usize;
    let _ = tick;

    let (accent_raw, accent_col) = match confirm.selected {
        ConfirmChoice::Yes => (pal.success, theme.success),
        ConfirmChoice::Guide => (pal.accent, theme.accent),
        ConfirmChoice::Cancel => (pal.error, theme.error),
    };
    let elev_bg = theme.surface_elevated;
    let code_bg = theme.surface_code;
    let elev_text = Style::default().fg(theme.text).bg(elev_bg);
    let elev_muted = Style::default().fg(theme.muted).bg(elev_bg);
    let confirm_rows = max_rows.min(5);

    // Paint full elevated surface for the sub-card interior without clobbering the left spine.
    let accent_cell = Style::default()
        .fg(accent_raw.to_color())
        .bg(elev_bg)
        .add_modifier(Modifier::BOLD);
    for r in 0..confirm_rows {
        let ry = y_start + r;
        for cx in x0 + 1..x1 {
            buf[(cx, ry)].set_symbol(" ").set_style(elev_text);
        }
        buf[(x0, ry)].set_symbol("┃").set_style(accent_cell);
        buf[(x1, ry)]
            .set_symbol("│")
            .set_style(Style::default().fg(theme.border_dim).bg(elev_bg));
    }

    // Row 0: header junction preserving left spine + amber choice badge + intent.
    let r0 = y_start;
    buf[(x0, r0)].set_symbol("├").set_style(accent_cell);
    buf[(x1, r0)]
        .set_symbol("┤")
        .set_style(Style::default().fg(theme.border_dim).bg(elev_bg));
    for cx in x0 + 1..x1 {
        buf[(cx, r0)].set_symbol("─").set_style(elev_muted);
    }
    buf.set_stringn(x0 + 1, r0, " ", 1, elev_text);

    let risk_label = match confirm.risk {
        RiskLevel::ReadOnly => " read-only ",
        RiskLevel::Mutating => " confirm ",
        RiskLevel::Blocked => " blocked ",
    };
    let risk_st = Style::default()
        .fg(theme.warning)
        .bg(Color::Rgb(58, 40, 14))
        .add_modifier(Modifier::BOLD);
    let rw = str_width(risk_label);
    buf.set_stringn(inner_x, r0, "⚠ ", 2, risk_st);
    buf.set_stringn(inner_x + 2, r0, risk_label, rw, risk_st);
    let intent_x = inner_x + 2 + rw as u16;
    let intent_avail = (x1.saturating_sub(2)).saturating_sub(intent_x) as usize;
    if intent_avail >= 6 {
        let clean_intent = truncate_width(confirm.intent.trim(), intent_avail);
        buf.set_stringn(intent_x, r0, &clean_intent, intent_avail, elev_muted);
    }

    if max_rows == 1 {
        return 1;
    }

    // Rows for ACTUAL command well (obsidian surface_code panel + bright accent bar).
    let has_diff = confirm
        .diff_preview
        .as_deref()
        .is_some_and(|d| !d.trim().is_empty());
    let cmd_rows: u16 = if max_rows >= 6 && has_diff { 2 } else { 1 };
    let cmd_y = r0 + 1;
    for r in 0..cmd_rows {
        let cy = cmd_y + r;
        for cx in inner_x..x1.saturating_sub(1) {
            buf[(cx, cy)]
                .set_symbol(" ")
                .set_style(theme.code_well_style());
        }
    }
    buf.set_stringn(
        inner_x,
        cmd_y,
        "▎",
        1,
        Style::default()
            .fg(accent_raw.to_color())
            .bg(code_bg)
            .add_modifier(Modifier::BOLD),
    );
    let cmd_text = truncate_width(confirm.command.trim(), inner_w.saturating_sub(3));
    buf.set_stringn(
        inner_x + 1,
        cmd_y,
        " $ ",
        3,
        Style::default()
            .fg(theme.accent)
            .bg(code_bg)
            .add_modifier(Modifier::BOLD),
    );
    buf.set_stringn(
        inner_x + 4,
        cmd_y,
        &cmd_text,
        inner_w.saturating_sub(4),
        Style::default().fg(theme.text).bg(code_bg),
    );
    if cmd_rows == 2
        && let Some(diff) = &confirm.diff_preview
    {
        let lines: Vec<&str> = diff.lines().collect();
        let del_line = lines
            .iter()
            .find(|l| l.trim_start().starts_with('-'))
            .copied();
        let add_line = lines
            .iter()
            .find(|l| l.trim_start().starts_with('+'))
            .copied();
        let diff_line = del_line
            .or(add_line)
            .unwrap_or_else(|| lines.first().copied().unwrap_or(""));
        let first_diff = diff_line.trim();
        let (diff_fg, diff_bg) = if first_diff.starts_with('+') {
            (theme.success, Color::Rgb(15, 42, 28))
        } else if first_diff.starts_with('-') {
            (theme.error, Color::Rgb(44, 18, 24))
        } else {
            (theme.muted, code_bg)
        };
        for cx in inner_x..x1.saturating_sub(1) {
            buf[(cx, cmd_y + 1)]
                .set_symbol(" ")
                .set_style(Style::default().fg(diff_fg).bg(diff_bg));
        }
        let clean_diff = truncate_width(first_diff, inner_w.saturating_sub(3));
        buf.set_stringn(
            inner_x + 2,
            cmd_y + 1,
            &clean_diff,
            inner_w.saturating_sub(3),
            Style::default()
                .fg(diff_fg)
                .bg(diff_bg)
                .add_modifier(Modifier::BOLD),
        );
    }

    let mut next_r = cmd_y + cmd_rows;
    if next_r < y_start + max_rows {
        // Interactive 3-choice bar or guide input well.
        if confirm.guiding {
            for cx in inner_x..x1.saturating_sub(1) {
                buf[(cx, next_r)]
                    .set_symbol(" ")
                    .set_style(theme.input_well_style());
            }
            let in_bg = theme.surface_input;
            buf.set_stringn(
                inner_x,
                next_r,
                "◆ › ",
                4,
                Style::default()
                    .fg(accent_col)
                    .bg(in_bg)
                    .add_modifier(Modifier::BOLD),
            );
            let field_w = inner_w.saturating_sub(4);
            if confirm.guide_input.is_empty() {
                buf.set_stringn(
                    inner_x + 4,
                    next_r,
                    truncate_width("Tell vexo what to change or avoid...", field_w),
                    field_w,
                    Style::default()
                        .fg(theme.muted)
                        .bg(in_bg)
                        .add_modifier(Modifier::ITALIC),
                );
            } else {
                let wrapped =
                    wrap_with_cursor(&confirm.guide_input, confirm.guide_cursor, field_w.max(4));
                let last = wrapped.lines.last().map(String::as_str).unwrap_or("");
                buf.set_stringn(
                    inner_x + 4,
                    next_r,
                    last,
                    field_w,
                    Style::default()
                        .fg(theme.text)
                        .bg(in_bg)
                        .add_modifier(Modifier::BOLD),
                );
            }
            next_r += 1;
        } else {
            for cx in inner_x..x1.saturating_sub(1) {
                buf[(cx, next_r)].set_symbol(" ").set_style(elev_text);
            }
            let compact = inner_w < 46;
            let labels: [(ConfirmChoice, &str); 3] = if compact {
                [
                    (ConfirmChoice::Yes, "[✓ Yes]"),
                    (ConfirmChoice::Guide, "[◆ Guide]"),
                    (ConfirmChoice::Cancel, "[✗ Cancel]"),
                ]
            } else {
                [
                    (ConfirmChoice::Yes, "[ ✓ Yes ]"),
                    (ConfirmChoice::Guide, "[ ◆ Guide ]"),
                    (ConfirmChoice::Cancel, "[ ✗ Cancel ]"),
                ]
            };
            let gap = 1u16;
            let mut bx = inner_x;
            let limit = x1.saturating_sub(1);
            for (choice, label) in labels {
                let focused = confirm.selected == choice;
                let text = if !compact && focused {
                    format!("▶{label}")
                } else {
                    label.to_string()
                };
                let bw = str_width(&text) as u16;
                if bx >= limit {
                    break;
                }
                let bw_clamped = bw.min(limit.saturating_sub(bx));
                if bw_clamped < 4 {
                    break;
                }
                let st = theme.confirm_button_style(focused, choice.index());
                buf.set_stringn(bx, next_r, &text, bw_clamped as usize, st);
                bx += bw_clamped + gap;
            }
            next_r += 1;
        }
    }

    if next_r < y_start + max_rows && max_rows >= 5 {
        let tip = match confirm.selected {
            ConfirmChoice::Yes => "runs command as shown above",
            ConfirmChoice::Guide => "enter: type what to change or avoid instead of running",
            ConfirmChoice::Cancel => "stops this step and tells the agent not to run it",
        };
        let tip_st = Style::default().fg(accent_raw.to_color()).bg(elev_bg);
        buf.set_stringn(
            inner_x,
            next_r,
            truncate_width(tip, inner_w),
            inner_w,
            tip_st,
        );
        next_r += 1;
    }

    let _ = time;
    next_r.saturating_sub(y_start).min(max_rows)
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
    let bleed = if max_h >= 4 {
        sky_bleed_rows(max_h, tier)
    } else {
        0
    };
    let card_top = area.y + bleed;
    let ch = max_h.saturating_sub(bleed).max(1);
    let panel = Rect::new(left.x, card_top, left.width, ch);
    let lw = left.width as usize;
    let body_rows = ch.saturating_sub(2);

    let ellip = ellipsis_frame(view.tick);
    let secs = format!("{:.1}s", view.elapsed_ms as f64 / 1000.0);
    let steps_count = view.steps.len();
    let header_title = if view.thinking_active && view.steps.is_empty() {
        format!("thinking{ellip}")
    } else {
        "vexo".to_string()
    };
    let header_meta = if view.pending_confirm.is_some() {
        format!("confirm · {steps_count} steps · {secs}")
    } else if view.show_details {
        format!("x-ray · {steps_count} steps · {secs}")
    } else {
        format!("{steps_count} steps · {secs}")
    };

    let footer_hint = if view.show_details {
        if lw >= 52 {
            WORKING_INSPECT_HINT
        } else {
            WORKING_INSPECT_HINT_NARROW
        }
    } else if let Some(ref confirm) = view.pending_confirm {
        if confirm.guiding {
            CONFIRM_GUIDE_HINT
        } else if lw >= 52 {
            CONFIRM_HINT
        } else {
            "←→ enter esc"
        }
    } else if !view.composer_popup.items.is_empty() {
        if lw >= 52 {
            WORKING_POPUP_HINT
        } else {
            "↑↓ · tab · esc"
        }
    } else if lw >= 52 {
        WORKING_HINT
    } else if lw >= 20 {
        WORKING_HINT_NARROW
    } else {
        ""
    };

    let title_stops = if header_title == "vexo" {
        brand_blue_stops(pal)
    } else {
        mood_aurora(view.mascot_mood, pal)
    };
    draw_card_shell(
        buf,
        panel,
        &header_title,
        title_stops,
        &header_meta,
        footer_hint,
        view.time,
        view.mascot_mood,
        pal,
        theme,
    );

    let mut row: u16 = 0;

    if view.show_details && body_rows > 0 {
        // Bounded scrollable Ctrl+O Inspector with dedicated rightmost scrollbar column.
        let inspector = build_inspector_lines(view, lw.saturating_sub(6));
        let visible_rows = body_rows as usize;
        let max_scroll = inspector.len().saturating_sub(visible_rows);
        let scrollable = max_scroll > 0;
        let offset = view
            .inspector_scroll
            .map(|s| s.min(max_scroll))
            .unwrap_or(max_scroll);
        let end_idx = (offset + visible_rows).min(inspector.len());
        let counter = if inspector.is_empty() {
            "0/0".to_string()
        } else {
            format!(
                "{}-{}/{} {}",
                offset + 1,
                end_idx,
                inspector.len(),
                if scrollable { "↓" } else { "" }
            )
            .trim_end()
            .to_string()
        };
        let cw = str_width(&counter).min(lw.saturating_sub(4)) as u16;
        if cw > 0 && lw >= 14 {
            buf.set_stringn(
                left.x + left.width.saturating_sub(cw + 2),
                card_top,
                &counter,
                cw as usize,
                Style::default()
                    .fg(theme.accent)
                    .bg(theme.surface_header)
                    .add_modifier(Modifier::BOLD),
            );
        }

        let bar_x = left.x + left.width.saturating_sub(2);
        for (i, (text, tone)) in inspector.iter().skip(offset).take(visible_rows).enumerate() {
            let y = card_top + 1 + i as u16;
            let (sym, fg) = match tone {
                InspectorTone::Accent => ("┃ ", theme.accent),
                InspectorTone::Success => ("┃ ", theme.success),
                InspectorTone::Error => ("┃ ", theme.error),
                InspectorTone::Text => ("│ ", theme.text),
                InspectorTone::Muted => ("│ ", theme.muted),
                InspectorTone::Dim => ("│ ", theme.dim),
            };
            buf.set_stringn(
                left.x,
                y,
                "┃",
                1,
                rail_style_on(
                    row,
                    body_rows.max(1),
                    view.time,
                    view.mascot_mood,
                    pal,
                    theme.surface_panel,
                ),
            );
            buf.set_stringn(
                left.x + 1,
                y,
                sym,
                2,
                Style::default().fg(fg).bg(theme.surface_panel),
            );
            buf.set_stringn(
                left.x + 3,
                y,
                truncate_width(text, lw.saturating_sub(5)),
                lw.saturating_sub(5),
                Style::default().fg(fg).bg(theme.surface_panel),
            );
            if scrollable && lw >= 12 {
                let thumb_start = if inspector.len() <= visible_rows {
                    0
                } else {
                    (offset * (visible_rows.saturating_sub(1)))
                        / (inspector.len().saturating_sub(visible_rows).max(1))
                };
                let in_thumb = i == thumb_start || visible_rows <= 2;
                let (bg_glyph, g_st) = if in_thumb {
                    (
                        "┃",
                        Style::default()
                            .fg(theme.accent)
                            .bg(theme.surface_panel)
                            .add_modifier(Modifier::BOLD),
                    )
                } else {
                    ("│", Style::default().fg(theme.dim).bg(theme.surface_panel))
                };
                buf.set_stringn(bar_x, y, bg_glyph, 1, g_st);
            }
            row += 1;
        }
    } else if view.pending_confirm.is_some() {
        // EMBEDDED CONFIRMATION MODE: keep the chronological trace visible above!
        let confirm = view.pending_confirm.as_ref().unwrap();
        let reserve_confirm = 5u16.min(body_rows.saturating_sub(1).max(1));
        let max_trace_rows = body_rows.saturating_sub(reserve_confirm);
        let take_n = view.steps.len().min(3).min(max_trace_rows as usize);
        let trace_slice: Vec<&StepView> = view
            .steps
            .iter()
            .rev()
            .take(take_n)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();

        let earlier = view.steps.len().saturating_sub(trace_slice.len());
        if earlier > 0 && row < body_rows.saturating_sub(reserve_confirm + 1) {
            buf.set_stringn(
                left.x + 4,
                card_top + 1 + row,
                truncate_width(
                    &format!("↑ {earlier} earlier steps · ctrl+o"),
                    lw.saturating_sub(6),
                ),
                lw.saturating_sub(6),
                Style::default().fg(theme.dim).bg(theme.surface_panel),
            );
            row += 1;
        }

        // Draw the 3 most recent trace rows in chronological order.
        for step in &trace_slice {
            if row >= max_trace_rows {
                break;
            }
            let y = card_top + 1 + row;
            draw_trace_step_row(
                buf,
                left.x,
                y,
                row,
                body_rows.max(1),
                lw,
                step,
                view.tick,
                view.time,
                view.mascot_mood,
                pal,
                theme,
            );
            row += 1;
        }

        // Subtle divider between trace and embedded confirmation card.
        if row < body_rows {
            let div_y = card_top + 1 + row;
            draw_confirm_card(
                buf,
                panel,
                div_y,
                body_rows.saturating_sub(row),
                confirm,
                view.tick,
                view.time,
                pal,
                theme,
            );
        }
    } else {
        // 1) Minimalist inline skill status chip
        if let Some((ref sk_name, loaded)) = view.active_skill_banner
            && row < body_rows
        {
            let y = card_top + 1 + row;
            let (sym, sym_col) = if loaded {
                ("✓", theme.success)
            } else {
                (spinner_frame(view.tick), theme.warning)
            };
            buf.set_stringn(
                left.x,
                y,
                "┃ ",
                2,
                rail_style_on(
                    row,
                    body_rows.max(1),
                    view.time,
                    view.mascot_mood,
                    pal,
                    theme.surface_panel,
                ),
            );
            buf.set_stringn(
                left.x + 2,
                y,
                sym,
                2,
                Style::default()
                    .fg(sym_col)
                    .bg(theme.surface_panel)
                    .add_modifier(Modifier::BOLD),
            );
            buf.set_stringn(
                left.x + 4,
                y,
                " skil ",
                6,
                theme.badge_pill_style(ToolBadge::Skill),
            );
            let prefix = if loaded { "" } else { "loading " };
            let pill = format!("@{sk_name}");
            let suffix = if loaded { " ready" } else { "" };
            let end_x = lw.saturating_sub(1);
            let mut cx = 10usize;
            if !prefix.is_empty() && cx < end_x {
                let p = truncate_width(prefix, end_x - cx);
                let pw = str_width(&p);
                buf.set_stringn(
                    left.x + cx as u16,
                    y,
                    &p,
                    end_x - cx,
                    Style::default().fg(theme.muted).bg(theme.surface_panel),
                );
                cx += pw;
            }
            if cx < end_x {
                let p = truncate_width(&pill, end_x - cx);
                let pw = str_width(&p);
                buf.set_stringn(
                    left.x + cx as u16,
                    y,
                    &p,
                    end_x - cx,
                    theme.mention_pill_style(sk_name),
                );
                cx += pw;
            }
            if !suffix.is_empty() && cx < end_x {
                let s = truncate_width(suffix, end_x - cx);
                buf.set_stringn(
                    left.x + cx as u16,
                    y,
                    &s,
                    end_x - cx,
                    Style::default()
                        .fg(if loaded { theme.success } else { theme.muted })
                        .bg(theme.surface_panel),
                );
            }
            row += 1;
        }

        // 2) Live todo strip with truecolor gradient progress bar
        if !view.todos.is_empty() && row < body_rows {
            let y = card_top + 1 + row;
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
                y,
                "┃ ",
                2,
                rail_style_on(
                    row,
                    body_rows.max(1),
                    view.time,
                    view.mascot_mood,
                    pal,
                    theme.surface_panel,
                ),
            );
            buf.set_stringn(
                left.x + 2,
                y,
                "todo ",
                5,
                Style::default()
                    .fg(theme.muted)
                    .bg(theme.surface_panel)
                    .add_modifier(Modifier::BOLD),
            );
            render_gradient_progress_bar(
                buf,
                (left.x + 7, y),
                done_n,
                view.todos.len(),
                6,
                view.time,
                pal,
            );
            let suffix = format!(" {}/{} · ", done_n, view.todos.len());
            buf.set_stringn(
                left.x + 13,
                y,
                &suffix,
                8,
                Style::default().fg(theme.muted).bg(theme.surface_panel),
            );
            let prefix_w = 13 + suffix.chars().count();
            let avail = lw.saturating_sub(prefix_w + 1);
            let tail = match active {
                Some(item) => truncate_width(&item.title, avail),
                None => truncate_width("complete", avail),
            };
            if active.is_some() {
                aurora_text(
                    buf,
                    (left.x + prefix_w as u16, y),
                    &tail,
                    avail,
                    mood_aurora(view.mascot_mood, pal),
                    view.time,
                    false,
                );
            } else {
                buf.set_stringn(
                    left.x + prefix_w as u16,
                    y,
                    &tail,
                    avail,
                    Style::default().fg(theme.success).bg(theme.surface_panel),
                );
            }
            row += 1;

            let items_left = if tier == MascotTier::Full && body_rows >= 9 && view.steps.is_empty()
            {
                2usize
            } else {
                0usize
            };
            if items_left > 0 {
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
                for item in picked.into_iter().take(items_left) {
                    if row >= body_rows {
                        break;
                    }
                    let y_item = card_top + 1 + row;
                    let (sym, st) = match item.status {
                        TodoStatus::Done => (
                            "✓",
                            Style::default().fg(theme.success).bg(theme.surface_panel),
                        ),
                        TodoStatus::InProgress => (
                            "●",
                            Style::default().fg(theme.accent).bg(theme.surface_panel),
                        ),
                        TodoStatus::Pending => (
                            "○",
                            Style::default().fg(theme.muted).bg(theme.surface_panel),
                        ),
                        TodoStatus::Skipped => {
                            ("·", Style::default().fg(theme.dim).bg(theme.surface_panel))
                        }
                    };
                    buf.set_stringn(
                        left.x,
                        y_item,
                        "┃ ",
                        2,
                        rail_style_on(
                            row,
                            body_rows.max(1),
                            view.time,
                            view.mascot_mood,
                            pal,
                            theme.surface_panel,
                        ),
                    );
                    buf.set_stringn(left.x + 4, y_item, sym, 2, st);
                    buf.set_stringn(
                        left.x + 6,
                        y_item,
                        truncate_width(&item.title, lw.saturating_sub(8)),
                        lw.saturating_sub(8),
                        st,
                    );
                    row += 1;
                }
            }
        }

        // 3) Polished single-line aurora thinking wave + prompt recap (never raw prose soup)
        let visible_steps_count = view.steps.len().min(3) as u16;
        if view.steps.is_empty() && row < body_rows {
            let y = card_top + 1 + row;
            let stops = mood_aurora(view.mascot_mood, pal);
            let mut cx = left.x + 4u16;
            paint_preserve_bg(
                buf,
                cx,
                y,
                "◆ ",
                2,
                stops[0].lerp(Rgba::WHITE, 0.25).to_color(),
                Modifier::BOLD,
            );
            cx += 2;
            let wave_w = 9usize;
            let head = ((view.time * 9.0) as usize) % (wave_w + 6);
            for i in 0..wave_w {
                if cx + i as u16 >= left.x + left.width.saturating_sub(2) {
                    break;
                }
                let dist = (i as isize - head as isize).abs() as f32;
                let energy = (-(dist * dist) / 5.0).exp();
                let fg = stops[0]
                    .lerp(stops[1], i as f32 / wave_w as f32)
                    .lerp(Rgba::WHITE, energy * 0.72)
                    .to_color();
                let glyph = if energy > 0.40 {
                    "━"
                } else if energy > 0.18 {
                    "╸"
                } else {
                    "─"
                };
                let bg = buf[(cx + i as u16, y)].bg;
                buf.set_stringn(
                    cx + i as u16,
                    y,
                    glyph,
                    1,
                    Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD),
                );
            }
            cx += wave_w as u16 + 2;
            let label = format!("thinking{ellip} · planning next step");
            let avail = (left.x + left.width.saturating_sub(2)).saturating_sub(cx) as usize;
            if avail >= 6 {
                paint_preserve_bg(
                    buf,
                    cx,
                    y,
                    &truncate_width(&label, avail),
                    avail,
                    Color::Rgb(198, 224, 245),
                    Modifier::ITALIC,
                );
            }
            row += 1;
            if row < body_rows && body_rows >= 7 {
                let sub_y = card_top + 1 + row;
                let sub = truncate_width(
                    &format!("▶ {}", clean_inline_markdown(&view.prompt).trim()),
                    lw.saturating_sub(6),
                );
                paint_preserve_bg(
                    buf,
                    left.x + 4,
                    sub_y,
                    &sub,
                    lw.saturating_sub(6),
                    theme.dim,
                    Modifier::empty(),
                );
                row += 1;
            }
            if row < body_rows && body_rows >= 9 {
                let hint_y = card_top + 1 + row;
                let hint = truncate_width(
                    &format!(
                        "requesting {} · 18 tools ready · FTS5 context active",
                        if view.model_label.is_empty() {
                            "model"
                        } else {
                            view.model_label.as_str()
                        }
                    ),
                    lw.saturating_sub(6),
                );
                paint_preserve_bg(
                    buf,
                    left.x + 4,
                    hint_y,
                    &hint,
                    lw.saturating_sub(6),
                    theme.muted,
                    Modifier::empty(),
                );
                row += 1;
            }
        }

        // 4) Chronological Step Trace: last 3 steps in order
        let visible_steps: Vec<&StepView> = view
            .steps
            .iter()
            .rev()
            .take(3)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        if !visible_steps.is_empty() && row < body_rows {
            let earlier = view.steps.len().saturating_sub(visible_steps.len());
            if earlier > 0 && body_rows.saturating_sub(row) > visible_steps_count {
                buf.set_stringn(
                    left.x + 4,
                    card_top + 1 + row,
                    truncate_width(
                        &format!("↑ {earlier} earlier steps · ctrl+o inspect"),
                        lw.saturating_sub(6),
                    ),
                    lw.saturating_sub(6),
                    Style::default().fg(theme.dim).bg(theme.surface_panel),
                );
                row += 1;
            }
            for step in &visible_steps {
                if row >= body_rows {
                    break;
                }
                let y = card_top + 1 + row;
                draw_trace_step_row(
                    buf,
                    left.x,
                    y,
                    row,
                    body_rows.max(1),
                    lw,
                    step,
                    view.tick,
                    view.time,
                    view.mascot_mood,
                    pal,
                    theme,
                );
                row += 1;
            }
        }

        // 5) Live follow-up composer pinned above bottom border (with optional @ popup below it)
        let popup_open = !view.composer_popup.items.is_empty();
        let popup_rows: u16 = if popup_open {
            if body_rows >= 6 {
                view.composer_popup.items.len().min(3) as u16
            } else if body_rows >= 4 {
                1
            } else {
                0
            }
        } else {
            0
        };
        let has_composer = body_rows >= 3;
        if has_composer {
            let c_row = body_rows.saturating_sub(1 + popup_rows);
            let y = card_top + 1 + c_row;
            if c_row > row && c_row >= 2 {
                let sep_y = y.saturating_sub(1);
                for cx in left.x + 1..left.x + left.width.saturating_sub(1) {
                    let bg = buf[(cx, sep_y)].bg;
                    buf[(cx, sep_y)]
                        .set_symbol("─")
                        .set_style(Style::default().fg(theme.border_dim).bg(bg));
                }
                let tag = "live steer ";
                let tw = str_width(tag) as u16;
                if left.x + 2 + tw < left.x + left.width.saturating_sub(2) {
                    let tx = left.x + left.width.saturating_sub(tw + 2);
                    for i in 0..tw {
                        let bg = buf[(tx + i, sep_y)].bg;
                        buf[(tx + i, sep_y)]
                            .set_symbol(" ")
                            .set_style(Style::default().fg(theme.dim).bg(bg));
                    }
                    paint_preserve_bg(
                        buf,
                        tx,
                        sep_y,
                        tag,
                        tw as usize,
                        theme.dim,
                        Modifier::ITALIC,
                    );
                }
            }
            let well_bg = theme.surface_input;
            let inner_w = lw.saturating_sub(6).max(6);

            // Clear composer well row
            for cx in left.x + 1..left.x + left.width.saturating_sub(1) {
                buf[(cx, y)]
                    .set_symbol(" ")
                    .set_style(theme.input_well_style());
            }
            buf.set_stringn(
                left.x,
                y,
                "┃ ",
                2,
                rail_style_on(
                    c_row,
                    body_rows.max(1),
                    view.time,
                    view.mascot_mood,
                    pal,
                    well_bg,
                ),
            );
            buf.set_stringn(
                left.x + 2,
                y,
                "› ",
                2,
                Style::default()
                    .fg(theme.accent)
                    .bg(well_bg)
                    .add_modifier(Modifier::BOLD),
            );
            if !view.composer.is_empty() {
                let wrapped = wrap_with_cursor(&view.composer, view.composer_cursor, inner_w);
                let start_line = wrapped.lines.len().saturating_sub(1);
                let line_txt = wrapped
                    .lines
                    .get(start_line)
                    .map(String::as_str)
                    .unwrap_or("");
                render_input_line_with_pills_on_bg(
                    buf,
                    left.x + 4,
                    y,
                    line_txt,
                    inner_w,
                    &view.known_mentions,
                    theme,
                    well_bg,
                );
            } else if !view.queued.is_empty() {
                let latest = view.queued.last().map(String::as_str).unwrap_or("");
                let msg = format!(
                    "queued ({}) \"{}\" · enter again to steer now",
                    view.queued.len(),
                    latest
                );
                buf.set_stringn(
                    left.x + 4,
                    y,
                    truncate_width(&msg, inner_w),
                    inner_w,
                    Style::default()
                        .fg(theme.warning)
                        .bg(well_bg)
                        .add_modifier(Modifier::BOLD),
                );
            } else if let Some(ref flash) = view.status_flash {
                buf.set_stringn(
                    left.x + 4,
                    y,
                    truncate_width(flash, inner_w),
                    inner_w,
                    Style::default()
                        .fg(theme.accent)
                        .bg(well_bg)
                        .add_modifier(Modifier::BOLD),
                );
            } else {
                buf.set_stringn(
                    left.x + 4,
                    y,
                    truncate_width("Type follow-up or @skill...", inner_w),
                    inner_w,
                    Style::default()
                        .fg(theme.muted)
                        .bg(well_bg)
                        .add_modifier(Modifier::ITALIC),
                );
            }

            if popup_open && popup_rows > 0 {
                let py = y + 1;
                let pw = lw.saturating_sub(4).max(8) as u16;
                render_at_popup(
                    buf,
                    left.x + 2,
                    py,
                    pw,
                    popup_rows,
                    &view.composer_popup,
                    theme,
                );
            }
        }
    }

    if let Some(mut stage_rect) = right {
        stage_rect.y = area.y + bleed;
        stage_rect.height = area.height.saturating_sub(bleed);
        vex.render(stage_rect, buf, tier, pal);
    }

    body_rows.max(1)
}

#[allow(clippy::too_many_arguments)]
fn draw_trace_step_row(
    buf: &mut Buffer,
    x0: u16,
    y: u16,
    row: u16,
    body_rows: u16,
    lw: usize,
    step: &StepView,
    tick: u64,
    time: f32,
    mood: MascotMood,
    pal: vexo_fx::FxPalette,
    theme: Theme,
) {
    let is_running = matches!(step.status, StepStatus::Running);
    let mut rail_st = rail_style_on(row, body_rows.max(1), time, mood, pal, theme.surface_panel);
    if let Some(age_ms) = step.completed_age_ms {
        let ok = matches!(step.status, StepStatus::Done { ok: true, .. });
        if let Some(rip) = completion_ripple(age_ms as f32 / 1000.0, ok, pal) {
            rail_st = Style::default()
                .fg(rip.to_color())
                .bg(theme.surface_panel)
                .add_modifier(Modifier::BOLD);
        }
    }
    let (mark, mark_style) = match &step.status {
        StepStatus::Running => (
            spinner_frame(tick),
            Style::default()
                .fg(theme.warning)
                .bg(theme.surface_panel)
                .add_modifier(Modifier::BOLD),
        ),
        StepStatus::Done { ok: true, .. } => {
            if let Some(age_ms) = step.completed_age_ms
                && let Some(rip) = completion_ripple(age_ms as f32 / 1000.0, true, pal)
            {
                (
                    "✓",
                    Style::default()
                        .fg(rip.to_color())
                        .bg(theme.surface_panel)
                        .add_modifier(Modifier::BOLD),
                )
            } else {
                (
                    "✓",
                    Style::default()
                        .fg(theme.success)
                        .bg(theme.surface_panel)
                        .add_modifier(Modifier::BOLD),
                )
            }
        }
        StepStatus::Done { ok: false, .. } => (
            "✗",
            Style::default()
                .fg(theme.error)
                .bg(theme.surface_panel)
                .add_modifier(Modifier::BOLD),
        ),
    };
    buf.set_stringn(x0, y, "┃ ", 2, rail_st);
    buf.set_stringn(x0 + 2, y, mark, 2, mark_style);

    // Tinted semantic pill: " bash ", " logs ", " file ", ...
    let badge = step.tool.label();
    let pill_bg = theme
        .badge_pill_style(step.tool)
        .bg
        .unwrap_or(theme.surface_panel);
    let pill = format!(" {badge:<4} ");
    let _ = pill_bg;

    let intent_x = 12usize;
    let avail = lw.saturating_sub(intent_x + 1);
    if is_running {
        // Subtle elevated focus tint across active step row.
        let focus_bg = Color::Rgb(21, 32, 49);
        for cx in x0 + 1..x0 + lw.saturating_sub(1) as u16 {
            buf[(cx, y)]
                .set_symbol(" ")
                .set_style(Style::default().fg(theme.text).bg(focus_bg));
        }
        buf.set_stringn(x0 + 1, y, " ", 1, Style::default().bg(focus_bg));
        buf.set_stringn(x0 + 5, y, &pill, 6, theme.badge_pill_style(step.tool));
        buf.set_stringn(x0 + 11, y, " ", 1, Style::default().bg(focus_bg));
        let bcol = theme.badge_pill_style(step.tool).fg.unwrap_or(theme.accent);
        let base_rgb = vexo_fx::Rgba::from_color(bcol);
        let stops = [
            base_rgb,
            base_rgb.lerp(pal.shell_hi, 0.42),
            mood_color(mood, pal),
        ];
        aurora_text(
            buf,
            (x0 + intent_x as u16, y),
            &truncate_width(&step.intent, avail),
            avail,
            stops,
            time,
            false,
        );
    } else {
        buf.set_stringn(x0 + 4, y, " ", 1, Style::default().bg(buf[(x0 + 4, y)].bg));
        buf.set_stringn(x0 + 5, y, &pill, 6, theme.badge_pill_style(step.tool));
        buf.set_stringn(
            x0 + 11,
            y,
            " ",
            1,
            Style::default().bg(buf[(x0 + 11, y)].bg),
        );
        let intent = truncate_width(&step.intent, avail);
        let row_bg = buf[(x0 + intent_x as u16, y)].bg;
        buf.set_stringn(
            x0 + intent_x as u16,
            y,
            &intent,
            avail,
            Style::default().fg(theme.text).bg(row_bg),
        );
    }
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
    let bleed = sky_bleed_rows(max_h, tier);
    let min_stage_h = if tier == MascotTier::Full && right.is_some() {
        12.min(max_h.saturating_sub(bleed).max(4))
    } else if tier == MascotTier::Compact && right.is_some() {
        8.min(max_h.saturating_sub(bleed).max(4))
    } else {
        6
    };
    let ch = min_stage_h.min(max_h.saturating_sub(bleed).max(4));
    let h = (ch + bleed).min(max_h.max(3));
    let panel = Rect::new(left.x, area.y + bleed, left.width, ch);

    draw_card_shell(
        buf,
        panel,
        "confirmation required",
        [pal.warning, pal.coral, pal.accent],
        "action review",
        if view.guiding {
            CONFIRM_GUIDE_HINT
        } else {
            CONFIRM_HINT
        },
        view.time,
        vex.mood,
        pal,
        theme,
    );

    let body_rows = ch.saturating_sub(2).max(1);
    draw_confirm_card(
        buf,
        panel,
        area.y + bleed + 1,
        body_rows,
        view,
        view.tick,
        view.time,
        pal,
        theme,
    );

    if let Some(mut stage_rect) = right {
        stage_rect.y = area.y + bleed;
        stage_rect.height = area.height.saturating_sub(bleed);
        vex.render(stage_rect, buf, tier, pal);
    }

    h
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
    let stops = brand_blue_stops(theme.fx_palette());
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

    let rail_style = Style::default()
        .fg(Color::Rgb(46, 132, 162))
        .bg(Color::Reset);
    for l in wrap_text(&card.summary, w.saturating_sub(4))
        .into_iter()
        .take(3)
    {
        lines.push(Line::from(vec![
            Span::styled("  ┃ ", rail_style),
            Span::styled(l, theme.text_style()),
        ]));
    }

    for d in card.details.iter().take(3) {
        let item = truncate_width(d, w.saturating_sub(6));
        lines.push(Line::from(vec![
            Span::styled("  ┃ ", rail_style),
            Span::styled("· ", theme.accent_style()),
            Span::styled(item, theme.text_style()),
        ]));
    }

    if let Some(next) = &card.next_step {
        let next_clean = truncate_width(next, w.saturating_sub(12));
        lines.push(Line::from(vec![
            Span::styled("  ┃ ", rail_style),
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
        (220, 45),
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
                        current: "0.9.0".to_string(),
                        latest: "1.0.0".to_string(),
                        release_url: "https://github.com/maxy618/vexo/releases/tag/v1.0.0"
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
            assert!(text.contains("1.0.0"), "size {w}x{h}: missing version");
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
                popup: AtPopupState::default(),
                known_mentions: vec!["pptx".to_string(), "docx".to_string()],
                is_followup: false,
            };
            let layout = compute_input_layout(w, h, "", 0);
            assert_eq!(layout.tier, tier);
            let (content_rect, stage_rect, _) = stage_layout(Rect::new(0, 0, w, h));
            assert_eq!(
                content_rect.x, 0,
                "size {w}x{h}: output starts at left edge"
            );
            if tier == MascotTier::Full && h >= 12 {
                assert_eq!(layout.content_x, 0);
                assert_eq!(layout.cursor_x, 4);
                assert_eq!(layout.cursor_y, sky_bleed_rows(h, tier) + 1);
                let stage = stage_rect.expect("full tier stage");
                assert_eq!(content_rect.width, 64.min(w - 34));
                assert_eq!(stage.x, content_rect.x + content_rect.width + 2);
                if w >= 160 {
                    assert_eq!(stage.x, 66, "size {w}x{h}: Vex sits beside output");
                    assert_eq!(stage.x + stage.width, 98);
                    assert!(
                        stage.x + stage.width < w,
                        "size {w}x{h}: Vex must not be pinned to far right wall"
                    );
                }
            } else if tier == MascotTier::Compact {
                assert_eq!(layout.content_x, 0);
                let stage = stage_rect.expect("compact tier stage");
                assert_eq!(stage.x, content_rect.width + 1);
            }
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
                    MascotMood::Idle
                        .synonyms()
                        .iter()
                        .any(|s| right.contains(s)),
                    "size {w}x{h}: full caption missing, got {right:?}"
                );
            } else if tier == MascotTier::Compact && h >= 5 {
                assert!(
                    right.contains('▀') || right.contains('▄') || right.contains('█'),
                    "size {w}x{h}: compact half-block ink missing"
                );
            }

            // Working phase with live todo gradient bar + semantic badges + Vex 4.1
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
                MascotTier::Compact => h.min(8),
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
                assert!(
                    MascotMood::Thinking
                        .synonyms()
                        .iter()
                        .any(|s| right.contains(s)),
                    "size {w}x{h}: caption missing, got {right:?}"
                );
            }

            // Embedded confirmation keeping trace above + actual command + 3 arrow choices
            let mut vex = VexEngine::new();
            vex.set_mood(MascotMood::Confirm, pal);
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            working.pending_confirm = Some(ConfirmView::new(
                "Remove stray semicolon in nginx.conf".to_string(),
                "edit_file /etc/nginx/nginx.conf".to_string(),
                RiskLevel::Mutating,
                Some("- L14: server_name foo;;\n+ L14: server_name foo;".to_string()),
            ));
            let confirm_h = compute_working_height(w, h, &working).min(h);
            term.draw(|f| {
                let area = Rect::new(0, 0, w, confirm_h);
                let drawn = render_working(area, f.buffer_mut(), &working, &mut vex, theme);
                assert!(drawn >= 1 && drawn <= confirm_h);
            })
            .unwrap();
            let ctext = buffer_text(term.backend().buffer());
            assert!(
                ctext.contains("Yes") && ctext.contains("Guide") && ctext.contains("Cancel"),
                "size {w}x{h}: confirm arrow choices missing in {ctext}"
            );
            if w >= 80 {
                assert!(
                    ctext.contains("/etc/nginx/nginx.conf"),
                    "size {w}x{h}: confirm must show actual command"
                );
                assert!(
                    ctext.contains("nginx") && ctext.contains("logs"),
                    "size {w}x{h}: confirm must preserve trace above"
                );
            } else if w >= 56 {
                assert!(
                    ctext.contains("edit_file"),
                    "size {w}x{h}: confirm must show actual command"
                );
            }

            // Standalone confirm wrapper with diff preview
            let mut vex = VexEngine::new();
            vex.set_mood(MascotMood::Confirm, pal);
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            let confirm = ConfirmView::new(
                "Remove stray semicolon in nginx.conf".to_string(),
                "edit_file /etc/nginx/nginx.conf".to_string(),
                RiskLevel::Mutating,
                Some("- L14: server_name foo;;\n+ L14: server_name foo;".to_string()),
            );
            term.draw(|f| {
                let area = f.area();
                let ch = render_confirm(area, f.buffer_mut(), &confirm, &mut vex, theme);
                assert!(ch >= 1 && ch <= h);
            })
            .unwrap();
            let text = buffer_text(term.backend().buffer());
            assert!(
                text.to_ascii_lowercase().contains("confirm"),
                "size {w}x{h}: confirm title"
            );
            if w >= 48 {
                assert!(text.contains("Guide"), "size {w}x{h}: confirm guide button");
                assert!(
                    text.contains("Cancel"),
                    "size {w}x{h}: confirm cancel button"
                );
            }

            // API key prompt: no duplicate hint text, stage visible, footer hint present
            let mut vex = VexEngine::new();
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            let api_view = ApiKeyView {
                input: String::new(),
                cursor: 0,
                error: None,
                tick: 0,
                time: 0.2,
                keystroke_glow: 0.0,
            };
            term.draw(|f| {
                let area = f.area();
                let ah = render_api_key(area, f.buffer_mut(), &api_view, &mut vex, theme);
                assert!(ah >= 3 && ah <= h);
            })
            .unwrap();
            let api_text = buffer_text(term.backend().buffer());
            assert!(api_text.contains("API key missing"), "size {w}x{h}");
            assert!(api_text.contains("enter save"), "size {w}x{h}");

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

    #[test]
    fn renders_inline_mentions_popup_composer_and_bounded_inspector_across_sizes() {
        let theme = Theme::dark();
        for &(w, h) in SIZES {
            // 1) Inline mention pill background vs email non-pill
            let mut buf = Buffer::empty(Rect::new(0, 0, 40, 1));
            render_input_line_with_pills(
                &mut buf,
                0,
                0,
                "use @pptx and user@pptx.org",
                40,
                &["pptx".to_string(), "docx".to_string()],
                theme,
            );
            let mut pill_saw_bg = false;
            for x in 4..9u16 {
                if buf[(x, 0)].bg != Color::Reset {
                    pill_saw_bg = true;
                }
            }
            // Verify email tail at @pptx.org stays un-pilled
            let mut plain_email = Buffer::empty(Rect::new(0, 0, 30, 1));
            render_input_line_with_pills(
                &mut plain_email,
                0,
                0,
                "user@pptx.org",
                30,
                &["pptx".to_string()],
                theme,
            );
            assert_eq!(plain_email[(4, 0)].bg, Color::Reset);
            assert_eq!(plain_email[(5, 0)].bg, Color::Reset);
            assert_eq!(plain_email[(10, 0)].bg, Color::Reset);
            assert!(
                pill_saw_bg,
                "size {w}x{h}: expected inline @pptx background pill"
            );

            // 2) Multi-line popup under input with selection + scrollbar, NO /11 counter
            let mut vex = VexEngine::new();
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            let popup_items: Vec<AtCandidate> = [
                ("@pptx", "Document Studio Slides"),
                ("@docx", "Document Studio Word"),
                ("@pdf", "Document Studio PDF"),
                ("@media", "Media Processing"),
                ("@systemd-ops", "Systemd Units"),
                ("@net-debug", "Network Diagnostics"),
            ]
            .into_iter()
            .map(|(m, t)| AtCandidate {
                mention: m.to_string(),
                title: t.to_string(),
                kind: "skill",
            })
            .collect();
            let input_view = InputView {
                text: "make @do".to_string(),
                cursor: 8,
                model_label: "nemotron-3.5-super-vl".to_string(),
                tick: 1,
                time: 0.4,
                keystroke_glow: 0.3,
                popup: AtPopupState {
                    items: popup_items,
                    selected: 1,
                    scroll: 0,
                },
                known_mentions: vec!["docx".to_string(), "pptx".to_string()],
                is_followup: false,
            };
            let layout =
                compute_input_layout_with_popup(w, h, &input_view.text, input_view.cursor, 4);
            term.draw(|f| {
                let area = Rect::new(0, 0, w, layout.height.min(h));
                let ih = render_input(area, f.buffer_mut(), &input_view, &mut vex, theme);
                assert!(ih >= 2 && ih <= h);
            })
            .unwrap();
            let pop_text = buffer_text(term.backend().buffer());
            assert!(
                pop_text.contains("▸ @docx"),
                "size {w}x{h}: popup selection missing"
            );
            assert!(
                !pop_text.contains("(2/6)"),
                "size {w}x{h}: skill popup must not show /6 counter"
            );

            // 3) Working view: persistent composer + minimalist skill banner + bounded Ctrl+O inspector
            let mut vex = VexEngine::new();
            let mut working = WorkingView::new("audit configs".to_string());
            working.active_skill_banner = Some(("pptx".to_string(), false));
            working.loaded_skills = vec!["pptx".to_string()];
            working.composer = "also check @do".to_string();
            working.composer_cursor = working.composer.chars().count();
            working.known_mentions = vec!["docx".to_string(), "pptx".to_string()];
            working.queued = vec!["follow up msg".to_string()];
            for i in 1..=20usize {
                working.steps.push(StepView {
                    id: i,
                    tool: if i % 2 == 0 {
                        ToolBadge::Skill
                    } else {
                        ToolBadge::Bash
                    },
                    intent: format!("Step number {i} verification"),
                    command: Some(format!("echo step-{i}")),
                    status: StepStatus::Done {
                        ok: i % 5 != 0,
                        preview: format!("ok-{i}"),
                    },
                    completed_age_ms: Some(120),
                    completed_at: None,
                });
            }
            assert!(
                compute_working_height(w, h, &working) <= 15,
                "inspector must stay bounded"
            );
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            let wh = compute_working_height(w, h, &working).min(h);
            working.show_details = true;
            working.inspector_scroll = Some(0);
            term.draw(|f| {
                let area = Rect::new(0, 0, w, wh);
                let drawn = render_working(area, f.buffer_mut(), &working, &mut vex, theme);
                assert!(drawn >= 1 && drawn <= wh);
            })
            .unwrap();
            let insp_text = buffer_text(term.backend().buffer());
            assert!(
                insp_text.contains("skills: @pptx"),
                "size {w}x{h}: inspector missing skills"
            );
            assert!(
                insp_text.contains("Step number 1") || insp_text.contains("skills:"),
                "size {w}x{h}: top of inspector scroll missing"
            );

            // Compact mode with queued follow-up + skill banner
            working.show_details = false;
            working.inspector_scroll = None;
            let compact_h = compute_working_height(w, h, &working).min(h);
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            term.draw(|f| {
                let area = Rect::new(0, 0, w, compact_h);
                render_working(area, f.buffer_mut(), &working, &mut vex, theme);
            })
            .unwrap();
            let wtext = buffer_text(term.backend().buffer());
            assert!(wtext.contains("skil"), "size {w}x{h}: skill badge missing");
            assert!(wtext.contains("@pptx"), "size {w}x{h}: skill pill missing");
            assert!(
                wtext.contains("@do"),
                "size {w}x{h}: live composer text missing"
            );
        }
    }

    #[test]
    fn summary_vexo_brand_stays_cyan_without_green_o() {
        let card = SummaryCard {
            summary: "Fixed nginx.".to_string(),
            details: Vec::new(),
            next_step: None,
            steps_count: 1,
            tool_counts: Vec::new(),
            elapsed_ms: 1200,
            trace_id: 1,
            ctx_saved_bytes: 0,
        };
        let lines = summary_lines(&card, 100);
        let first = &lines[0];
        let brand_chars: Vec<(String, Color)> = first
            .spans
            .iter()
            .filter_map(|s| s.style.fg.map(|c| (s.content.to_string(), c)))
            .collect();
        let o_color = brand_chars
            .iter()
            .find(|(ch, _)| ch == "o")
            .map(|(_, c)| *c)
            .expect("vexo brand should contain 'o'");
        match o_color {
            Color::Rgb(r, g, b) => {
                assert!(
                    b >= g && g > r,
                    "vexo 'o' should stay cyan/blue, got rgb({r},{g},{b})"
                );
            }
            other => panic!("unexpected non-rgb color for vexo 'o': {other:?}"),
        }
    }

    #[test]
    fn followup_input_renders_anything_else_prompt_and_chip() {
        let theme = Theme::dark();
        let mut vex = VexEngine::new();
        let mut term = Terminal::new(TestBackend::new(100, 13)).unwrap();
        let view = InputView {
            text: String::new(),
            cursor: 0,
            model_label: "nemotron-3.5-super-vl".to_string(),
            tick: 0,
            time: 0.5,
            keystroke_glow: 0.0,
            popup: AtPopupState::default(),
            known_mentions: Vec::new(),
            is_followup: true,
        };
        term.draw(|f| {
            let area = f.area();
            render_input(area, f.buffer_mut(), &view, &mut vex, theme);
        })
        .unwrap();
        let text = buffer_text(term.backend().buffer());
        assert!(
            text.contains("Anything else?"),
            "follow-up placeholder missing: {text}"
        );
        assert!(
            text.contains("follow-up"),
            "follow-up header chip missing: {text}"
        );
    }
}
