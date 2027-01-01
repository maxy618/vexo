//! Transparent minimalist TUI renderers and layout geometry for vexo.

use std::cell::{Ref, RefCell};
use std::hash::{Hash, Hasher};
use std::time::Instant;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use vexo_fx::shaders::{
    aurora_text, completion_ripple, keystroke_accent, mood_aurora, mood_color,
    render_gradient_progress_bar,
};
use vexo_fx::{MascotMood, MascotTier, Rgba, VexEngine, stage_layout, tier_for_size};
use vexo_protocol::{
    ConfirmMode, EffortLevel, FileChange, RiskLevel, SummaryCard, TodoItem, TodoStatus, ToolBadge,
    UpdateInfo,
};

use crate::ambient;
use crate::motion;
use crate::text::{
    approx_tokens, clean_inline_markdown, ellipsis_frame, line_window_with_cursor, marquee_view,
    sanitize_inline, spinner_frame, str_width, truncate_width, wrap_text,
};
use crate::theme::{Theme, mascot_palette};

pub const PLACEHOLDER_INPUT: &str = "Describe a Linux problem or ask anything...";
pub const PLACEHOLDER_INPUT_MEDIUM: &str = "Ask anything or @skill...";
pub const PLACEHOLDER_INPUT_SMALL: &str = "Ask anything...";
pub const PLACEHOLDER_INPUT_TINY: &str = "Ask...";
pub const PLACEHOLDER_FOLLOWUP: &str = "Anything else?";
pub const PLACEHOLDER_FOLLOWUP_SMALL: &str = "Follow up...";
pub const INPUT_HINT: &str = "ctrl+e effort · ctrl+t mode · ctrl+p settings";
pub const INPUT_HINT_NARROW: &str = INPUT_HINT;
pub const INPUT_HINT_MINI: &str = INPUT_HINT;
pub const INPUT_FOLLOWUP_HINT: &str =
    "ctrl+e effort · ctrl+t mode · ctrl+o trace · ctrl+p settings";
pub const INPUT_FOLLOWUP_HINT_NARROW: &str = INPUT_FOLLOWUP_HINT;
pub const INPUT_POPUP_HINT: &str = "ctrl+e effort · ctrl+t mode · ctrl+p settings";
pub const INPUT_POPUP_HINT_NARROW: &str = INPUT_POPUP_HINT;
pub const WORKING_HINT: &str = "ctrl+e effort · ctrl+t mode · ctrl+o trace · ctrl+p settings";
pub const WORKING_HINT_NARROW: &str = WORKING_HINT;
pub const WORKING_POPUP_HINT: &str = "ctrl+e effort · ctrl+t mode · ctrl+p settings";
pub const WORKING_INSPECT_HINT: &str =
    "ctrl+o compact · ctrl+e effort · ctrl+t mode · ctrl+p settings";
pub const WORKING_INSPECT_HINT_NARROW: &str = WORKING_INSPECT_HINT;
pub const CONFIRM_TITLE: &str = "Confirmation required";
pub const CONFIRM_HINT: &str = "ctrl+e effort · ctrl+t mode";
pub const CONFIRM_HINT_NARROW: &str = CONFIRM_HINT;
pub const CONFIRM_GUIDE_HINT: &str = CONFIRM_HINT;
pub const UPDATE_HINT: &str = "";
pub const UPDATE_FAILED: &str = "Update failed";
pub const UPDATE_INSTALLING: &str = "Downloading and verifying SHA256...";
pub const API_KEY_TITLE: &str = "API key missing";
pub const API_KEY_HINT: &str = "Paste API key (stored locally with 0600 permissions)";
pub const API_KEY_FOOTER: &str = "ctrl+p provider";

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
pub enum TraceEntry {
    Thought { duration_ms: u64, tokens: usize },
    Step(usize),
}

#[derive(Debug, Clone)]
pub struct WorkingView {
    pub prompt: String,
    pub thinking: String,
    pub thinking_active: bool,
    pub thinking_chars: usize,
    pub thinking_started_at: Option<Instant>,
    pub trace: Vec<TraceEntry>,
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
    pub mode: ConfirmMode,
    pub effort: EffortLevel,
    pub status_notice: Option<String>,
}

impl WorkingView {
    pub fn new(prompt: String) -> Self {
        Self {
            prompt,
            thinking: String::new(),
            thinking_active: true,
            thinking_chars: 0,
            thinking_started_at: None,
            trace: Vec::new(),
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
            mode: ConfirmMode::Auto,
            effort: EffortLevel::Medium,
            status_notice: None,
        }
    }

    /// Starts tracking a reasoning block if one is not already active.
    pub fn push_thinking_chunk(&mut self, chunk: &str) {
        if self.thinking_started_at.is_none() {
            self.thinking_started_at = Some(Instant::now());
        }
        self.thinking_active = true;
        self.thinking.push_str(chunk);
        self.thinking_chars += chunk.chars().filter(|c| !c.is_whitespace()).count();
        if self.thinking.len() > 8192 {
            let drain_to = self.thinking.len() - 4096;
            let boundary = self
                .thinking
                .char_indices()
                .find(|(i, _)| *i >= drain_to)
                .map(|(i, _)| i)
                .unwrap_or(0);
            self.thinking.drain(..boundary);
        }
    }

    /// Collapses the current reasoning block into a concise trace row.
    pub fn finish_thinking(&mut self) {
        self.thinking_active = false;
        if let Some(started) = self.thinking_started_at.take() {
            let duration_ms = started.elapsed().as_millis() as u64;
            let tokens = self.thinking_chars.div_ceil(4);
            if tokens > 0 || !self.thinking.trim().is_empty() {
                self.trace.push(TraceEntry::Thought {
                    duration_ms,
                    tokens,
                });
                if self.trace.len() > 160 {
                    let excess = self.trace.len() - 160;
                    self.trace.drain(..excess);
                }
            }
        }
        self.thinking.clear();
        self.thinking_chars = 0;
    }

    pub fn trace_entries(&self) -> Vec<TraceEntry> {
        use std::collections::HashSet;
        let step_ids: HashSet<usize> = self.steps.iter().map(|s| s.id).collect();
        let mut out = Vec::with_capacity(self.trace.len() + self.steps.len());
        let mut seen: HashSet<usize> = HashSet::with_capacity(self.steps.len());
        for entry in &self.trace {
            match entry {
                TraceEntry::Thought { .. } => out.push(entry.clone()),
                TraceEntry::Step(id) => {
                    if step_ids.contains(id) {
                        seen.insert(*id);
                        out.push(entry.clone());
                    }
                }
            }
        }
        for step in &self.steps {
            if !seen.contains(&step.id) {
                out.push(TraceEntry::Step(step.id));
            }
        }
        out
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
    pub provider_name: String,
}

#[doc(hidden)]
#[derive(Debug, Clone)]
pub struct ChatCache {
    width: usize,
    hash: u64,
    rows: Vec<ChatRow>,
}

#[derive(Debug, Clone, Default)]
pub struct ChatTurn {
    pub steps: Vec<StepView>,
    pub answer: Vec<String>,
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
    pub mode: ConfirmMode,
    pub effort: EffortLevel,
    pub last_steps: Vec<StepView>,
    pub last_answer: Vec<String>,
    pub chat_history: Vec<ChatTurn>,
    #[doc(hidden)]
    pub chat_cache: RefCell<Option<ChatCache>>,
    pub last_elapsed_ms: Option<u64>,
    pub total_turns: usize,
    pub show_details: bool,
    pub inspector_scroll: Option<usize>,
    pub all_session_steps: Vec<StepView>,
    pub chat_scroll: Option<usize>,
    pub status_notice: Option<String>,
    pub cwd_label: String,
    pub provider_label: String,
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
}

#[derive(Debug, Clone, Default)]
pub struct SessionSummary {
    pub turns: Vec<String>,
    pub steps_count: usize,
    pub tool_counts: Vec<(String, usize)>,
    pub file_changes: Vec<FileChange>,
    pub elapsed_ms: u64,
    pub ctx_saved_bytes: usize,
    pub last_trace_id: i64,
    pub undo_session_id: Option<i64>,
}

impl SessionSummary {
    #[allow(clippy::too_many_arguments)]
    pub fn record_turn(
        &mut self,
        summary: &str,
        steps_count: usize,
        tool_counts: &[(String, usize)],
        file_changes: &[FileChange],
        elapsed_ms: u64,
        ctx_saved_bytes: usize,
        trace_id: i64,
        undo_session_id: Option<i64>,
    ) {
        let cleaned = clean_inline_markdown(summary.trim());
        if !cleaned.is_empty() {
            self.turns.push(cleaned);
        }
        self.steps_count += steps_count;
        self.elapsed_ms += elapsed_ms;
        self.ctx_saved_bytes = self.ctx_saved_bytes.max(ctx_saved_bytes);
        if trace_id > 0 {
            self.last_trace_id = trace_id;
        }
        if undo_session_id.is_some() {
            self.undo_session_id = undo_session_id;
        }
        for (tool, count) in tool_counts {
            if let Some((_, existing)) = self.tool_counts.iter_mut().find(|(t, _)| t == tool) {
                *existing += count;
            } else {
                self.tool_counts.push((tool.clone(), *count));
            }
        }
        for fc in file_changes {
            if let Some(existing) = self.file_changes.iter_mut().find(|c| c.path == fc.path) {
                existing.added += fc.added;
                existing.removed += fc.removed;
                existing.created &= fc.created;
                for l in &fc.diff_lines {
                    if existing.diff_lines.len() < 3 && !existing.diff_lines.contains(l) {
                        existing.diff_lines.push(l.clone());
                    }
                }
            } else {
                let mut item = fc.clone();
                item.diff_lines.truncate(3);
                self.file_changes.push(item);
            }
        }
    }

    pub fn has_turns(&self) -> bool {
        !self.turns.is_empty()
    }
}

fn brand_stops(pal: vexo_fx::FxPalette) -> [Rgba; 3] {
    [pal.accent, pal.web, Rgba::from_rgb(158, 228, 255)]
}

pub fn mode_color(mode: ConfirmMode, theme: Theme) -> Color {
    match mode {
        ConfirmMode::Auto => theme.accent,
        ConfirmMode::All => theme.warning,
        ConfirmMode::None => theme.success,
    }
}

pub fn effort_color(_effort: EffortLevel, theme: Theme) -> Color {
    theme.key_fg
}

fn draw_pill(buf: &mut Buffer, x: u16, y: u16, text: &str, max_w: u16, st: Style) -> u16 {
    let w = str_width(text) as u16;
    if w == 0 || max_w < w {
        return 0;
    }
    buf.set_stringn(x, y, text, w as usize, st);
    w
}

fn draw_model_chip(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    model_label: &str,
    max_w: u16,
    theme: Theme,
) -> u16 {
    if model_label.is_empty() || max_w < 10 {
        return 0;
    }
    // Cap very long model names cleanly before building the chip so pills never split mid-glyph.
    let capped = if str_width(model_label) > 24 {
        truncate_width(model_label, 22)
    } else {
        model_label.to_string()
    };
    let chip = format!(" {capped} ");
    draw_pill(buf, x, y, &chip, max_w, theme.model_chip_style())
}

#[allow(clippy::too_many_arguments)]
fn draw_header_bar(
    buf: &mut Buffer,
    x0: u16,
    width: u16,
    model_label: &str,
    elapsed_secs: Option<f32>,
    mode: ConfirmMode,
    effort: EffortLevel,
    time: f32,
    pal: vexo_fx::FxPalette,
    theme: Theme,
) {
    if width < 10 {
        return;
    }
    let fg_bg = theme.bg;

    // Measure right status pills first so left side never collides or clips.
    let mode_pill = format!(" {} ", mode.short_label());
    let mode_w = str_width(&mode_pill) as u16;
    let effort_full = format!(" effort: {} ", effort.short_label());
    let effort_short = format!(" {} ", effort.short_label());
    let (effort_pill, effort_w) = if width >= 62 {
        (effort_full.as_str(), str_width(&effort_full) as u16)
    } else {
        (effort_short.as_str(), str_width(&effort_short) as u16)
    };

    let show_effort = width >= 24 + effort_w;
    let show_mode = width >= 18;
    let right_reserve = if show_mode && show_effort {
        mode_w + 1 + effort_w + 1
    } else if show_mode {
        mode_w + 1
    } else {
        0
    };

    // Left brand: "◆ vexo" directly on native transparent canvas.
    let stops = brand_stops(pal);
    let brand_fg = stops[0].lerp(Rgba::WHITE, 0.25).to_color();
    let gem_fg = motion::pulse_color(
        brand_fg,
        Color::Rgb(255, 255, 255),
        time,
        2.7,
        0.0,
        0.55,
        theme,
    );
    buf.set_stringn(
        x0,
        0,
        "◆ ",
        2,
        Style::default()
            .fg(gem_fg)
            .bg(fg_bg)
            .add_modifier(Modifier::BOLD),
    );
    aurora_text(buf, (x0 + 2, 0), "vexo", 4, stops, time, true);

    let mut cx = x0 + 6;
    let left_limit = x0 + width.saturating_sub(right_reserve);

    // Optional elapsed pill (e.g. " 4.2s ")
    if let Some(secs) = elapsed_secs {
        let elapsed_pill = format!(" {secs:.1}s ");
        let ew = str_width(&elapsed_pill) as u16;
        if cx + 1 + ew <= left_limit {
            cx += 1;
            let elapsed_fg = motion::pulse_color(
                theme.accent,
                Color::Rgb(255, 255, 255),
                time,
                2.2,
                0.0,
                0.45,
                theme,
            );
            let elapsed_bg =
                motion::selection_glow_bg(theme.pill_bg, theme.accent, time, 0.2, theme);
            let st = Style::default()
                .fg(elapsed_fg)
                .bg(elapsed_bg)
                .add_modifier(Modifier::BOLD);
            cx += draw_pill(buf, cx, 0, &elapsed_pill, left_limit.saturating_sub(cx), st);
        }
    }

    // Optional model chip (whole pill only; never split mid-word).
    if !model_label.is_empty() && cx + 3 < left_limit {
        let cap_w = if str_width(model_label) > 24 {
            let capped = truncate_width(model_label, 22);
            str_width(&capped) as u16 + 2
        } else {
            str_width(model_label) as u16 + 2
        };
        let avail = left_limit.saturating_sub(cx + 1);
        if avail >= cap_w + 2 && cap_w >= 6 {
            cx += 1;
            let _ = draw_model_chip(buf, cx, 0, model_label, avail, theme);
        }
    }

    // Right side status pills: [ mode ] [ effort ]
    if show_mode {
        let mut bx = x0 + width.saturating_sub(right_reserve);
        bx += draw_pill(buf, bx, 0, &mode_pill, mode_w, theme.mode_pill_style(mode));
        if show_effort {
            bx += 1;
            let _ = draw_pill(
                buf,
                bx,
                0,
                effort_pill,
                effort_w,
                theme.effort_pill_style(effort),
            );
        }
    }
}

/// Parsed hotkey hint segment: only `ctrl+*` keycaps are kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HintSegment {
    pub key: String,
    pub desc: Option<String>,
}

pub fn parse_hint_segments(hint: &str) -> Vec<HintSegment> {
    let mut out = Vec::new();
    for seg in hint.split(" · ") {
        let mut parts = seg.trim().splitn(2, ' ');
        let key = parts.next().unwrap_or("").trim();
        if key.is_empty() || !key.starts_with("ctrl+") {
            continue;
        }
        let desc = parts
            .next()
            .map(str::trim)
            .filter(|d| !d.is_empty())
            .map(str::to_string);
        out.push(HintSegment {
            key: key.to_string(),
            desc,
        });
    }
    out
}

fn hint_segment_width(seg: &HintSegment) -> usize {
    let kpw = str_width(&seg.key) + 2;
    kpw + seg.desc.as_deref().map(|d| 1 + str_width(d)).unwrap_or(0)
}

/// Greedy wrap of hint segments into at most two rows, dropping segments that
/// still cannot fit whole (never clips a keycap or a word).
pub fn layout_hint_rows(hint: &str, max_w: usize) -> Vec<Vec<HintSegment>> {
    if max_w == 0 {
        return Vec::new();
    }
    let mut rows: Vec<Vec<HintSegment>> = Vec::new();
    let mut cur: Vec<HintSegment> = Vec::new();
    let mut cur_w = 0usize;
    for seg in parse_hint_segments(hint) {
        let sw = hint_segment_width(&seg);
        if sw > max_w {
            continue;
        }
        let need = if cur.is_empty() { 0 } else { 1 + sw };
        if cur.is_empty() || cur_w + need <= max_w {
            if !cur.is_empty() {
                cur_w += 1;
            }
            cur.push(seg);
            cur_w += sw;
        } else {
            rows.push(std::mem::take(&mut cur));
            if rows.len() >= 2 {
                break;
            }
            cur_w = sw;
            cur.push(seg);
        }
    }
    if !cur.is_empty() && rows.len() < 2 {
        rows.push(cur);
    }
    rows
}

pub fn hint_row_count(hint: &str, max_w: usize) -> u16 {
    layout_hint_rows(hint, max_w).len() as u16
}

/// Renders Ctrl-only footer keycaps in at most two wrapped rows.
pub fn draw_footer_hints(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    hint: &str,
    max_w: usize,
    theme: Theme,
) -> u16 {
    if max_w == 0 || hint.is_empty() {
        return 0;
    }
    let rows = layout_hint_rows(hint, max_w);
    let area = buf.area;
    let mut drawn = 0u16;
    for (ri, row) in rows.iter().enumerate() {
        let ry = y.saturating_add(ri as u16);
        if ry < area.y || ry >= area.y + area.height {
            continue;
        }
        let max_x = (area.x + area.width).min(x.saturating_add(max_w as u16));
        let mut cx = x;
        for (i, seg) in row.iter().enumerate() {
            let key_pill = format!(" {} ", seg.key);
            let kpw = str_width(&key_pill) as u16;
            let desc_part = seg.desc.as_deref().map(|d| format!(" {d}"));
            let dw = desc_part.as_deref().map(str_width).unwrap_or(0) as u16;
            let gap = if i > 0 { 1u16 } else { 0u16 };
            if cx.saturating_add(gap + kpw + dw) > max_x {
                break;
            }
            if i > 0 {
                buf.set_stringn(cx, ry, " ", 1, Style::default().fg(theme.dim).bg(theme.bg));
                cx += 1;
            }
            buf.set_stringn(cx, ry, &key_pill, kpw as usize, theme.keycap_style());
            cx += kpw;
            if let Some(dp) = desc_part {
                buf.set_stringn(
                    cx,
                    ry,
                    &dp,
                    dw as usize,
                    Style::default().fg(theme.muted).bg(theme.bg),
                );
                cx += dw;
            }
        }
        drawn += 1;
    }
    drawn
}

pub fn api_key_height(term_w: u16, term_h: u16) -> u16 {
    let tier = tier_for_size(term_w, term_h);
    let max_h = term_h.saturating_sub(1).max(1);
    match tier {
        MascotTier::Full => surface_height_for_tier(MascotTier::Full).min(max_h),
        MascotTier::Compact => surface_height_for_tier(MascotTier::Compact).min(max_h),
        MascotTier::Mini => surface_height_for_tier(MascotTier::Mini).min(max_h),
        _ => 4,
    }
}

pub fn api_key_cursor_pos(term_w: u16, term_h: u16, input_len: usize, cursor: usize) -> (u16, u16) {
    let w = term_w.max(20);
    let h = term_h.max(6);
    let probe = Rect::new(0, 0, w, api_key_height(w, h).min(h));
    let (content, _, _) = stage_layout(probe);
    let field_w = content.width.saturating_sub(6).max(4) as usize;
    let cur = cursor.min(input_len);
    let start = cur.saturating_sub(field_w.saturating_sub(2));
    let cx =
        (content.x + 4 + (cur - start) as u16).min(content.x + content.width.saturating_sub(2));
    (cx, 1)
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

#[allow(clippy::too_many_arguments)]
pub fn render_input_line_with_pills_bg(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    line: &str,
    max_w: usize,
    known_mentions: &[String],
    theme: Theme,
    plain_bg: Color,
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
            None => Style::default().fg(theme.text).bg(plain_bg),
        };
        buf.set_stringn(x + col as u16, y, &seg, rem, st);
        col += seg_w.min(rem);
    }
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
    render_input_line_with_pills_bg(buf, x, y, line, max_w, known_mentions, theme, theme.bg);
}

#[allow(clippy::too_many_arguments)]
pub fn render_at_popup(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    width: u16,
    max_rows: u16,
    popup: &AtPopupState,
    time: f32,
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
        if ry < buf.area.y || ry >= buf.area.y + buf.area.height {
            continue;
        }
        for cx in 0..width.min(buf.area.width.saturating_sub(x)) {
            buf[(x + cx, ry)]
                .set_symbol(" ")
                .set_style(Style::default().fg(theme.text).bg(theme.bg));
        }
        let marker = if selected { "▸ " } else { "  " };
        let row_style = if selected {
            let base = theme.popup_selected_style();
            let bg = motion::selection_glow_bg(
                base.bg.unwrap_or(theme.popup_selected_bg),
                theme.accent,
                time,
                0.0,
                theme,
            );
            let fg = motion::pulse_color(
                base.fg.unwrap_or(theme.text),
                Color::Rgb(255, 255, 255),
                time,
                2.4,
                0.0,
                0.55,
                theme,
            );
            base.bg(bg).fg(fg)
        } else {
            theme.popup_row_style()
        };
        if selected {
            for cx in 0..width.saturating_sub(if has_bar { 1 } else { 0 }) {
                buf[(x + cx, ry)].set_symbol(" ").set_style(row_style);
            }
        }
        let mention_w = str_width(&item.mention).min(row_w.saturating_sub(2));
        buf.set_stringn(x, ry, marker, 2, row_style);
        let mention_st = if selected {
            row_style
        } else {
            theme.mention_pill_style(item.mention.trim_start_matches('@'))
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
            let seed = desc
                .bytes()
                .fold(29u32, |acc, b| acc.wrapping_mul(31).wrapping_add(b as u32));
            let shown = marquee_view(&desc, avail, time, seed);
            buf.set_stringn(x + meta_x as u16, ry, &shown, avail, st);
        }
        if has_bar {
            let max_start = popup.items.len().saturating_sub(visible).max(1);
            let thumb_row = if total_rows <= 1 {
                0u16
            } else {
                ((start * (total_rows as usize - 1) + max_start / 2) / max_start) as u16
            };
            let (glyph, st) = if row == thumb_row {
                ("┃", theme.accent_style())
            } else {
                ("│", theme.dim_style())
            };
            buf.set_stringn(bar_x, ry, glyph, 1, st);
        }
    }
    total_rows
}

#[derive(Debug, Clone, Copy)]
struct InputGeometry {
    height: u16,
    input_row: u16,
    cursor_x: u16,
    cursor_y: u16,
    content_x: u16,
    content_w: u16,
    tier: MascotTier,
    chat_rows: u16,
    popup_row: Option<u16>,
    popup_rows: u16,
}

fn compute_input_geometry(
    term_w: u16,
    term_h: u16,
    text: &str,
    cursor: usize,
    popup_items: u16,
    has_followup_body: bool,
) -> InputGeometry {
    let max_h = term_h.saturating_sub(1).max(1);
    compute_input_geometry_with_max_h(term_w, max_h, text, cursor, popup_items, has_followup_body)
}

fn idle_placeholder(inner_w: usize) -> &'static str {
    if inner_w >= 44 {
        PLACEHOLDER_INPUT
    } else if inner_w >= 27 {
        PLACEHOLDER_INPUT_MEDIUM
    } else if inner_w >= 16 {
        PLACEHOLDER_INPUT_SMALL
    } else {
        PLACEHOLDER_INPUT_TINY
    }
}

fn followup_placeholder(inner_w: usize) -> &'static str {
    if inner_w >= 16 {
        PLACEHOLDER_FOLLOWUP
    } else {
        PLACEHOLDER_FOLLOWUP_SMALL
    }
}

fn idle_strip_rows(height: u16, min_rows: usize, popup_h: u16) -> u16 {
    if popup_h > 0 {
        return (min_rows as u16).max(1);
    }
    if height >= 12 {
        let max_strip = height.saturating_sub(6).max(1);
        (min_rows.max(2) as u16).min(max_strip)
    } else if height >= 8 {
        let max_strip = height.saturating_sub(6).max(1);
        (min_rows.max(1) as u16).min(max_strip)
    } else {
        (min_rows.max(1) as u16).min(height.saturating_sub(2).max(1))
    }
}

pub fn surface_height_for_tier(tier: MascotTier) -> u16 {
    match tier {
        MascotTier::Full => 14,
        MascotTier::Compact => 10,
        MascotTier::Mini => 8,
        MascotTier::Hidden => 7,
    }
}

/// Places the Vex canvas so its bleed rows never clip above the inline buffer.
pub fn vex_stage_rect(area: Rect, right: Option<Rect>, h: u16, tier: MascotTier) -> Option<Rect> {
    let offset = match tier {
        MascotTier::Full => 2u16,
        MascotTier::Compact | MascotTier::Mini => 1u16,
        MascotTier::Hidden => 0u16,
    };
    right.map(|mut r| {
        let y_off = offset.min(h.saturating_sub(1));
        r.y = area.y + y_off;
        r.height = h.saturating_sub(y_off);
        r
    })
}

fn input_hint_text(popup_open: bool, followup: bool) -> &'static str {
    if popup_open {
        INPUT_POPUP_HINT
    } else if followup {
        INPUT_FOLLOWUP_HINT
    } else {
        INPUT_HINT
    }
}

fn paint_row_bg(buf: &mut Buffer, x: u16, y: u16, width: u16, bg: Color) {
    if bg == Color::Reset || y >= buf.area.y + buf.area.height {
        return;
    }
    let max_x = (buf.area.x + buf.area.width).min(x.saturating_add(width));
    for cx in x..max_x {
        buf[(cx, y)].set_symbol(" ").set_bg(bg);
    }
}

fn paint_hairline(buf: &mut Buffer, x0: u16, y: u16, width: u16, time: f32, theme: Theme) {
    motion::paint_aurora_hairline(buf, x0, y, width, time, theme.fx_palette(), theme);
}

fn draw_idle_context_row(
    buf: &mut Buffer,
    x0: u16,
    y: u16,
    width: u16,
    view: &InputView,
    theme: Theme,
) {
    let max_x = x0.saturating_add(width);
    let mut cx = x0;
    let lbl_st = Style::default()
        .fg(theme.muted)
        .bg(theme.bg)
        .add_modifier(Modifier::ITALIC);
    let val_st = theme.value_pill_style(false);
    let gap = 2u16;

    if !view.cwd_label.is_empty() {
        let lbl = "in ";
        let lw = str_width(lbl) as u16;
        let chip_txt = format!(" {} ", view.cwd_label);
        let chip_w = str_width(&chip_txt) as u16;
        if cx + lw + chip_w <= max_x && width >= 14 {
            buf.set_stringn(cx, y, lbl, lw as usize, lbl_st);
            cx += lw;
            cx += draw_pill(buf, cx, y, &chip_txt, max_x.saturating_sub(cx), val_st);
        }
    }
    if !view.provider_label.is_empty() && width >= 20 {
        let lbl = "via ";
        let lw = str_width(lbl) as u16;
        let chip_txt = format!(" {} ", view.provider_label);
        let chip_w = str_width(&chip_txt) as u16;
        let lead = if cx > x0 { gap } else { 0 };
        if cx + lead + lw + chip_w <= max_x {
            cx += lead;
            buf.set_stringn(cx, y, lbl, lw as usize, lbl_st);
            cx += lw;
            let _ = draw_pill(buf, cx, y, &chip_txt, max_x.saturating_sub(cx), val_st);
        }
    }
}

#[doc(hidden)]
#[derive(Debug, Clone)]
pub enum ChatRow {
    Step {
        mark: &'static str,
        fg: Color,
        tool: ToolBadge,
        intent: String,
    },
    Plain(String, InspectorTone),
}

fn compute_input_geometry_with_max_h(
    term_w: u16,
    max_h: u16,
    text: &str,
    cursor: usize,
    popup_items: u16,
    has_followup_body: bool,
) -> InputGeometry {
    let w = term_w.max(20);
    let probe = Rect::new(0, 0, w, max_h);
    let (content, _, tier) = stage_layout(probe);
    let content_w = content.width;

    if has_followup_body {
        // Steady height matching active Vex tier and fully containing its bleed/caption.
        let hint = input_hint_text(popup_items > 0, true);
        let hint_rows = hint_row_count(hint, content_w.saturating_sub(2) as usize).max(1);
        let height = surface_height_for_tier(tier).min(max_h).max(1);
        let input_row = height.saturating_sub(1 + hint_rows).max(1);
        let chat_rows = input_row.saturating_sub(2);
        let inner_w = content_w.saturating_sub(6).max(8) as usize;
        let wrapped = wrap_with_cursor(text, cursor, inner_w);
        let popup_h = popup_items.min(4).min(chat_rows);
        let cursor_x = (content.x + 4 + wrapped.cursor_col as u16)
            .min(content.x + content_w.saturating_sub(2));
        let cursor_y = input_row;
        let popup_row = if popup_h > 0 {
            Some(input_row.saturating_sub(1 + popup_h))
        } else {
            None
        };
        return InputGeometry {
            height,
            input_row,
            cursor_x,
            cursor_y,
            content_x: content.x,
            content_w,
            tier,
            chat_rows,
            popup_row,
            popup_rows: popup_h,
        };
    }

    let inner_w = content_w.saturating_sub(6).max(8) as usize;
    let wrapped = wrap_with_cursor(text, cursor, inner_w);
    let raw_popup_h = if text.contains('@') || popup_items > 0 {
        popup_items.min(4)
    } else {
        0
    };
    let hint = input_hint_text(raw_popup_h > 0, false);
    let hint_rows = hint_row_count(hint, content_w.saturating_sub(2) as usize).max(1);
    let min_tier_h = surface_height_for_tier(tier);
    let show_chrome_floor = if raw_popup_h > 0 { 8 } else { 0 };
    let base_min = min_tier_h.max(show_chrome_floor);
    let content_need = 2 + wrapped.lines.len() as u16 + raw_popup_h + hint_rows + 1;
    let height = content_need.max(base_min).min(max_h).max(1);
    let input_row: u16 = if height >= 8 { 2 } else { 1 };
    let popup_h = raw_popup_h.min(height.saturating_sub(input_row + hint_rows + 1));
    let strip_min = idle_strip_rows(height, wrapped.lines.len(), popup_h);
    let footer_reserved = hint_rows + 1;
    let max_input_rows = height
        .saturating_sub(input_row + popup_h + footer_reserved)
        .min(strip_min.max(1))
        .max(1) as usize;
    let scroll_start = if wrapped.cursor_row >= max_input_rows {
        wrapped.cursor_row + 1 - max_input_rows
    } else {
        0
    };
    let cursor_x =
        (content.x + 4 + wrapped.cursor_col as u16).min(content.x + content_w.saturating_sub(2));
    let cursor_y = input_row + (wrapped.cursor_row - scroll_start) as u16;
    let vis_input_rows = wrapped
        .lines
        .len()
        .saturating_sub(scroll_start)
        .min(max_input_rows) as u16;
    let strip_rows = idle_strip_rows(height, vis_input_rows.max(1) as usize, popup_h);
    let popup_row = if popup_h > 0 {
        Some((input_row + strip_rows).min(height.saturating_sub(1 + popup_h)))
    } else {
        None
    };
    InputGeometry {
        height,
        input_row,
        cursor_x,
        cursor_y,
        content_x: content.x,
        content_w,
        tier,
        chat_rows: 0,
        popup_row,
        popup_rows: popup_h,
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
    let g = compute_input_geometry(term_w, term_h, text, cursor, popup_items, false);
    InputLayout {
        height: g.height,
        cursor_x: g.cursor_x,
        cursor_y: g.cursor_y,
        left_w: g.content_w,
        content_x: g.content_x,
        input_start_row: g.input_row,
        tier: g.tier,
    }
}

pub fn compute_followup_input_layout(
    term_w: u16,
    term_h: u16,
    text: &str,
    cursor: usize,
    popup_items: u16,
) -> InputLayout {
    let g = compute_input_geometry(term_w, term_h, text, cursor, popup_items, true);
    InputLayout {
        height: g.height,
        cursor_x: g.cursor_x,
        cursor_y: g.cursor_y,
        left_w: g.content_w,
        content_x: g.content_x,
        input_start_row: g.input_row,
        tier: g.tier,
    }
}

pub fn followup_input_height(term_w: u16, term_h: u16, is_followup: bool) -> u16 {
    let g = compute_input_geometry(term_w, term_h, "", 0, 0, is_followup);
    g.height
}

fn build_chat_turn_lines(steps: &[StepView], answer: &[String], width: usize) -> Vec<ChatRow> {
    let mut out = Vec::new();
    let w = width.max(12);
    let recent_steps: Vec<&StepView> = steps
        .iter()
        .rev()
        .take(3)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    for step in recent_steps {
        let (mark, fg) = match &step.status {
            StepStatus::Running => ("●", Color::Rgb(78, 242, 255)),
            StepStatus::Done { ok: true, .. } => ("✓", Color::Rgb(86, 240, 165)),
            StepStatus::Done { ok: false, .. } => ("✗", Color::Rgb(255, 92, 108)),
        };
        out.push(ChatRow::Step {
            mark,
            fg,
            tool: step.tool,
            intent: step.intent.trim().to_string(),
        });
    }
    if !answer.is_empty() && !steps.is_empty() {
        out.push(ChatRow::Plain(String::new(), InspectorTone::Dim));
    }
    for raw in answer {
        let clean = clean_inline_markdown(raw.trim());
        if clean.is_empty() {
            out.push(ChatRow::Plain(String::new(), InspectorTone::Text));
            continue;
        }
        for wrapped in wrap_text(&clean, w) {
            out.push(ChatRow::Plain(wrapped, InspectorTone::Text));
        }
    }
    out
}

fn build_chat_lines(view: &InputView, width: usize) -> Vec<ChatRow> {
    let mut out = Vec::new();
    for turn in &view.chat_history {
        let rows = build_chat_turn_lines(&turn.steps, &turn.answer, width);
        if rows.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(ChatRow::Plain(String::new(), InspectorTone::Dim));
        }
        out.extend(rows);
    }
    let rows = build_chat_turn_lines(&view.last_steps, &view.last_answer, width);
    if !rows.is_empty() {
        if !out.is_empty() {
            out.push(ChatRow::Plain(String::new(), InspectorTone::Dim));
        }
        out.extend(rows);
    }
    out
}

fn hash_steps_and_answer(steps: &[StepView], answer: &[String], h: &mut impl Hasher) {
    for s in steps {
        s.id.hash(h);
        s.intent.hash(h);
        s.tool.label().hash(h);
        match &s.status {
            StepStatus::Running => 0u8.hash(h),
            StepStatus::Done { ok, .. } => (1u8, *ok).hash(h),
        }
    }
    for line in answer {
        line.hash(h);
    }
}

fn chat_content_hash(view: &InputView) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    view.chat_history.len().hash(&mut h);
    for turn in &view.chat_history {
        turn.steps.len().hash(&mut h);
        turn.answer.len().hash(&mut h);
        hash_steps_and_answer(&turn.steps, &turn.answer, &mut h);
    }
    view.last_steps.len().hash(&mut h);
    view.last_answer.len().hash(&mut h);
    hash_steps_and_answer(&view.last_steps, &view.last_answer, &mut h);
    h.finish()
}

fn cached_chat_rows(view: &InputView, width: usize) -> Ref<'_, Vec<ChatRow>> {
    let want_hash = chat_content_hash(view);
    {
        let mut cache = view.chat_cache.borrow_mut();
        let stale = match cache.as_ref() {
            Some(c) => c.width != width || c.hash != want_hash,
            None => true,
        };
        if stale {
            *cache = Some(ChatCache {
                width,
                hash: want_hash,
                rows: build_chat_lines(view, width),
            });
        }
    }
    Ref::map(view.chat_cache.borrow(), |c| {
        &c.as_ref().expect("chat cache populated").rows
    })
}

pub fn chat_max_scroll(view: &InputView, term_w: u16, term_h: u16) -> usize {
    let g = compute_input_geometry(term_w, term_h, "", 0, 0, true);
    let popup_take = if view.popup.items.is_empty() {
        0
    } else {
        view.popup.items.len().min(4) as u16
    };
    let visible = g.chat_rows.saturating_sub(popup_take) as usize;
    let text_w = g.content_w.saturating_sub(3) as usize;
    let lines_count = if view.show_details {
        build_inspector_lines_from_parts(&view.all_session_steps, &[], text_w).len()
    } else {
        cached_chat_rows(view, text_w).len()
    };
    lines_count.saturating_sub(visible)
}

#[allow(clippy::too_many_arguments)]
fn render_step_pill_line(
    buf: &mut Buffer,
    cx0: u16,
    y: u16,
    cw: u16,
    mark: &str,
    mark_fg: Color,
    tool: ToolBadge,
    intent: &str,
    time: f32,
    theme: Theme,
) {
    let label = tool.label();
    let pill = format!(" {label:<4} ");
    let pw = str_width(&pill) as u16;
    let intent_x = cx0 + 2 + 2 + pw + 1;
    let avail = cw.saturating_sub(2 + 2 + pw + 1);
    buf.set_stringn(
        cx0 + 2,
        y,
        mark,
        2,
        Style::default()
            .fg(mark_fg)
            .bg(theme.bg)
            .add_modifier(Modifier::BOLD),
    );
    buf.set_stringn(cx0 + 4, y, &pill, pw as usize, theme.badge_pill_style(tool));
    if avail > 0 {
        let seed = intent
            .bytes()
            .fold(19u32, |acc, b| acc.wrapping_mul(31).wrapping_add(b as u32));
        let shown = marquee_view(intent, avail as usize, time, seed);
        buf.set_stringn(
            intent_x,
            y,
            &shown,
            avail as usize,
            Style::default().fg(theme.text).bg(theme.bg),
        );
    }
}

pub fn render_input(
    area: Rect,
    buf: &mut Buffer,
    view: &InputView,
    vex: &mut VexEngine,
    theme: Theme,
) -> u16 {
    if area.width == 0 || area.height == 0 {
        return 0;
    }
    let pal = theme.fx_palette();
    let time = view.time;
    let has_body = view.is_followup
        || view.total_turns > 0
        || !view.last_steps.is_empty()
        || !view.last_answer.is_empty();
    let popup_items = view.popup.items.len().min(4) as u16;
    let alloc_h = area.height.max(1);
    let g = compute_input_geometry_with_max_h(
        area.width,
        alloc_h,
        &view.text,
        view.cursor,
        popup_items,
        has_body,
    );
    let h = g.height.min(alloc_h);
    let (content, right, tier) = stage_layout(Rect::new(area.x, area.y, area.width, h));
    let cx0 = area.x + content.x;
    let cw = content.width;

    draw_header_bar(
        buf,
        cx0,
        cw,
        &view.model_label,
        view.last_elapsed_ms.map(|ms| ms as f32 / 1000.0),
        view.mode,
        view.effort,
        time,
        pal,
        theme,
    );

    if has_body {
        let hint = input_hint_text(!view.popup.items.is_empty(), true);
        let hint_rows = hint_row_count(hint, cw.saturating_sub(2) as usize).max(1);
        let input_row = g
            .input_row
            .min(h.saturating_sub(hint_rows + 1))
            .min(h.saturating_sub(1));
        let chat_rows = input_row.saturating_sub(2);
        let text_w = cw.saturating_sub(3) as usize;
        let popup_take = g.popup_rows.min(chat_rows);
        let vis_rows = chat_rows.saturating_sub(popup_take) as usize;

        let inspector_rows: Vec<ChatRow> = if view.show_details {
            build_inspector_lines_from_parts(&view.all_session_steps, &[], text_w)
                .into_iter()
                .map(|(s, t)| ChatRow::Plain(s, t))
                .collect()
        } else {
            Vec::new()
        };
        let chat_cache_ref: Option<Ref<'_, Vec<ChatRow>>> = if view.show_details {
            None
        } else {
            Some(cached_chat_rows(view, text_w))
        };
        let chat_lines: &[ChatRow] = match &chat_cache_ref {
            Some(rows) => rows.as_slice(),
            None => inspector_rows.as_slice(),
        };

        let scrollable = chat_lines.len() > vis_rows;
        let max_scroll = chat_lines.len().saturating_sub(vis_rows);
        let offset = view
            .chat_scroll
            .map(|s| s.min(max_scroll))
            .unwrap_or(max_scroll);

        for (i, row_item) in chat_lines.iter().skip(offset).take(vis_rows).enumerate() {
            let y = area.y + 1 + i as u16;
            motion::paint_rail(
                buf,
                cx0,
                y,
                i as u16,
                vis_rows.max(1) as u16,
                time,
                false,
                vex.mood,
                pal,
                theme,
            );
            match row_item {
                ChatRow::Step {
                    mark,
                    fg,
                    tool,
                    intent,
                } => {
                    let mark_col = if *mark == "●" {
                        theme.accent
                    } else if *mark == "✗" {
                        theme.error
                    } else {
                        theme.success
                    };
                    let _ = fg;
                    render_step_pill_line(
                        buf, cx0, y, cw, mark, mark_col, *tool, intent, time, theme,
                    );
                }
                ChatRow::Plain(text, tone) => {
                    let (fg, bold) = match tone {
                        InspectorTone::Accent => (theme.accent, true),
                        InspectorTone::Success => (theme.success, false),
                        InspectorTone::Error => (theme.error, true),
                        InspectorTone::Text => (theme.text, false),
                        InspectorTone::Muted => (theme.muted, false),
                        InspectorTone::Dim => (theme.dim, false),
                    };
                    let mut st = Style::default().fg(fg).bg(theme.bg);
                    if bold {
                        st = st.add_modifier(Modifier::BOLD);
                    }
                    buf.set_stringn(cx0 + 2, y, truncate_width(text, text_w), text_w, st);
                }
            }
            if scrollable && cw >= 12 {
                let bar_x = cx0 + cw - 1;
                let thumb = if chat_lines.len() <= vis_rows || vis_rows <= 1 {
                    0
                } else {
                    (offset * (vis_rows - 1)) / max_scroll.max(1)
                };
                let (glyph, gst) =
                    if i == thumb || (vis_rows >= 6 && i == thumb + 1 && max_scroll > 8) {
                        (
                            "┃",
                            Style::default()
                                .fg(theme.accent)
                                .bg(theme.bg)
                                .add_modifier(Modifier::BOLD),
                        )
                    } else {
                        ("│", Style::default().fg(theme.dim).bg(theme.bg))
                    };
                buf.set_stringn(bar_x, y, glyph, 1, gst);
            }
        }

        // Subtle hairline separator above the inline input row.
        if input_row > 1 {
            paint_hairline(buf, cx0, area.y + input_row - 1, cw, time, theme);
        }

        // @ autocomplete popup overlays bottom rows of chat viewport right above input.
        if popup_take > 0 {
            let py = g
                .popup_row
                .unwrap_or(input_row.saturating_sub(1 + popup_take))
                .min(input_row.saturating_sub(1 + popup_take));
            let pw = cw.saturating_sub(2).max(8);
            render_at_popup(
                buf,
                cx0 + 2,
                area.y + py,
                pw,
                popup_take,
                &view.popup,
                time,
                theme,
            );
        }

        // Inline input row with subtle lifted strip on focus.
        let iy = area.y + input_row;
        if cw > 2 {
            paint_row_bg(buf, cx0 + 2, iy, cw - 2, theme.input_bg);
        }
        motion::paint_rail(
            buf,
            cx0,
            iy,
            0,
            chat_rows.max(1),
            time,
            true,
            vex.mood,
            pal,
            theme,
        );
        let chev_col = keystroke_accent(pal.accent, view.keystroke_glow);
        let chev_col = motion::pulse_color(
            chev_col,
            Color::Rgb(255, 255, 255),
            time,
            3.0,
            0.0,
            0.55 + 0.35 * view.keystroke_glow,
            theme,
        );
        buf.set_stringn(
            cx0 + 2,
            iy,
            "› ",
            2,
            Style::default()
                .fg(chev_col)
                .bg(theme.input_bg)
                .add_modifier(Modifier::BOLD),
        );
        let inner_w = cw.saturating_sub(6).max(8) as usize;
        let wrapped = wrap_with_cursor(&view.text, view.cursor, inner_w);
        let cur_line = wrapped
            .lines
            .get(wrapped.cursor_row)
            .map(String::as_str)
            .unwrap_or("");
        if let Some(ref notice) = view.status_notice {
            if view.text.is_empty() {
                let shown = marquee_view(notice, inner_w, time, 23);
                buf.set_stringn(
                    cx0 + 4,
                    iy,
                    &shown,
                    inner_w,
                    Style::default().fg(theme.accent).bg(theme.input_bg),
                );
            } else {
                render_input_line_with_pills_bg(
                    buf,
                    cx0 + 4,
                    iy,
                    cur_line,
                    inner_w,
                    &view.known_mentions,
                    theme,
                    theme.input_bg,
                );
            }
        } else if view.text.is_empty() {
            buf.set_stringn(
                cx0 + 4,
                iy,
                followup_placeholder(inner_w),
                str_width(followup_placeholder(inner_w)),
                Style::default()
                    .fg(theme.muted)
                    .bg(theme.input_bg)
                    .add_modifier(Modifier::ITALIC),
            );
        } else {
            render_input_line_with_pills_bg(
                buf,
                cx0 + 4,
                iy,
                cur_line,
                inner_w,
                &view.known_mentions,
                theme,
                theme.input_bg,
            );
        }
        motion::apply_surface_wash(
            buf,
            Rect::new(cx0 + 2, iy, cw.saturating_sub(2), 1),
            time,
            pal,
            theme,
        );

        let hint_y = area.y + h.saturating_sub(hint_rows);
        draw_footer_hints(
            buf,
            cx0 + 2,
            hint_y,
            hint,
            cw.saturating_sub(2) as usize,
            theme,
        );
    } else {
        // Fresh start (0 turns): structured grounded composer strip + context + optional @ popup.
        let inner_w = cw.saturating_sub(6).max(8) as usize;
        let wrapped = wrap_with_cursor(&view.text, view.cursor, inner_w);
        let popup_take = g.popup_rows;
        let hint = input_hint_text(!view.popup.items.is_empty(), false);
        let hint_rows = hint_row_count(hint, cw.saturating_sub(2) as usize).max(1);
        let input_row = g
            .input_row
            .min(h.saturating_sub(hint_rows + 1))
            .min(h.saturating_sub(1));
        let footer_reserved = hint_rows + 1;
        let max_input_rows = h
            .saturating_sub(input_row + popup_take + footer_reserved)
            .max(1) as usize;
        let scroll_start = if wrapped.cursor_row >= max_input_rows {
            wrapped.cursor_row + 1 - max_input_rows
        } else {
            0
        };
        let vis_rows = wrapped
            .lines
            .len()
            .saturating_sub(scroll_start)
            .min(max_input_rows);
        let strip_rows = idle_strip_rows(h, vis_rows.max(1), popup_take);

        // Subtle lifted composer strip covering all strip rows with a continuous vertical rail.
        let focus_sr = wrapped
            .cursor_row
            .saturating_sub(scroll_start)
            .min(strip_rows.saturating_sub(1) as usize) as u16;
        if cw > 2 {
            for sr in 0..strip_rows {
                let sy = area.y + input_row + sr;
                if sy < area.y + h.saturating_sub(hint_rows + 1) {
                    paint_row_bg(buf, cx0 + 2, sy, cw - 2, theme.input_bg);
                    motion::paint_rail(
                        buf,
                        cx0,
                        sy,
                        sr,
                        strip_rows.max(1),
                        time,
                        sr == focus_sr,
                        vex.mood,
                        pal,
                        theme,
                    );
                }
            }
        }

        let placeholder = idle_placeholder(inner_w);
        for (i, line) in wrapped
            .lines
            .iter()
            .skip(scroll_start)
            .take((vis_rows as u16).min(strip_rows) as usize)
            .enumerate()
        {
            let y = area.y + input_row + i as u16;
            if y >= area.y + h.saturating_sub(1) {
                break;
            }
            if scroll_start + i == 0 {
                let chev_col = keystroke_accent(pal.accent, view.keystroke_glow);
                let chev_col = motion::pulse_color(
                    chev_col,
                    Color::Rgb(255, 255, 255),
                    time,
                    3.0,
                    0.0,
                    0.55 + 0.35 * view.keystroke_glow,
                    theme,
                );
                buf.set_stringn(
                    cx0 + 2,
                    y,
                    "› ",
                    2,
                    Style::default()
                        .fg(chev_col)
                        .bg(theme.input_bg)
                        .add_modifier(Modifier::BOLD),
                );
            } else {
                buf.set_stringn(cx0 + 2, y, "  ", 2, Style::default().bg(theme.input_bg));
            }
            if view.text.is_empty() && i == 0 {
                if let Some(ref notice) = view.status_notice {
                    let shown = marquee_view(notice, inner_w, time, 23);
                    buf.set_stringn(
                        cx0 + 4,
                        y,
                        &shown,
                        inner_w,
                        Style::default().fg(theme.accent).bg(theme.input_bg),
                    );
                } else {
                    buf.set_stringn(
                        cx0 + 4,
                        y,
                        placeholder,
                        str_width(placeholder),
                        Style::default()
                            .fg(theme.dim)
                            .bg(theme.input_bg)
                            .add_modifier(Modifier::ITALIC),
                    );
                }
            } else {
                render_input_line_with_pills_bg(
                    buf,
                    cx0 + 4,
                    y,
                    line,
                    inner_w,
                    &view.known_mentions,
                    theme,
                    theme.input_bg,
                );
            }
        }
        motion::apply_surface_wash(
            buf,
            Rect::new(
                cx0 + 2,
                area.y + input_row,
                cw.saturating_sub(2),
                strip_rows,
            ),
            time,
            pal,
            theme,
        );

        let hint_y = area.y + h.saturating_sub(hint_rows);

        if popup_take > 0 {
            let py = g
                .popup_row
                .unwrap_or((input_row + strip_rows).min(h.saturating_sub(1 + popup_take)));
            let pw = cw.saturating_sub(2).max(8);
            render_at_popup(
                buf,
                cx0 + 2,
                area.y + py,
                pw,
                popup_take,
                &view.popup,
                time,
                theme,
            );
        }
        let after_strip = input_row + strip_rows;
        let hint_top = h.saturating_sub(hint_rows);
        if popup_take > 0 {
            if hint_top > 1 && h >= 5 {
                paint_hairline(buf, cx0, area.y + hint_top - 1, cw, time, theme);
            }
        } else if after_strip < hint_top {
            let sep_y = area.y + after_strip;
            paint_hairline(buf, cx0, sep_y, cw, time, theme);
            let ctx_y = sep_y + 1;
            if ctx_y < area.y + hint_top {
                draw_idle_context_row(buf, cx0, ctx_y, cw, view, theme);
            }
        } else if hint_top > 1 && h >= 5 {
            paint_hairline(buf, cx0, area.y + hint_top - 1, cw, time, theme);
        }
        draw_footer_hints(
            buf,
            cx0 + 2,
            hint_y,
            hint,
            cw.saturating_sub(2) as usize,
            theme,
        );
    }
    ambient::paint_ambient(
        buf,
        Rect::new(cx0, area.y + 1, cw, h.saturating_sub(1)),
        time,
        theme,
        vex.mood,
    );
    if let Some(stage_rect) = vex_stage_rect(area, right, h, tier) {
        vex.render(stage_rect, buf, tier, mascot_palette());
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
    if area.width == 0 || area.height == 0 {
        return 0;
    }
    let (left, right, tier) = stage_layout(area);
    let u = &view.update;
    let base_h: u16 = if u.installing || u.result.is_some() {
        4
    } else {
        3
    };
    let desired_h = match tier {
        MascotTier::Full => surface_height_for_tier(MascotTier::Full),
        MascotTier::Compact => surface_height_for_tier(MascotTier::Compact),
        MascotTier::Mini => surface_height_for_tier(MascotTier::Mini),
        MascotTier::Hidden => base_h,
    };
    let h = desired_h.min(area.height.max(1));
    let cw = left.width as usize;

    let stops = brand_stops(pal);
    let time = u.time;
    aurora_text(buf, (area.x, area.y), "◆ vexo", 6, stops, time, true);
    buf.set_stringn(
        area.x + 8,
        area.y,
        truncate_width(
            &format!("v{} available (current v{})", u.info.latest, u.info.current),
            cw.saturating_sub(10),
        ),
        cw.saturating_sub(10),
        Style::default()
            .fg(theme.text)
            .bg(theme.bg)
            .add_modifier(Modifier::BOLD),
    );

    if h <= 1 {
        return h;
    }

    if let Some(res) = &u.result {
        let (icon, msg, color) = match res {
            Ok(v) => ("✓", format!("Updated to v{v}."), theme.success),
            Err(e) => ("✗", format!("{UPDATE_FAILED}: {e}"), theme.error),
        };
        let fg = motion::pulse_color(color, Color::Rgb(255, 255, 255), time, 2.5, 0.0, 0.5, theme);
        let st = Style::default().fg(color).bg(theme.bg);
        buf.set_stringn(
            area.x,
            area.y + 1,
            motion::rail_glyph(true),
            2,
            Style::default().fg(fg).bg(theme.bg),
        );
        buf.set_stringn(
            area.x + 2,
            area.y + 1,
            icon,
            2,
            Style::default()
                .fg(fg)
                .bg(theme.bg)
                .add_modifier(Modifier::BOLD),
        );
        buf.set_stringn(
            area.x + 4,
            area.y + 1,
            truncate_width(&msg, cw.saturating_sub(6)),
            cw.saturating_sub(6),
            st,
        );
    } else if u.installing {
        buf.set_stringn(
            area.x,
            area.y + 1,
            motion::rail_glyph(true),
            2,
            Style::default()
                .fg(motion::pulse_color(
                    theme.accent,
                    Color::Rgb(255, 255, 255),
                    time,
                    2.6,
                    0.0,
                    0.55,
                    theme,
                ))
                .bg(theme.bg),
        );
        let msg = format!("{} {UPDATE_INSTALLING}", spinner_frame(u.tick));
        let msg_fg = motion::pulse_color(
            theme.warning,
            Color::Rgb(255, 255, 255),
            time,
            2.2,
            0.0,
            0.35,
            theme,
        );
        buf.set_stringn(
            area.x + 2,
            area.y + 1,
            truncate_width(&msg, cw.saturating_sub(4)),
            cw.saturating_sub(4),
            Style::default().fg(msg_fg).bg(theme.bg),
        );
    } else {
        buf.set_stringn(
            area.x,
            area.y + 1,
            motion::rail_glyph(true),
            2,
            Style::default()
                .fg(motion::pulse_color(
                    theme.accent,
                    Color::Rgb(255, 255, 255),
                    time,
                    2.6,
                    0.0,
                    0.55,
                    theme,
                ))
                .bg(theme.bg),
        );
        if h > 2 && cw >= 30 {
            let mut x = area.x + 4;
            let cap_y = area.y + 2;
            let cap = Style::default()
                .fg(theme.key_fg)
                .bg(theme.keycap_bg)
                .add_modifier(Modifier::BOLD);
            let lbl = Style::default().fg(theme.muted).bg(theme.bg);
            for (key, label) in [(" y ", " update"), (" n ", " skip")] {
                if x + str_width(key) as u16 + str_width(label) as u16 > area.x + cw as u16 {
                    break;
                }
                buf.set_stringn(x, cap_y, key, str_width(key), cap);
                x += str_width(key) as u16;
                buf.set_stringn(x, cap_y, label, str_width(label), lbl);
                x += str_width(label) as u16 + 3;
            }
        }
    }
    if let Some(stage_rect) = vex_stage_rect(area, right, h, tier) {
        vex.render(stage_rect, buf, tier, mascot_palette());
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
    if area.width == 0 || area.height == 0 {
        return 0;
    }
    let time = view.time;
    let (left, right, tier) = stage_layout(area);
    let h = api_key_height(area.width, area.height.saturating_add(1)).min(area.height.max(1));
    let cx0 = area.x + left.x;
    let cw = (left.width as usize).min(area.width.saturating_sub(left.x) as usize);

    let stops = brand_stops(pal);
    aurora_text(buf, (cx0, area.y), "◆ vexo", 6, stops, time, true);
    let title = if view.provider_name.is_empty() {
        format!("· {API_KEY_TITLE}")
    } else {
        format!("· {API_KEY_TITLE} · {}", view.provider_name)
    };
    buf.set_stringn(
        cx0 + 8,
        area.y,
        truncate_width(&title, cw.saturating_sub(10)),
        cw.saturating_sub(10),
        Style::default()
            .fg(theme.warning)
            .bg(theme.bg)
            .add_modifier(Modifier::BOLD),
    );

    if h <= 1 {
        return h;
    }

    let well_y = area.y + 1;
    if cw > 2 {
        paint_row_bg(buf, cx0 + 2, well_y, cw as u16 - 2, theme.input_bg);
    }
    let rail_fg = motion::pulse_color(
        theme.warning,
        Color::Rgb(255, 255, 255),
        time,
        2.5,
        0.0,
        0.5,
        theme,
    );
    buf.set_stringn(
        cx0,
        well_y,
        motion::rail_glyph(true),
        2,
        Style::default()
            .fg(rail_fg)
            .bg(theme.bg)
            .add_modifier(Modifier::BOLD),
    );
    let chev = motion::pulse_color(
        keystroke_accent(pal.accent, view.keystroke_glow),
        Color::Rgb(255, 255, 255),
        time,
        3.0,
        0.0,
        0.55 + 0.35 * view.keystroke_glow,
        theme,
    );
    buf.set_stringn(
        cx0 + 2,
        well_y,
        "› ",
        2,
        Style::default()
            .fg(chev)
            .bg(theme.input_bg)
            .add_modifier(Modifier::BOLD),
    );
    let len = view.input.chars().count();
    let field_w = cw.saturating_sub(6).max(4);
    let cur = view.cursor.min(len);
    let start = cur.saturating_sub(field_w.saturating_sub(2));
    if view.input.is_empty() {
        buf.set_stringn(
            cx0 + 4,
            well_y,
            truncate_width(API_KEY_HINT, field_w),
            field_w,
            Style::default()
                .fg(theme.muted)
                .bg(theme.input_bg)
                .add_modifier(Modifier::ITALIC),
        );
    } else {
        let masked: String = std::iter::repeat_n('•', len)
            .skip(start)
            .take(field_w)
            .collect();
        buf.set_stringn(
            cx0 + 4,
            well_y,
            &masked,
            field_w,
            Style::default()
                .fg(theme.text)
                .bg(theme.input_bg)
                .add_modifier(Modifier::BOLD),
        );
    }
    motion::apply_surface_wash(
        buf,
        Rect::new(cx0 + 2, well_y, cw.saturating_sub(2) as u16, 1),
        time,
        pal,
        theme,
    );

    if h >= 3 {
        if let Some(err) = &view.error {
            buf.set_stringn(
                cx0 + 2,
                area.y + 2,
                truncate_width(err, cw.saturating_sub(4)),
                cw.saturating_sub(4),
                Style::default().fg(theme.error).bg(theme.bg),
            );
        } else {
            draw_footer_hints(
                buf,
                cx0 + 2,
                area.y + 2,
                API_KEY_FOOTER,
                cw.saturating_sub(4),
                theme,
            );
        }
    }
    if let Some(stage_rect) = vex_stage_rect(area, right, h, tier) {
        vex.render(stage_rect, buf, tier, mascot_palette());
    }
    h
}

pub fn mentions_in_line(line: &str, known_mentions: &[String]) -> Vec<String> {
    split_mentions_for_pill(line, known_mentions)
        .into_iter()
        .filter_map(|(_, m)| m)
        .collect()
}

fn build_inspector_lines_from_parts(
    steps: &[StepView],
    loaded_skills: &[String],
    width: usize,
) -> Vec<(String, InspectorTone)> {
    let w = width.max(14);
    let mut out = Vec::new();
    if !loaded_skills.is_empty() {
        let list = loaded_skills
            .iter()
            .map(|s| format!("@{s}"))
            .collect::<Vec<_>>()
            .join(" ");
        out.push((
            truncate_width(&format!("skills: {list}"), w),
            InspectorTone::Accent,
        ));
    }
    for step in steps {
        let mark = match &step.status {
            StepStatus::Running => spinner_frame(0),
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
    }
    if out.is_empty() {
        out.push(("No steps yet.".to_string(), InspectorTone::Dim));
    }
    out
}

pub fn build_inspector_lines(view: &WorkingView, width: usize) -> Vec<(String, InspectorTone)> {
    let w = width.max(14);
    let mut out = Vec::new();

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

    if out.is_empty() {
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

pub fn compute_working_height(term_w: u16, term_h: u16, _view: &WorkingView) -> u16 {
    let max_hard = term_h.saturating_sub(1).max(1);
    let tier = tier_for_size(term_w, max_hard);
    surface_height_for_tier(tier).min(max_hard)
}

fn confirm_trace_and_guide_row(
    view: &WorkingView,
    confirm_end_row: u16,
    width: u16,
) -> (usize, u16) {
    let avail = confirm_end_row.saturating_sub(1);
    let reserve_confirm = 8u16.min(avail.max(1));
    let max_trace = avail.saturating_sub(reserve_confirm);
    let take_n = view.trace_entries().len().min(max_trace as usize);
    let confirm_start = 1 + take_n as u16;
    let max_rows = confirm_end_row.saturating_sub(confirm_start);
    let extra = if let Some(cf) = &view.pending_confirm {
        let cmd_w = width.saturating_sub(6) as usize;
        let lines = wrap_text(cf.command.trim(), cmd_w).len();
        if lines > 1 && max_rows >= 5 {
            1u16
        } else {
            0u16
        }
    } else {
        0u16
    };
    let guide_row = (confirm_start + 2 + extra).min(confirm_end_row.saturating_sub(1));
    (take_n, guide_row)
}

pub fn working_composer_cursor(term_w: u16, term_h: u16, view: &WorkingView) -> Option<(u16, u16)> {
    if view.show_details && view.pending_confirm.is_none() {
        return None;
    }
    let h = compute_working_height(term_w, term_h, view);
    let area = Rect::new(0, 0, term_w, h);
    let (left, _, _) = stage_layout(area);
    let lw = left.width as usize;
    let hint = working_hint(view, lw);
    let hint_rows = hint_row_count(hint, lw.saturating_sub(2));
    let footer_rows = hint_rows.max(1);
    let footer_y = h.saturating_sub(footer_rows);

    if let Some(ref confirm) = view.pending_confirm
        && confirm.guiding
    {
        let (_, guide_row) = confirm_trace_and_guide_row(view, footer_y, left.width);
        let field_w = lw.saturating_sub(8).max(6);
        let (_, cursor_col) =
            line_window_with_cursor(&confirm.guide_input, confirm.guide_cursor, field_w);
        let cx = (left.x + 4 + cursor_col as u16).min(left.x + left.width.saturating_sub(2));
        return Some((cx, area.y + guide_row));
    }
    if view.pending_confirm.is_some() {
        return None;
    }
    if view.composer.is_empty() {
        return None;
    }
    let input_row = footer_y.saturating_sub(1).max(1);
    let inner_w = lw.saturating_sub(6).max(6);
    let wrapped = wrap_with_cursor(&view.composer, view.composer_cursor, inner_w);
    let cx = (left.x + 4 + wrapped.cursor_col as u16).min(left.x + left.width.saturating_sub(2));
    Some((cx, area.y + input_row))
}

pub fn inspector_max_scroll(view: &WorkingView, term_w: u16, term_h: u16) -> usize {
    if !view.show_details {
        return 0;
    }
    let h = compute_working_height(term_w, term_h, view);
    let area = Rect::new(0, 0, term_w, h);
    let (left, _, _) = stage_layout(area);
    let lw = left.width as usize;
    let hint = working_hint(view, lw);
    let hint_rows = hint_row_count(hint, lw.saturating_sub(2)).max(1);
    let body_rows = h.saturating_sub(hint_rows + 1) as usize;
    let lines = build_inspector_lines(view, lw.saturating_sub(4));
    lines.len().saturating_sub(body_rows)
}

#[allow(clippy::too_many_arguments)]
fn draw_confirm_inline(
    buf: &mut Buffer,
    x0: u16,
    y_start: u16,
    width: u16,
    max_rows: u16,
    confirm: &ConfirmView,
    pal: vexo_fx::FxPalette,
    theme: Theme,
) -> u16 {
    if max_rows == 0 || width < 12 {
        return 0;
    }
    let time = confirm.time;
    let inner_w = width.saturating_sub(4) as usize;
    let accent_raw = match confirm.selected {
        ConfirmChoice::Yes => pal.success,
        ConfirmChoice::Guide => pal.accent,
        ConfirmChoice::Cancel => pal.error,
    };

    // Reserve button row + optional tip row BEFORE diff lines so buttons stay visible on short terminals.
    let has_diff = confirm
        .diff_preview
        .as_deref()
        .is_some_and(|d| !d.trim().is_empty() && !confirm.guiding);
    let show_tip = max_rows >= 5 && !confirm.guiding;
    let reserved_controls: u16 = if confirm.guiding || show_tip { 2 } else { 1 };
    let cmd_w = width.saturating_sub(6) as usize;
    let cmd_lines = wrap_text(confirm.command.trim(), cmd_w);
    let cmd_extra: u16 = if cmd_lines.len() > 1 && max_rows >= 3 + reserved_controls {
        1
    } else {
        0
    };
    // max_rows budget: 1 header + command (1-2 rows) + optional diff lines + controls
    let diff_rows: u16 = if has_diff && max_rows > 2 + cmd_extra + reserved_controls {
        (max_rows - 2 - cmd_extra - reserved_controls).min(4)
    } else {
        0
    };

    // Row 0: header junction
    let r0 = y_start;
    buf[(x0, r0)].set_symbol("├").set_style(
        Style::default()
            .fg(accent_raw.to_color())
            .bg(theme.bg)
            .add_modifier(Modifier::BOLD),
    );
    motion::paint_aurora_hairline(buf, x0 + 1, r0, width.saturating_sub(2), time, pal, theme);
    let risk_label = match confirm.risk {
        RiskLevel::ReadOnly => " read-only ",
        RiskLevel::Mutating => " confirm ",
        RiskLevel::Blocked => " blocked ",
    };
    let risk_bg = match confirm.risk {
        RiskLevel::ReadOnly => theme.pill_bg,
        RiskLevel::Mutating => theme.confirm_warn_bg,
        RiskLevel::Blocked => theme.diff_del_bg,
    };
    let risk_fg = match confirm.risk {
        RiskLevel::ReadOnly => theme.key_fg,
        RiskLevel::Mutating => theme.warning,
        RiskLevel::Blocked => theme.error,
    };
    let mark_fg = motion::pulse_color(
        risk_fg,
        Color::Rgb(255, 255, 255),
        time,
        2.8,
        0.0,
        0.65,
        theme,
    );
    buf.set_stringn(
        x0 + 2,
        r0,
        "! ",
        2,
        Style::default()
            .fg(mark_fg)
            .bg(theme.bg)
            .add_modifier(Modifier::BOLD),
    );
    let bw = str_width(risk_label) as u16;
    let risk_style = Style::default()
        .fg(risk_fg)
        .bg(motion::selection_glow_bg(
            risk_bg, risk_fg, time, 0.35, theme,
        ))
        .add_modifier(Modifier::BOLD);
    buf.set_stringn(x0 + 4, r0, risk_label, bw as usize, risk_style);
    let intent_x = x0 + 4 + bw;
    let intent_avail = (x0 + width.saturating_sub(2)).saturating_sub(intent_x) as usize;
    if intent_avail >= 5 {
        let inner = intent_avail.saturating_sub(2);
        let shown = truncate_width(confirm.intent.trim(), inner);
        buf.set_stringn(
            intent_x,
            r0,
            format!(" {shown} "),
            intent_avail,
            Style::default().fg(theme.muted).bg(theme.bg),
        );
    }

    if max_rows == 1 {
        return 1;
    }

    // Row 1: actual command on subtle lifted strip
    let cmd_y = r0 + 1;
    if width > 2 {
        paint_row_bg(buf, x0 + 2, cmd_y, width - 2, theme.input_bg);
    }
    buf.set_stringn(
        x0,
        cmd_y,
        motion::rail_glyph(true),
        2,
        Style::default()
            .fg(motion::pulse_color(
                accent_raw.to_color(),
                Color::Rgb(255, 255, 255),
                time,
                2.5,
                0.0,
                0.6,
                theme,
            ))
            .bg(theme.bg)
            .add_modifier(Modifier::BOLD),
    );
    buf.set_stringn(
        x0 + 2,
        cmd_y,
        "$ ",
        2,
        Style::default()
            .fg(theme.accent)
            .bg(theme.input_bg)
            .add_modifier(Modifier::BOLD),
    );
    let first_cmd = cmd_lines.first().map(String::as_str).unwrap_or("");
    buf.set_stringn(
        x0 + 4,
        cmd_y,
        truncate_width(first_cmd, cmd_w),
        cmd_w,
        Style::default().fg(theme.text).bg(theme.input_bg),
    );
    if cmd_extra > 0 {
        let cont_y = cmd_y + 1;
        if width > 2 {
            paint_row_bg(buf, x0 + 2, cont_y, width - 2, theme.input_bg);
        }
        buf.set_stringn(
            x0,
            cont_y,
            motion::rail_glyph(false),
            2,
            Style::default().fg(theme.rail_dim).bg(theme.bg),
        );
        let rest = cmd_lines[1..].join(" ");
        let shown_rest = truncate_width(&rest, cmd_w);
        buf.set_stringn(
            x0 + 4,
            cont_y,
            &shown_rest,
            cmd_w,
            Style::default().fg(theme.text).bg(theme.input_bg),
        );
    }
    for k in 0..=cmd_extra {
        motion::apply_surface_wash(
            buf,
            Rect::new(x0 + 2, cmd_y + k, width.saturating_sub(2), 1),
            time,
            pal,
            theme,
        );
    }
    let mut next_r = cmd_y + 1 + cmd_extra;

    // Optional diff lines with lifted tinted surfaces and animated gutters
    if diff_rows > 0
        && let Some(diff) = &confirm.diff_preview
    {
        let diff_lines: Vec<&str> = diff
            .lines()
            .map(str::trim)
            .filter(|t| t.starts_with('-') || t.starts_with('+'))
            .collect();
        let total = diff_lines.len();
        let (show_n, show_more) = if total > diff_rows as usize && diff_rows > 1 {
            (diff_rows as usize - 1, true)
        } else {
            (total.min(diff_rows as usize), false)
        };
        for (i, t) in diff_lines.iter().take(show_n).enumerate() {
            let is_add = t.starts_with('+');
            let dy = next_r + i as u16;
            motion::paint_diff_row(buf, x0, dy, width, t, is_add, time, pal, theme);
        }
        next_r += show_n as u16;
        if show_more {
            let more = total.saturating_sub(show_n);
            let msg = format!(
                "… +{more} more diff line{}",
                if more == 1 { "" } else { "s" }
            );
            buf.set_stringn(
                x0 + 4,
                next_r,
                truncate_width(&msg, width.saturating_sub(4) as usize),
                width.saturating_sub(4) as usize,
                Style::default()
                    .fg(theme.muted)
                    .bg(theme.bg)
                    .add_modifier(Modifier::ITALIC),
            );
            next_r += 1;
        }
    }

    // Interactive buttons or guide input
    if next_r < y_start + max_rows {
        if confirm.guiding {
            if width > 2 {
                paint_row_bg(buf, x0 + 2, next_r, width - 2, theme.input_bg);
            }
            buf.set_stringn(
                x0,
                next_r,
                motion::rail_glyph(true),
                2,
                Style::default()
                    .fg(theme.accent)
                    .bg(theme.bg)
                    .add_modifier(Modifier::BOLD),
            );
            buf.set_stringn(
                x0 + 2,
                next_r,
                "› ",
                2,
                Style::default()
                    .fg(theme.accent)
                    .bg(theme.input_bg)
                    .add_modifier(Modifier::BOLD),
            );
            let field_w = inner_w.saturating_sub(4);
            let txt = if confirm.guide_input.is_empty() {
                truncate_width("Type guidance instead of running...", field_w)
            } else {
                line_window_with_cursor(&confirm.guide_input, confirm.guide_cursor, field_w).0
            };
            let st = if confirm.guide_input.is_empty() {
                Style::default()
                    .fg(theme.muted)
                    .bg(theme.input_bg)
                    .add_modifier(Modifier::ITALIC)
            } else {
                Style::default().fg(theme.text).bg(theme.input_bg)
            };
            buf.set_stringn(x0 + 4, next_r, &txt, field_w, st);
            motion::apply_surface_wash(
                buf,
                Rect::new(x0 + 2, next_r, width.saturating_sub(2), 1),
                time,
                pal,
                theme,
            );
            next_r += 1;
        } else {
            let pad_buttons = inner_w >= 40;
            let mut bx = x0 + 2;
            let limit = x0 + width.saturating_sub(2);
            for (choice, short_lbl, pad_lbl) in [
                (ConfirmChoice::Yes, "✓Yes", " ✓ Yes "),
                (ConfirmChoice::Guide, "◆Guide", " ◆ Guide "),
                (ConfirmChoice::Cancel, "✗No", " ✗ Cancel "),
            ] {
                let focused = confirm.selected == choice;
                let text = if pad_buttons {
                    if focused {
                        format!("▸{pad_lbl}")
                    } else {
                        pad_lbl.to_string()
                    }
                } else if focused {
                    format!("▸{short_lbl}")
                } else {
                    short_lbl.to_string()
                };
                let bw = str_width(&text) as u16;
                if bx + bw > limit {
                    break;
                }
                let mut bst = theme.confirm_button_style(focused, choice.index());
                if focused {
                    let base_bg = bst.bg.unwrap_or(theme.focus_bg);
                    let base_fg = bst.fg.unwrap_or(theme.text);
                    let glow_bg =
                        motion::selection_glow_bg(base_bg, theme.accent, time, 0.0, theme);
                    let glow_fg = motion::pulse_color(
                        base_fg,
                        accent_raw.to_color(),
                        time,
                        2.6,
                        0.0,
                        0.55,
                        theme,
                    );
                    bst = bst.bg(glow_bg).fg(glow_fg);
                }
                buf.set_stringn(bx, next_r, &text, bw as usize, bst);
                bx += bw + 1;
            }
            next_r += 1;
        }
    }

    if show_tip && next_r < y_start + max_rows {
        let tip = match confirm.selected {
            ConfirmChoice::Yes => "runs command as shown above",
            ConfirmChoice::Guide => "enter: type what to change instead of running",
            ConfirmChoice::Cancel => "stops this step and tells the agent not to run it",
        };
        let tip_fg = motion::pulse_color(
            accent_raw.to_color(),
            Color::Rgb(255, 255, 255),
            time,
            2.4,
            0.4,
            0.55,
            theme,
        );
        buf.set_stringn(
            x0,
            next_r,
            motion::rail_glyph(false),
            2,
            Style::default().fg(tip_fg).bg(theme.bg),
        );
        buf.set_stringn(
            x0 + 4,
            next_r,
            truncate_width(tip, inner_w),
            inner_w,
            Style::default().fg(tip_fg).bg(theme.bg),
        );
        next_r += 1;
    }

    next_r.saturating_sub(y_start).min(max_rows)
}

fn working_hint(view: &WorkingView, _lw: usize) -> &'static str {
    if view.show_details {
        WORKING_INSPECT_HINT
    } else if let Some(confirm) = &view.pending_confirm {
        if confirm.guiding {
            CONFIRM_GUIDE_HINT
        } else {
            CONFIRM_HINT
        }
    } else if !view.composer_popup.items.is_empty() {
        WORKING_POPUP_HINT
    } else {
        WORKING_HINT
    }
}

fn format_duration_ms(ms: u64) -> String {
    if ms < 100 {
        "<0.1s".to_string()
    } else {
        format!("{:.1}s", ms as f32 / 1000.0)
    }
}

fn format_token_count(tokens: usize) -> String {
    if tokens >= 1000 {
        format!("{:.1}k", tokens as f32 / 1000.0)
    } else {
        tokens.to_string()
    }
}

fn fade_col(base: Color, theme: Theme, alpha: f32) -> Color {
    motion::mix(theme.border_dim, base, alpha.clamp(0.0, 1.0))
}

fn trace_entry_seed(entry: &TraceEntry) -> u32 {
    match entry {
        TraceEntry::Step(id) => (*id as u32).wrapping_mul(2_654_435_761),
        TraceEntry::Thought {
            duration_ms,
            tokens,
        } => (*duration_ms as u32)
            .wrapping_mul(40_503)
            .wrapping_add(*tokens as u32),
    }
}

#[allow(clippy::too_many_arguments)]
fn render_trace_block(
    buf: &mut Buffer,
    area: Rect,
    cx0: u16,
    lw: usize,
    top_row: u16,
    bottom_row: u16,
    view: &WorkingView,
    entries: &[TraceEntry],
    pal: vexo_fx::FxPalette,
    theme: Theme,
    time: f32,
) -> usize {
    if bottom_row <= top_row || entries.is_empty() || lw < 6 {
        return 0;
    }
    let rows = bottom_row.saturating_sub(top_row) as usize;
    let take = entries.len().min(rows);
    let slice = &entries[entries.len() - take..];
    let mut drawn = 0usize;
    for (i, entry) in slice.iter().enumerate() {
        let age = take.saturating_sub(1 + i);
        let alpha = match age {
            0 => 1.0,
            1 => 0.80,
            2 => 0.62,
            3 => 0.48,
            _ => 0.38,
        };
        let y = area.y + bottom_row.saturating_sub(take as u16) + i as u16;
        if y >= area.y + area.height {
            break;
        }
        match entry {
            TraceEntry::Thought { duration_ms, .. } => {
                let mut rail_st = motion::rail_style(
                    i as u16,
                    take.max(1) as u16,
                    time,
                    false,
                    view.mascot_mood,
                    pal,
                    theme,
                );
                if let Some(fg) = rail_st.fg {
                    rail_st = rail_st.fg(fade_col(fg, theme, alpha));
                }
                buf.set_stringn(cx0, y, motion::rail_glyph(false), 2, rail_st);
                let mark_fg = fade_col(theme.accent, theme, alpha);
                let mark_st = Style::default()
                    .fg(mark_fg)
                    .bg(theme.bg)
                    .add_modifier(Modifier::BOLD);
                buf.set_stringn(cx0 + 2, y, "◇", 2, mark_st);
                let text = format!("thought for {}", format_duration_ms(*duration_ms));
                let avail = lw.saturating_sub(4);
                if avail > 0 {
                    let shown = marquee_view(&text, avail, time, trace_entry_seed(entry));
                    let fg = fade_col(theme.muted, theme, alpha.max(0.65));
                    let st = Style::default().fg(fg).bg(theme.bg);
                    buf.set_stringn(cx0 + 4, y, &shown, avail, st);
                }
            }
            TraceEntry::Step(id) => {
                let Some(step) = view.steps.iter().find(|s| s.id == *id) else {
                    continue;
                };
                let is_run = matches!(step.status, StepStatus::Running);
                let mut rail_st = motion::rail_style(
                    i as u16,
                    take.max(1) as u16,
                    time,
                    is_run,
                    view.mascot_mood,
                    pal,
                    theme,
                );
                let (mark, mut mark_col) = match &step.status {
                    StepStatus::Running => (spinner_frame(view.tick), theme.warning),
                    StepStatus::Done { ok: true, .. } => ("✓", theme.success),
                    StepStatus::Done { ok: false, .. } => ("✗", theme.error),
                };
                if let Some(age_ms) = step.completed_age_ms
                    && age_ms < 1200
                {
                    let ok = matches!(step.status, StepStatus::Done { ok: true, .. });
                    if let Some(rip) = completion_ripple(age_ms as f32 / 1000.0, ok, pal) {
                        let c = rip.to_color();
                        rail_st = Style::default()
                            .fg(c)
                            .bg(theme.bg)
                            .add_modifier(Modifier::BOLD);
                        mark_col = c;
                    }
                } else if let Some(fg) = rail_st.fg {
                    rail_st = rail_st.fg(fade_col(fg, theme, alpha));
                }
                if age > 0 && !is_run {
                    mark_col = fade_col(mark_col, theme, alpha);
                }
                buf.set_stringn(cx0, y, motion::rail_glyph(is_run), 2, rail_st);
                let mark_st = Style::default()
                    .fg(mark_col)
                    .bg(theme.bg)
                    .add_modifier(Modifier::BOLD);
                buf.set_stringn(cx0 + 2, y, mark, 2, mark_st);
                let pill = format!(" {:<4} ", step.tool.label());
                let pw = str_width(&pill) as u16;
                let mut badge = theme.badge_pill_style(step.tool);
                if age > 0 {
                    let base_fg = badge.fg.unwrap_or(theme.text);
                    badge = badge.fg(fade_col(base_fg, theme, alpha));
                }
                buf.set_stringn(cx0 + 4, y, &pill, pw as usize, badge);
                let intent_x = cx0 + 4 + pw + 1;
                let avail = lw.saturating_sub(4 + pw as usize + 1);
                if avail == 0 {
                    drawn += 1;
                    continue;
                }
                let short_avail = if age >= 2 {
                    avail
                        .saturating_sub(age.saturating_sub(1) * 6)
                        .max(10)
                        .min(avail)
                } else {
                    avail
                };
                let window = marquee_view(&step.intent, short_avail, time, trace_entry_seed(entry));
                if is_run && age == 0 {
                    let base = theme.badge_style(step.tool).fg.unwrap_or(theme.accent);
                    let stops = [
                        Rgba::from_color(base),
                        pal.accent,
                        mood_color(view.mascot_mood, pal),
                    ];
                    aurora_text(buf, (intent_x, y), &window, short_avail, stops, time, true);
                    motion::apply_focus_beam(buf, intent_x, y, short_avail as u16, time, theme);
                } else {
                    let fg = fade_col(theme.text, theme, alpha);
                    let st = Style::default().fg(fg).bg(theme.bg);
                    buf.set_stringn(intent_x, y, &window, short_avail, st);
                }
            }
        }
        drawn += 1;
    }
    drawn
}

#[allow(clippy::too_many_arguments)]
fn render_thinking_block(
    buf: &mut Buffer,
    area: Rect,
    cx0: u16,
    lw: usize,
    top_row: u16,
    bottom_row: u16,
    view: &WorkingView,
    pal: vexo_fx::FxPalette,
    theme: Theme,
    time: f32,
) -> usize {
    if bottom_row <= top_row || lw < 6 {
        return 0;
    }
    let rows = bottom_row.saturating_sub(top_row) as usize;
    let header_y = area.y + top_row;
    let stops = mood_aurora(view.mascot_mood, pal);
    let gem_base = stops[0].lerp(Rgba::WHITE, 0.25).to_color();
    let gem = motion::pulse_color(
        gem_base,
        Color::Rgb(255, 255, 255),
        time,
        3.1,
        0.0,
        0.62,
        theme,
    );
    motion::paint_rail(
        buf,
        cx0,
        header_y,
        0,
        rows.max(1) as u16,
        time,
        view.thinking_active,
        view.mascot_mood,
        pal,
        theme,
    );
    let mark_st = Style::default()
        .fg(gem)
        .bg(theme.bg)
        .add_modifier(Modifier::BOLD);
    buf.set_stringn(cx0 + 2, header_y, "◆ ", 2, mark_st);
    let label = format!(
        "thinking{}",
        if view.thinking_active {
            ellipsis_frame(view.tick)
        } else {
            ""
        }
    );
    let label_w = str_width(&label);
    let label_fg = if view.thinking_active {
        theme.text
    } else {
        theme.muted
    };
    buf.set_stringn(
        cx0 + 4,
        header_y,
        &label,
        label_w,
        Style::default()
            .fg(label_fg)
            .bg(theme.bg)
            .add_modifier(Modifier::BOLD),
    );
    let tokens = if view.thinking_chars > 0 {
        view.thinking_chars.div_ceil(4)
    } else {
        approx_tokens(&view.thinking)
    };
    let tok_text = format!("~{} tok", format_token_count(tokens));
    let tok_w = str_width(&tok_text);
    let tok_x = cx0 + lw.saturating_sub(tok_w + 1) as u16;
    let min_x = cx0 + 4 + label_w as u16 + 2;
    if tok_x >= min_x {
        buf.set_stringn(
            tok_x,
            header_y,
            &tok_text,
            tok_w,
            Style::default().fg(theme.muted).bg(theme.bg),
        );
    } else if min_x + tok_w as u16 <= cx0 + lw as u16 {
        buf.set_stringn(
            min_x,
            header_y,
            &tok_text,
            tok_w,
            Style::default().fg(theme.muted).bg(theme.bg),
        );
    }

    let content_rows = rows.saturating_sub(1);
    if content_rows == 0 {
        return rows.min(1);
    }
    let text_x = cx0 + 4;
    let text_w = lw.saturating_sub(6).max(4);
    let raw = sanitize_inline(&view.thinking);
    let cleaned = clean_inline_markdown(&raw);
    let lines: Vec<String> = if cleaned.trim().is_empty() {
        Vec::new()
    } else {
        wrap_text(cleaned.trim(), text_w)
    };
    let start = lines.len().saturating_sub(content_rows);
    let visible: Vec<&String> = lines.iter().skip(start).take(content_rows).collect();
    let n = visible.len();
    if n == 0 {
        if view.thinking_active {
            let y = area.y + top_row + 1;
            let wave_w = 8usize.min(text_w);
            let head = ((time * 8.0) as usize) % (wave_w + 6);
            for i in 0..wave_w {
                let p = text_x + i as u16;
                if p >= cx0 + lw as u16 {
                    break;
                }
                let dist = (i as isize - head as isize).abs() as f32;
                let energy = (-(dist * dist) / 4.5).exp();
                let fg = stops[0]
                    .lerp(stops[1], i as f32 / wave_w.max(1) as f32)
                    .lerp(Rgba::WHITE, energy * 0.7)
                    .to_color();
                let glyph = if energy > 0.42 {
                    "━"
                } else if energy > 0.18 {
                    "╸"
                } else {
                    "─"
                };
                buf.set_stringn(
                    p,
                    y,
                    glyph,
                    1,
                    Style::default()
                        .fg(fg)
                        .bg(theme.bg)
                        .add_modifier(Modifier::BOLD),
                );
            }
        }
        return rows.min(1 + 1);
    }
    for (i, line) in visible.iter().enumerate() {
        let y = area.y + top_row + 1 + i as u16;
        if y >= area.y + area.height {
            break;
        }
        let alpha = if n <= 1 {
            0.86
        } else if i == 0 {
            0.42
        } else if i + 1 == n {
            0.64
        } else if i == 1 && n >= 3 {
            0.74
        } else if i + 2 == n && n >= 4 {
            0.84
        } else {
            1.0
        };
        let mut rail_st = motion::rail_style(
            top_row + 1 + i as u16,
            rows.max(1) as u16,
            time,
            false,
            view.mascot_mood,
            pal,
            theme,
        );
        if let Some(fg) = rail_st.fg {
            rail_st = rail_st.fg(fade_col(fg, theme, alpha));
        }
        buf.set_stringn(cx0, y, motion::rail_glyph(false), 2, rail_st);
        let fg = fade_col(theme.text, theme, alpha);
        buf.set_stringn(
            text_x,
            y,
            line,
            text_w,
            Style::default().fg(fg).bg(theme.bg),
        );
        if view.thinking_active && i + 1 == n {
            let used = str_width(line);
            if used + 2 <= text_w {
                let blink = 0.45 + 0.45 * (time * 4.2).sin().abs();
                let caret = motion::mix(theme.border_dim, theme.accent, blink);
                buf.set_stringn(
                    text_x + used as u16 + 1,
                    y,
                    "▍",
                    1,
                    Style::default()
                        .fg(caret)
                        .bg(theme.bg)
                        .add_modifier(Modifier::BOLD),
                );
            }
        }
    }
    rows
}

fn allocate_thinking_rows(available: u16, trace_empty: bool) -> u16 {
    if available == 0 {
        return 0;
    }
    if trace_empty {
        return available.min(5);
    }
    // Give the live reasoning ribbon room without starving the running trace
    // row on short surfaces.
    let reserve_trace = available.saturating_sub(1).min(2);
    let want = available.saturating_sub(reserve_trace).clamp(1, 4);
    want.min(available)
}

pub fn render_working(
    area: Rect,
    buf: &mut Buffer,
    view: &WorkingView,
    vex: &mut VexEngine,
    theme: Theme,
) -> u16 {
    if area.width == 0 || area.height == 0 {
        return 0;
    }
    let pal = theme.fx_palette();
    let time = view.time;
    let max_h = area.height.max(1);
    let (left, right, tier) = stage_layout(area);
    let cx0 = area.x + left.x;
    let lw = left.width as usize;
    let h = max_h.min(surface_height_for_tier(tier));

    let secs = view.elapsed_ms as f32 / 1000.0;
    draw_header_bar(
        buf,
        cx0,
        left.width,
        &view.model_label,
        Some(secs),
        view.mode,
        view.effort,
        time,
        pal,
        theme,
    );

    let hint = working_hint(view, lw);
    let hint_rows = hint_row_count(hint, lw.saturating_sub(2));
    let footer_rows = hint_rows.max(1);
    let footer_y = h.saturating_sub(footer_rows);
    let composer_row = footer_y.saturating_sub(1);
    let body_sep = composer_row.saturating_sub(1);

    if view.show_details && view.pending_confirm.is_none() {
        let inspector = build_inspector_lines(view, lw.saturating_sub(4));
        let visible_rows = footer_y.saturating_sub(1) as usize;
        let max_scroll = inspector.len().saturating_sub(visible_rows);
        let offset = view
            .inspector_scroll
            .map(|s| s.min(max_scroll))
            .unwrap_or(max_scroll);
        for (i, (text, tone)) in inspector.iter().skip(offset).take(visible_rows).enumerate() {
            let y = area.y + 1 + i as u16;
            motion::paint_rail(
                buf,
                cx0,
                y,
                i as u16,
                visible_rows.max(1) as u16,
                time,
                i == 0,
                view.mascot_mood,
                pal,
                theme,
            );
            let fg = match tone {
                InspectorTone::Accent => theme.accent,
                InspectorTone::Success => theme.success,
                InspectorTone::Error => theme.error,
                InspectorTone::Text => theme.text,
                InspectorTone::Muted => theme.muted,
                InspectorTone::Dim => theme.dim,
            };
            buf.set_stringn(
                cx0 + 2,
                y,
                truncate_width(text, lw.saturating_sub(4)),
                lw.saturating_sub(4),
                Style::default().fg(fg).bg(theme.bg),
            );
            if max_scroll > 0 && lw >= 12 {
                let thumb = if inspector.len() <= visible_rows || visible_rows <= 1 {
                    0
                } else {
                    (offset * (visible_rows - 1)) / max_scroll.max(1)
                };
                let bar_x = cx0 + left.width - 1;
                let (glyph, gst) = if i == thumb {
                    (
                        "┃",
                        Style::default()
                            .fg(theme.accent)
                            .bg(theme.bg)
                            .add_modifier(Modifier::BOLD),
                    )
                } else {
                    ("│", Style::default().fg(theme.dim).bg(theme.bg))
                };
                buf.set_stringn(bar_x, y, glyph, 1, gst);
            }
        }
    } else if let Some(confirm) = &view.pending_confirm {
        let entries = view.trace_entries();
        let (take_n, _) = confirm_trace_and_guide_row(view, footer_y, left.width);
        let trace_top = 1u16;
        let trace_bottom = trace_top.saturating_add(take_n as u16).min(footer_y);
        let _ = render_trace_block(
            buf,
            area,
            cx0,
            lw,
            trace_top,
            trace_bottom,
            view,
            &entries,
            pal,
            theme,
            time,
        );
        let confirm_start = trace_bottom;
        if confirm_start < footer_y {
            draw_confirm_inline(
                buf,
                cx0,
                area.y + confirm_start,
                left.width,
                footer_y.saturating_sub(confirm_start),
                confirm,
                pal,
                theme,
            );
        }
    } else {
        let body_top = 1u16;
        let body_bottom = body_sep;
        let entries = view.trace_entries();
        let mut top = body_top;

        if let Some((ref sk_name, loaded)) = view.active_skill_banner
            && top < body_bottom
        {
            let y = area.y + top;
            motion::paint_rail(
                buf,
                cx0,
                y,
                top - body_top,
                body_bottom.saturating_sub(body_top).max(1),
                time,
                !loaded,
                view.mascot_mood,
                pal,
                theme,
            );
            let (sym, sym_col) = if loaded {
                ("✓", theme.success)
            } else {
                (spinner_frame(view.tick), theme.warning)
            };
            buf.set_stringn(
                cx0 + 2,
                y,
                sym,
                2,
                Style::default()
                    .fg(sym_col)
                    .bg(theme.bg)
                    .add_modifier(Modifier::BOLD),
            );
            let pill = format!(" @{sk_name} ");
            let pw = str_width(&pill) as u16;
            buf.set_stringn(
                cx0 + 4,
                y,
                &pill,
                pw as usize,
                theme.mention_pill_style(sk_name),
            );
            let status_txt = if loaded { " ready" } else { " loading" };
            buf.set_stringn(
                cx0 + 4 + pw,
                y,
                status_txt,
                str_width(status_txt),
                Style::default()
                    .fg(if loaded { theme.success } else { theme.muted })
                    .bg(theme.bg),
            );
            top += 1;
        }

        if !view.todos.is_empty() && top < body_bottom {
            let y = area.y + top;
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
            motion::paint_rail(
                buf,
                cx0,
                y,
                top - body_top,
                body_bottom.saturating_sub(body_top).max(1),
                time,
                active.is_some(),
                view.mascot_mood,
                pal,
                theme,
            );
            buf.set_stringn(
                cx0 + 2,
                y,
                "todo ",
                5,
                Style::default()
                    .fg(theme.muted)
                    .bg(theme.bg)
                    .add_modifier(Modifier::BOLD),
            );
            render_gradient_progress_bar(buf, (cx0 + 7, y), done_n, view.todos.len(), 6, time, pal);
            let suffix = format!(" {}/{} · ", done_n, view.todos.len());
            let sw = str_width(&suffix) as u16;
            buf.set_stringn(
                cx0 + 13,
                y,
                &suffix,
                sw as usize,
                Style::default().fg(theme.muted).bg(theme.bg),
            );
            let prefix_w = 13 + sw;
            let avail = lw.saturating_sub(prefix_w as usize + 1);
            if avail >= 4 {
                let (title, active_item) = match active {
                    Some(item) => (item.title.as_str(), true),
                    None => ("complete", false),
                };
                let seed = title
                    .bytes()
                    .fold(17u32, |acc, b| acc.wrapping_mul(31).wrapping_add(b as u32));
                let shown = marquee_view(title, avail, time, seed);
                if active_item {
                    aurora_text(
                        buf,
                        (cx0 + prefix_w, y),
                        &shown,
                        avail,
                        mood_aurora(view.mascot_mood, pal),
                        time,
                        false,
                    );
                } else {
                    buf.set_stringn(
                        cx0 + prefix_w,
                        y,
                        &shown,
                        avail,
                        Style::default().fg(theme.success).bg(theme.bg),
                    );
                }
            }
            top += 1;
        }

        let region_top = top.min(body_bottom);
        let region_bottom = body_bottom;
        let has_thinking =
            !view.thinking.trim().is_empty() || (view.thinking_active && entries.is_empty());
        if region_bottom > region_top {
            if has_thinking {
                let available = region_bottom - region_top;
                let block_h = allocate_thinking_rows(available, entries.is_empty()).max(1);
                let think_top = region_bottom.saturating_sub(block_h).max(region_top);
                let _ = render_trace_block(
                    buf, area, cx0, lw, region_top, think_top, view, &entries, pal, theme, time,
                );
                let _ = render_thinking_block(
                    buf,
                    area,
                    cx0,
                    lw,
                    think_top,
                    region_bottom,
                    view,
                    pal,
                    theme,
                    time,
                );
            } else {
                let _ = render_trace_block(
                    buf,
                    area,
                    cx0,
                    lw,
                    region_top,
                    region_bottom,
                    view,
                    &entries,
                    pal,
                    theme,
                    time,
                );
            }
        }

        // Bottom inline follow-up composer (NO "live steer" chrome)
        if composer_row > 0 && h >= 4 {
            if !view.composer_popup.items.is_empty() && composer_row > 2 {
                let pop_h = (view.composer_popup.items.len().min(3) as u16)
                    .min(composer_row.saturating_sub(2));
                if pop_h > 0 {
                    let pw = left.width.saturating_sub(2).max(8);
                    render_at_popup(
                        buf,
                        cx0 + 2,
                        area.y + composer_row - 1 - pop_h,
                        pw,
                        pop_h,
                        &view.composer_popup,
                        time,
                        theme,
                    );
                }
            }
            if composer_row >= 1 {
                let sep_y = area.y + composer_row - 1;
                if sep_y > area.y {
                    paint_hairline(buf, cx0, sep_y, left.width, time, theme);
                }
            }
            let cy = area.y + composer_row;
            if left.width > 2 {
                paint_row_bg(buf, cx0 + 2, cy, left.width - 2, theme.input_bg);
            }
            motion::paint_rail(
                buf,
                cx0,
                cy,
                composer_row.saturating_sub(1),
                composer_row.max(1),
                time,
                true,
                view.mascot_mood,
                pal,
                theme,
            );
            let chev = motion::pulse_color(
                theme.accent,
                Color::Rgb(255, 255, 255),
                time,
                3.0,
                0.0,
                0.55,
                theme,
            );
            buf.set_stringn(
                cx0 + 2,
                cy,
                "› ",
                2,
                Style::default()
                    .fg(chev)
                    .bg(theme.input_bg)
                    .add_modifier(Modifier::BOLD),
            );
            let inner_w = lw.saturating_sub(6).max(6);
            if !view.composer.is_empty() {
                let wrapped = wrap_with_cursor(&view.composer, view.composer_cursor, inner_w);
                let cur_txt = wrapped
                    .lines
                    .get(wrapped.cursor_row)
                    .map(String::as_str)
                    .unwrap_or("");
                render_input_line_with_pills_bg(
                    buf,
                    cx0 + 4,
                    cy,
                    cur_txt,
                    inner_w,
                    &view.known_mentions,
                    theme,
                    theme.input_bg,
                );
            } else if let Some(ref flash) = view.status_flash {
                let shown = marquee_view(flash, inner_w, time, 7);
                buf.set_stringn(
                    cx0 + 4,
                    cy,
                    &shown,
                    inner_w,
                    Style::default().fg(theme.accent).bg(theme.input_bg),
                );
            } else if let Some(ref notice) = view.status_notice {
                let shown = marquee_view(notice, inner_w, time, 11);
                buf.set_stringn(
                    cx0 + 4,
                    cy,
                    &shown,
                    inner_w,
                    Style::default().fg(theme.accent).bg(theme.input_bg),
                );
            } else {
                let ph = if inner_w >= 16 {
                    "Type follow-up..."
                } else {
                    "Follow up..."
                };
                buf.set_stringn(
                    cx0 + 4,
                    cy,
                    ph,
                    str_width(ph),
                    Style::default()
                        .fg(theme.muted)
                        .bg(theme.input_bg)
                        .add_modifier(Modifier::ITALIC),
                );
            }
            motion::apply_surface_wash(
                buf,
                Rect::new(cx0 + 2, cy, left.width.saturating_sub(2), 1),
                time,
                pal,
                theme,
            );
        }
    }

    if !hint.is_empty() {
        draw_footer_hints(
            buf,
            cx0 + 2,
            area.y + footer_y,
            hint,
            lw.saturating_sub(2),
            theme,
        );
    }
    ambient::paint_ambient(
        buf,
        Rect::new(cx0, area.y + 1, left.width, h.saturating_sub(1)),
        time,
        theme,
        view.mascot_mood,
    );
    if let Some(stage_rect) = vex_stage_rect(area, right, h, tier) {
        vex.render(stage_rect, buf, tier, mascot_palette());
    }

    h
}

pub fn render_confirm(
    area: Rect,
    buf: &mut Buffer,
    view: &ConfirmView,
    vex: &mut VexEngine,
    theme: Theme,
) -> u16 {
    if area.width == 0 || area.height == 0 {
        return 0;
    }
    let pal = theme.fx_palette();
    let time = view.time;
    let max_h = area.height.max(1);
    let (left, right, tier) = stage_layout(area);
    let h = max_h.min(surface_height_for_tier(tier));
    let cx0 = area.x + left.x;
    let cw = left.width as usize;

    let stops = brand_stops(pal);
    aurora_text(buf, (cx0, area.y), "◆ vexo", 6, stops, time, true);
    buf.set_stringn(
        cx0 + 8,
        area.y,
        truncate_width(&format!("· {CONFIRM_TITLE}"), cw.saturating_sub(10)),
        cw.saturating_sub(10),
        Style::default()
            .fg(theme.warning)
            .bg(theme.bg)
            .add_modifier(Modifier::BOLD),
    );
    draw_confirm_inline(
        buf,
        cx0,
        area.y + 1,
        left.width,
        h.saturating_sub(2),
        view,
        pal,
        theme,
    );
    if let Some(stage_rect) = vex_stage_rect(area, right, h, tier) {
        vex.render(stage_rect, buf, tier, mascot_palette());
    }
    h
}

fn steps_label(n: usize) -> &'static str {
    if n == 1 { "step" } else { "steps" }
}

fn brand_span(theme: Theme) -> Vec<Span<'static>> {
    let stops = brand_stops(theme.fx_palette());
    let mut spans = vec![Span::styled("◆ ", theme.accent_style())];
    for (i, ch) in "vexo".chars().enumerate() {
        let t = i as f32 / 3.0;
        let c = if t < 0.5 {
            stops[0].lerp(stops[1], t * 2.0)
        } else {
            stops[1].lerp(stops[2], (t - 0.5) * 2.0)
        };
        spans.push(Span::styled(
            ch.to_string(),
            Style::default()
                .fg(c.to_color())
                .bg(Color::Reset)
                .add_modifier(Modifier::BOLD),
        ));
    }
    spans
}

/// Single-turn summary lines (kept for CLI/tests; markdown-cleaned, transparent bg).
fn brand_header_line(theme: Theme, suffix: &str, max_w: usize) -> Line<'static> {
    let brand_w = str_width("◆ vexo");
    if max_w <= brand_w {
        let full = truncate_width(&format!("◆ vexo{suffix}"), max_w);
        return Line::from(Span::styled(full, theme.accent_style()));
    }
    let avail = max_w - brand_w;
    let shown = truncate_width(suffix, avail);
    let mut spans = brand_span(theme);
    spans.push(Span::styled(shown, theme.muted_style()));
    Line::from(spans)
}

pub fn summary_lines(card: &SummaryCard, width: u16) -> Vec<Line<'static>> {
    let theme = Theme::dark();
    let w = width.max(24) as usize;
    let mut lines = Vec::new();
    let secs = format!("{:.1}s", card.elapsed_ms as f64 / 1000.0);
    lines.push(brand_header_line(theme, &format!(" · done ({secs})"), w));

    let rail_style = Style::default().fg(theme.accent).bg(Color::Reset);
    for l in wrap_text(&clean_inline_markdown(&card.summary), w.saturating_sub(4))
        .into_iter()
        .take(3)
    {
        lines.push(Line::from(vec![
            Span::styled("  ┃ ", rail_style),
            Span::styled(l, theme.text_style()),
        ]));
    }
    for d in card.details.iter().take(3) {
        let item = truncate_width(&clean_inline_markdown(d), w.saturating_sub(6));
        lines.push(Line::from(vec![
            Span::styled("  ┃ ", rail_style),
            Span::styled("· ", theme.accent_style()),
            Span::styled(item, theme.text_style()),
        ]));
    }
    if let Some(next) = &card.next_step {
        let next_clean = truncate_width(&clean_inline_markdown(next), w.saturating_sub(12));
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
                    format!("{name} x{n}")
                } else {
                    name.clone()
                }
            })
            .collect();
        format!(" ({})", items.join(", "))
    };
    let ctx_part = if card.ctx_saved_bytes >= 1024 {
        format!(" · saved {} KB ctx", card.ctx_saved_bytes / 1024)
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

/// Structured English session summary emitted ONLY on session exit.
pub fn session_summary_lines(
    summary: &SessionSummary,
    width: u16,
    theme: Theme,
) -> Vec<Line<'static>> {
    let w = width.max(24) as usize;
    let mut lines = Vec::new();
    let secs = format!("{:.1}s", summary.elapsed_ms as f64 / 1000.0);
    let turns_word = if summary.turns.len() == 1 {
        "turn"
    } else {
        "turns"
    };
    let turns_n = summary.turns.len();
    let suffix = if w < 44 {
        format!(" · {turns_n} {turns_word} · {secs}")
    } else {
        format!(" · session summary ({turns_n} {turns_word} · {secs})")
    };
    lines.push(brand_header_line(theme, &suffix, w));

    if !summary.turns.is_empty() {
        lines.push(Line::from(Span::styled("  Done", theme.accent_style())));
        for turn in &summary.turns {
            let clean = clean_inline_markdown(turn.trim());
            let wrapped: Vec<String> = wrap_text(&clean, w.saturating_sub(8));
            for (i, chunk) in wrapped.into_iter().take(3).enumerate() {
                let prefix = if i == 0 { "    ✓ " } else { "      " };
                lines.push(Line::from(vec![
                    Span::styled(prefix, Style::default().fg(theme.success).bg(Color::Reset)),
                    Span::styled(chunk, theme.text_style()),
                ]));
            }
        }
    }

    if !summary.file_changes.is_empty() {
        lines.push(Line::from(Span::styled("  Files", theme.accent_style())));
        for fc in summary.file_changes.iter().take(8) {
            let (sym, col) = if fc.created {
                ("+", theme.success)
            } else {
                ("~", theme.warning)
            };
            let stats = if fc.removed > 0 {
                format!(" (+{} -{})", fc.added, fc.removed)
            } else if fc.added > 0 {
                format!(" (+{})", fc.added)
            } else {
                String::new()
            };
            let stats_w = str_width(&stats).min(w.saturating_sub(12));
            let stats = truncate_width(&stats, stats_w);
            let stats_len = str_width(&stats);
            let path_w = w.saturating_sub(10 + stats_len);
            let shown_path = truncate_width(&fc.path, path_w);
            lines.push(Line::from(vec![
                Span::styled(
                    format!("    {sym} "),
                    Style::default()
                        .fg(col)
                        .bg(Color::Reset)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(shown_path, theme.text_style()),
                Span::styled(stats, Style::default().fg(theme.muted).bg(Color::Reset)),
            ]));
            for dl in fc.diff_lines.iter().take(3) {
                let t = dl.trim();
                let (dcol, dbg) = if t.starts_with('+') {
                    (theme.success, theme.diff_add_bg)
                } else if t.starts_with('-') {
                    (theme.error, theme.diff_del_bg)
                } else {
                    (theme.dim, theme.bg)
                };
                let clipped = truncate_width(t, w.saturating_sub(12));
                if t.starts_with('+') || t.starts_with('-') {
                    lines.push(Line::from(vec![
                        Span::styled(
                            "        ▎ ",
                            Style::default()
                                .fg(dcol)
                                .bg(dbg)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(clipped, Style::default().fg(dcol).bg(dbg)),
                    ]));
                } else {
                    lines.push(Line::from(Span::styled(
                        format!("        {clipped}"),
                        Style::default().fg(dcol).bg(Color::Reset),
                    )));
                }
            }
        }
    }

    let tools_part = if summary.tool_counts.is_empty() {
        String::new()
    } else {
        let items: Vec<String> = summary
            .tool_counts
            .iter()
            .map(|(name, n)| {
                if *n > 1 {
                    format!("{name} x{n}")
                } else {
                    name.clone()
                }
            })
            .collect();
        format!(" ({})", items.join(", "))
    };
    let ctx_part = if summary.ctx_saved_bytes >= 1024 {
        format!(" · saved {} KB ctx", summary.ctx_saved_bytes / 1024)
    } else {
        String::new()
    };
    let trace_part = if summary.last_trace_id > 0 {
        format!(" · trace #{}", summary.last_trace_id)
    } else {
        String::new()
    };
    let undo_part = match summary.undo_session_id {
        Some(sid) => format!(" · vexo undo --session {sid}"),
        None => String::new(),
    };
    let meta = format!(
        "  {} {}{}{}{}{}",
        summary.steps_count,
        steps_label(summary.steps_count),
        tools_part,
        ctx_part,
        trace_part,
        undo_part
    );
    lines.push(Line::from(Span::styled(
        truncate_width(&meta, w),
        theme.muted_style(),
    )));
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
    for l in wrap_text(&clean_inline_markdown(err), w.saturating_sub(2))
        .into_iter()
        .take(3)
    {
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
    use vexo_fx::tier_for_size;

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

    fn between_channel(c: u8, a: u8, b: u8) -> bool {
        c >= a.min(b) && c <= a.max(b)
    }

    fn is_surface_or_tint(c: Color, token: Color, tint: Color) -> bool {
        match (c, token, tint) {
            (Color::Rgb(r, g, b), Color::Rgb(tr, tg, tb), Color::Rgb(xr, xg, xb)) => {
                between_channel(r, tr, xr)
                    && between_channel(g, tg, xg)
                    && between_channel(b, tb, xb)
            }
            _ => false,
        }
    }

    fn surface_allowed(bg: Color, theme: Theme, tokens: &[Color]) -> bool {
        tokens.contains(&bg)
            || is_surface_or_tint(bg, theme.input_bg, theme.accent)
            || is_surface_or_tint(bg, theme.input_bg, theme.accent_alt)
            || is_surface_or_tint(bg, theme.focus_bg, theme.accent)
            || is_surface_or_tint(bg, theme.popup_selected_bg, theme.accent)
    }

    fn sample_input(w: u16, h: u16) -> InputView {
        let _ = (w, h);
        InputView {
            text: String::new(),
            cursor: 0,
            model_label: "nemotron-3.5-super-vl".to_string(),
            tick: 0,
            time: 0.4,
            keystroke_glow: 0.0,
            popup: AtPopupState::default(),
            known_mentions: vec![
                "systemd-ops".to_string(),
                "net-debug".to_string(),
                "linux-rescue".to_string(),
                "sec-audit".to_string(),
                "data".to_string(),
                "media".to_string(),
            ],
            is_followup: false,
            mode: ConfirmMode::Auto,
            effort: EffortLevel::Medium,
            last_steps: Vec::new(),
            last_answer: Vec::new(),
            chat_history: Vec::new(),
            chat_cache: RefCell::new(None),
            last_elapsed_ms: None,
            total_turns: 0,
            show_details: false,
            inspector_scroll: None,
            all_session_steps: Vec::new(),
            chat_scroll: None,
            status_notice: None,
            cwd_label: "~/Projects/vexo".to_string(),
            provider_label: "OpenRouter".to_string(),
        }
    }

    fn render_into(
        term: &mut Terminal<TestBackend>,
        w: u16,
        h: u16,
        f: impl FnOnce(Rect, &mut Buffer),
    ) {
        term.draw(|fr| {
            let area = Rect::new(0, 0, w, h);
            f(area, fr.buffer_mut());
        })
        .unwrap();
    }

    fn done_step(id: usize, tool: ToolBadge, intent: &str, age_ms: Option<u64>) -> StepView {
        StepView {
            id,
            tool,
            intent: intent.to_string(),
            command: None,
            status: StepStatus::Done {
                ok: true,
                preview: String::new(),
            },
            completed_age_ms: age_ms,
            completed_at: None,
        }
    }

    fn running_step(id: usize, tool: ToolBadge, intent: &str, command: Option<&str>) -> StepView {
        StepView {
            id,
            tool,
            intent: intent.to_string(),
            command: command.map(String::from),
            status: StepStatus::Running,
            completed_age_ms: None,
            completed_at: None,
        }
    }

    #[test]
    fn cursor_always_lands_on_inline_input_row_and_transparent_canvas_across_sizes() {
        let theme = Theme::dark();
        for &(w, h) in SIZES {
            let tier = tier_for_size(w, h);
            let mut vex = VexEngine::new();
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            let input = sample_input(w, h);
            let layout = compute_input_layout(w, h, "", 0);
            assert_eq!(layout.tier, tier, "size {w}x{h}");
            let ih = layout.height;
            assert!(
                ih >= 3 && ih <= h,
                "size {w}x{h}: invalid input height {ih}"
            );
            term.draw(|f| {
                let area = Rect::new(0, 0, w, ih);
                let drawn = render_input(area, f.buffer_mut(), &input, &mut vex, theme);
                assert_eq!(
                    drawn, ih,
                    "size {w}x{h}: render height must equal computed layout height"
                );
            })
            .unwrap();
            let buf = term.backend().buffer();
            // Cursor row MUST match the `› ` prompt row computed in geometry, never drifting.
            assert_eq!(
                layout.cursor_y, layout.input_start_row,
                "size {w}x{h}: cursor_y {} must equal input_start_row {}",
                layout.cursor_y, layout.input_start_row
            );
            assert_eq!(
                buf[(layout.content_x + 2, layout.cursor_y)].symbol(),
                "›",
                "size {w}x{h}: inline prompt chevron missing at cursor row {}",
                layout.cursor_y
            );
            assert_eq!(
                layout.cursor_x,
                layout.content_x + 4,
                "size {w}x{h}: cursor_x off"
            );
            // Outer margins and unused cells remain transparent; interactive pills/strips use subtle tokens only.
            let allowed_surface = [
                Color::Reset,
                theme.pill_bg,
                theme.keycap_bg,
                theme.input_bg,
                theme.focus_bg,
                theme.confirm_warn_bg,
                theme.diff_add_bg,
                theme.diff_del_bg,
                theme.popup_selected_bg,
            ];
            for y in 0..ih {
                assert_eq!(
                    buf[(0, y)].bg,
                    Color::Reset,
                    "size {w}x{h}: outer left margin opaque at (0,{y})"
                );
                for x in 0..layout.left_w {
                    assert!(
                        surface_allowed(buf[(x, y)].bg, theme, &allowed_surface),
                        "size {w}x{h}: opaque slab at ({x},{y}): {:?}",
                        buf[(x, y)].bg
                    );
                }
            }
            let text = buffer_text(buf);
            let compact_text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
            assert!(
                compact_text.contains("DescribeaLinux") || compact_text.contains("Askanything"),
                "size {w}x{h}: responsive placeholder missing:\n{text}"
            );
            assert!(text.contains("vexo"), "size {w}x{h}: brand missing");
            assert!(
                compact_text.contains("auto"),
                "size {w}x{h}: mode pill missing:\n{text}"
            );
            if layout.left_w >= 40 {
                assert!(
                    compact_text.contains("medium"),
                    "size {w}x{h}: full effort label 'medium' must appear (never 'med'):\n{text}"
                );
            }
            assert!(
                !text.contains(" med ") && !text.contains("·med") && !text.contains("med "),
                "size {w}x{h}: abbreviated 'med' leaked:\n{text}"
            );
            // Zero AI-slop strings.
            for forbidden in [
                "live steer",
                "follow-up · esc exit",
                "18 tools ready",
                "@skills",
                "session active",
            ] {
                assert!(
                    !text.contains(forbidden),
                    "size {w}x{h}: forbidden AI-slop string {forbidden:?} present"
                );
            }
            let right = right_slice_text(buf);
            if tier == MascotTier::Full && ih >= 12 {
                assert!(
                    MascotMood::Idle
                        .synonyms()
                        .iter()
                        .any(|s| right.contains(s)),
                    "size {w}x{h}: full caption missing"
                );
            } else if tier == MascotTier::Compact && ih >= 8 {
                assert!(
                    MascotMood::Idle
                        .synonyms()
                        .iter()
                        .any(|s| right.contains(s)),
                    "size {w}x{h}: compact caption missing"
                );
            } else if tier == MascotTier::Mini {
                assert!(
                    right.contains('▀') || right.contains('▄') || right.contains('█'),
                    "size {w}x{h}: mini tier ink missing"
                );
            }
        }
    }

    #[test]
    fn working_confirm_and_followup_chat_scroll_work_across_sizes() {
        let theme = Theme::dark();
        for &(w, h) in SIZES {
            // Working with todo bar + steps
            let mut vex = VexEngine::new();
            vex.set_mood(MascotMood::Thinking, mascot_palette());
            let mut working = WorkingView::new("fix nginx".to_string());
            working.model_label = "nemotron-3.5-super-vl".to_string();
            working.elapsed_ms = 1800;
            working.time = 1.8;
            working.mascot_mood = MascotMood::Thinking;
            working.todos = vec![
                TodoItem {
                    id: "1".into(),
                    title: "Inspect config".into(),
                    status: TodoStatus::Done,
                },
                TodoItem {
                    id: "2".into(),
                    title: "Patch syntax".into(),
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
            let wh = compute_working_height(w, h, &working);
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            term.draw(|f| {
                let area = Rect::new(0, 0, w, wh);
                let drawn = render_working(area, f.buffer_mut(), &working, &mut vex, theme);
                assert!(drawn >= 3 && drawn <= wh);
            })
            .unwrap();
            let wtext = buffer_text(term.backend().buffer());
            assert!(wtext.contains("todo ━"), "size {w}x{h}: todo bar missing");
            assert!(
                wtext.contains("bash") || wtext.contains("logs"),
                "size {w}x{h}: trace step missing"
            );
            assert!(
                !wtext.contains("live steer"),
                "size {w}x{h}: live steer forbidden"
            );
            if wh >= 10 {
                assert!(wtext.contains("bash"), "size {w}x{h}: bash step missing");
            }

            // Embedded confirm with trace above + actual command + 3 arrow buttons
            let mut vex2 = VexEngine::new();
            vex2.set_mood(MascotMood::Confirm, mascot_palette());
            working.pending_confirm = Some(ConfirmView::new(
                "Remove stray semicolon in nginx.conf".to_string(),
                "edit_file /etc/nginx/nginx.conf".to_string(),
                RiskLevel::Mutating,
                Some("- L14: server_name foo;;\n+ L14: server_name foo;".to_string()),
            ));
            let mut term2 = Terminal::new(TestBackend::new(w, h)).unwrap();
            term2
                .draw(|f| {
                    let area = Rect::new(0, 0, w, wh);
                    render_working(area, f.buffer_mut(), &working, &mut vex2, theme);
                })
                .unwrap();
            let ctext = buffer_text(term2.backend().buffer());
            assert!(
                ctext.contains("Yes")
                    && ctext.contains("Guide")
                    && (ctext.contains("Cancel") || ctext.contains("No")),
                "size {w}x{h}: confirm choices missing in {ctext}"
            );
            if w >= 68 {
                assert!(
                    ctext.contains("/etc/nginx/nginx.conf"),
                    "size {w}x{h}: command missing"
                );
                assert!(
                    ctext.contains("nginx"),
                    "size {w}x{h}: trace above confirm missing"
                );
            }

            // Guiding mode cursor must align with the inline guide prompt inside the confirm block.
            let mut guiding = ConfirmView::new(
                "Remove stray semicolon in nginx.conf".to_string(),
                "edit_file /etc/nginx/nginx.conf".to_string(),
                RiskLevel::Mutating,
                None,
            );
            guiding.guiding = true;
            guiding.guide_input = "use tee instead".to_string();
            guiding.guide_cursor = guiding.guide_input.chars().count();
            working.pending_confirm = Some(guiding);
            working.steps.truncate(2);
            if let Some((cx, cy)) = working_composer_cursor(w, h, &working) {
                let mut term_g = Terminal::new(TestBackend::new(w, h)).unwrap();
                term_g
                    .draw(|f| {
                        let area = Rect::new(0, 0, w, wh);
                        let mut vexg = VexEngine::new();
                        render_working(area, f.buffer_mut(), &working, &mut vexg, theme);
                    })
                    .unwrap();
                let gb = term_g.backend().buffer();
                let row_str: String = (0..w).map(|x| gb[(x, cy)].symbol()).collect();
                assert!(
                    row_str.contains("›"),
                    "size {w}x{h}: guiding cursor row {cy} missing chevron: {row_str}"
                );
                assert!(cx < w, "size {w}x{h}: guiding cursor_x {cx} out of bounds");
            }

            // Follow-up in-place scrollable chat (steady height, zero raw `**` markdown)
            let mut vex3 = VexEngine::new();
            let mut term3 = Terminal::new(TestBackend::new(w, h)).unwrap();
            let mut follow = sample_input(w, h);
            follow.is_followup = true;
            follow.total_turns = 1;
            follow.model_label = "nemotron-3.5-super-vl".to_string();
            follow.last_steps = vec![StepView {
                id: 1,
                tool: ToolBadge::Logs,
                intent: "Read recent journalctl boot logs".to_string(),
                command: None,
                status: StepStatus::Done {
                    ok: true,
                    preview: String::new(),
                },
                completed_age_ms: None,
                completed_at: None,
            }];
            follow.last_answer = vec![
                "**Boot summary**: checked `journalctl` output.".to_string(),
                "Line one of detailed log findings.".to_string(),
                "Line two of detailed log findings.".to_string(),
                "Line three of detailed log findings.".to_string(),
                "Line four of detailed log findings.".to_string(),
            ];
            let flayout = compute_followup_input_layout(w, h, "", 0, 0);
            term3
                .draw(|f| {
                    let area = Rect::new(0, 0, w, flayout.height.min(h));
                    render_input(area, f.buffer_mut(), &follow, &mut vex3, theme);
                })
                .unwrap();
            let ftext = buffer_text(term3.backend().buffer());
            let fcompact: String = ftext.chars().filter(|c| !c.is_whitespace()).collect();
            assert!(
                fcompact.contains("Anythingelse?"),
                "size {w}x{h}: followup placeholder missing"
            );
            assert!(
                !ftext.contains("**"),
                "size {w}x{h}: raw markdown ** leaked: {ftext}"
            );
            assert!(
                !ftext.contains("follow-up · esc exit"),
                "size {w}x{h}: header pill slop still present"
            );
            // Cursor must be on the input row in follow-up mode too.
            term3
                .draw(|f| {
                    let buf = f.buffer_mut();
                    let area = Rect::new(0, 0, w, flayout.height.min(h));
                    render_input(area, buf, &follow, &mut vex3, theme);
                })
                .unwrap();
            let fb = term3.backend().buffer();
            assert_eq!(
                fb[(flayout.content_x + 2, flayout.cursor_y)].symbol(),
                "›",
                "size {w}x{h}: follow-up cursor not on input row ({},{})",
                flayout.cursor_x,
                flayout.cursor_y
            );
            assert_eq!(flayout.cursor_x, flayout.content_x + 4);
        }
    }

    fn cell_sig(buf: &Buffer) -> Vec<(String, Color, Color, bool)> {
        let mut out = Vec::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                let c = &buf[(x, y)];
                let st = c.style();
                out.push((
                    c.symbol().to_string(),
                    st.fg.unwrap_or(Color::Reset),
                    st.bg.unwrap_or(Color::Reset),
                    st.add_modifier.contains(Modifier::BOLD),
                ));
            }
        }
        out
    }

    #[test]
    fn full_motion_animates_composer_frames() {
        let mut view = sample_input(100, 24);
        view.text = "check the service".to_string();
        view.cursor = view.text.chars().count();
        let layout = compute_input_layout(100, 24, &view.text, view.cursor);
        let render = |theme: Theme, time: f32| {
            let mut vex = VexEngine::new();
            let mut term = Terminal::new(TestBackend::new(100, 24)).unwrap();
            let mut v = view.clone();
            v.time = time;
            term.draw(|f| {
                let area = Rect::new(0, 0, 100, layout.height);
                render_input(area, f.buffer_mut(), &v, &mut vex, theme);
            })
            .unwrap();
            cell_sig(term.backend().buffer())
        };
        let full = Theme::dark();
        assert_ne!(
            render(full, 0.4),
            render(full, 2.2),
            "the composer should visibly animate"
        );
    }

    #[test]
    fn focus_rail_marks_active_input_row() {
        let theme = Theme::dark();
        let mut vex = VexEngine::new();
        let view = sample_input(100, 24);
        let layout = compute_input_layout(100, 24, "", 0);
        let mut term = Terminal::new(TestBackend::new(100, 24)).unwrap();
        term.draw(|f| {
            let area = Rect::new(0, 0, 100, layout.height);
            render_input(area, f.buffer_mut(), &view, &mut vex, theme);
        })
        .unwrap();
        let buf = term.backend().buffer();
        let x = layout.content_x;
        let y = layout.cursor_y;
        assert_eq!(buf[(x, y)].symbol(), "┃", "rail body at focus row");
        assert_eq!(buf[(x + 1, y)].symbol(), "▎", "active focus marker");
    }

    #[test]
    fn confirm_diff_rows_have_tinted_surfaces_and_keep_buttons() {
        let theme = Theme::dark();
        let mut vex = VexEngine::new();
        let mut working = WorkingView::new("fix nginx".to_string());
        working.elapsed_ms = 1200;
        working.time = 1.2;
        working.pending_confirm = Some(ConfirmView::new(
            "Remove stray semicolon in nginx.conf".to_string(),
            "edit_file /etc/nginx/nginx.conf".to_string(),
            RiskLevel::Mutating,
            Some(
                "- L14: server_name foo;;\n- L15: proxy_read_timeout 60s\n+ L14: server_name foo;\n+ L15: proxy_read_timeout 15s"
                    .to_string(),
            ),
        ));
        let wh = compute_working_height(100, 24, &working);
        let mut term = Terminal::new(TestBackend::new(100, 24)).unwrap();
        term.draw(|f| {
            let area = Rect::new(0, 0, 100, wh);
            render_working(area, f.buffer_mut(), &working, &mut vex, theme);
        })
        .unwrap();
        let buf = term.backend().buffer();
        let mut has_add = false;
        let mut has_del = false;
        for y in 0..wh {
            for x in 0..100 {
                let bg = buf[(x, y)].bg;
                if bg == theme.diff_add_bg {
                    has_add = true;
                }
                if bg == theme.diff_del_bg {
                    has_del = true;
                }
            }
        }
        assert!(has_add, "added diff line should have tinted surface");
        assert!(has_del, "removed diff line should have tinted surface");
        let text = buffer_text(buf);
        assert!(text.contains("Yes") && text.contains("Guide") && text.contains("Cancel"));
    }

    #[test]
    fn popup_has_selection_and_no_11_counter() {
        let theme = Theme::dark();
        let mut vex = VexEngine::new();
        let popup_items: Vec<AtCandidate> = [
            ("@systemd-ops", "Systemd Units"),
            ("@net-debug", "Network Diagnostics"),
            ("@linux-rescue", "Linux Rescue"),
            ("@sec-audit", "Security Audit"),
            ("@data", "Data Analysis"),
            ("@media", "Media Processing"),
        ]
        .into_iter()
        .map(|(m, t)| AtCandidate {
            mention: m.into(),
            title: t.into(),
            kind: "skill",
        })
        .collect();
        let view = InputView {
            text: "check @sy".to_string(),
            cursor: 9,
            popup: AtPopupState {
                items: popup_items,
                selected: 0,
                scroll: 0,
            },
            ..sample_input(100, 20)
        };
        let layout = compute_input_layout_with_popup(100, 20, &view.text, view.cursor, 4);
        let mut term = Terminal::new(TestBackend::new(100, 20)).unwrap();
        term.draw(|f| {
            let area = Rect::new(0, 0, 100, layout.height);
            render_input(area, f.buffer_mut(), &view, &mut vex, theme);
        })
        .unwrap();
        let text = buffer_text(term.backend().buffer());
        let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        assert!(
            compact.contains("▸@systemd-ops"),
            "selection missing: {text}"
        );
        assert!(!text.contains("(1/"), "counter must not appear");
    }

    #[test]
    fn session_summary_renders_done_files_diffs_and_undo_hint() {
        let theme = Theme::dark();
        let mut s = SessionSummary::default();
        s.record_turn(
            "**Hardened** worker.service and checked boot logs.",
            4,
            &[("file".to_string(), 2), ("logs".to_string(), 2)],
            &[FileChange {
                path: "deploy/worker.service".to_string(),
                added: 3,
                removed: 1,
                created: false,
                diff_lines: vec![
                    "- ExecStart=/usr/bin/worker --unsafe".to_string(),
                    "+ ExecStart=/usr/bin/worker --hardened".to_string(),
                ],
            }],
            4200,
            43_008,
            56,
            Some(12),
        );
        let lines = session_summary_lines(&s, 110, theme);
        let joined: String = lines
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|sp| sp.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            joined.contains("session summary (1 turn · 4.2s)"),
            "got: {joined}"
        );
        assert!(joined.contains("Done"), "got: {joined}");
        assert!(joined.contains("Hardened worker.service"), "got: {joined}");
        assert!(
            !joined.contains("**"),
            "raw markdown leak in summary: {joined}"
        );
        assert!(joined.contains("Files"), "got: {joined}");
        assert!(
            joined.contains("~ deploy/worker.service (+3 -1)"),
            "got: {joined}"
        );
        assert!(
            joined.contains("- ExecStart=/usr/bin/worker --unsafe"),
            "got: {joined}"
        );
        assert!(
            joined.contains("+ ExecStart=/usr/bin/worker --hardened"),
            "got: {joined}"
        );
        assert!(joined.contains("vexo undo --session 12"), "got: {joined}");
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
            file_changes: Vec::new(),
            undo_session_id: None,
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
    fn all_surfaces_render_across_edge_sizes_without_panicking() {
        let sizes = [
            (20u16, 1u16),
            (24, 2),
            (30, 3),
            (20, 4),
            (24, 6),
            (30, 6),
            (34, 9),
            (40, 10),
            (48, 14),
            (56, 16),
            (72, 12),
            (80, 24),
            (100, 30),
            (160, 45),
        ];
        for &(w, h) in &sizes {
            for theme in [
                Theme::dark(),
                Theme::by_name("nord"),
                Theme::by_name("tokyo-night"),
                Theme::by_name("catppuccin"),
                Theme::by_name("gruvbox"),
                Theme::by_name("monochrome"),
            ] {
                let mut vex = VexEngine::new();
                let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
                let input = sample_input(w, h);
                render_into(&mut term, w, h, |area, buf| {
                    render_input(area, buf, &input, &mut vex, theme);
                });

                let mut filled = sample_input(w, h);
                filled.text = "проверить nginx @net-debug и показать длинный вывод ".repeat(4);
                filled.cursor = filled.text.chars().count();
                filled.keystroke_glow = 1.0;
                filled.popup = AtPopupState {
                    items: vec![
                        AtCandidate {
                            mention: "@net-debug".into(),
                            title: "Network diagnostics".into(),
                            kind: "skill",
                        },
                        AtCandidate {
                            mention: "@screen".into(),
                            title: "Attach screen".into(),
                            kind: "desktop",
                        },
                        AtCandidate {
                            mention: "@sql".into(),
                            title: "SQL helpers".into(),
                            kind: "skill",
                        },
                        AtCandidate {
                            mention: "@containers".into(),
                            title: "Containers".into(),
                            kind: "skill",
                        },
                    ],
                    selected: 2,
                    scroll: 1,
                };
                render_into(&mut term, w, h, |area, buf| {
                    render_input(area, buf, &filled, &mut vex, theme);
                });

                let mut follow = sample_input(w, h);
                follow.is_followup = true;
                follow.total_turns = 2;
                follow.last_elapsed_ms = Some(12345);
                follow.last_steps = vec![
                    done_step(1, ToolBadge::Logs, "Read logs", Some(80)),
                    running_step(
                        2,
                        ToolBadge::Bash,
                        "Verify service",
                        Some("systemctl status"),
                    ),
                ];
                follow.last_answer = vec![
                    "A **long** answer with `inline` code and много текста".repeat(3),
                    "Second paragraph with a very long unbroken token abcdefghijklmnopqrstuvwxyz0123456789".repeat(2),
                ];
                follow.all_session_steps = follow.last_steps.clone();
                render_into(&mut term, w, h, |area, buf| {
                    render_input(area, buf, &follow, &mut vex, theme);
                });
                follow.show_details = true;
                render_into(&mut term, w, h, |area, buf| {
                    render_input(area, buf, &follow, &mut vex, theme);
                });

                let mut working = WorkingView::new("test".into());
                working.model_label = "very-long-model-name-that-keeps-going".into();
                working.elapsed_ms = 98765;
                working.time = 4.2;
                working.todos = vec![
                    TodoItem {
                        id: "1".into(),
                        title: "A very long todo title that may need truncation in narrow layouts"
                            .into(),
                        status: TodoStatus::Done,
                    },
                    TodoItem {
                        id: "2".into(),
                        title: "Second".into(),
                        status: TodoStatus::InProgress,
                    },
                ];
                working.active_skill_banner = Some(("systemd-ops".into(), false));
                working.steps = vec![
                    done_step(
                        1,
                        ToolBadge::Logs,
                        "Read logs with a very long description that must be truncated cleanly",
                        Some(120),
                    ),
                    running_step(
                        2,
                        ToolBadge::Bash,
                        "Run a long verification command",
                        Some(
                            "sudo systemctl restart worker.service && journalctl -u worker.service -n 50 --no-pager",
                        ),
                    ),
                ];
                working.composer = "Additional steering text with @net-debug mention".into();
                working.composer_cursor = working.composer.chars().count();
                working.composer_popup = filled.popup.clone();
                render_into(&mut term, w, h, |area, buf| {
                    render_working(area, buf, &working, &mut vex, theme);
                });
                working.show_details = true;
                working.contract_criteria = vec!["criterion one".into(), "criterion two".into()];
                working.loaded_skills = vec!["sql".into(), "containers".into()];
                render_into(&mut term, w, h, |area, buf| {
                    render_working(area, buf, &working, &mut vex, theme);
                });
                working.show_details = false;
                for (risk, diff, selected, guiding) in [
                    (RiskLevel::ReadOnly, None, ConfirmChoice::Yes, false),
                    (
                        RiskLevel::Mutating,
                        Some("- old line\n+ new line".to_string()),
                        ConfirmChoice::Guide,
                        true,
                    ),
                    (
                        RiskLevel::Blocked,
                        Some("- a\n- b\n+ c\n+ d".to_string()),
                        ConfirmChoice::Cancel,
                        false,
                    ),
                ] {
                    let mut cf = ConfirmView::new(
                        "Intent with a very long description for narrow terminals".into(),
                        "edit_file /etc/nginx/nginx.conf --with-a-long-argument value".into(),
                        risk,
                        diff,
                    );
                    cf.selected = selected;
                    cf.guiding = guiding;
                    cf.guide_input = "use another approach please".into();
                    cf.guide_cursor = cf.guide_input.chars().count();
                    cf.time = 1.3;
                    working.pending_confirm = Some(cf);
                    render_into(&mut term, w, h, |area, buf| {
                        render_working(area, buf, &working, &mut vex, theme);
                    });
                }

                let mut standalone_confirm = ConfirmView::new(
                    "Confirm standalone layout".into(),
                    "rm -rf /tmp/example-cache".into(),
                    RiskLevel::Mutating,
                    Some("- old\n+ new".into()),
                );
                standalone_confirm.time = 1.3;
                render_into(&mut term, w, h, |area, buf| {
                    render_confirm(area, buf, &standalone_confirm, &mut vex, theme);
                });

                let uv = UpdateView {
                    info: UpdateInfo {
                        current: "1.2.0".into(),
                        latest: "1.3.0".into(),
                        release_url: "https://example.invalid".into(),
                        asset_url: None,
                        checksums_url: None,
                    },
                    installing: false,
                    result: None,
                    tick: 4,
                    time: 1.2,
                };
                let up = UpdatePromptView { update: uv.clone() };
                render_into(&mut term, w, h, |area, buf| {
                    render_update(area, buf, &up, &mut vex, theme);
                });
                let up_installing = UpdatePromptView {
                    update: UpdateView {
                        installing: true,
                        ..uv
                    },
                };
                render_into(&mut term, w, h, |area, buf| {
                    render_update(area, buf, &up_installing, &mut vex, theme);
                });

                let ak = ApiKeyView {
                    input: "sk-test-abcdef".into(),
                    cursor: 13,
                    error: None,
                    tick: 3,
                    time: 1.1,
                    keystroke_glow: 0.8,
                    provider_name: "OpenRouter".into(),
                };
                render_into(&mut term, w, h, |area, buf| {
                    render_api_key(area, buf, &ak, &mut vex, theme);
                });
                let ak_err = ApiKeyView {
                    error: Some("bad key with a long message that wraps or clips".into()),
                    ..ak
                };
                render_into(&mut term, w, h, |area, buf| {
                    render_api_key(area, buf, &ak_err, &mut vex, theme);
                });
            }
        }
    }

    #[test]
    fn full_tier_surface_heights_are_unified_and_vex_bleed_fits() {
        assert_eq!(compute_input_layout(100, 24, "", 0).height, 14);
        assert_eq!(followup_input_height(100, 24, true), 14);
        let mut working = WorkingView::new("check".into());
        working.model_label = "nemotron".into();
        assert_eq!(compute_working_height(100, 24, &working), 14);
        assert_eq!(compute_input_layout(76, 24, "", 0).height, 10);
        assert_eq!(compute_input_layout(56, 24, "", 0).height, 8);

        let area = Rect::new(0, 0, 100, 14);
        let (_, right, tier) = stage_layout(area);
        let stage = vex_stage_rect(area, right, 14, tier).unwrap();
        assert_eq!(tier, MascotTier::Full);
        assert_eq!(stage.y, 2, "full bleed needs two rows above stage");
        assert_eq!(stage.height, 12, "canvas bleed + caption fit in stage");
        assert_eq!(stage.y + stage.height - 1, 13);
    }

    fn count_hairline_rows(buf: &Buffer, left_width: u16) -> usize {
        let mut rows = 0;
        for y in 0..buf.area.height {
            let n = (0..left_width.min(buf.area.width))
                .filter(|&x| buf[(x, y)].symbol() == "─")
                .count();
            if n >= (left_width as usize / 2).max(3) {
                rows += 1;
            }
        }
        rows
    }

    #[test]
    fn exactly_one_hairline_on_idle_followup_working_and_confirm() {
        let theme = Theme::dark();
        for time in [0.4_f32, 2.7] {
            let view = sample_input(100, 24);
            let mut vex = VexEngine::new();
            let mut term = Terminal::new(TestBackend::new(100, 24)).unwrap();
            term.draw(|f| {
                let area = Rect::new(0, 0, 100, 14);
                render_input(area, f.buffer_mut(), &view, &mut vex, theme);
            })
            .unwrap();
            let rows = count_hairline_rows(term.backend().buffer(), 66);
            assert_eq!(rows, 1, "idle should have exactly one hairline, got {rows}");

            let mut follow = view.clone();
            follow.is_followup = true;
            follow.total_turns = 1;
            follow.last_answer = vec!["done".into()];
            let mut term = Terminal::new(TestBackend::new(100, 24)).unwrap();
            term.draw(|f| {
                let area = Rect::new(0, 0, 100, 14);
                render_input(area, f.buffer_mut(), &follow, &mut vex, theme);
            })
            .unwrap();
            let rows = count_hairline_rows(term.backend().buffer(), 66);
            assert_eq!(rows, 1, "followup should have exactly one hairline");

            let mut working = WorkingView::new("fix".into());
            working.model_label = "nemotron".into();
            working.time = time;
            working.time = time;
            let mut term = Terminal::new(TestBackend::new(100, 24)).unwrap();
            term.draw(|f| {
                let area = Rect::new(0, 0, 100, 14);
                render_working(area, f.buffer_mut(), &working, &mut vex, theme);
            })
            .unwrap();
            let rows = count_hairline_rows(term.backend().buffer(), 66);
            assert_eq!(rows, 1, "working should have exactly one hairline");
        }

        let mut cf = ConfirmView::new(
            "Delete cache".into(),
            "rm -rf /tmp/cache".into(),
            RiskLevel::Mutating,
            Some("- old\n+ new".into()),
        );
        cf.time = 1.2;
        let mut vex = VexEngine::new();
        let mut term = Terminal::new(TestBackend::new(100, 24)).unwrap();
        term.draw(|f| {
            let area = Rect::new(0, 0, 100, 14);
            render_confirm(area, f.buffer_mut(), &cf, &mut vex, theme);
        })
        .unwrap();
        let rows = count_hairline_rows(term.backend().buffer(), 66);
        assert_eq!(rows, 1, "confirm should have one hairline card edge");
    }

    fn render_working_text(view: &WorkingView, time: f32) -> String {
        let theme = Theme::dark();
        let mut vex = VexEngine::new();
        let mut term = Terminal::new(TestBackend::new(100, 24)).unwrap();
        let mut v = view.clone();
        v.time = time;
        term.draw(|f| {
            let area = Rect::new(0, 0, 100, 14);
            render_working(area, f.buffer_mut(), &v, &mut vex, theme);
        })
        .unwrap();
        buffer_text(term.backend().buffer())
    }

    #[test]
    fn thinking_ribbon_streams_tokens_and_collapses_to_thought_trace() {
        let mut view = WorkingView::new("check".into());
        view.model_label = "nemotron".into();
        view.todos = vec![TodoItem {
            id: "1".into(),
            title: "Inspect".into(),
            status: TodoStatus::InProgress,
        }];
        view.mascot_mood = MascotMood::Thinking;
        view.push_thinking_chunk("Checking the worker unit file, then reading the recent journal.");
        view.push_thinking_chunk(" The service should come back cleanly.");
        assert!(view.thinking_active);
        assert!(view.thinking_chars > 20);
        let text = render_working_text(&view, 1.2);
        assert!(text.contains("thinking"), "thinking header missing: {text}");
        assert!(text.contains("tok"), "token meter missing: {text}");
        assert!(
            text.contains("Checking the worker"),
            "thinking body missing"
        );

        view.finish_thinking();
        assert!(!view.thinking_active);
        assert!(view.thinking.is_empty());
        assert!(matches!(
            view.trace.last(),
            Some(TraceEntry::Thought { .. })
        ));
        let text2 = render_working_text(&view, 1.6);
        assert!(
            text2.contains("thought for "),
            "collapsed thought row missing: {text2}"
        );
        assert!(
            !text2.contains("tok"),
            "live token meter should vanish after collapse"
        );
    }

    #[test]
    fn trace_fills_upward_with_newest_at_bottom_and_fades_older() {
        let mut view = WorkingView::new("check".into());
        view.model_label = "nemotron".into();
        view.mascot_mood = MascotMood::RunningBash;
        view.thinking_active = false;
        view.todos = vec![TodoItem {
            id: "1".into(),
            title: "Work".into(),
            status: TodoStatus::InProgress,
        }];
        for i in 1..=9 {
            view.steps.push(StepView {
                id: i,
                tool: if i % 2 == 0 {
                    ToolBadge::Bash
                } else {
                    ToolBadge::Logs
                },
                intent: format!("intent-{i}"),
                command: None,
                status: if i == 9 {
                    StepStatus::Running
                } else {
                    StepStatus::Done {
                        ok: i != 5,
                        preview: String::new(),
                    }
                },
                completed_age_ms: Some(5000),
                completed_at: None,
            });
            view.trace.push(TraceEntry::Step(i));
            if i == 7 {
                view.trace.push(TraceEntry::Thought {
                    duration_ms: 2400,
                    tokens: 512,
                });
            }
        }
        let theme = Theme::dark();
        let mut vex = VexEngine::new();
        let mut term = Terminal::new(TestBackend::new(100, 24)).unwrap();
        let mut v = view.clone();
        v.time = 2.0;
        term.draw(|f| {
            let area = Rect::new(0, 0, 100, 14);
            render_working(area, f.buffer_mut(), &v, &mut vex, theme);
        })
        .unwrap();
        let buf = term.backend().buffer();
        let find_row = |needle: &str| -> Option<u16> {
            (0..14).find(|&y| {
                let line: String = (0..66).map(|x| buf[(x, y)].symbol()).collect();
                line.contains(needle)
            })
        };
        let oldest = find_row("intent-9").expect("newest step missing");
        let thought_y = find_row("thought for 2.4s").expect("thought row missing");
        let older_y = find_row("intent-3").expect("older step missing");
        let newest_y = find_row("intent-9").expect("newest step row missing");
        assert!(
            older_y < thought_y,
            "older rows should scroll above thought row"
        );
        assert!(thought_y < newest_y, "newest row must sit at the bottom");
        assert_eq!(newest_y, oldest);
        assert!(find_row("intent-1").is_none(), "oldest scrolls out");
        assert!(
            find_row("intent-2").is_some(),
            "remaining rows should fill the viewport"
        );
        // Older rows fade toward border colour while newest stays bright.
        let col_at = |needle: &str, x0: usize| -> Option<ratatui::style::Color> {
            let y = find_row(needle)?;
            let line: String = (0..66).map(|x| buf[(x, y)].symbol()).collect();
            let pos = line.find(needle)?;
            Some(buf[(x0 as u16 + pos as u16, y)].fg)
        };
        assert_ne!(
            col_at("intent-7", 0),
            col_at("intent-3", 0),
            "older trace text should be faded"
        );
    }

    #[test]
    fn marquee_animates_overflowing_todo_and_confirm_command() {
        let theme = Theme::dark();
        let mut vex = VexEngine::new();
        let mut view = WorkingView::new("check".into());
        view.model_label = "model".into();
        view.thinking_active = false;
        view.todos = vec![TodoItem {
            id: "1".into(),
            title: "A very long todo that absolutely cannot fit inside the narrow todo strip"
                .into(),
            status: TodoStatus::InProgress,
        }];
        let mut text_at = |t: f32| {
            let mut v = view.clone();
            v.time = t;
            let mut term = Terminal::new(TestBackend::new(100, 24)).unwrap();
            term.draw(|f| {
                let area = Rect::new(0, 0, 100, 14);
                render_working(area, f.buffer_mut(), &v, &mut vex, theme);
            })
            .unwrap();
            buffer_text(term.backend().buffer())
        };
        let a = text_at(0.0);
        let b = text_at(5.0);
        assert_ne!(a, b, "long todo must circulate instead of truncating");
        assert!(a.contains("A very long todo"));

        let mut cf = ConfirmView::new(
            "Run".into(),
            "systemctl restart a-really-long-service-name --with-a-long-flag=value-1234567890"
                .into(),
            RiskLevel::Mutating,
            None,
        );
        let mut ctext = |t: f32| {
            cf.time = t;
            let mut term = Terminal::new(TestBackend::new(100, 24)).unwrap();
            term.draw(|f| {
                let area = Rect::new(0, 0, 100, 14);
                render_confirm(area, f.buffer_mut(), &cf, &mut vex, theme);
            })
            .unwrap();
            buffer_text(term.backend().buffer())
        };
        let ca = ctext(0.0);
        let cb = ctext(5.0);
        assert_eq!(
            ca, cb,
            "safety-critical confirm command must not scroll away"
        );
        assert!(ca.contains("systemctl restart"));
        assert!(
            ca.contains("--with-a-long-flag") && ca.contains("1234567890"),
            "long confirm command must wrap instead of losing its target: {ca}"
        );
    }

    #[test]
    fn footer_hints_keep_only_ctrl_hotkeys_and_wrap_to_two_rows() {
        for hint in [
            INPUT_HINT,
            INPUT_FOLLOWUP_HINT,
            WORKING_HINT,
            WORKING_INSPECT_HINT,
            CONFIRM_HINT,
        ] {
            let segs = parse_hint_segments(hint);
            assert!(!segs.is_empty());
            assert!(segs.iter().all(|s| s.key.starts_with("ctrl+")));
            for bad in ["enter", "esc", "↑↓", "tab", "@"] {
                assert!(!hint.contains(bad), "non-Ctrl hint leaked: {hint}");
            }
        }
        let rows = layout_hint_rows(WORKING_HINT, 30);
        assert!(rows.len() <= 2 && !rows.is_empty());
        let theme = Theme::dark();
        let mut buf = Buffer::empty(Rect::new(0, 0, 30, 2));
        let drawn = draw_footer_hints(&mut buf, 0, 0, WORKING_HINT, 30, theme);
        assert!(drawn <= 2);
        let text = buffer_text(&buf);
        assert!(text.contains("ctrl+"), "hint text missing: {text}");
        assert!(!text.contains("esc") && !text.contains("enter"));
    }

    #[test]
    fn followup_history_keeps_previous_turns_in_chat() {
        let mut view = sample_input(100, 24);
        view.is_followup = true;
        view.chat_history.push(ChatTurn {
            steps: vec![StepView {
                id: 1,
                tool: ToolBadge::File,
                intent: "first turn step".into(),
                command: None,
                status: StepStatus::Done {
                    ok: true,
                    preview: String::new(),
                },
                completed_age_ms: None,
                completed_at: None,
            }],
            answer: vec!["FIRST_TURN_ANSWER".into()],
        });
        view.last_steps = vec![StepView {
            id: 2,
            tool: ToolBadge::Bash,
            intent: "second turn step".into(),
            command: None,
            status: StepStatus::Done {
                ok: true,
                preview: String::new(),
            },
            completed_age_ms: None,
            completed_at: None,
        }];
        view.last_answer = vec!["SECOND_TURN_ANSWER".into()];
        let rows = build_chat_lines(&view, 60);
        let joined = rows
            .iter()
            .filter_map(|r| match r {
                ChatRow::Plain(t, _) => Some(t.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            joined.contains("FIRST_TURN_ANSWER"),
            "missing first turn: {joined}"
        );
        assert!(
            joined.contains("SECOND_TURN_ANSWER"),
            "missing second turn: {joined}"
        );
        // Cache must invalidate when the transcript changes.
        view.last_answer = vec!["THIRD_TURN_ANSWER".into()];
        let rows2 = build_chat_lines(&view, 60);
        let joined2 = rows2
            .iter()
            .filter_map(|r| match r {
                ChatRow::Plain(t, _) => Some(t.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(joined2.contains("THIRD_TURN_ANSWER"));
    }

    #[test]
    fn summary_headers_fit_narrow_widths() {
        let card = SummaryCard {
            summary: "Done".into(),
            details: vec![],
            next_step: None,
            steps_count: 1,
            tool_counts: vec![],
            elapsed_ms: 1200,
            trace_id: 0,
            ctx_saved_bytes: 0,
            file_changes: vec![],
            undo_session_id: None,
        };
        for w in [24u16, 30, 48, 80] {
            for line in summary_lines(&card, w) {
                let lw: usize = line
                    .spans
                    .iter()
                    .map(|sp| str_width(sp.content.as_ref()))
                    .sum();
                assert!(lw <= w as usize, "summary line overflows {w}: {lw}");
            }
            for line in error_summary_lines("error message", w) {
                let lw: usize = line
                    .spans
                    .iter()
                    .map(|sp| str_width(sp.content.as_ref()))
                    .sum();
                assert!(lw <= w as usize, "error line overflows {w}: {lw}");
            }
            let mut summary = SessionSummary::default();
            summary.record_turn("turn", 1, &[], &[], 1000, 0, 0, None);
            for line in session_summary_lines(&summary, w, Theme::dark()) {
                let lw: usize = line
                    .spans
                    .iter()
                    .map(|sp| str_width(sp.content.as_ref()))
                    .sum();
                assert!(lw <= w as usize, "session line overflows {w}: {lw}");
            }
        }
    }

    #[test]
    fn mascot_stage_pixels_are_identical_across_all_themes() {
        let mut working = WorkingView::new("check".into());
        working.model_label = "nemotron".into();
        working.mascot_mood = MascotMood::Thinking;
        working.push_thinking_chunk("reasoning about the task");
        let mut baseline: Option<Vec<(String, Color, Color)>> = None;
        for name in crate::theme::THEME_NAMES {
            let theme = Theme::by_name(name);
            let mut vex = VexEngine::new();
            let mut v = working.clone();
            v.time = 1.5;
            let mut buf = Buffer::empty(Rect::new(0, 0, 100, 14));
            render_working(Rect::new(0, 0, 100, 14), &mut buf, &v, &mut vex, theme);
            let mut stage = Vec::new();
            for y in 0..14 {
                for x in 68..100 {
                    let c = &buf[(x, y)];
                    stage.push((c.symbol().to_string(), c.fg, c.bg));
                }
            }
            if let Some(ref base) = baseline {
                assert_eq!(base, &stage, "theme {name} changed mascot pixels");
            } else {
                baseline = Some(stage);
            }
        }
    }
}
