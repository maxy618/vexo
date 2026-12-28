use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use vexo_protocol::ToolBadge;

use crate::theme::Theme;

pub const SLEEPY_AFTER_TICKS: u64 = 180;
const WAKE_PERK_TICKS: u64 = 12;
const TODO_FLASH_TICKS: u64 = 16;
const TYPING_HOLD_TICKS: u64 = 10;

const FULL_STAGE_WIDTH: u16 = 18;
const COMPACT_STAGE_WIDTH: u16 = 11;
const GUTTER_FULL: u16 = 2;
const GUTTER_COMPACT: u16 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MascotTier {
    Full,
    Compact,
    Hidden,
}

pub fn tier_for_width(width: u16) -> MascotTier {
    if width >= 64 {
        MascotTier::Full
    } else if width >= 50 {
        MascotTier::Compact
    } else {
        MascotTier::Hidden
    }
}

pub fn stage_layout(area: Rect) -> (Rect, Option<Rect>, MascotTier) {
    let tier = tier_for_width(area.width);
    let stage_w = match tier {
        MascotTier::Full => FULL_STAGE_WIDTH,
        MascotTier::Compact => COMPACT_STAGE_WIDTH,
        MascotTier::Hidden => 0,
    };
    let gutter = match tier {
        MascotTier::Full => GUTTER_FULL,
        MascotTier::Compact => GUTTER_COMPACT,
        MascotTier::Hidden => 0,
    };
    if tier == MascotTier::Hidden || area.width <= stage_w + gutter + 12 {
        return (area, None, MascotTier::Hidden);
    }
    let left_w = area.width.saturating_sub(stage_w + gutter);
    let left = Rect::new(area.x, area.y, left_w, area.height);
    let right = Rect::new(area.x + left_w + gutter, area.y, stage_w, area.height);
    (left, Some(right), tier)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MascotMood {
    Idle,
    Typing {
        cursor_ratio_bucket: u8,
        pulse: bool,
    },
    WakePerk,
    Sleepy,
    Thinking,
    WebSearch,
    SysSearch,
    RunningBash,
    EditingFile,
    TodoPlan,
    Confirm,
    Updating,
    Celebrate,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MascotState {
    pub mood: MascotMood,
    pub tick: u64,
    pub last_input_tick: Option<u64>,
    pub wake_until_tick: u64,
    pub todo_flash_until_tick: u64,
}

impl Default for MascotState {
    fn default() -> Self {
        Self::new()
    }
}

impl MascotState {
    pub const fn new() -> Self {
        Self {
            mood: MascotMood::Idle,
            tick: 0,
            last_input_tick: None,
            wake_until_tick: 0,
            todo_flash_until_tick: 0,
        }
    }

    pub fn on_tick(&mut self) {
        self.tick = self.tick.wrapping_add(1);
    }

    pub fn on_keystroke(&mut self, cursor_ratio: f32) {
        let was_sleepy = self.compute_input_mood(cursor_ratio) == MascotMood::Sleepy;
        self.last_input_tick = Some(self.tick);
        if was_sleepy {
            self.wake_until_tick = self.tick + WAKE_PERK_TICKS;
            self.mood = MascotMood::WakePerk;
        } else {
            let bucket = cursor_bucket(cursor_ratio);
            self.mood = MascotMood::Typing {
                cursor_ratio_bucket: bucket,
                pulse: true,
            };
        }
    }

    pub fn notify_todo(&mut self) {
        self.todo_flash_until_tick = self.tick + TODO_FLASH_TICKS;
    }

    pub fn compute_input_mood(&self, cursor_ratio: f32) -> MascotMood {
        if self.tick < self.wake_until_tick {
            return MascotMood::WakePerk;
        }
        match self.last_input_tick {
            None => {
                if self.tick >= SLEEPY_AFTER_TICKS {
                    MascotMood::Sleepy
                } else {
                    MascotMood::Idle
                }
            }
            Some(last) => {
                let idle = self.tick.saturating_sub(last);
                if idle >= SLEEPY_AFTER_TICKS {
                    MascotMood::Sleepy
                } else if idle <= TYPING_HOLD_TICKS {
                    MascotMood::Typing {
                        cursor_ratio_bucket: cursor_bucket(cursor_ratio),
                        pulse: self.tick.is_multiple_of(2),
                    }
                } else {
                    MascotMood::Idle
                }
            }
        }
    }

    pub fn compute_working_mood(&self, running_tool: Option<ToolBadge>) -> MascotMood {
        if self.tick < self.todo_flash_until_tick {
            return MascotMood::TodoPlan;
        }
        match running_tool {
            Some(ToolBadge::Web) => MascotMood::WebSearch,
            Some(ToolBadge::Find | ToolBadge::Ctx | ToolBadge::Logs) => MascotMood::SysSearch,
            Some(ToolBadge::Bash) => MascotMood::RunningBash,
            Some(ToolBadge::File) => MascotMood::EditingFile,
            Some(ToolBadge::Todo) => MascotMood::TodoPlan,
            Some(ToolBadge::Finish) => MascotMood::Celebrate,
            None => MascotMood::Thinking,
        }
    }
}

fn cursor_bucket(ratio: f32) -> u8 {
    if ratio < 0.33 {
        0
    } else if ratio < 0.67 {
        1
    } else {
        2
    }
}

pub fn render_mascot(
    stage: Rect,
    buf: &mut Buffer,
    mood: MascotMood,
    tick: u64,
    tier: MascotTier,
    theme: Theme,
) {
    if stage.width == 0 || stage.height == 0 {
        return;
    }
    match tier {
        MascotTier::Hidden => {}
        MascotTier::Compact => render_compact(stage, buf, mood, tick, theme),
        MascotTier::Full => render_full(stage, buf, mood, tick, theme),
    }
}

struct SpriteView<'a> {
    ears: &'a str,
    visor: &'a str,
    chin: &'a str,
    eye_style: Style,
    body_style: Style,
    mood_style: Style,
    caption: &'a str,
}

fn render_full(stage: Rect, buf: &mut Buffer, mood: MascotMood, tick: u64, theme: Theme) {
    if stage.width < 18 || stage.height < 6 {
        render_compact(stage, buf, mood, tick, theme);
        return;
    }

    let parts = full_sprite_parts(mood, tick, theme);

    let bob_y: i16 = match mood {
        MascotMood::Thinking if (tick / 3).is_multiple_of(2) => -1,
        MascotMood::TodoPlan | MascotMood::Celebrate | MascotMood::WakePerk
            if (tick / 2).is_multiple_of(2) =>
        {
            -1
        }
        _ => 0,
    };

    // Resting position sits at row 1 so bob_y = -1 stays inside row 0.
    let base_y = stage.y as i16 + 1 + bob_y;
    let sprite_x = stage.x + (stage.width.saturating_sub(9) / 2);

    if base_y >= stage.y as i16 {
        buf.set_stringn(sprite_x, base_y as u16, parts.ears, 9, parts.body_style);
    }
    if base_y + 1 >= stage.y as i16 && base_y + 1 < (stage.y + stage.height) as i16 {
        paint_visor(
            buf,
            sprite_x,
            (base_y + 1) as u16,
            parts.visor,
            parts.body_style,
            parts.eye_style,
        );
    }
    if base_y + 2 >= stage.y as i16 && base_y + 2 < (stage.y + stage.height) as i16 {
        paint_chin(
            buf,
            sprite_x,
            (base_y + 2) as u16,
            parts.chin,
            parts.body_style,
            parts.mood_style,
        );
    }

    render_side_auras(stage, buf, mood, tick, base_y, parts.mood_style);

    // Row stage.y + 4 is always kept strictly blank as a calm breathing gap.
    let caption_y = stage.y + 5;
    if caption_y < stage.y + stage.height {
        let cap_w = parts.caption.len() as u16;
        let cap_x = stage.x + stage.width.saturating_sub(cap_w) / 2;
        buf.set_stringn(
            cap_x,
            caption_y,
            parts.caption,
            cap_w as usize,
            parts.mood_style,
        );
    }
}

fn paint_visor(buf: &mut Buffer, x: u16, y: u16, text: &str, frame: Style, eyes: Style) {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() < 2 {
        buf.set_stringn(x, y, text, 9, frame);
        return;
    }
    let inner: String = chars[1..chars.len() - 1].iter().collect();
    buf.set_stringn(x, y, "█", 1, frame);
    buf.set_stringn(x + 1, y, &inner, chars.len() - 2, eyes);
    buf.set_stringn(x + chars.len() as u16 - 1, y, "█", 1, frame);
}

fn paint_chin(buf: &mut Buffer, x: u16, y: u16, text: &str, frame: Style, mouth: Style) {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() < 4 {
        buf.set_stringn(x, y, text, 9, frame);
        return;
    }
    let inner: String = chars[2..chars.len() - 2].iter().collect();
    buf.set_stringn(x, y, "▀▄", 2, frame);
    buf.set_stringn(x + 2, y, &inner, chars.len() - 4, mouth);
    buf.set_stringn(x + chars.len() as u16 - 2, y, "▄▀", 2, frame);
}

fn render_compact(stage: Rect, buf: &mut Buffer, mood: MascotMood, tick: u64, theme: Theme) {
    if stage.width < 7 || stage.height < 2 {
        return;
    }
    let parts = compact_sprite_parts(mood, tick, theme);
    let core_x = stage.x + stage.width.saturating_sub(7) / 2;
    buf.set_stringn(core_x, stage.y, parts.ears, 7, parts.body_style);
    if stage.height >= 3 {
        paint_visor(
            buf,
            core_x,
            stage.y + 1,
            parts.visor,
            parts.body_style,
            parts.eye_style,
        );
        paint_chin(
            buf,
            core_x,
            stage.y + 2,
            parts.chin,
            parts.body_style,
            parts.mood_style,
        );
    }
}

fn bold_color(theme: Theme, color: ratatui::style::Color) -> Style {
    Style::default()
        .fg(color)
        .bg(theme.bg)
        .add_modifier(ratatui::style::Modifier::BOLD)
}

fn full_sprite_parts(mood: MascotMood, tick: u64, theme: Theme) -> SpriteView<'static> {
    let body = theme.mascot_body_style();
    let accent = theme.accent_style();
    let success = theme.success_style();
    let warning = theme.warning_style();
    let error = theme.error_style();
    let web = bold_color(theme, theme.web_badge);
    let file = bold_color(theme, theme.file_badge);
    let find = bold_color(theme, theme.find_badge);

    match mood {
        MascotMood::Idle => {
            let blink_phase = tick % 42;
            let double_blink = (tick % 168) >= 42 && (tick % 168) <= 44;
            let visor = if blink_phase <= 1 || double_blink {
                "█ ─   ─ █"
            } else if (tick % 60) >= 14 && (tick % 60) <= 21 {
                "█ ●  ●  █"
            } else if (tick % 60) >= 36 && (tick % 60) <= 43 {
                "█  ●  ● █"
            } else {
                "█ ●   ● █"
            };
            let ears = match tick % 52 {
                12 | 13 => "▄▁▄▄▄▄▄▀▄",
                38 | 39 => "▄▀▄▄▄▄▄▁▄",
                _ => "▄▀▄▄▄▄▄▀▄",
            };
            SpriteView {
                ears,
                visor,
                chin: "▀▄  ─  ▄▀",
                eye_style: accent,
                body_style: body,
                mood_style: theme.muted_style(),
                caption: "ready",
            }
        }
        MascotMood::Typing {
            cursor_ratio_bucket,
            pulse,
        } => {
            let visor = match cursor_ratio_bucket {
                0 => "█●    ● █",
                1 => "█ ●   ● █",
                _ => "█  ●   ●█",
            };
            let ears = if pulse {
                "▄▀▄▄▄▄▄▀▄"
            } else {
                "▄█▄▄▄▄▄█▄"
            };
            SpriteView {
                ears,
                visor,
                chin: "▀▄  o  ▄▀",
                eye_style: accent,
                body_style: body,
                mood_style: accent,
                caption: "typing",
            }
        }
        MascotMood::WakePerk => {
            let chin = if (tick / 2).is_multiple_of(2) {
                "▀▄  o  ▄▀"
            } else {
                "▀▄  ─  ▄▀"
            };
            SpriteView {
                ears: "▛▀▄▄▄▄▄▀▜",
                visor: "█ ◉   ◉ █",
                chin,
                eye_style: accent,
                body_style: body,
                mood_style: accent,
                caption: "awake",
            }
        }
        MascotMood::Sleepy => {
            let chin = if (tick / 10).is_multiple_of(2) {
                "▀▄  ·  ▄▀"
            } else {
                "▀▄  o  ▄▀"
            };
            SpriteView {
                ears: "▁▄▄▄▄▄▄▄▁",
                visor: "█ ─   ─ █",
                chin,
                eye_style: theme.mascot_dim_style(),
                body_style: theme.mascot_dim_style(),
                mood_style: theme.muted_style(),
                caption: "dozing",
            }
        }
        MascotMood::Thinking => {
            let phase = (tick / 4) % 4;
            let (ears, visor) = match phase {
                0 => ("▄▀▄▄▄▄▄▀▄", "█ ▘   ▘ █"),
                1 => ("▄▀▄▄▄▄▄▀▄", "█ ●   ● █"),
                2 => ("▄▀▄▄▄▄▄▀▄", "█ ▝   ▝ █"),
                _ => ("▄▀▄▄▄▄▄▀▄", "█  ◉ ◉  █"),
            };
            SpriteView {
                ears,
                visor,
                chin: "▀▄  ~  ▄▀",
                eye_style: accent,
                body_style: body,
                mood_style: accent,
                caption: "thinking",
            }
        }
        MascotMood::WebSearch => {
            let sweep = (tick / 3).is_multiple_of(2);
            let visor = if sweep {
                "█ ◎   ◎ █"
            } else {
                "█  ◎ ◎  █"
            };
            SpriteView {
                ears: "▄▀▄▄▄▄▄▀▄",
                visor,
                chin: "▀▄  o  ▄▀",
                eye_style: web,
                body_style: body,
                mood_style: web,
                caption: "radar",
            }
        }
        MascotMood::SysSearch => {
            let phase = (tick / 3) % 3;
            let visor = match phase {
                0 => "█ ◂ ──◂ █",
                1 => "█ ▸─ ─◂ █",
                _ => "█ ▸── ▸ █",
            };
            SpriteView {
                ears: "▄▀▄▄▄▄▄▀▄",
                visor,
                chin: "▀▄  ·  ▄▀",
                eye_style: find,
                body_style: body,
                mood_style: find,
                caption: "scanning",
            }
        }
        MascotMood::RunningBash => {
            let visor = if tick.is_multiple_of(10) {
                "█ ▪   ▪ █"
            } else {
                "█ ■   ■ █"
            };
            SpriteView {
                ears: "▄▀▄▄▄▄▄▀▄",
                visor,
                chin: "▀▄ ━━━ ▄▀",
                eye_style: warning,
                body_style: body,
                mood_style: warning,
                caption: "running",
            }
        }
        MascotMood::EditingFile => {
            let wink = (tick / 3).is_multiple_of(2);
            let visor = if wink {
                "█ ●   ─ █"
            } else {
                "█ ─   ● █"
            };
            SpriteView {
                ears: "▄▀▄▄▄▄▄▀▄",
                visor,
                chin: "▀▄  ·  ▄▀",
                eye_style: file,
                body_style: body,
                mood_style: file,
                caption: "editing",
            }
        }
        MascotMood::TodoPlan => {
            let visor = if (tick / 2).is_multiple_of(2) {
                "█ ▴   ▴ █"
            } else {
                "█ ◉   ◉ █"
            };
            SpriteView {
                ears: "▛▀▄▄▄▄▄▀▜",
                visor,
                chin: "▀▄ ╰─╯ ▄▀",
                eye_style: success,
                body_style: body,
                mood_style: success,
                caption: "planning",
            }
        }
        MascotMood::Confirm => {
            let chin = if (tick / 3).is_multiple_of(2) {
                "▀▄  o  ▄▀"
            } else {
                "▀▄  ~  ▄▀"
            };
            SpriteView {
                ears: "▛▀▄▄▄▄▄▀▜",
                visor: "█ ◉   ◉ █",
                chin,
                eye_style: warning,
                body_style: body,
                mood_style: warning,
                caption: "confirm",
            }
        }
        MascotMood::Updating => {
            let visor = if (tick / 3).is_multiple_of(2) {
                "█ ▘   ▝ █"
            } else {
                "█ ◉   ◉ █"
            };
            SpriteView {
                ears: "▄▀▄▄▄▄▄▀▄",
                visor,
                chin: "▀▄  ·  ▄▀",
                eye_style: accent,
                body_style: body,
                mood_style: accent,
                caption: "updating",
            }
        }
        MascotMood::Celebrate => {
            let visor = if (tick / 2).is_multiple_of(2) {
                "█ ▴   ▴ █"
            } else {
                "█ ◉   ◉ █"
            };
            SpriteView {
                ears: "▛▀▄▄▄▄▄▀▜",
                visor,
                chin: "▀▄ ╰─╯ ▄▀",
                eye_style: success,
                body_style: body,
                mood_style: success,
                caption: "done!",
            }
        }
        MascotMood::Error => SpriteView {
            ears: "▁▄▄▄▄▄▄▄▁",
            visor: "█ ×   × █",
            chin: "▀▄ ╭─╮ ▄▀",
            eye_style: error,
            body_style: body,
            mood_style: error,
            caption: "oops",
        },
    }
}

fn compact_sprite_parts(mood: MascotMood, tick: u64, theme: Theme) -> SpriteView<'static> {
    let body = theme.mascot_body_style();
    let accent = theme.accent_style();
    let success = theme.success_style();
    let warning = theme.warning_style();
    let error = theme.error_style();
    let web = bold_color(theme, theme.web_badge);
    let file = bold_color(theme, theme.file_badge);
    let find = bold_color(theme, theme.find_badge);

    match mood {
        MascotMood::Idle => {
            let blink = (tick % 42) <= 1 || ((tick % 168) >= 42 && (tick % 168) <= 44);
            let visor = if blink {
                "█ ─ ─ █"
            } else {
                "█ ● ● █"
            };
            SpriteView {
                ears: "▄▀▄▄▄▀▄",
                visor,
                chin: "▀▄ ─ ▄▀",
                eye_style: accent,
                body_style: body,
                mood_style: theme.muted_style(),
                caption: "",
            }
        }
        MascotMood::Typing {
            cursor_ratio_bucket,
            ..
        } => {
            let visor = match cursor_ratio_bucket {
                0 => "█●  ● █",
                1 => "█ ● ● █",
                _ => "█  ● ●█",
            };
            SpriteView {
                ears: "▄▀▄▄▄▀▄",
                visor,
                chin: "▀▄ o ▄▀",
                eye_style: accent,
                body_style: body,
                mood_style: accent,
                caption: "",
            }
        }
        MascotMood::WakePerk => SpriteView {
            ears: "▛▀▄▄▄▀▜",
            visor: "█ ◉ ◉ █",
            chin: "▀▄ o ▄▀",
            eye_style: accent,
            body_style: body,
            mood_style: accent,
            caption: "",
        },
        MascotMood::Sleepy => SpriteView {
            ears: "▁▄▄▄▄▄▁",
            visor: "█ ─ ─ █",
            chin: "▀▄ · ▄▀",
            eye_style: theme.mascot_dim_style(),
            body_style: theme.mascot_dim_style(),
            mood_style: theme.muted_style(),
            caption: "",
        },
        MascotMood::Thinking => {
            let visor = match (tick / 4) % 3 {
                0 => "█ ▘ ▘ █",
                1 => "█ ● ● █",
                _ => "█ ▝ ▝ █",
            };
            SpriteView {
                ears: "▄▀▄▄▄▀▄",
                visor,
                chin: "▀▄ ~ ▄▀",
                eye_style: accent,
                body_style: body,
                mood_style: accent,
                caption: "",
            }
        }
        MascotMood::WebSearch => SpriteView {
            ears: "▄▀▄▄▄▀▄",
            visor: "█ ◎ ◎ █",
            chin: "▀▄ o ▄▀",
            eye_style: web,
            body_style: body,
            mood_style: web,
            caption: "",
        },
        MascotMood::SysSearch => {
            let visor = if (tick / 3).is_multiple_of(2) {
                "█ ◂ ◂ █"
            } else {
                "█ ▸ ▸ █"
            };
            SpriteView {
                ears: "▄▀▄▄▄▀▄",
                visor,
                chin: "▀▄ · ▄▀",
                eye_style: find,
                body_style: body,
                mood_style: find,
                caption: "",
            }
        }
        MascotMood::RunningBash => SpriteView {
            ears: "▄▀▄▄▄▀▄",
            visor: "█ ■ ■ █",
            chin: "▀▄ ━ ▄▀",
            eye_style: warning,
            body_style: body,
            mood_style: warning,
            caption: "",
        },
        MascotMood::EditingFile => {
            let visor = if (tick / 3).is_multiple_of(2) {
                "█ ● ─ █"
            } else {
                "█ ─ ● █"
            };
            SpriteView {
                ears: "▄▀▄▄▄▀▄",
                visor,
                chin: "▀▄ · ▄▀",
                eye_style: file,
                body_style: body,
                mood_style: file,
                caption: "",
            }
        }
        MascotMood::TodoPlan => SpriteView {
            ears: "▛▀▄▄▄▀▜",
            visor: "█ ▴ ▴ █",
            chin: "▀▄╰─╯▄▀",
            eye_style: success,
            body_style: body,
            mood_style: success,
            caption: "",
        },
        MascotMood::Confirm => SpriteView {
            ears: "▛▀▄▄▄▀▜",
            visor: "█ ◉ ◉ █",
            chin: "▀▄ o ▄▀",
            eye_style: warning,
            body_style: body,
            mood_style: warning,
            caption: "",
        },
        MascotMood::Updating => SpriteView {
            ears: "▄▀▄▄▄▀▄",
            visor: "█ ◉ ◉ █",
            chin: "▀▄ · ▄▀",
            eye_style: accent,
            body_style: body,
            mood_style: accent,
            caption: "",
        },
        MascotMood::Celebrate => SpriteView {
            ears: "▛▀▄▄▄▀▜",
            visor: "█ ▴ ▴ █",
            chin: "▀▄╰─╯▄▀",
            eye_style: success,
            body_style: body,
            mood_style: success,
            caption: "",
        },
        MascotMood::Error => SpriteView {
            ears: "▁▄▄▄▄▄▁",
            visor: "█ × × █",
            chin: "▀▄╭─╮▄▀",
            eye_style: error,
            body_style: body,
            mood_style: error,
            caption: "",
        },
    }
}

fn render_side_auras(
    stage: Rect,
    buf: &mut Buffer,
    mood: MascotMood,
    tick: u64,
    base_y: i16,
    style: Style,
) {
    let left_x = stage.x + 1;
    let right_x = stage.x + (stage.width.saturating_sub(9) / 2) + 10;
    let min_y = stage.y as i16;
    let max_y = (stage.y + 3) as i16;

    let put = |buf: &mut Buffer, x: u16, y: i16, s: &str| {
        let row = y.clamp(min_y, max_y) as u16;
        let w = (stage.x + stage.width).saturating_sub(x) as usize;
        if w > 0 {
            buf.set_stringn(x, row, s, w, style);
        }
    };

    match mood {
        MascotMood::Idle => {
            if (tick % 60) >= 14 && (tick % 60) <= 21 {
                put(buf, left_x, base_y + 1, "·");
            } else if (tick % 60) >= 36 && (tick % 60) <= 43 {
                put(buf, right_x, base_y + 1, "·");
            }
        }
        MascotMood::Typing { pulse, .. } => {
            put(buf, left_x, base_y + 1, if pulse { " >" } else { "  " });
        }
        MascotMood::WakePerk => {
            put(buf, right_x, base_y, "!");
        }
        MascotMood::Sleepy => {
            let z_phase = (tick / 6) % 3;
            match z_phase {
                0 => put(buf, right_x + 1, base_y + 1, "z"),
                1 => put(buf, right_x, base_y, "zZ"),
                _ => put(buf, right_x - 1, base_y - 1, "zZz"),
            }
        }
        MascotMood::Thinking => {
            let phase = (tick / 4) % 4;
            let (lx, ly, ls, rx, ry, rs) = match phase {
                0 => (left_x, base_y, "◇", right_x, base_y + 2, "·"),
                1 => (left_x, base_y + 1, "·", right_x, base_y, "◇"),
                2 => (left_x, base_y + 2, "o", right_x, base_y + 1, "·"),
                _ => (left_x, base_y + 1, "*", right_x, base_y + 2, "o"),
            };
            put(buf, lx, ly, ls);
            put(buf, rx, ry, rs);
        }
        MascotMood::WebSearch => {
            let wave = (tick / 3) % 3;
            let r_arc = match wave {
                0 => ")",
                1 => "))",
                _ => ")))",
            };
            let l_arc = match wave {
                0 => "",
                1 => " (",
                _ => "((",
            };
            if !l_arc.is_empty() {
                put(buf, left_x, base_y + 1, l_arc);
            }
            put(buf, right_x, base_y + 1, r_arc);
        }
        MascotMood::SysSearch => {
            let phase = (tick / 3) % 3;
            let (lx, ls, rx, rs) = match phase {
                0 => (left_x, "◇", right_x + 1, "·"),
                1 => (left_x, "·", right_x, "◇"),
                _ => (left_x + 1, "·", right_x + 1, "◇"),
            };
            put(buf, lx, base_y + 1, ls);
            put(buf, rx, base_y + 1, rs);
        }
        MascotMood::RunningBash => {
            let blink = (tick / 2) % 3;
            let cmd = match blink {
                0 => ">_",
                1 => ">",
                _ => "_",
            };
            put(buf, right_x, base_y + 1, cmd);
        }
        MascotMood::EditingFile => {
            let phase = (tick / 2) % 3;
            let sym = match phase {
                0 => "*",
                1 => "+",
                _ => "·",
            };
            put(buf, left_x, base_y + 1, "·");
            put(buf, right_x + 1, base_y, sym);
        }
        MascotMood::TodoPlan => {
            let flash = (tick / 2).is_multiple_of(2);
            put(buf, right_x, base_y, if flash { "✓" } else { "·" });
        }
        MascotMood::Confirm => {
            let pulse = (tick / 2).is_multiple_of(2);
            put(buf, right_x, base_y + 1, if pulse { "!" } else { " " });
        }
        MascotMood::Updating => {
            let drop_y = base_y - 1 + ((tick / 2) % 4) as i16;
            put(buf, right_x, drop_y, "↓");
        }
        MascotMood::Celebrate => {
            let phase = (tick / 2) % 4;
            let ls = if phase.is_multiple_of(2) { "*" } else { "·" };
            let rs = match phase {
                0 => "+",
                2 => "*",
                _ => "·",
            };
            put(buf, left_x, base_y, ls);
            put(buf, right_x, base_y, rs);
        }
        MascotMood::Error => {
            put(buf, right_x, base_y + 1, "×");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    const ALL_MOODS: &[MascotMood] = &[
        MascotMood::Idle,
        MascotMood::Typing {
            cursor_ratio_bucket: 1,
            pulse: true,
        },
        MascotMood::WakePerk,
        MascotMood::Sleepy,
        MascotMood::Thinking,
        MascotMood::WebSearch,
        MascotMood::SysSearch,
        MascotMood::RunningBash,
        MascotMood::EditingFile,
        MascotMood::TodoPlan,
        MascotMood::Confirm,
        MascotMood::Updating,
        MascotMood::Celebrate,
        MascotMood::Error,
    ];

    #[test]
    fn tier_selection_is_strictly_monotonic_by_width() {
        assert_eq!(tier_for_width(34), MascotTier::Hidden);
        assert_eq!(tier_for_width(48), MascotTier::Hidden);
        assert_eq!(tier_for_width(49), MascotTier::Hidden);
        assert_eq!(tier_for_width(50), MascotTier::Compact);
        assert_eq!(tier_for_width(56), MascotTier::Compact);
        assert_eq!(tier_for_width(63), MascotTier::Compact);
        assert_eq!(tier_for_width(64), MascotTier::Full);
        assert_eq!(tier_for_width(74), MascotTier::Full);
        assert_eq!(tier_for_width(80), MascotTier::Full);
        assert_eq!(tier_for_width(100), MascotTier::Full);
        assert_eq!(tier_for_width(160), MascotTier::Full);
    }

    #[test]
    fn mascot_state_cycles_idle_to_sleepy_to_wake_perk_to_typing() {
        let mut state = MascotState::new();
        assert_eq!(state.compute_input_mood(0.5), MascotMood::Idle);

        for _ in 0..SLEEPY_AFTER_TICKS {
            state.on_tick();
        }
        assert_eq!(state.compute_input_mood(0.5), MascotMood::Sleepy);

        state.on_keystroke(0.1);
        assert_eq!(state.compute_input_mood(0.1), MascotMood::WakePerk);

        for _ in 0..WAKE_PERK_TICKS {
            state.on_tick();
        }
        state.on_keystroke(0.9);
        assert_eq!(
            state.compute_input_mood(0.9),
            MascotMood::Typing {
                cursor_ratio_bucket: 2,
                pulse: state.tick.is_multiple_of(2),
            }
        );

        for _ in 0..(TYPING_HOLD_TICKS + 1) {
            state.on_tick();
        }
        assert_eq!(state.compute_input_mood(0.9), MascotMood::Idle);
    }

    #[test]
    fn mascot_mood_overrides_tool_states_in_working_phase() {
        let mut state = MascotState::new();
        assert_eq!(
            state.compute_working_mood(Some(ToolBadge::Web)),
            MascotMood::WebSearch
        );
        assert_eq!(
            state.compute_working_mood(Some(ToolBadge::Bash)),
            MascotMood::RunningBash
        );
        assert_eq!(
            state.compute_working_mood(Some(ToolBadge::File)),
            MascotMood::EditingFile
        );
        assert_eq!(state.compute_working_mood(None), MascotMood::Thinking);

        state.notify_todo();
        assert_eq!(
            state.compute_working_mood(Some(ToolBadge::Bash)),
            MascotMood::TodoPlan
        );
    }

    #[test]
    fn full_mascot_keeps_breathing_row_blank_and_stays_in_bounds() {
        let theme = Theme::dark();
        let stage = Rect::new(40, 0, 18, 7);
        for &mood in ALL_MOODS {
            for tick in 0..40u64 {
                let mut term = Terminal::new(TestBackend::new(60, 8)).unwrap();
                term.draw(|f| {
                    render_mascot(stage, f.buffer_mut(), mood, tick, MascotTier::Full, theme);
                })
                .unwrap();
                let buf = term.backend().buffer();
                for x in stage.x..stage.x + stage.width {
                    assert_eq!(
                        buf[(x, stage.y + 4)].symbol(),
                        " ",
                        "mood={mood:?} tick={tick} polluted breathing row at x={x}"
                    );
                }
                let mut row5 = String::new();
                for x in stage.x..stage.x + stage.width {
                    row5.push_str(buf[(x, stage.y + 5)].symbol());
                }
                assert!(
                    !row5.trim().is_empty(),
                    "mood={mood:?} missing caption on row 5"
                );
            }
        }
    }

    #[test]
    fn compact_mascot_renders_within_bounds_for_all_moods() {
        let theme = Theme::dark();
        let stage = Rect::new(10, 0, 11, 5);
        for &mood in ALL_MOODS {
            let mut term = Terminal::new(TestBackend::new(30, 6)).unwrap();
            term.draw(|f| {
                render_mascot(stage, f.buffer_mut(), mood, 7, MascotTier::Compact, theme);
            })
            .unwrap();
            let buf = term.backend().buffer();
            let mut any_ink = false;
            for y in 0..3 {
                for x in stage.x..stage.x + stage.width {
                    if buf[(x, y)].symbol() != " " {
                        any_ink = true;
                    }
                }
            }
            assert!(any_ink, "compact mascot empty for mood={mood:?}");
        }
    }
}
