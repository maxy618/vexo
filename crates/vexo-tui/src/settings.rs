use std::time::{Duration, Instant};

use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use vexo_core::config::{Config, mask_secret};
use vexo_core::providers::all_providers;
use vexo_fx::{MascotTier, VexEngine, stage_layout, tier_for_size};

use crate::inline::{InlineTerminal, restore_terminal};
use crate::keys::matches_action;
use crate::text::{short_model_name, str_width, truncate_width};
use crate::theme::{THEME_NAMES, Theme, mascot_palette};
use crate::ui::draw_footer_hints;

fn edit_cursor_pos(area: Rect, input: &str, cursor: usize, masked: bool) -> (u16, u16) {
    let h = area.height.max(1);
    let (left, _, _) = stage_layout(Rect::new(area.x, area.y, area.width, h));
    let field_w = (left.width as usize).saturating_sub(6).max(6);
    let _ = masked;
    let len = input.chars().count();
    let cur = cursor.min(len);
    let start_char = cur.saturating_sub(field_w.saturating_sub(2));
    let col_off = cur.saturating_sub(start_char);
    let cx = (area.x + left.x + 4 + col_off.min(field_w) as u16)
        .min(area.x + left.x + left.width.saturating_sub(2));
    let cy = area.y + 3.min(h.saturating_sub(1));
    (cx, cy)
}

const TICK_MS: u64 = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsItem {
    Provider,
    Model,
    ApiKey,
    Effort,
    SafetyMode,
    Theme,
    Vision,
    WebSearch,
    MaxSteps,
    AutoUpdate,
}

impl SettingsItem {
    const ALL: &'static [SettingsItem] = &[
        SettingsItem::Provider,
        SettingsItem::Model,
        SettingsItem::ApiKey,
        SettingsItem::Effort,
        SettingsItem::SafetyMode,
        SettingsItem::Theme,
        SettingsItem::Vision,
        SettingsItem::WebSearch,
        SettingsItem::MaxSteps,
        SettingsItem::AutoUpdate,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Provider => "Provider",
            Self::Model => "Model",
            Self::ApiKey => "API Key",
            Self::Effort => "Reasoning Effort",
            Self::SafetyMode => "Safety Mode",
            Self::Theme => "Theme",
            Self::Vision => "Vision",
            Self::WebSearch => "Web Search",
            Self::MaxSteps => "Max Steps",
            Self::AutoUpdate => "Auto Update Check",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SettingsMode {
    List,
    PickProvider {
        selected: usize,
    },
    PickModel {
        selected: usize,
    },
    PickTheme {
        selected: usize,
        original: String,
    },
    EditText {
        title: String,
        hint: String,
        input: String,
        cursor: usize,
        masked: bool,
        target: TextTarget,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TextTarget {
    ApiKey,
    Model,
}

pub struct SettingsState {
    pub config: Config,
    mode: SettingsMode,
    pub list_selected: usize,
    pub notice: Option<(String, Instant)>,
    pub tick: u64,
    pub time: f32,
    save_path: Option<std::path::PathBuf>,
    persist: bool,
}

impl SettingsState {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            mode: SettingsMode::List,
            list_selected: 0,
            notice: None,
            tick: 0,
            time: 0.0,
            save_path: None,
            persist: true,
        }
    }

    #[cfg(test)]
    fn new_ephemeral(config: Config) -> Self {
        Self {
            persist: false,
            ..Self::new(config)
        }
    }

    pub fn current_theme(&self) -> Theme {
        Theme::by_name(&self.config.theme)
    }

    pub fn sync_from(&mut self, other: &SettingsState) {
        self.mode = other.mode.clone();
        self.list_selected = other.list_selected;
        self.notice = other.notice.clone();
        self.tick = other.tick;
        self.time = other.time;
    }

    pub fn save_with_notice(&mut self, msg: &str) {
        if !self.persist {
            self.notice = Some((msg.to_string(), Instant::now()));
            return;
        }
        let res = if let Some(ref path) = self.save_path {
            self.config.save_to(path)
        } else {
            self.config.save()
        };
        if let Err(e) = res {
            self.notice = Some((format!("Save failed: {e}"), Instant::now()));
        } else {
            self.notice = Some((msg.to_string(), Instant::now()));
        }
    }

    fn active_notice(&self) -> Option<&str> {
        self.notice.as_ref().and_then(|(m, at)| {
            if at.elapsed() < Duration::from_secs(3) {
                Some(m.as_str())
            } else {
                None
            }
        })
    }

    fn value_display(&self, item: SettingsItem) -> String {
        match item {
            SettingsItem::Provider => {
                let spec = self.config.active_provider();
                if !spec.requires_key || self.config.has_required_credentials() {
                    format!("{} · {}", spec.name, spec.id)
                } else {
                    format!("{} (key needed)", spec.name)
                }
            }
            SettingsItem::Model => short_model_name(&self.config.model),
            SettingsItem::ApiKey => {
                let spec = self.config.active_provider();
                if let Some(k) = self.config.active_api_key_stored() {
                    mask_secret(k)
                } else if !spec.requires_key {
                    "not required (local)".to_string()
                } else {
                    "(not set)".to_string()
                }
            }
            SettingsItem::Effort => self.config.effort.short_label().to_string(),
            SettingsItem::SafetyMode => self.config.confirm_mode.display_name().to_string(),
            SettingsItem::Theme => self.config.theme.clone(),
            SettingsItem::Vision => self.config.vision_mode.clone(),
            SettingsItem::WebSearch => self
                .config
                .search_provider
                .clone()
                .unwrap_or_else(|| "auto".to_string()),
            SettingsItem::MaxSteps => self.config.max_steps.to_string(),
            SettingsItem::AutoUpdate => {
                if self.config.auto_update_check {
                    "on".to_string()
                } else {
                    "off".to_string()
                }
            }
        }
    }

    /// Handle a key event in settings; returns true if settings panel should close.
    pub fn handle_key(&mut self, key: KeyEvent) -> bool {
        if key.kind != KeyEventKind::Press {
            return false;
        }
        if matches_action(&key, crate::keys::Action::SmartCtrlC) {
            if let SettingsMode::PickTheme { original, .. } = &self.mode {
                self.config.theme = original.clone();
            }
            self.mode = SettingsMode::List;
            return true;
        }
        let mode = std::mem::replace(&mut self.mode, SettingsMode::List);
        match mode {
            SettingsMode::List => self.handle_list_key(key),
            SettingsMode::PickProvider { selected } => self.handle_pick_provider_key(key, selected),
            SettingsMode::PickModel { selected } => self.handle_pick_model_key(key, selected),
            SettingsMode::PickTheme { selected, original } => {
                self.handle_pick_theme_key(key, selected, original)
            }
            SettingsMode::EditText {
                title,
                hint,
                mut input,
                mut cursor,
                masked,
                target,
            } => {
                let exited = self.handle_edit_key(
                    key,
                    &title,
                    &hint,
                    &mut input,
                    &mut cursor,
                    masked,
                    target,
                );
                if exited {
                    self.mode = SettingsMode::List;
                } else {
                    self.mode = SettingsMode::EditText {
                        title,
                        hint,
                        input,
                        cursor,
                        masked,
                        target,
                    };
                }
                false
            }
        }
    }

    pub fn handle_paste(&mut self, text: &str) {
        if let SettingsMode::EditText { input, cursor, .. } = &mut self.mode {
            for ch in text.chars() {
                if ch != '\r' && ch != '\n' {
                    insert_char_at(input, *cursor, ch);
                    *cursor += 1;
                }
            }
        }
    }

    fn handle_list_key(&mut self, key: KeyEvent) -> bool {
        let len = SettingsItem::ALL.len();
        match key.code {
            KeyCode::Esc => return true,
            KeyCode::Up => {
                if self.list_selected == 0 {
                    self.list_selected = len - 1;
                } else {
                    self.list_selected -= 1;
                }
            }
            KeyCode::Down | KeyCode::Tab => {
                self.list_selected = (self.list_selected + 1) % len;
            }
            KeyCode::BackTab => {
                self.list_selected = if self.list_selected == 0 {
                    len - 1
                } else {
                    self.list_selected - 1
                };
            }
            KeyCode::Home => self.list_selected = 0,
            KeyCode::End => self.list_selected = len - 1,
            KeyCode::PageUp => self.list_selected = self.list_selected.saturating_sub(5),
            KeyCode::PageDown => self.list_selected = (self.list_selected + 5).min(len - 1),
            KeyCode::Enter | KeyCode::Char(' ') => {
                let item = SettingsItem::ALL[self.list_selected];
                self.activate_item(item);
            }
            _ => {}
        }
        false
    }

    fn activate_item(&mut self, item: SettingsItem) {
        match item {
            SettingsItem::Provider => {
                let cur_id = self.config.provider.as_str();
                let idx = all_providers()
                    .iter()
                    .position(|p| p.id == cur_id)
                    .unwrap_or(0);
                self.mode = SettingsMode::PickProvider { selected: idx };
            }
            SettingsItem::Model => {
                let spec = self.config.active_provider();
                let idx = spec
                    .models
                    .iter()
                    .position(|&m| m == self.config.model)
                    .unwrap_or(spec.models.len());
                self.mode = SettingsMode::PickModel { selected: idx };
            }
            SettingsItem::ApiKey => {
                let existing = self
                    .config
                    .active_api_key_stored()
                    .unwrap_or("")
                    .to_string();
                let cursor = existing.chars().count();
                let spec = self.config.active_provider();
                self.mode = SettingsMode::EditText {
                    title: format!("API Key · {}", spec.name),
                    hint: if spec.api_key_env.is_empty() {
                        "Optional local API key (leave empty if not required)".to_string()
                    } else {
                        format!(
                            "Paste {} (stored locally with 0600 permissions)",
                            spec.api_key_env
                        )
                    },
                    input: existing,
                    cursor,
                    masked: true,
                    target: TextTarget::ApiKey,
                };
            }
            SettingsItem::Effort => {
                self.config.effort = self.config.effort.next();
                let label = self.config.effort.short_label().to_string();
                self.save_with_notice(&format!("Saved · effort {label}"));
            }
            SettingsItem::SafetyMode => {
                self.config.confirm_mode = self.config.confirm_mode.next();
                let label = self.config.confirm_mode.short_label().to_string();
                self.save_with_notice(&format!("Saved · mode {label}"));
            }
            SettingsItem::Theme => {
                let cur =
                    vexo_protocol::canonical_theme_name(&self.config.theme).unwrap_or("aurora");
                let idx = THEME_NAMES.iter().position(|&t| t == cur).unwrap_or(0);
                self.mode = SettingsMode::PickTheme {
                    selected: idx,
                    original: self.config.theme.clone(),
                };
            }
            SettingsItem::Vision => {
                self.config.vision_mode = match self.config.vision_mode.as_str() {
                    "auto" => "on".to_string(),
                    "on" => "off".to_string(),
                    _ => "auto".to_string(),
                };
                let v = self.config.vision_mode.clone();
                self.save_with_notice(&format!("Saved · vision {v}"));
            }
            SettingsItem::WebSearch => {
                self.config.search_provider = match self.config.search_provider.as_deref() {
                    None => Some("tavily".to_string()),
                    Some("tavily") => Some("brave".to_string()),
                    Some("brave") => Some("exa".to_string()),
                    Some("exa") => Some("searxng".to_string()),
                    _ => None,
                };
                let v = self
                    .config
                    .search_provider
                    .clone()
                    .unwrap_or_else(|| "auto".into());
                self.save_with_notice(&format!("Saved · search {v}"));
            }
            SettingsItem::MaxSteps => {
                self.config.max_steps = match self.config.max_steps {
                    12 => 24,
                    24 => 40,
                    40 => 64,
                    64 => 100,
                    _ => 12,
                };
                let v = self.config.max_steps;
                self.save_with_notice(&format!("Saved · max steps {v}"));
            }
            SettingsItem::AutoUpdate => {
                self.config.auto_update_check = !self.config.auto_update_check;
                let v = if self.config.auto_update_check {
                    "on"
                } else {
                    "off"
                };
                self.save_with_notice(&format!("Saved · auto update {v}"));
            }
        }
    }

    fn handle_pick_provider_key(&mut self, key: KeyEvent, selected: usize) -> bool {
        let providers = all_providers();
        let len = providers.len();
        let mut sel = selected.min(len - 1);
        match key.code {
            KeyCode::Esc => {
                self.mode = SettingsMode::List;
            }
            KeyCode::Up | KeyCode::BackTab => {
                sel = if sel == 0 { len - 1 } else { sel - 1 };
                self.mode = SettingsMode::PickProvider { selected: sel };
            }
            KeyCode::Down | KeyCode::Tab => {
                sel = (sel + 1) % len;
                self.mode = SettingsMode::PickProvider { selected: sel };
            }
            KeyCode::Home => self.mode = SettingsMode::PickProvider { selected: 0 },
            KeyCode::End => self.mode = SettingsMode::PickProvider { selected: len - 1 },
            KeyCode::PageUp => {
                self.mode = SettingsMode::PickProvider {
                    selected: sel.saturating_sub(5),
                };
            }
            KeyCode::PageDown => {
                self.mode = SettingsMode::PickProvider {
                    selected: (sel + 5).min(len - 1),
                };
            }
            KeyCode::Enter => {
                let id = providers[sel].id;
                if let Err(e) = self.config.switch_provider(id) {
                    self.notice = Some((format!("Error: {e}"), Instant::now()));
                } else {
                    self.save_with_notice(&format!("Saved · provider {}", providers[sel].name));
                }
                self.mode = SettingsMode::List;
            }
            _ => {}
        }
        false
    }

    fn handle_pick_model_key(&mut self, key: KeyEvent, selected: usize) -> bool {
        let spec = self.config.active_provider();
        let total = spec.models.len() + 1; // last item is "Custom model ID..."
        let mut sel = selected.min(total - 1);
        match key.code {
            KeyCode::Esc => {
                self.mode = SettingsMode::List;
            }
            KeyCode::Up | KeyCode::BackTab => {
                sel = if sel == 0 { total - 1 } else { sel - 1 };
                self.mode = SettingsMode::PickModel { selected: sel };
            }
            KeyCode::Down | KeyCode::Tab => {
                sel = (sel + 1) % total;
                self.mode = SettingsMode::PickModel { selected: sel };
            }
            KeyCode::Home => self.mode = SettingsMode::PickModel { selected: 0 },
            KeyCode::End => {
                self.mode = SettingsMode::PickModel {
                    selected: total - 1,
                }
            }
            KeyCode::PageUp => {
                self.mode = SettingsMode::PickModel {
                    selected: sel.saturating_sub(4),
                };
            }
            KeyCode::PageDown => {
                self.mode = SettingsMode::PickModel {
                    selected: (sel + 4).min(total - 1),
                };
            }
            KeyCode::Enter => {
                if sel < spec.models.len() {
                    self.config.model = spec.models[sel].to_string();
                    let label = short_model_name(&self.config.model);
                    self.mode = SettingsMode::List;
                    self.save_with_notice(&format!("Saved · model {label}"));
                } else {
                    let existing = self.config.model.clone();
                    let cursor = existing.chars().count();
                    self.mode = SettingsMode::EditText {
                        title: format!("Model ID · {}", spec.name),
                        hint: "Enter exact model identifier for provider".to_string(),
                        input: existing,
                        cursor,
                        masked: false,
                        target: TextTarget::Model,
                    };
                }
            }
            _ => {}
        }
        false
    }

    fn handle_pick_theme_key(&mut self, key: KeyEvent, selected: usize, original: String) -> bool {
        let len = THEME_NAMES.len();
        let sel = selected.min(len - 1);
        let mut next_sel = sel;
        let mut keep_picking = true;
        let mut commit = false;
        match key.code {
            KeyCode::Esc => {
                self.config.theme = original.clone();
                keep_picking = false;
            }
            KeyCode::Up | KeyCode::BackTab => {
                next_sel = if sel == 0 { len - 1 } else { sel - 1 };
                self.config.theme = THEME_NAMES[next_sel].to_string();
            }
            KeyCode::Down | KeyCode::Tab => {
                next_sel = (sel + 1) % len;
                self.config.theme = THEME_NAMES[next_sel].to_string();
            }
            KeyCode::Home => {
                next_sel = 0;
                self.config.theme = THEME_NAMES[0].to_string();
            }
            KeyCode::End => {
                next_sel = len - 1;
                self.config.theme = THEME_NAMES[next_sel].to_string();
            }
            KeyCode::Enter => {
                self.config.theme = THEME_NAMES[sel].to_string();
                keep_picking = false;
                commit = true;
            }
            _ => {}
        }
        if keep_picking {
            self.mode = SettingsMode::PickTheme {
                selected: next_sel,
                original,
            };
        } else if commit {
            let name = self.config.theme.clone();
            self.save_with_notice(&format!("Saved · theme {name}"));
        }
        false
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_edit_key(
        &mut self,
        key: KeyEvent,
        title: &str,
        hint: &str,
        input: &mut String,
        cursor: &mut usize,
        masked: bool,
        target: TextTarget,
    ) -> bool {
        let _ = (title, hint, masked);
        match key.code {
            KeyCode::Esc => {
                return true;
            }
            KeyCode::Enter => {
                let trimmed = input.trim().to_string();
                match target {
                    TextTarget::ApiKey => {
                        self.config.set_active_api_key(if trimmed.is_empty() {
                            None
                        } else {
                            Some(trimmed)
                        });
                        self.save_with_notice("Saved · API key updated");
                    }
                    TextTarget::Model => {
                        if !trimmed.is_empty() {
                            self.config.model = trimmed;
                            let label = short_model_name(&self.config.model);
                            self.save_with_notice(&format!("Saved · model {label}"));
                        }
                    }
                }
                return true;
            }
            KeyCode::Backspace => {
                if *cursor > 0 {
                    *cursor -= 1;
                    remove_char_at(input, *cursor);
                }
            }
            KeyCode::Delete => {
                if *cursor < input.chars().count() {
                    remove_char_at(input, *cursor);
                }
            }
            KeyCode::Left => *cursor = cursor.saturating_sub(1),
            KeyCode::Right => {
                if *cursor < input.chars().count() {
                    *cursor += 1;
                }
            }
            KeyCode::Home => *cursor = 0,
            KeyCode::End => *cursor = input.chars().count(),
            KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                insert_char_at(input, *cursor, ch);
                *cursor += 1;
            }
            _ => {}
        }
        false
    }

    pub fn cursor_pos(&self, area: Rect) -> Option<(u16, u16)> {
        if area.height < 4 && matches!(self.mode, SettingsMode::EditText { .. }) {
            return None;
        }
        match &self.mode {
            SettingsMode::EditText {
                input,
                cursor,
                masked,
                ..
            } => Some(edit_cursor_pos(area, input, *cursor, *masked)),
            _ => None,
        }
    }

    /// Renders the settings panel into `buf.area`. Returns the allocated height.
    pub fn render(&mut self, area: Rect, buf: &mut Buffer) -> u16 {
        self.render_with_vex(area, buf, None)
    }

    /// Renders the settings panel with optional live Vex beside it on wide terminals.
    pub fn render_with_vex(
        &mut self,
        area: Rect,
        buf: &mut Buffer,
        vex: Option<&mut VexEngine>,
    ) -> u16 {
        if area.width == 0 || area.height == 0 {
            return 0;
        }
        let theme = self.current_theme();
        let h = area.height.max(1);
        let (left, right, tier) = stage_layout(Rect::new(area.x, area.y, area.width, h));
        let cx0 = area.x + left.x;
        let lw = left.width as usize;
        let pal = theme.fx_palette();
        let time = self.time;
        let focus_bg =
            crate::motion::selection_glow_bg(theme.focus_bg, theme.accent, time, 0.0, theme);

        // Header row with subtle pills on native transparent canvas.
        let stops = [pal.accent, pal.web, vexo_fx::Rgba::from_rgb(158, 228, 255)];
        buf.set_stringn(
            cx0,
            area.y,
            "◆ ",
            2,
            Style::default()
                .fg(theme.accent)
                .bg(theme.bg)
                .add_modifier(Modifier::BOLD),
        );
        vexo_fx::shaders::aurora_text(buf, (cx0 + 2, area.y), "vexo", 4, stops, time, true);
        let mut hx = cx0 + 6;
        let right_model = if lw >= 34 {
            let m = short_model_name(&self.config.model);
            let chip = format!(" {m} ");
            let cw_chip = str_width(&chip) as u16;
            if lw as u16 >= cw_chip + 22 {
                Some((chip, cw_chip))
            } else {
                None
            }
        } else {
            None
        };
        let hdr_right_limit =
            cx0 + left.width - right_model.as_ref().map(|(_, w)| w + 1).unwrap_or(0);
        let (tag_txt, tag_st) = match self.active_notice() {
            Some(n) => {
                let raw = format!(" {n} ");
                let capped = if str_width(&raw) > 24 {
                    truncate_width(&raw, 24)
                } else {
                    raw
                };
                (
                    capped,
                    Style::default()
                        .fg(theme.success)
                        .bg(theme.diff_add_bg)
                        .add_modifier(Modifier::BOLD),
                )
            }
            None => (
                " settings ".to_string(),
                Style::default()
                    .fg(theme.accent)
                    .bg(focus_bg)
                    .add_modifier(Modifier::BOLD),
            ),
        };
        if hx + 1 < hdr_right_limit {
            hx += 1;
            let tw = str_width(&tag_txt) as u16;
            if hx + tw <= hdr_right_limit {
                buf.set_stringn(hx, area.y, &tag_txt, tw as usize, tag_st);
            }
        }
        if let Some((chip, cw_chip)) = right_model {
            let mx = cx0 + left.width.saturating_sub(cw_chip);
            if mx >= hx + 2 {
                buf.set_stringn(
                    mx,
                    area.y,
                    &chip,
                    cw_chip as usize,
                    theme.model_chip_style(),
                );
            }
        }

        let body_rows = h.saturating_sub(2) as usize;
        let value_col = ((lw * 40) / 100).clamp(14, 28).min(lw.saturating_sub(10));

        match self.mode.clone() {
            SettingsMode::List => {
                let items = SettingsItem::ALL;
                let scroll = if self.list_selected >= body_rows {
                    self.list_selected + 1 - body_rows
                } else {
                    0
                };
                let scrollable = items.len() > body_rows;
                let has_bar = scrollable && lw >= 14;
                for (vi, item) in items.iter().enumerate().skip(scroll).take(body_rows) {
                    let row = (vi - scroll) as u16;
                    let y = area.y + 1 + row;
                    let selected = vi == self.list_selected;
                    let row_st = if selected {
                        Style::default()
                            .fg(theme.text)
                            .bg(focus_bg)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.text).bg(theme.bg)
                    };
                    let marker = if selected { "▸" } else { "│" };
                    if selected {
                        for x in 1..left.width.saturating_sub(if has_bar { 1 } else { 0 }) {
                            buf[(cx0 + x, y)].set_symbol(" ").set_style(row_st);
                        }
                    }
                    buf.set_stringn(
                        cx0,
                        y,
                        format!("{marker} "),
                        2,
                        if selected {
                            Style::default()
                                .fg(theme.accent)
                                .bg(focus_bg)
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(theme.rail_dim).bg(theme.bg)
                        },
                    );
                    buf.set_stringn(
                        cx0 + 2,
                        y,
                        truncate_width(item.label(), value_col.saturating_sub(3)),
                        value_col.saturating_sub(3),
                        row_st,
                    );
                    let val = self.value_display(*item);
                    let avail_val = lw.saturating_sub(value_col + 3);
                    let val_st = if selected {
                        Style::default()
                            .fg(theme.key_fg)
                            .bg(focus_bg)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.muted).bg(theme.bg)
                    };
                    let pill_enum = matches!(
                        item,
                        SettingsItem::Effort
                            | SettingsItem::SafetyMode
                            | SettingsItem::Theme
                            | SettingsItem::Vision
                            | SettingsItem::WebSearch
                            | SettingsItem::MaxSteps
                            | SettingsItem::AutoUpdate
                    );
                    if pill_enum && !selected {
                        let inner_pill = match item {
                            SettingsItem::Effort => {
                                format!(" {} ", self.config.effort.short_label())
                            }
                            SettingsItem::SafetyMode => {
                                format!(" {} ", self.config.confirm_mode.short_label())
                            }
                            SettingsItem::AutoUpdate => format!(" {val} "),
                            _ => format!(" {val} "),
                        };
                        let pw = str_width(&inner_pill) as u16;
                        if pw <= avail_val as u16 {
                            let pst = match item {
                                SettingsItem::Effort => theme.effort_pill_style(self.config.effort),
                                SettingsItem::SafetyMode => {
                                    theme.mode_pill_style(self.config.confirm_mode)
                                }
                                _ if *item == SettingsItem::ALL[self.list_selected] => {
                                    theme.value_pill_style(true)
                                }
                                _ => theme.value_pill_style(false),
                            };
                            buf.set_stringn(
                                cx0 + value_col as u16,
                                y,
                                &inner_pill,
                                pw as usize,
                                pst,
                            );
                        } else {
                            buf.set_stringn(
                                cx0 + value_col as u16,
                                y,
                                truncate_width(&val, avail_val),
                                avail_val,
                                val_st,
                            );
                        }
                    } else {
                        buf.set_stringn(
                            cx0 + value_col as u16,
                            y,
                            truncate_width(&val, avail_val),
                            avail_val,
                            val_st,
                        );
                    }
                    if has_bar {
                        let bar_x = cx0 + left.width - 1;
                        let max_scroll = items.len().saturating_sub(body_rows).max(1);
                        let thumb = (scroll * (body_rows.saturating_sub(1))) / max_scroll;
                        let (sym, st) = if row as usize == thumb {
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
                        buf.set_stringn(bar_x, y, sym, 1, st);
                    }
                }
            }
            SettingsMode::PickProvider { selected } => {
                let providers = all_providers();
                let scroll = if selected >= body_rows {
                    selected + 1 - body_rows
                } else {
                    0
                };
                let has_bar = providers.len() > body_rows;
                let row_w = lw.saturating_sub(if has_bar { 2 } else { 1 });
                for (vi, spec) in providers.iter().enumerate().skip(scroll).take(body_rows) {
                    let row = (vi - scroll) as u16;
                    let y = area.y + 1 + row;
                    let active = vi == selected;
                    let row_st = if active {
                        Style::default()
                            .fg(theme.text)
                            .bg(focus_bg)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.text).bg(theme.bg)
                    };
                    if active {
                        for x in 1..lw.saturating_sub(if has_bar { 1 } else { 0 }) as u16 {
                            buf[(cx0 + x, y)].set_symbol(" ").set_style(row_st);
                        }
                    }
                    let marker = if active { "▸ " } else { "  " };
                    buf.set_stringn(
                        cx0,
                        y,
                        marker,
                        2,
                        if active {
                            Style::default()
                                .fg(theme.accent)
                                .bg(focus_bg)
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(theme.rail_dim).bg(theme.bg)
                        },
                    );
                    let badge = if self.config.provider == spec.id {
                        "✓ "
                    } else if !spec.requires_key {
                        "local "
                    } else {
                        ""
                    };
                    let name_txt = format!("{badge}{}", spec.name);
                    let desc = format!("· {} ({})", spec.id, spec.default_model);
                    let name_w = str_width(&name_txt).min(row_w.saturating_sub(4));
                    buf.set_stringn(
                        cx0 + 2,
                        y,
                        truncate_width(&name_txt, name_w),
                        name_w,
                        row_st,
                    );
                    let meta_x = 2 + name_w + 1;
                    if meta_x + 8 < row_w {
                        let avail = row_w.saturating_sub(meta_x);
                        let meta_st = if active {
                            Style::default().fg(theme.key_fg).bg(focus_bg)
                        } else {
                            Style::default().fg(theme.muted).bg(theme.bg)
                        };
                        buf.set_stringn(
                            cx0 + meta_x as u16,
                            y,
                            truncate_width(&desc, avail),
                            avail,
                            meta_st,
                        );
                    }
                    if has_bar {
                        let bar_x = cx0 + left.width - 1;
                        let max_scroll = providers.len().saturating_sub(body_rows).max(1);
                        let thumb = (scroll * (body_rows.saturating_sub(1))) / max_scroll;
                        let (sym, st) = if row as usize == thumb {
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
                        buf.set_stringn(bar_x, y, sym, 1, st);
                    }
                }
            }
            SettingsMode::PickModel { selected } => {
                let spec = self.config.active_provider();
                let total = spec.models.len() + 1;
                let scroll = if selected >= body_rows {
                    selected + 1 - body_rows
                } else {
                    0
                };
                let has_bar = total > body_rows;
                for vi in scroll..(scroll + body_rows).min(total) {
                    let row = (vi - scroll) as u16;
                    let y = area.y + 1 + row;
                    let active = vi == selected;
                    let row_st = if active {
                        Style::default()
                            .fg(theme.text)
                            .bg(focus_bg)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.text).bg(theme.bg)
                    };
                    if active {
                        for x in 1..lw.saturating_sub(if has_bar { 1 } else { 0 }) as u16 {
                            buf[(cx0 + x, y)].set_symbol(" ").set_style(row_st);
                        }
                    }
                    let label = if vi < spec.models.len() {
                        let m = spec.models[vi];
                        if m == self.config.model {
                            format!("  ✓ {m}")
                        } else {
                            format!("  {m}")
                        }
                    } else {
                        "  Custom model ID...".to_string()
                    };
                    let marker = if active { "▸ " } else { "  " };
                    buf.set_stringn(
                        cx0,
                        y,
                        marker,
                        2,
                        if active {
                            Style::default()
                                .fg(theme.accent)
                                .bg(focus_bg)
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(theme.rail_dim).bg(theme.bg)
                        },
                    );
                    buf.set_stringn(
                        cx0 + 2,
                        y,
                        truncate_width(&label, lw.saturating_sub(3)),
                        lw.saturating_sub(3),
                        row_st,
                    );
                    if has_bar {
                        let bar_x = cx0 + left.width - 1;
                        let max_scroll = total.saturating_sub(body_rows).max(1);
                        let thumb = (scroll * (body_rows.saturating_sub(1))) / max_scroll;
                        let (sym, st) = if row as usize == thumb {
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
                        buf.set_stringn(bar_x, y, sym, 1, st);
                    }
                }
            }
            SettingsMode::PickTheme { selected, original } => {
                let visible = body_rows;
                let start = selected.saturating_sub(visible.saturating_sub(1));
                let has_bar = THEME_NAMES.len() > visible && lw >= 14;
                for (vi, &name) in THEME_NAMES.iter().enumerate().skip(start).take(visible) {
                    let row = vi.saturating_sub(start) as u16;
                    let y = area.y + 1 + row;
                    let active = vi == selected;
                    let preview_theme = Theme::by_name(name);
                    let row_st = if active {
                        Style::default()
                            .fg(preview_theme.text)
                            .bg(focus_bg)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.text).bg(theme.bg)
                    };
                    if active {
                        for x in 1..left.width.saturating_sub(1) {
                            buf[(cx0 + x, y)].set_symbol(" ").set_style(row_st);
                        }
                    }
                    let marker = if active { "▸ " } else { "  " };
                    buf.set_stringn(
                        cx0,
                        y,
                        marker,
                        2,
                        if active {
                            Style::default()
                                .fg(theme.accent)
                                .bg(focus_bg)
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(theme.rail_dim).bg(theme.bg)
                        },
                    );
                    let is_cur = vexo_protocol::canonical_theme_name(&original) == Some(name);
                    let title = if is_cur {
                        format!("{name}  (current)")
                    } else {
                        name.to_string()
                    };
                    buf.set_stringn(
                        cx0 + 2,
                        y,
                        truncate_width(&title, lw.saturating_sub(14)),
                        lw.saturating_sub(14),
                        row_st,
                    );
                    // Color swatch dots on the right previewing theme palette.
                    let swatches = [
                        ("●", preview_theme.accent),
                        ("●", preview_theme.success),
                        ("●", preview_theme.warning),
                        ("●", preview_theme.error),
                        ("●", preview_theme.file_badge),
                    ];
                    let sx_start = cx0 + left.width.saturating_sub(11);
                    for (i, (glyph, col)) in swatches.iter().enumerate() {
                        buf.set_stringn(
                            sx_start + i as u16 * 2,
                            y,
                            glyph,
                            1,
                            Style::default()
                                .fg(*col)
                                .bg(if active { focus_bg } else { theme.bg }),
                        );
                    }
                    if has_bar && y < area.y + h {
                        let max_start = THEME_NAMES.len().saturating_sub(visible).max(1);
                        let thumb = if visible <= 1 {
                            0u16
                        } else {
                            ((start * (visible - 1)) / max_start) as u16
                        };
                        let bar_x = cx0 + left.width - 1;
                        let (glyph, st) = if row == thumb {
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
                        buf.set_stringn(bar_x, y, glyph, 1, st);
                    }
                }
            }
            SettingsMode::EditText {
                title,
                hint,
                input,
                cursor,
                masked,
                ..
            } => {
                if h >= 2 {
                    buf.set_stringn(
                        cx0,
                        area.y + 1,
                        crate::motion::rail_glyph(true),
                        2,
                        Style::default()
                            .fg(crate::motion::pulse_color(
                                theme.accent,
                                ratatui::style::Color::Rgb(255, 255, 255),
                                time,
                                2.8,
                                0.0,
                                0.5,
                                theme,
                            ))
                            .bg(theme.bg)
                            .add_modifier(Modifier::BOLD),
                    );
                    buf.set_stringn(
                        cx0 + 2,
                        area.y + 1,
                        truncate_width(&title, lw.saturating_sub(4)),
                        lw.saturating_sub(4),
                        Style::default()
                            .fg(theme.accent)
                            .bg(theme.bg)
                            .add_modifier(Modifier::BOLD),
                    );
                }
                if h >= 3 {
                    buf.set_stringn(
                        cx0 + 2,
                        area.y + 2,
                        truncate_width(&hint, lw.saturating_sub(4)),
                        lw.saturating_sub(4),
                        Style::default().fg(theme.muted).bg(theme.bg),
                    );
                }
                if h < 4 {
                    return h;
                }
                let iy = area.y + 3;
                if left.width > 2 {
                    for cx in (cx0 + 2)..(cx0 + left.width) {
                        buf[(cx, iy)].set_symbol(" ").set_bg(theme.input_bg);
                    }
                }
                buf.set_stringn(
                    cx0,
                    iy,
                    crate::motion::rail_glyph(true),
                    2,
                    Style::default()
                        .fg(theme.accent)
                        .bg(theme.bg)
                        .add_modifier(Modifier::BOLD),
                );
                buf.set_stringn(
                    cx0 + 2,
                    iy,
                    "› ",
                    2,
                    Style::default()
                        .fg(crate::motion::pulse_color(
                            theme.accent,
                            ratatui::style::Color::Rgb(255, 255, 255),
                            time,
                            3.0,
                            0.0,
                            0.5,
                            theme,
                        ))
                        .bg(theme.input_bg)
                        .add_modifier(Modifier::BOLD),
                );
                let field_w = lw.saturating_sub(6);
                let shown = if masked {
                    "•".repeat(input.chars().count())
                } else {
                    input.clone()
                };
                let start_char = cursor.saturating_sub(field_w.saturating_sub(2));
                let vis: String = shown.chars().skip(start_char).take(field_w).collect();
                buf.set_stringn(
                    cx0 + 4,
                    iy,
                    &vis,
                    field_w,
                    Style::default()
                        .fg(theme.text)
                        .bg(theme.input_bg)
                        .add_modifier(Modifier::BOLD),
                );
                let _ = cursor;
                crate::motion::apply_surface_wash(
                    buf,
                    Rect::new(cx0 + 2, iy, left.width.saturating_sub(2), 1),
                    time,
                    pal,
                    theme,
                );
            }
        }

        // Single-source-of-truth footer: Ctrl-only hints.
        if h >= 2 && !(matches!(self.mode, SettingsMode::EditText { .. }) && h < 5) {
            draw_footer_hints(
                buf,
                cx0 + 2,
                area.y + h.saturating_sub(1),
                "ctrl+c close",
                lw.saturating_sub(2),
                theme,
            );
        }
        if let (Some(right), Some(v)) = (right, vex)
            && let Some(stage_rect) = crate::ui::vex_stage_rect(area, Some(right), h, tier)
        {
            v.render(stage_rect, buf, tier, mascot_palette());
        }
        h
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

/// Standalone interactive `vexo settings` entry point (and reusable inline overlay driver).
pub async fn run_settings_tui(mut config: Config) -> Result<Config> {
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        prev_hook(info);
    }));

    let mut term = InlineTerminal::enter()?;
    let mut state = SettingsState::new(config.clone());
    let mut vex = VexEngine::new();
    let started = Instant::now();
    let mut last_frame = Instant::now();

    loop {
        let dt = last_frame.elapsed().as_secs_f32().clamp(0.001, 0.05);
        last_frame = Instant::now();
        state.tick = (started.elapsed().as_millis() / 40) as u64;
        state.time = started.elapsed().as_secs_f32() + dt * 0.0;
        vex.step(dt, mascot_palette());

        let (term_w, term_h) = InlineTerminal::terminal_size();
        let h = settings_panel_height(term_w, term_h);
        let snap = {
            let mut s = SettingsState::new(state.config.clone());
            s.sync_from(&state);
            s
        };
        let cursor_pos = snap.cursor_pos(Rect::new(0, 0, term_w, h));
        let mut render_state = snap;
        term.draw(h, cursor_pos, |buf| {
            let area = Rect::new(0, 0, buf.area.width, buf.area.height);
            render_state.render_with_vex(area, buf, Some(&mut vex));
        })?;

        if event::poll(Duration::from_millis(TICK_MS))? {
            match event::read()? {
                Event::Key(k) => {
                    if state.handle_key(k) {
                        config = state.config;
                        term.commit_and_collapse(&[])?;
                        return Ok(config);
                    }
                }
                Event::Paste(t) => state.handle_paste(&t),
                Event::Resize(_, _) => term.invalidate_for_resize(),
                _ => {}
            }
        }
    }
}

pub fn settings_panel_height(term_w: u16, term_h: u16) -> u16 {
    let max_h = term_h.saturating_sub(1).max(1);
    let tier = tier_for_size(term_w, max_h);
    let desired = match tier {
        MascotTier::Full => 14,
        MascotTier::Compact => 10,
        _ => 8,
    };
    desired.min(max_h)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::style::Color;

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

    fn key(code: KeyCode, mods: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, mods)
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
            || is_surface_or_tint(bg, theme.focus_bg, theme.accent)
            || is_surface_or_tint(bg, theme.popup_selected_bg, theme.accent)
    }

    #[test]
    fn edit_api_key_persists_typed_and_pasted_characters() {
        let mut cfg = Config {
            provider: "openrouter".to_string(),
            ..Default::default()
        };
        cfg.provider_keys.clear();
        let mut st = SettingsState::new_ephemeral(cfg);
        st.list_selected = 2; // ApiKey
        assert!(!st.handle_key(key(KeyCode::Enter, KeyModifiers::NONE)));
        st.handle_key(key(KeyCode::Char('s'), KeyModifiers::NONE));
        st.handle_key(key(KeyCode::Char('k'), KeyModifiers::NONE));
        st.handle_key(key(KeyCode::Char('x'), KeyModifiers::NONE));
        st.handle_key(key(KeyCode::Backspace, KeyModifiers::NONE));
        st.handle_paste("-123");
        assert!(!st.handle_key(key(KeyCode::Enter, KeyModifiers::NONE)));
        assert_eq!(
            st.config.active_api_key_stored(),
            Some("sk-123"),
            "typed/pasted API key must be retained across EditText keystrokes"
        );
    }

    #[test]
    fn pick_theme_previews_live_and_esc_reverts() {
        let cfg = Config {
            theme: "aurora".to_string(),
            ..Default::default()
        };
        let mut st = SettingsState::new_ephemeral(cfg);
        st.list_selected = 5; // Theme
        st.handle_key(key(KeyCode::Enter, KeyModifiers::NONE));
        st.handle_key(key(KeyCode::Down, KeyModifiers::NONE));
        assert_ne!(st.config.theme, "aurora");
        st.handle_key(key(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(st.config.theme, "aurora");
        // Committing with Enter keeps new selection.
        st.handle_key(key(KeyCode::Enter, KeyModifiers::NONE));
        st.handle_key(key(KeyCode::Down, KeyModifiers::NONE));
        let chosen = st.config.theme.clone();
        st.handle_key(key(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(st.config.theme, chosen);
    }

    #[test]
    fn theme_picker_scrolls_to_selection_beyond_visible_rows() {
        let cfg = Config {
            theme: "aurora".to_string(),
            ..Default::default()
        };
        let mut st = SettingsState::new_ephemeral(cfg);
        st.list_selected = 5; // Theme
        st.handle_key(key(KeyCode::Enter, KeyModifiers::NONE));
        st.handle_key(key(KeyCode::End, KeyModifiers::NONE));
        let last = *THEME_NAMES.last().unwrap();
        assert_eq!(st.config.theme, last);
        let (w, h) = (100u16, 24u16);
        let ph = settings_panel_height(w, h);
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| {
            let area = Rect::new(0, 0, w, ph);
            st.render_with_vex(area, f.buffer_mut(), None);
        })
        .unwrap();
        let mut text = String::new();
        for y in 0..ph {
            for x in 0..w {
                text.push_str(term.backend().buffer()[(x, y)].symbol());
            }
            text.push('\n');
        }
        assert!(
            text.contains(last),
            "selected theme {last} must scroll into view:\n{text}"
        );
        assert!(
            !text.contains("aurora  (current)"),
            "top of list should scroll away when selecting bottom"
        );
    }

    #[test]
    fn settings_footer_uses_only_ctrl_hints() {
        let cfg = Config::default();
        let mut st = SettingsState::new_ephemeral(cfg);
        let (w, h) = (100u16, 24u16);
        let ph = settings_panel_height(w, h);
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| {
            let area = Rect::new(0, 0, w, ph);
            st.render_with_vex(area, f.buffer_mut(), None);
        })
        .unwrap();
        let mut text = String::new();
        for y in 0..ph {
            for x in 0..w {
                text.push_str(term.backend().buffer()[(x, y)].symbol());
            }
        }
        assert!(text.contains("ctrl+c") && text.contains("close"));
        for bad in ["enter select", "esc", "arrows"] {
            assert!(!text.contains(bad), "non-Ctrl footer hint leaked: {text}");
        }
    }

    #[test]
    fn pick_provider_switches_to_google_gemini() {
        let cfg = Config {
            provider: "openrouter".to_string(),
            ..Default::default()
        };
        let mut st = SettingsState::new_ephemeral(cfg);
        st.list_selected = 0; // Provider
        st.handle_key(key(KeyCode::Enter, KeyModifiers::NONE));
        let idx = all_providers()
            .iter()
            .position(|p| p.id == "gemini")
            .unwrap();
        for _ in 0..idx {
            st.handle_key(key(KeyCode::Down, KeyModifiers::NONE));
        }
        st.handle_key(key(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(st.config.provider, "gemini");
        assert!(st.config.model.contains("gemini"));
    }

    #[test]
    fn settings_render_never_panics_in_tiny_terminals() {
        for &(w, h) in &[(20u16, 4u16), (24, 5), (30, 6), (34, 9), (48, 14)] {
            let mut st = SettingsState::new_ephemeral(Config::default());
            let ph = settings_panel_height(w, h).min(h);
            let mut vex = VexEngine::new();
            let modes = [
                SettingsMode::List,
                SettingsMode::PickProvider { selected: 15 },
                SettingsMode::PickModel { selected: 50 },
                SettingsMode::PickTheme {
                    selected: 5,
                    original: "aurora".into(),
                },
                SettingsMode::EditText {
                    title: "API Key".into(),
                    hint: "Paste a key".into(),
                    input: "sk-secret".into(),
                    cursor: 9,
                    masked: true,
                    target: TextTarget::ApiKey,
                },
            ];
            for mode in modes {
                st.mode = mode;
                let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
                term.draw(|f| {
                    let area = Rect::new(0, 0, w, ph);
                    st.render_with_vex(area, f.buffer_mut(), Some(&mut vex));
                })
                .unwrap();
            }
        }
    }

    #[test]
    fn settings_render_is_transparent_and_showcases_vex_without_redundant_rows() {
        for &(w, h) in SIZES {
            let cfg = Config {
                theme: "aurora".to_string(),
                ..Default::default()
            };
            let mut st = SettingsState::new_ephemeral(cfg);
            let ph = settings_panel_height(w, h);
            let mut vex = VexEngine::new();
            vex.set_mood(vexo_fx::MascotMood::Idle, mascot_palette());
            vex.step(0.1, mascot_palette());
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            term.draw(|f| {
                let area = Rect::new(0, 0, w, ph);
                st.render_with_vex(area, f.buffer_mut(), Some(&mut vex));
            })
            .unwrap();
            let buf = term.backend().buffer();
            let (left, right, tier) = stage_layout(Rect::new(0, 0, w, ph));
            let theme = st.current_theme();
            let allowed_surface = [
                Color::Reset,
                theme.focus_bg,
                theme.pill_bg,
                theme.keycap_bg,
                theme.input_bg,
                theme.confirm_warn_bg,
                theme.diff_add_bg,
            ];
            for y in 0..ph {
                for x in 0..left.width {
                    assert!(
                        surface_allowed(buf[(x, y)].bg, theme, &allowed_surface),
                        "size {w}x{h}: unexpected bg at ({x},{y}): {:?}",
                        buf[(x, y)].bg
                    );
                }
                if y > 1 {
                    assert_eq!(
                        buf[(0, y)].bg,
                        Color::Reset,
                        "size {w}x{h}: outer left margin opaque at (0,{y})"
                    );
                }
            }
            let mut all_text = String::new();
            for y in 0..ph {
                for x in 0..w {
                    all_text.push_str(buf[(x, y)].symbol());
                }
                all_text.push('\n');
            }
            assert!(all_text.contains("Provider"), "size {w}x{h}: list missing");
            assert!(
                !all_text.contains("Motion"),
                "size {w}x{h}: motion mode should not be a settings row"
            );
            assert!(
                !all_text.contains("Back"),
                "size {w}x{h}: redundant Back row"
            );
            assert!(
                !all_text.contains("Done"),
                "size {w}x{h}: redundant Done row"
            );
            if let Some(r) = right
                && matches!(
                    tier,
                    MascotTier::Mini | MascotTier::Compact | MascotTier::Full
                )
            {
                let mut ink = false;
                for y in 0..ph {
                    for x in r.x..(r.x + r.width).min(w) {
                        if matches!(buf[(x, y)].symbol(), "▀" | "▄" | "█") {
                            ink = true;
                        }
                    }
                }
                assert!(ink, "size {w}x{h}: live Vex ink missing beside settings");
            }
        }
    }

    #[test]
    fn edit_enter_and_esc_return_to_list_and_persist_correctly() {
        let mut st = SettingsState::new_ephemeral(Config::default());
        st.list_selected = 2; // API Key
        st.handle_key(key(KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(st.mode, SettingsMode::EditText { .. }));
        st.handle_key(key(KeyCode::Char('a'), KeyModifiers::NONE));
        st.handle_key(key(KeyCode::Esc, KeyModifiers::NONE));
        assert!(matches!(st.mode, SettingsMode::List));
        assert_eq!(st.config.active_api_key_stored(), None);
        st.handle_key(key(KeyCode::Enter, KeyModifiers::NONE));
        st.handle_key(key(KeyCode::Char('k'), KeyModifiers::NONE));
        st.handle_key(key(KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(st.mode, SettingsMode::List));
        assert_eq!(st.config.active_api_key_stored(), Some("k"));
    }

    #[test]
    fn ctrl_c_in_theme_picker_reverts_preview() {
        let cfg = Config {
            theme: "aurora".to_string(),
            ..Default::default()
        };
        let mut st = SettingsState::new_ephemeral(cfg);
        st.list_selected = 5;
        st.handle_key(key(KeyCode::Enter, KeyModifiers::NONE));
        st.handle_key(key(KeyCode::Down, KeyModifiers::NONE));
        assert_ne!(st.config.theme, "aurora");
        assert!(st.handle_key(key(KeyCode::Char('c'), KeyModifiers::CONTROL)));
        assert_eq!(st.config.theme, "aurora");
    }
}
