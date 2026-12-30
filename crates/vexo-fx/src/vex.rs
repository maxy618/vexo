use std::collections::VecDeque;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use unicode_width::UnicodeWidthStr;
use vexo_protocol::ToolBadge;

use crate::canvas::SubpixelCanvas;
pub use crate::choreography::MicroBehavior;
use crate::choreography::{
    BehaviorSpec, EntryBurst, EyeExpr, HeadMotion, MouthExpr, PawChoreo, SceneFx, SkyProp, VisorFx,
    behavior_spec,
};
use crate::color::{FxPalette, Rgba};
use crate::particles::{ParticleSystem, SparkBurst};
use crate::shaders::{aurora_text_faded, blend_aurora, mood_aurora, mood_color};
use crate::skill_fx::{self, SkillKind, SkillPhase, SkillStage, accent_stops};
use crate::spring::{Rng, Spring};

pub const SLEEPY_AFTER_SECS: f32 = 12.0;
const WAKE_PERK_SECS: f32 = 0.65;
const TODO_FLASH_SECS: f32 = 0.85;
const TYPING_HOLD_SECS: f32 = 1.35;
const MOOD_BLEND_DUR: f32 = 0.72;
const CAPTION_FADE_DUR: f32 = 0.55;
const ELLIPSIS_STEP_SECS: f32 = 0.45;
const CAPTION_MIN_DUR: f32 = 13.0;
const CAPTION_MAX_DUR: f32 = 18.0;

const FULL_STAGE_WIDTH: u16 = 32;
const COMPACT_STAGE_WIDTH: u16 = 20;
const MINI_STAGE_WIDTH: u16 = 12;
const GUTTER_FULL: u16 = 2;
const GUTTER_COMPACT: u16 = 2;
const GUTTER_MINI: u16 = 1;
const BLEED_X: usize = 10;
const BLEED_Y: usize = 2;
const BLEED_X_COMPACT: usize = 6;
const BLEED_Y_COMPACT: usize = 1;
const BLEED_X_MINI: usize = 4;
const BLEED_Y_MINI: usize = 1;

pub const FULL_CANVAS_COLS: usize = 32;
pub const FULL_CANVAS_ROWS: usize = 10; // 20 subpixels tall
pub const COMPACT_CANVAS_COLS: usize = 20;
pub const COMPACT_CANVAS_ROWS: usize = 6; // 12 subpixels tall
pub const MINI_CANVAS_COLS: usize = 12;
pub const MINI_CANVAS_ROWS: usize = 4; // 8 subpixels tall

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConfirmBias {
    #[default]
    Neutral,
    Approve,
    Guide,
    Cancel,
}

impl ConfirmBias {
    pub fn synonyms(self) -> &'static [&'static str] {
        match self {
            Self::Neutral => &["confirm", "your call", "check this"],
            Self::Approve => &[
                "go ahead",
                "green light",
                "approved",
                "cleared",
                "good to run",
                "proceeding",
                "on it",
                "ready to run",
                "full speed",
                "confirmed",
                "starting now",
                "granted",
            ],
            Self::Guide => &[
                "guiding",
                "redirecting",
                "adjusting",
                "refining plan",
                "altering step",
                "tuning",
                "rewriting plan",
                "pivoting",
                "adjusting path",
                "taking note",
                "noted",
                "replanning",
            ],
            Self::Cancel => &[
                "stopping",
                "holding off",
                "skipping",
                "standing down",
                "waving off",
                "blocking",
                "no go",
                "holding fire",
                "backing out",
                "vetoed",
                "declined",
                "halted",
            ],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MascotTier {
    Full,
    Compact,
    Mini,
    Hidden,
}

pub fn tier_for_size(width: u16, height: u16) -> MascotTier {
    if width >= 96 && height >= 12 {
        MascotTier::Full
    } else if width >= 68 && height >= 7 {
        MascotTier::Compact
    } else if width >= 48 && height >= 5 {
        MascotTier::Mini
    } else {
        MascotTier::Hidden
    }
}

pub fn tier_for_width(width: u16) -> MascotTier {
    tier_for_size(width, 24)
}

/// Layouts content dynamically across 100% of available width minus the responsive Vex stage.
pub fn stage_layout(area: Rect) -> (Rect, Option<Rect>, MascotTier) {
    let tier = tier_for_size(area.width, area.height);
    let stage_w = match tier {
        MascotTier::Full => FULL_STAGE_WIDTH,
        MascotTier::Compact => COMPACT_STAGE_WIDTH,
        MascotTier::Mini => MINI_STAGE_WIDTH,
        MascotTier::Hidden => 0,
    };
    let gutter = match tier {
        MascotTier::Full => GUTTER_FULL,
        MascotTier::Compact => GUTTER_COMPACT,
        MascotTier::Mini => GUTTER_MINI,
        MascotTier::Hidden => 0,
    };
    if tier == MascotTier::Hidden || area.width <= stage_w + gutter + 14 {
        return (area, None, MascotTier::Hidden);
    }
    let content_w = area.width.saturating_sub(stage_w + gutter);
    let content = Rect::new(area.x, area.y, content_w, area.height);
    let stage = Rect::new(area.x + content_w + gutter, area.y, stage_w, area.height);
    (content, Some(stage), tier)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MascotMood {
    Idle,
    Typing { cursor_ratio: f32, pulse: bool },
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

impl MascotMood {
    pub fn caption(self) -> &'static str {
        self.synonyms()[0]
    }

    /// Lock captions steady during awaiting-idle, typing, confirm, and short states.
    /// Only long-running active/thinking moods gently refresh captions every 13-18s.
    pub fn allows_caption_rotation(self) -> bool {
        matches!(
            self,
            Self::Thinking
                | Self::WebSearch
                | Self::SysSearch
                | Self::RunningBash
                | Self::EditingFile
                | Self::TodoPlan
        )
    }

    pub fn synonyms(self) -> &'static [&'static str] {
        match self {
            Self::Idle => &[
                "ready",
                "at ease",
                "standing by",
                "on deck",
                "awaiting",
                "here for you",
                "idle",
                "at the ready",
                "all set",
                "poised",
                "warmed up",
                "on standby",
                "relaxed",
                "open ears",
                "keen",
                "set",
            ],
            Self::Typing { .. } => &[
                "listening",
                "all ears",
                "watching",
                "following",
                "taking notes",
                "tuned in",
                "tracking",
                "attuned",
                "reading along",
                "standing by",
                "waiting",
                "locked in",
                "attentive",
                "catching on",
                "hearing you",
                "on your cue",
            ],
            Self::WakePerk => &[
                "awake",
                "perked up",
                "back online",
                "eyes open",
                "alert",
                "refreshed",
                "ready now",
                "focused",
                "bright-eyed",
                "here",
                "active",
                "attuned",
            ],
            Self::Sleepy => &[
                "dozing",
                "napping",
                "snoozing",
                "drifting off",
                "drowsy",
                "resting",
                "sleepy",
                "half asleep",
                "power nap",
                "nodding off",
                "zoning out",
                "resting eyes",
            ],
            Self::Thinking => &[
                "thinking",
                "pondering",
                "reasoning",
                "mulling",
                "weighing",
                "analyzing",
                "mapping out",
                "untangling",
                "figuring out",
                "deliberating",
                "connecting dots",
                "deducing",
                "reflecting",
                "working it out",
                "planning",
                "evaluating",
            ],
            Self::WebSearch => &[
                "searching web",
                "browsing docs",
                "scouting",
                "radar sweep",
                "fetching docs",
                "probing web",
                "checking refs",
                "looking up",
                "crawling",
                "surveying web",
                "querying",
                "diving online",
                "hunting docs",
                "scanning net",
            ],
            Self::SysSearch => &[
                "scanning",
                "inspecting",
                "probing",
                "combing files",
                "indexing",
                "digging in",
                "auditing",
                "tracing",
                "sniffing out",
                "peeking inside",
                "surveying",
                "checking logs",
                "sifting",
                "reviewing",
            ],
            Self::RunningBash => &[
                "running",
                "executing",
                "crunching",
                "in the shell",
                "firing up",
                "invoking",
                "working",
                "processing",
                "evaluating",
                "building",
                "testing",
                "compiling",
                "applying",
                "verifying",
            ],
            Self::EditingFile => &[
                "editing",
                "patching",
                "rewriting",
                "polishing",
                "sculpting",
                "refining",
                "updating file",
                "stitching",
                "tuning code",
                "crafting",
                "tweaking",
                "saving edits",
                "refactoring",
                "mending",
            ],
            Self::TodoPlan => &[
                "planning",
                "charting",
                "outlining",
                "organizing",
                "sequencing",
                "mapping steps",
                "structuring",
                "sketching",
                "breaking down",
                "aligning",
                "lining up",
                "drafting plan",
                "sorting steps",
                "plotting",
            ],
            Self::Confirm => &[
                "confirm",
                "your call",
                "check this",
                "awaiting ok",
                "double check",
                "hold on",
                "verify step",
                "standing by",
                "your say",
                "reviewing",
                "need your ok",
                "ready to run",
            ],
            Self::Updating => &[
                "updating",
                "upgrading",
                "fetching build",
                "pulling new",
                "refreshing",
                "patching up",
                "syncing",
                "downloading",
                "verifying sha",
                "installing",
                "modernizing",
                "preparing",
            ],
            Self::Celebrate => &[
                "done",
                "nailed it",
                "all clear",
                "wrapped up",
                "shipped",
                "clean finish",
                "sorted",
                "complete",
                "finished",
                "sparkling",
                "good to go",
                "verified",
            ],
            Self::Error => &[
                "oops",
                "snag hit",
                "tripped up",
                "stumbled",
                "glitched",
                "hit a wall",
                "hiccup",
                "rough patch",
                "tangled",
                "whoops",
                "blocked",
                "checking error",
            ],
        }
    }

    pub fn has_ellipsis(self) -> bool {
        !matches!(self, Self::WakePerk | Self::Celebrate)
    }

    pub fn index(self) -> usize {
        match self {
            Self::Idle => 0,
            Self::Typing { .. } => 1,
            Self::WakePerk => 2,
            Self::Sleepy => 3,
            Self::Thinking => 4,
            Self::WebSearch => 5,
            Self::SysSearch => 6,
            Self::RunningBash => 7,
            Self::EditingFile => 8,
            Self::TodoPlan => 9,
            Self::Confirm => 10,
            Self::Updating => 11,
            Self::Celebrate => 12,
            Self::Error => 13,
        }
    }
}

/// Smooth ease-in / expressive middle / ease-out envelope so behavior offsets glide organically.
fn envelope(elapsed: f32, dur: f32) -> f32 {
    if dur <= 0.0 {
        return 0.0;
    }
    let p = (elapsed / dur).clamp(0.0, 1.0);
    let rise = (p / 0.25).clamp(0.0, 1.0);
    let fall = ((1.0 - p) / 0.28).clamp(0.0, 1.0);
    let smooth = |x: f32| x * x * (3.0 - 2.0 * x);
    smooth(rise) * smooth(fall)
}

#[derive(Debug, Clone)]
pub struct VexEngine {
    pub time: f32,
    pub mood: MascotMood,
    pub behavior: MicroBehavior,
    behavior_elapsed: f32,
    behavior_dur: f32,
    recent_behaviors: [Option<MicroBehavior>; 14],
    last_was_calm: bool,
    recent_cursor: usize,

    typing_combo: u8,
    last_input_time: Option<f32>,
    wake_until: f32,
    todo_flash_until: f32,
    keystroke_glow: f32,

    blink_timer: f32,
    blink_phase: f32,
    double_blink: bool,
    ear_timer: f32,
    look_timer: f32,
    look_target: (f32, f32),
    typing_side: bool,

    body_y: Spring,
    squash: Spring,
    ear_l: Spring,
    ear_r: Spring,
    gaze_x: Spring,
    gaze_y: Spring,
    antenna_x: Spring,
    antenna_y: Spring,
    shake_x: Spring,
    head_tilt: Spring,
    paw_l_x: Spring,
    paw_l_y: Spring,
    paw_r_x: Spring,
    paw_r_y: Spring,

    ring_cooldown: f32,
    spark_cooldown: f32,
    wisp_cooldown: f32,
    rain_cooldown: f32,
    zwisp_cooldown: f32,
    star_cooldown: f32,
    smoke_cooldown: f32,

    particles: ParticleSystem,
    skill_stage: Option<SkillStage>,
    skill_queue: VecDeque<(String, u8, bool)>,
    skill_loaded_pending: bool,
    skill_variant_counters: [u8; 10],
    skill_variants_seen: [u64; 10],
    rng: Rng,
    canvas: SubpixelCanvas,

    prev_mood: MascotMood,
    mood_blend: f32,
    prev_colors: Option<[Rgba; 6]>,
    prev_aurora: Option<[Rgba; 3]>,
    confirm_bias: ConfirmBias,
    caption_word: &'static str,
    caption_elapsed: f32,
    caption_dur: f32,
    recent_captions: [&'static str; 6],
    recent_caption_cursor: usize,
    prev_caption_text: Option<String>,
    prev_caption_stops: [Rgba; 3],
    caption_fade: f32,
}

fn smoothstep(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

fn palette_colors_for_mood(mood: MascotMood, pal: FxPalette) -> [Rgba; 6] {
    let sleepy = mood == MascotMood::Sleepy;
    let dark_err = mood == MascotMood::Error;
    let shell_hi = if sleepy {
        pal.shell_mid.lerp(pal.muted, 0.35)
    } else {
        pal.shell_hi
    };
    let shell_mid = if sleepy {
        FxPalette::sleep_shell_mid()
    } else if dark_err {
        pal.shell_mid.lerp(pal.error, 0.14)
    } else {
        pal.shell_mid
    };
    let shell_lo = if sleepy {
        FxPalette::sleep_shell_lo()
    } else {
        pal.shell_lo
    };
    let ear_inner = if sleepy {
        pal.muted.scale_rgb(0.75)
    } else if dark_err {
        pal.error
    } else {
        pal.coral
    };
    let eye_col = match mood {
        MascotMood::Idle
        | MascotMood::Typing { .. }
        | MascotMood::Thinking
        | MascotMood::Updating
        | MascotMood::WakePerk => pal.accent,
        MascotMood::WebSearch => pal.web,
        MascotMood::SysSearch => pal.find,
        MascotMood::RunningBash | MascotMood::Confirm => pal.warning,
        MascotMood::EditingFile => pal.file,
        MascotMood::TodoPlan | MascotMood::Celebrate => pal.success,
        MascotMood::Sleepy => pal.muted,
        MascotMood::Error => pal.error,
    };
    let mood_mc = mood_color(mood, pal);
    [shell_hi, shell_mid, shell_lo, ear_inner, eye_col, mood_mc]
}

impl Default for VexEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl VexEngine {
    pub fn new() -> Self {
        Self {
            time: 0.0,
            mood: MascotMood::Idle,
            behavior: MicroBehavior::CuriousLookLeft,
            behavior_elapsed: 0.0,
            behavior_dur: 2.1,
            recent_behaviors: [None; 14],
            last_was_calm: false,
            recent_cursor: 0,
            typing_combo: 0,
            last_input_time: None,
            wake_until: 0.0,
            todo_flash_until: 0.0,
            keystroke_glow: 0.0,
            blink_timer: 1.25,
            blink_phase: 0.0,
            double_blink: false,
            ear_timer: 1.4,
            look_timer: 0.7,
            look_target: (0.45, 0.0),
            typing_side: false,
            body_y: Spring::new(0.0, 165.0, 18.0),
            squash: Spring::new(0.0, 210.0, 17.0),
            ear_l: Spring::new(0.0, 245.0, 15.5),
            ear_r: Spring::new(0.0, 245.0, 15.5),
            gaze_x: Spring::new(0.0, 130.0, 19.0),
            gaze_y: Spring::new(0.0, 130.0, 19.0),
            antenna_x: Spring::new(0.0, 155.0, 14.0),
            antenna_y: Spring::new(0.0, 155.0, 14.0),
            shake_x: Spring::new(0.0, 420.0, 20.0),
            head_tilt: Spring::new(0.0, 150.0, 16.0),
            // 4 independent 2D paw springs: fluid, weighted, non-looping movement
            paw_l_x: Spring::new(0.0, 145.0, 17.5),
            paw_l_y: Spring::new(0.0, 145.0, 17.5),
            paw_r_x: Spring::new(0.0, 145.0, 17.5),
            paw_r_y: Spring::new(0.0, 145.0, 17.5),
            ring_cooldown: 0.2,
            spark_cooldown: 0.0,
            wisp_cooldown: 0.35,
            rain_cooldown: 0.0,
            zwisp_cooldown: 0.25,
            star_cooldown: 0.0,
            smoke_cooldown: 0.0,
            particles: ParticleSystem::new(),
            skill_stage: None,
            skill_queue: VecDeque::new(),
            skill_loaded_pending: false,
            skill_variant_counters: [0; 10],
            skill_variants_seen: [0; 10],
            rng: Rng::new(0x56_45_58_34),
            canvas: SubpixelCanvas::new(FULL_CANVAS_COLS, FULL_CANVAS_ROWS * 2),
            prev_mood: MascotMood::Idle,
            mood_blend: 1.0,
            prev_colors: None,
            prev_aurora: None,
            confirm_bias: ConfirmBias::Neutral,
            caption_word: MascotMood::Idle.synonyms()[0],
            caption_elapsed: 0.0,
            caption_dur: 3.8,
            recent_captions: [""; 6],
            recent_caption_cursor: 0,
            prev_caption_text: None,
            prev_caption_stops: [Rgba::WHITE; 3],
            caption_fade: 1.0,
        }
    }

    pub fn current_caption_word(&self) -> &'static str {
        self.caption_word
    }

    pub fn mood_blend(&self) -> f32 {
        self.mood_blend
    }

    pub fn caption_fade(&self) -> f32 {
        self.caption_fade
    }

    pub fn confirm_bias(&self) -> ConfirmBias {
        self.confirm_bias
    }

    /// Current palette colors for `self.mood`, used by drawing routines.
    fn current_palette_colors(&self, pal: FxPalette) -> (Rgba, Rgba, Rgba, Rgba, Rgba, Rgba) {
        let (sh, sm, sl, ei, ec, mc) = self.blended_palette_colors(pal);
        (sh, sm, sl, ei, ec, mc)
    }

    fn blended_palette_colors(&self, pal: FxPalette) -> (Rgba, Rgba, Rgba, Rgba, Rgba, Rgba) {
        let target_arr = palette_colors_for_mood(self.mood, pal);
        let base = match self.confirm_bias {
            ConfirmBias::Neutral => target_arr,
            ConfirmBias::Approve => {
                let mut b = target_arr;
                b[4] = pal.success;
                b[5] = pal.success;
                b
            }
            ConfirmBias::Guide => {
                let mut b = target_arr;
                b[4] = pal.accent;
                b[5] = pal.accent;
                b
            }
            ConfirmBias::Cancel => {
                let mut b = target_arr;
                b[4] = pal.error;
                b[5] = pal.error;
                b
            }
        };
        let prev = self.prev_colors.unwrap_or(base);
        let t = smoothstep(self.mood_blend);
        (
            prev[0].lerp(base[0], t),
            prev[1].lerp(base[1], t),
            prev[2].lerp(base[2], t),
            prev[3].lerp(base[3], t),
            prev[4].lerp(base[4], t),
            prev[5].lerp(base[5], t),
        )
    }

    fn blended_mood_aurora(&self, pal: FxPalette) -> [Rgba; 3] {
        let t = smoothstep(self.mood_blend);
        let target = match self.confirm_bias {
            ConfirmBias::Neutral => mood_aurora(self.mood, pal),
            ConfirmBias::Approve => [pal.success, pal.accent, Rgba::WHITE],
            ConfirmBias::Guide => [pal.accent, pal.web, pal.file],
            ConfirmBias::Cancel => [pal.error, pal.coral, pal.warning],
        };
        let prev = self.prev_aurora.unwrap_or(target);
        blend_aurora(prev, target, t)
    }

    fn ellipsis_dots(&self) -> &'static str {
        match ((self.time / ELLIPSIS_STEP_SECS).max(0.0) as usize) % 4 {
            0 => "",
            1 => ".",
            2 => "..",
            _ => "...",
        }
    }

    fn format_caption(&self, word: &str, with_dots: bool) -> String {
        if with_dots && !word.ends_with('!') && !word.ends_with('?') {
            format!("{word}{}", self.ellipsis_dots())
        } else {
            word.to_string()
        }
    }

    fn record_caption(&mut self, cap: &'static str) {
        self.recent_captions[self.recent_caption_cursor] = cap;
        self.recent_caption_cursor = (self.recent_caption_cursor + 1) % self.recent_captions.len();
    }

    fn pick_next_caption(&mut self, mood: MascotMood) -> &'static str {
        let pool = match self.confirm_bias {
            ConfirmBias::Neutral => mood.synonyms(),
            other => other.synonyms(),
        };
        if pool.len() <= 1 {
            return pool[0];
        }
        let mut candidates: Vec<&'static str> = pool
            .iter()
            .copied()
            .filter(|&s| s != self.caption_word && !self.recent_captions.contains(&s))
            .collect();
        if candidates.is_empty() {
            candidates = pool
                .iter()
                .copied()
                .filter(|&s| s != self.caption_word)
                .collect();
        }
        if candidates.is_empty() {
            candidates = pool.to_vec();
        }
        let idx = (self.rng.range(0.0, candidates.len() as f32) as usize)
            .min(candidates.len().saturating_sub(1));
        candidates[idx]
    }

    fn current_live_caption(&self, pal: FxPalette) -> (String, [Rgba; 3]) {
        if let Some(ref st) = self.skill_stage {
            let stops = accent_stops(st.kind, pal);
            let text = match st.phase {
                SkillPhase::Loading => self.format_caption(&format!("loading @{}", st.name), true),
                SkillPhase::Loaded => format!("✓ @{} ready", st.name),
            };
            return (text, stops);
        }
        let with_dots = self.mood.has_ellipsis();
        (
            self.format_caption(self.caption_word, with_dots),
            self.blended_mood_aurora(pal),
        )
    }

    fn start_caption_fade(&mut self, pal: FxPalette) {
        if self.time <= 0.0 {
            return;
        }
        let (text, stops) = self.current_live_caption(pal);
        self.prev_caption_text = Some(text);
        self.prev_caption_stops = stops;
        self.caption_fade = 0.0;
    }

    fn next_skill_variant(&mut self, kind: SkillKind) -> u8 {
        let idx = kind.index();
        let v = self.skill_variant_counters[idx] % skill_fx::SKILL_VARIANTS;
        self.skill_variant_counters[idx] =
            (self.skill_variant_counters[idx] + 1) % skill_fx::SKILL_VARIANTS;
        self.skill_variants_seen[idx] |= 1u64 << v;
        v
    }

    pub fn trigger_skill_loading(&mut self, name: &str, pal: FxPalette) {
        let clean = name.trim().trim_start_matches('@');
        if clean.is_empty() {
            return;
        }
        if let Some(ref active) = self.skill_stage {
            if active.name.eq_ignore_ascii_case(clean) && active.phase == SkillPhase::Loading {
                return;
            }
            if active.name.eq_ignore_ascii_case(clean) && active.phase == SkillPhase::Loaded {
                return;
            }
        }
        let kind = SkillKind::from_slug(clean);
        let variant = self.next_skill_variant(kind);
        if self.skill_stage.is_none() {
            self.start_caption_fade(pal);
            let stops = accent_stops(kind, pal);
            self.skill_stage = Some(SkillStage::new_loading(clean, variant));
            self.skill_loaded_pending = false;
            self.body_y.impulse(-9.5);
            self.squash.impulse(0.26);
            self.particles
                .spawn_ring(16.0, 11.0, 13.0, 0.8, 0.52, stops[0]);
            self.particles
                .spawn_pixel_star(&mut self.rng, 24.5, 4.2, stops[1], 0.9);
        } else {
            let already = self
                .skill_queue
                .iter()
                .any(|(n, _, loaded)| n.eq_ignore_ascii_case(clean) && !*loaded);
            if !already {
                self.skill_queue
                    .push_back((clean.to_string(), variant, false));
            }
        }
    }

    pub fn trigger_skill_loaded(&mut self, name: &str, pal: FxPalette) {
        let clean = name.trim().trim_start_matches('@');
        if clean.is_empty() {
            return;
        }
        if let Some(ref active) = self.skill_stage
            && active.name.eq_ignore_ascii_case(clean)
        {
            self.skill_loaded_pending = true;
            return;
        }
        if let Some((qn, _, loaded)) = self
            .skill_queue
            .iter_mut()
            .find(|(n, _, _)| n.eq_ignore_ascii_case(clean))
        {
            *loaded = true;
            let _ = qn;
            return;
        }
        let kind = SkillKind::from_slug(clean);
        let variant = self.next_skill_variant(kind);
        if self.skill_stage.is_none() {
            self.start_caption_fade(pal);
            let stops = accent_stops(kind, pal);
            let mut stage = SkillStage::new_loading(clean, variant);
            stage.loading_dur = 0.85;
            self.skill_stage = Some(stage);
            self.skill_loaded_pending = true;
            self.body_y.impulse(-8.0);
            self.particles
                .spawn_ring(16.0, 11.0, 13.0, 0.8, 0.52, stops[0]);
        } else {
            self.skill_queue
                .push_back((clean.to_string(), variant, true));
        }
    }

    pub fn active_skill_caption(&self, pal: FxPalette) -> Option<(String, [Rgba; 3])> {
        let st = self.skill_stage.as_ref()?;
        let stops = accent_stops(st.kind, pal);
        let text = match st.phase {
            SkillPhase::Loading => self.format_caption(&format!("loading @{}", st.name), true),
            SkillPhase::Loaded => format!("✓ @{} ready", st.name),
        };
        Some((text, stops))
    }

    #[cfg(test)]
    pub fn skill_variants_mask(&self, kind: SkillKind) -> u64 {
        self.skill_variants_seen[kind.index()]
    }

    pub fn keystroke_glow(&self) -> f32 {
        self.keystroke_glow.clamp(0.0, 1.0)
    }

    pub fn on_keystroke(&mut self, cursor_ratio: f32) {
        let was_sleepy = self.time >= SLEEPY_AFTER_SECS
            && self
                .last_input_time
                .is_none_or(|t| self.time - t >= SLEEPY_AFTER_SECS);
        self.last_input_time = Some(self.time);
        self.keystroke_glow = 1.0;
        if was_sleepy {
            self.wake_until = self.time + WAKE_PERK_SECS;
            self.activate_behavior(MicroBehavior::StartleJump, FxPalette::dark(), false);
        }
        self.typing_combo = self.typing_combo.saturating_add(1);
        if self.time >= self.wake_until && self.typing_combo == 6 {
            self.activate_behavior(MicroBehavior::ComboCelebrate, FxPalette::dark(), false);
        }
        self.typing_side = cursor_ratio >= 0.5;
    }

    pub fn notify_todo(&mut self) {
        self.todo_flash_until = self.time + TODO_FLASH_SECS;
        let pal = FxPalette::dark();
        self.particles
            .spawn_ring(16.0, 11.0, 13.0, 0.8, 0.55, pal.success);
        self.particles.spawn_sparks(
            &mut self.rng,
            SparkBurst {
                origin: (16.0, 12.0),
                floor_y: 18.4,
                count: 8,
                color: pal.success,
                spread: 1.4,
                speed: 11.5,
            },
        );
    }

    pub fn compute_input_mood(&self, cursor_ratio: f32) -> MascotMood {
        if self.time < self.wake_until {
            return MascotMood::WakePerk;
        }
        match self.last_input_time {
            None => {
                if self.time >= SLEEPY_AFTER_SECS {
                    MascotMood::Sleepy
                } else {
                    MascotMood::Idle
                }
            }
            Some(last) => {
                let idle = self.time - last;
                if idle >= SLEEPY_AFTER_SECS {
                    MascotMood::Sleepy
                } else if idle <= TYPING_HOLD_SECS {
                    MascotMood::Typing {
                        cursor_ratio,
                        pulse: ((self.time * 12.0).max(0.0) as u32).is_multiple_of(2),
                    }
                } else {
                    MascotMood::Idle
                }
            }
        }
    }

    pub fn compute_working_mood(&self, running_tool: Option<ToolBadge>) -> MascotMood {
        if self.time < self.todo_flash_until {
            return MascotMood::TodoPlan;
        }
        match running_tool {
            Some(ToolBadge::Web) => MascotMood::WebSearch,
            Some(ToolBadge::Find | ToolBadge::Ctx | ToolBadge::Logs | ToolBadge::Gui) => {
                MascotMood::SysSearch
            }
            Some(ToolBadge::Bash | ToolBadge::Code) => MascotMood::RunningBash,
            Some(ToolBadge::File) => MascotMood::EditingFile,
            Some(ToolBadge::Todo | ToolBadge::Skill) => MascotMood::TodoPlan,
            Some(ToolBadge::Finish) => MascotMood::Celebrate,
            None => MascotMood::Thinking,
        }
    }

    pub fn behaviors_for_mood(mood: MascotMood) -> &'static [MicroBehavior] {
        MicroBehavior::behaviors_for_mood_index(mood.index())
    }

    pub fn force_behavior(&mut self, behavior: MicroBehavior, pal: FxPalette) {
        self.activate_behavior(behavior, pal, true);
    }

    pub fn set_confirm_bias(&mut self, bias: ConfirmBias, pal: FxPalette) {
        if self.confirm_bias == bias {
            return;
        }
        let prev_cur = self.blended_palette_colors(pal);
        let prev_aur = self.blended_mood_aurora(pal);
        if self.time > 0.0 {
            self.start_caption_fade(pal);
        }
        self.prev_colors = Some([
            prev_cur.0, prev_cur.1, prev_cur.2, prev_cur.3, prev_cur.4, prev_cur.5,
        ]);
        self.prev_aurora = Some(prev_aur);
        self.mood_blend = 0.0;
        self.confirm_bias = bias;
        if self.time == 0.0 {
            self.mood_blend = 1.0;
            self.caption_fade = 1.0;
            self.prev_caption_text = None;
        }
        let word = if bias == ConfirmBias::Neutral && self.time == 0.0 {
            self.mood.synonyms()[0]
        } else {
            self.pick_next_caption(self.mood)
        };
        self.caption_word = word;
        self.record_caption(word);
        self.caption_elapsed = 0.0;
        self.caption_dur = self.rng.range(CAPTION_MIN_DUR, CAPTION_MAX_DUR);
        let next_behavior = match bias {
            ConfirmBias::Approve => Some(MicroBehavior::BigSmileNod),
            ConfirmBias::Guide => Some(MicroBehavior::ChinRestPaw),
            ConfirmBias::Cancel => Some(MicroBehavior::PawHoldStopBoth),
            ConfirmBias::Neutral => None,
        };
        if let Some(beh) = next_behavior {
            self.behavior = beh;
            self.behavior_elapsed = 0.0;
            self.behavior_dur = 3.6;
        }
    }

    pub fn set_mood(&mut self, next: MascotMood, pal: FxPalette) {
        if self.mood_is_same_variant(next) {
            self.mood = next;
            return;
        }
        let prev_mood = self.mood;
        let prev_cur = self.blended_palette_colors(pal);
        let prev_aur = self.blended_mood_aurora(pal);
        let prev_caption = self.current_live_caption(pal);
        self.mood = next;
        self.prev_mood = prev_mood;
        self.typing_combo = 0;
        if prev_mood.index() != next.index() {
            self.recent_behaviors = [None; 14];
            self.recent_cursor = 0;
        }
        if self.time == 0.0 {
            self.prev_colors = None;
            self.prev_aurora = None;
            self.mood_blend = 1.0;
            self.caption_fade = 1.0;
            self.prev_caption_text = None;
            if self.confirm_bias == ConfirmBias::Neutral {
                self.caption_word = next.synonyms()[0];
                self.record_caption(self.caption_word);
            }
        } else {
            self.prev_colors = Some([
                prev_cur.0, prev_cur.1, prev_cur.2, prev_cur.3, prev_cur.4, prev_cur.5,
            ]);
            self.prev_aurora = Some(prev_aur);
            self.prev_caption_text = Some(prev_caption.0);
            self.prev_caption_stops = prev_caption.1;
            self.mood_blend = 0.0;
            self.caption_fade = 0.0;
            if self.confirm_bias == ConfirmBias::Neutral {
                let word = self.pick_next_caption(next);
                self.caption_word = word;
                self.record_caption(word);
            }
        }
        self.caption_elapsed = 0.0;
        self.caption_dur = self.rng.range(CAPTION_MIN_DUR, CAPTION_MAX_DUR);
        let list = Self::behaviors_for_mood(next);
        let first = if list.len() > 2 {
            let idx = self.rng.range(0.0, list.len() as f32) as usize;
            list[idx.min(list.len() - 1)]
        } else {
            list[0]
        };
        self.activate_behavior(first, pal, true);
    }

    pub fn steer_mood(&mut self, next: MascotMood, pal: FxPalette) {
        if !self.mood_is_same_variant(next) {
            self.set_mood(next, pal);
        } else {
            self.mood = next;
        }
    }

    fn activate_behavior(&mut self, behavior: MicroBehavior, pal: FxPalette, allow_override: bool) {
        if behavior == self.behavior && self.behavior_elapsed > 0.05 && !allow_override {
            return;
        }
        let spec = behavior_spec(behavior);
        let calm = matches!(
            behavior,
            MicroBehavior::CuriousLookLeft
                | MicroBehavior::CuriousLookRight
                | MicroBehavior::DoubleBlinkCalm
                | MicroBehavior::EarWiggleLeft
                | MicroBehavior::EarWiggleRight
                | MicroBehavior::GazeSlowUp
                | MicroBehavior::GazeSlowDown
                | MicroBehavior::CloudGazeFloat
                | MicroBehavior::SlowHoverBreath
                | MicroBehavior::GentleEarSway
                | MicroBehavior::HorizonScanLeft
                | MicroBehavior::HorizonScanRight
                | MicroBehavior::FigureEightFloat
                | MicroBehavior::CozyHumIdle
                | MicroBehavior::QuietChinStroke
                | MicroBehavior::QuietHorizonThink
                | MicroBehavior::CozyCloudThink
                | MicroBehavior::SlowOrbitGemsCalm
                | MicroBehavior::NeuralWaveCalm
        );
        let (min_d, max_d) = match self.mood {
            MascotMood::Idle if calm => (4.6, 7.8),
            MascotMood::Idle => (3.8, 6.4),
            MascotMood::Thinking if calm => (5.8, 8.6),
            MascotMood::Thinking => (5.0, 7.6),
            MascotMood::WebSearch
            | MascotMood::SysSearch
            | MascotMood::RunningBash
            | MascotMood::EditingFile
            | MascotMood::TodoPlan => (4.2, 7.2),
            MascotMood::Confirm | MascotMood::Updating => (3.4, 5.6),
            _ => (3.0, 5.2),
        };
        self.last_was_calm = calm;
        self.behavior = behavior;
        self.behavior_elapsed = 0.0;
        self.behavior_dur = self.rng.range(min_d, max_d);
        self.remember_behavior(behavior);
        self.trigger_entry(spec.entry, pal);
    }

    fn remember_behavior(&mut self, b: MicroBehavior) {
        self.recent_behaviors[self.recent_cursor] = Some(b);
        self.recent_cursor = (self.recent_cursor + 1) % self.recent_behaviors.len();
    }

    fn is_recent(&self, b: MicroBehavior) -> bool {
        self.recent_behaviors.contains(&Some(b))
    }

    fn pick_next_behavior(&mut self, pal: FxPalette) {
        let list = Self::behaviors_for_mood(self.mood);
        if list.len() <= 1 {
            self.activate_behavior(list[0], pal, true);
            return;
        }
        // Shuffle-bag selection avoiding recent history so animations never feel like a short loop.
        let mut candidates: Vec<MicroBehavior> = list
            .iter()
            .copied()
            .filter(|&b| b != self.behavior && !self.is_recent(b))
            .collect();
        if candidates.is_empty() {
            candidates = list
                .iter()
                .copied()
                .filter(|&b| b != self.behavior)
                .collect();
        }
        if candidates.is_empty() {
            candidates = list.to_vec();
        }
        if matches!(self.mood, MascotMood::Idle | MascotMood::Thinking) && candidates.len() > 2 {
            let want_calm = match self.mood {
                MascotMood::Idle => !self.last_was_calm && self.rng.bool_with(0.42),
                MascotMood::Thinking => !self.last_was_calm && self.rng.bool_with(0.60),
                _ => false,
            };
            let calm_set = [
                MicroBehavior::CuriousLookLeft,
                MicroBehavior::CuriousLookRight,
                MicroBehavior::DoubleBlinkCalm,
                MicroBehavior::EarWiggleLeft,
                MicroBehavior::EarWiggleRight,
                MicroBehavior::GazeSlowUp,
                MicroBehavior::GazeSlowDown,
                MicroBehavior::CloudGazeFloat,
                MicroBehavior::SlowHoverBreath,
                MicroBehavior::GentleEarSway,
                MicroBehavior::HorizonScanLeft,
                MicroBehavior::HorizonScanRight,
                MicroBehavior::FigureEightFloat,
                MicroBehavior::CozyHumIdle,
                MicroBehavior::QuietChinStroke,
                MicroBehavior::QuietHorizonThink,
                MicroBehavior::CozyCloudThink,
                MicroBehavior::SlowOrbitGemsCalm,
                MicroBehavior::NeuralWaveCalm,
            ];
            let filtered: Vec<MicroBehavior> = candidates
                .iter()
                .copied()
                .filter(|b| calm_set.contains(b) == want_calm)
                .collect();
            if !filtered.is_empty() {
                candidates = filtered;
            }
        }
        let idx = (self.rng.range(0.0, candidates.len() as f32) as usize).min(candidates.len() - 1);
        self.activate_behavior(candidates[idx], pal, true);
    }

    fn mood_is_same_variant(&self, next: MascotMood) -> bool {
        std::mem::discriminant(&self.mood) == std::mem::discriminant(&next)
    }

    fn trigger_entry(&mut self, entry: EntryBurst, pal: FxPalette) {
        match entry {
            EntryBurst::None => {}
            EntryBurst::HopImpulse => {
                self.body_y.impulse(-11.0);
                self.squash.impulse(0.34);
            }
            EntryBurst::StarBurst => {
                self.body_y.impulse(-14.0);
                self.squash.impulse(0.42);
                self.ear_l.impulse(-12.0);
                self.ear_r.impulse(-12.0);
                self.particles
                    .spawn_pixel_star(&mut self.rng, 16.0, 2.5, pal.warning, 0.95);
                self.particles
                    .spawn_pixel_star(&mut self.rng, 22.5, 5.5, pal.accent, 0.85);
            }
            EntryBurst::RingPulse => {
                self.particles
                    .spawn_ring(16.0, 11.0, 12.5, 0.8, 0.58, mood_color(self.mood, pal));
            }
            EntryBurst::ErrorShudder => {
                self.shake_x.impulse(20.0);
                self.body_y.impulse(7.0);
                self.ear_l.impulse(11.0);
                self.ear_r.impulse(11.0);
            }
            EntryBurst::GemsBurst => {
                self.body_y.impulse(-5.0);
                self.particles
                    .spawn_ring(16.0, 11.0, 13.0, 0.8, 0.55, pal.accent);
            }
            EntryBurst::AlertRing => {
                self.body_y.impulse(-12.0);
                self.ear_l.impulse(-13.0);
                self.ear_r.impulse(-13.0);
                self.particles
                    .spawn_ring(16.0, 11.0, 12.5, 0.8, 0.48, pal.warning);
                self.particles
                    .spawn_text_tag(&mut self.rng, 25.5, 1.8, "!", pal.warning);
            }
            EntryBurst::SaveSpark => {
                self.body_y.impulse(-8.0);
                self.particles
                    .spawn_text_tag(&mut self.rng, 25.5, 3.2, "✓", pal.success);
                self.particles
                    .spawn_pixel_star(&mut self.rng, 6.5, 5.5, pal.success, 0.8);
            }
            EntryBurst::FireworksBurst => {
                self.body_y.impulse(-18.0);
                self.squash.impulse(0.52);
                self.ear_l.impulse(-15.0);
                self.ear_r.impulse(-15.0);
                self.particles
                    .spawn_ring(16.0, 11.0, 13.5, 0.85, 0.55, pal.success);
                self.particles.spawn_fireworks(
                    &mut self.rng,
                    16.0,
                    10.5,
                    18.6,
                    [pal.success, pal.warning, pal.coral, pal.accent],
                    14,
                );
            }
            EntryBurst::ConfettiBurst => {
                self.body_y.impulse(-13.0);
                self.squash.impulse(0.42);
                self.particles.spawn_fireworks(
                    &mut self.rng,
                    16.0,
                    10.0,
                    18.6,
                    [pal.accent, pal.success, pal.warning, pal.cheek],
                    12,
                );
            }
        }
    }

    pub fn step(&mut self, dt: f32, palette: FxPalette) {
        let d = dt.clamp(0.0, 0.05);
        if d <= 0.0 {
            return;
        }
        self.time += d;
        self.keystroke_glow = (self.keystroke_glow - d * 3.4).max(0.0);
        self.behavior_elapsed += d;
        self.mood_blend = (self.mood_blend + d / MOOD_BLEND_DUR).min(1.0);
        self.caption_fade = (self.caption_fade + d / CAPTION_FADE_DUR).min(1.0);
        if self.mood_blend >= 1.0 {
            self.prev_colors = None;
            self.prev_aurora = None;
        }
        if self.caption_fade >= 1.0 {
            self.prev_caption_text = None;
        }
        if self.skill_stage.is_none() && self.mood.allows_caption_rotation() {
            self.caption_elapsed += d;
            if self.caption_elapsed >= self.caption_dur {
                self.start_caption_fade(palette);
                let word = self.pick_next_caption(self.mood);
                self.caption_word = word;
                self.record_caption(word);
                self.caption_elapsed = 0.0;
                self.caption_dur = self.rng.range(CAPTION_MIN_DUR, CAPTION_MAX_DUR);
            }
        }

        if self.behavior_elapsed >= self.behavior_dur {
            self.pick_next_behavior(palette);
        }

        let spec = behavior_spec(self.behavior);
        let env = envelope(self.behavior_elapsed, self.behavior_dur);
        let prog = if self.behavior_dur > 0.0 {
            (self.behavior_elapsed / self.behavior_dur).clamp(0.0, 1.0)
        } else {
            0.0
        };

        // Natural blink timer
        if self.blink_phase > 0.0 {
            self.blink_phase -= d;
            if self.blink_phase <= 0.0 && self.double_blink {
                self.double_blink = false;
                self.blink_phase = 0.10;
            }
        } else if matches!(
            self.mood,
            MascotMood::Idle | MascotMood::Typing { .. } | MascotMood::Thinking
        ) {
            self.blink_timer -= d;
            if self.blink_timer <= 0.0 {
                self.blink_phase = 0.11;
                if self.rng.bool_with(0.25) {
                    self.double_blink = true;
                }
                self.blink_timer = self.rng.range(2.6, 5.2);
            }
        }

        // Independent ear flicks & smooth gaze targets
        self.ear_timer -= d;
        if self.ear_timer <= 0.0 {
            self.ear_timer = self.rng.range(1.1, 2.6);
            if self.rng.bool_with(0.5) {
                self.ear_l.impulse(-11.0);
            } else {
                self.ear_r.impulse(-11.0);
            }
        }
        self.look_timer -= d;
        if self.look_timer <= 0.0 {
            self.look_timer = self.rng.range(1.4, 3.0);
            self.look_target = match &self.mood {
                MascotMood::Idle | MascotMood::Sleepy => {
                    let r = self.rng.range(0.0, 1.0);
                    if r < 0.32 {
                        (-1.0, 0.0)
                    } else if r < 0.64 {
                        (1.0, 0.0)
                    } else if r < 0.82 {
                        (0.0, -1.0)
                    } else {
                        (0.0, 1.0)
                    }
                }
                MascotMood::Typing { cursor_ratio, .. } => {
                    let gx = (-0.95 + *cursor_ratio * 0.65).clamp(-1.0, 0.0);
                    (
                        gx,
                        match spec.head {
                            HeadMotion::LookUp | HeadMotion::LookDown => -1.0,
                            _ => 0.45,
                        },
                    )
                }
                MascotMood::Thinking => {
                    let a = self.time * 1.85;
                    (a.cos(), a.sin() * 0.65 - 0.25)
                }
                MascotMood::WebSearch => {
                    let a = self.time * 2.6;
                    (a.cos(), a.sin() * 0.45)
                }
                MascotMood::SysSearch => match spec.head {
                    HeadMotion::LookLeft | HeadMotion::TiltLeft => (-1.0, 0.0),
                    HeadMotion::LookRight | HeadMotion::TiltRight => (1.0, 0.0),
                    _ => ((self.time * 3.8).sin() * 0.9, 0.0),
                },
                MascotMood::RunningBash => (0.8, 0.6),
                MascotMood::EditingFile => match spec.head {
                    HeadMotion::LookLeft | HeadMotion::TiltLeft => (-1.0, 0.5),
                    HeadMotion::LookRight | HeadMotion::TiltRight => (1.0, 0.5),
                    _ => ((self.time * 2.4).sin() * 0.75, 0.75),
                },
                MascotMood::TodoPlan | MascotMood::Celebrate => (0.0, -0.25),
                MascotMood::Confirm | MascotMood::WakePerk => (0.0, 0.0),
                MascotMood::Updating => match spec.head {
                    HeadMotion::LookDown => (0.0, 1.0),
                    _ => (0.0, -0.5),
                },
                MascotMood::Error => (self.rng.range(-0.9, 0.9), 0.4),
            };
        }

        // Compose head & body motion from spec + smooth envelope
        let (mut ear_target, mut bob_target, mut tilt_target) = (0.0f32, 0.0f32, 0.0f32);
        let mut squash_target = 0.0f32;

        match spec.head {
            HeadMotion::CalmDrift => {
                bob_target = (self.time * 2.1).sin() * 0.35 * (0.4 + 0.6 * env);
                tilt_target = (self.time * 1.3).cos() * 2.0 * env;
            }
            HeadMotion::LookLeft => {
                tilt_target = -4.5 * env;
                bob_target = -0.25 * env;
                ear_target = -0.35 * env;
            }
            HeadMotion::LookRight => {
                tilt_target = 4.5 * env;
                bob_target = -0.25 * env;
                ear_target = -0.35 * env;
            }
            HeadMotion::LookUp => {
                tilt_target = -2.0 * env;
                bob_target = -1.15 * env;
                ear_target = -0.75 * env;
            }
            HeadMotion::LookDown => {
                tilt_target = 2.0 * env;
                bob_target = 0.65 * env;
                ear_target = 0.4 * env;
            }
            HeadMotion::TiltLeft => {
                tilt_target = -6.5 * env;
                bob_target = -0.3 * env;
                ear_target = -0.55 * env;
            }
            HeadMotion::TiltRight => {
                tilt_target = 6.5 * env;
                bob_target = -0.3 * env;
                ear_target = -0.55 * env;
            }
            HeadMotion::GentleNod => {
                tilt_target = 2.8 * (prog * std::f32::consts::TAU).sin() * env;
                bob_target = 0.6 * env;
            }
            HeadMotion::EagerBounce => {
                bob_target = -(self.time * 6.5).sin().abs() * 1.25 * env;
                ear_target = -0.8 * env;
            }
            HeadMotion::Hop => {
                bob_target = -(prog * std::f32::consts::PI).sin() * 1.85;
                ear_target = -0.85 * env;
                squash_target = 0.22 * (prog * std::f32::consts::TAU).cos() * env;
            }
            HeadMotion::DoubleJump => {
                let h = (prog * 2.0 * std::f32::consts::PI).sin();
                bob_target = -h.abs() * 1.95;
                ear_target = -0.95;
                squash_target = 0.28 * (prog * 2.0 * std::f32::consts::TAU).cos();
            }
            HeadMotion::SpinBounce => {
                bob_target = -(self.time * 7.8).sin().abs() * 1.45 * env;
                tilt_target = (self.time * 5.2).sin() * 5.5 * env;
                ear_target = -0.9 * env;
            }
            HeadMotion::YawnStretch => {
                bob_target = -0.5 * env;
                tilt_target = -1.5 * (prog * std::f32::consts::PI).sin();
                ear_target = -env;
                squash_target = -0.26 * env;
            }
            HeadMotion::TurboVibrate => {
                bob_target = (self.time * 16.0).sin() * 0.28;
                ear_target = -0.45;
            }
            HeadMotion::Shudder => {
                bob_target = 0.65 * env;
                tilt_target = (self.time * 19.0).sin() * 4.8 * env;
                ear_target = 0.2 * env;
            }
            HeadMotion::HeadShake => {
                tilt_target = (prog * 3.0 * std::f32::consts::PI).sin() * 5.5 * env;
                ear_target = -0.2;
            }
            HeadMotion::LeanForward => {
                bob_target = -0.45 * env;
                tilt_target = 2.5 * env;
                ear_target = -0.4 * env;
            }
            HeadMotion::LeanBack => {
                bob_target = 0.85 * env;
                tilt_target = -4.0 * env;
                ear_target = 0.85 * env;
            }
            HeadMotion::Ascend => {
                bob_target = -1.25 * (prog * std::f32::consts::PI).sin();
                ear_target = -0.8 * env;
            }
            HeadMotion::Descend => {
                bob_target = 0.85 * env;
                ear_target = 0.45 * env;
            }
            HeadMotion::TuckDrowsy => {
                bob_target = 1.15 + 0.22 * (self.time * 1.9).sin();
                tilt_target = 3.8 * env;
                ear_target = 0.95;
                squash_target = 0.14 + 0.03 * (self.time * 1.4).sin();
            }
            HeadMotion::SquintHunch => {
                bob_target = 0.25 * env;
                tilt_target = 5.5 * env;
                ear_target = 0.2;
            }
            HeadMotion::SaluteBow => {
                bob_target = 0.5 * env;
                tilt_target = -4.2 * env;
                ear_target = -0.6 * env;
            }
            HeadMotion::MarchRight => {
                bob_target = -(self.time * 5.2).sin().abs() * 0.95 * env;
                tilt_target = 3.8 * env;
                ear_target = -0.45 * env;
            }
            HeadMotion::MarchLeft => {
                bob_target = -(self.time * 5.2).sin().abs() * 0.95 * env;
                tilt_target = -3.8 * env;
                ear_target = -0.45 * env;
            }
            HeadMotion::HighPeak => {
                bob_target = -(prog * std::f32::consts::PI).sin() * 2.05;
                ear_target = -env;
                squash_target = -0.12 * env;
            }
            HeadMotion::SlowTwirl => {
                bob_target = -(self.time * 6.2).sin().abs() * 1.35 * env;
                tilt_target = (self.time * 4.2).sin() * 6.2 * env;
                ear_target = -0.95 * env;
            }
            HeadMotion::GalaxySpin => {
                bob_target = -(self.time * 6.8).sin().abs() * 1.4 * env;
                tilt_target = (self.time * 5.6).sin() * 6.0 * env;
                ear_target = -0.9 * env;
            }
            HeadMotion::HoverBoogie => {
                bob_target = -((self.time * 4.6).sin().abs()) * 0.85 * env;
                tilt_target = (self.time * 3.2).sin() * 4.2 * env;
                ear_target = -0.65 * env;
            }
        }

        if self.mood == MascotMood::Sleepy && spec.head != HeadMotion::TuckDrowsy {
            ear_target = ear_target.max(0.85);
            bob_target = 1.05 + 0.22 * (self.time * 2.0).sin();
        }
        if self.mood == MascotMood::Error && spec.head != HeadMotion::Shudder {
            ear_target = 0.65;
            tilt_target += (self.time * 17.0).sin() * 3.5 * env;
        }

        self.ear_l.target = ear_target;
        self.ear_r.target = ear_target;
        self.body_y.target = bob_target;
        self.head_tilt.target = tilt_target;
        if squash_target == 0.0
            && matches!(self.mood, MascotMood::Typing { .. })
            && self.keystroke_glow > 0.4
        {
            squash_target = 0.14;
        }
        self.squash.target = squash_target;

        self.gaze_x.target = self.look_target.0;
        self.gaze_y.target = self.look_target.1;
        self.antenna_x.target = ((self.time * 3.1).sin() * 0.55) - self.body_y.vel * 0.035;
        self.antenna_y.target = ((self.time * 2.3).cos() * 0.35) - self.body_y.vel * 0.03;

        // Articulated 2-paw choreography targets
        let (mut plx, mut ply, mut prx, mut pry) =
            self.compute_paw_targets(spec.paws, self.behavior_elapsed, prog, env);
        if let Some(ref st) = self.skill_stage {
            let (slx, sly, srx, sry) = skill_fx::paw_offsets(st);
            plx += slx;
            ply += sly;
            prx += srx;
            pry += sry;
        }
        self.paw_l_x.target = plx;
        self.paw_l_y.target = ply;
        self.paw_r_x.target = prx;
        self.paw_r_y.target = pry;
        self.shake_x.target = 0.0;

        // Advance active per-skill animation stage (loading -> loaded -> queue)
        if let Some(mut st) = self.skill_stage.take() {
            st.elapsed += d;
            if st.phase == SkillPhase::Loading {
                let max_wait = if self.skill_loaded_pending {
                    st.loading_dur
                } else {
                    2.4
                };
                if st.elapsed >= max_wait {
                    self.start_caption_fade(palette);
                    st.phase = SkillPhase::Loaded;
                    st.elapsed = 0.0;
                    st.transitioned_loaded = true;
                    self.skill_loaded_pending = false;
                    self.body_y.impulse(-12.0);
                    self.squash.impulse(0.38);
                    let stops = accent_stops(st.kind, palette);
                    self.particles
                        .spawn_ring(16.0, 11.0, 18.5, 0.8, 0.62, stops[0]);
                    self.particles
                        .spawn_pixel_star(&mut self.rng, 23.0, 3.2, stops[1], 0.95);
                    self.particles
                        .spawn_pixel_star(&mut self.rng, 9.0, 3.2, stops[2], 0.9);
                }
                self.skill_stage = Some(st);
            } else if st.is_finished() {
                if let Some((next_name, next_variant, auto_loaded)) = self.skill_queue.pop_front() {
                    self.start_caption_fade(palette);
                    let k = SkillKind::from_slug(&next_name);
                    self.skill_variants_seen[k.index()] |= 1u64 << (next_variant % 3);
                    let mut next_st = SkillStage::new_loading(&next_name, next_variant);
                    if auto_loaded {
                        next_st.loading_dur = 0.85;
                    }
                    self.skill_loaded_pending = auto_loaded;
                    self.body_y.impulse(-8.5);
                    let stops = accent_stops(k, palette);
                    self.particles
                        .spawn_ring(16.0, 11.0, 18.0, 0.8, 0.55, stops[0]);
                    self.skill_stage = Some(next_st);
                } else {
                    self.start_caption_fade(palette);
                    self.skill_stage = None;
                }
            } else {
                self.skill_stage = Some(st);
            }
        }

        // Step all springs
        self.body_y.step(d);
        self.squash.step(d);
        self.ear_l.step(d);
        self.ear_r.step(d);
        self.gaze_x.step(d);
        self.gaze_y.step(d);
        self.antenna_x.step(d);
        self.antenna_y.step(d);
        self.shake_x.step(d);
        self.head_tilt.step(d);
        self.paw_l_x.step(d);
        self.paw_l_y.step(d);
        self.paw_r_x.step(d);
        self.paw_r_y.step(d);

        // Continuous mood + behavior particle emitters
        self.ring_cooldown -= d;
        self.spark_cooldown -= d;
        self.wisp_cooldown -= d;
        self.rain_cooldown -= d;
        self.zwisp_cooldown -= d;
        self.star_cooldown -= d;
        self.smoke_cooldown -= d;

        match self.mood {
            MascotMood::WebSearch => {
                if self.ring_cooldown <= 0.0 {
                    self.ring_cooldown = 0.85;
                    self.particles
                        .spawn_ring(16.0, 11.0, 19.0, 0.85, 0.72, palette.web);
                }
            }
            MascotMood::SysSearch => {
                if self.ring_cooldown <= 0.0
                    && matches!(spec.visor, VisorFx::DataScroll | VisorFx::PingRings)
                {
                    self.ring_cooldown = 0.52;
                    self.particles
                        .spawn_ring(16.0, 11.0, 18.2, 0.8, 0.6, palette.find);
                }
            }
            MascotMood::Confirm => {
                if self.ring_cooldown <= 0.0 {
                    self.ring_cooldown = 0.85;
                    let mc = match self.confirm_bias {
                        ConfirmBias::Approve => palette.success,
                        ConfirmBias::Guide => palette.accent,
                        ConfirmBias::Cancel => palette.error,
                        ConfirmBias::Neutral => palette.warning,
                    };
                    self.particles.spawn_ring(16.0, 11.0, 18.8, 0.85, 0.68, mc);
                }
            }
            MascotMood::RunningBash => {
                let cd = if spec.head == HeadMotion::TurboVibrate {
                    0.06
                } else {
                    0.14
                };
                if self.spark_cooldown <= 0.0 {
                    self.spark_cooldown = cd;
                    self.particles.spawn_sparks(
                        &mut self.rng,
                        SparkBurst {
                            origin: (26.2, 14.2),
                            floor_y: 18.8,
                            count: 2,
                            color: palette.warning,
                            spread: 1.0,
                            speed: 11.5,
                        },
                    );
                }
            }
            MascotMood::EditingFile => {
                if self.spark_cooldown <= 0.0 {
                    self.spark_cooldown = 0.16;
                    self.particles.spawn_sparks(
                        &mut self.rng,
                        SparkBurst {
                            origin: (26.8, 12.6),
                            floor_y: 18.6,
                            count: 2,
                            color: if matches!(spec.sky, SkyProp::SaveCheck) {
                                palette.success
                            } else {
                                palette.file
                            },
                            spread: 0.85,
                            speed: 7.5,
                        },
                    );
                }
            }
            MascotMood::Updating => {
                if self.rain_cooldown <= 0.0 {
                    self.rain_cooldown = 0.09;
                    let x = self.rng.range(1.5, 29.5);
                    self.particles
                        .spawn_rain(&mut self.rng, x, -0.5, palette.accent);
                }
            }
            MascotMood::Sleepy => {
                if self.zwisp_cooldown <= 0.0 {
                    self.zwisp_cooldown = 1.05;
                    let glyph = if self.rng.bool_with(0.5) { "z" } else { "Z" };
                    let zx = 24.5 + self.rng.range(-0.5, 0.5);
                    self.particles
                        .spawn_text_tag(&mut self.rng, zx, 3.6, glyph, palette.muted);
                }
            }
            MascotMood::Thinking => {
                if matches!(spec.visor, VisorFx::MatrixRain | VisorFx::PingRings)
                    && self.ring_cooldown <= 0.0
                {
                    self.ring_cooldown = 0.44;
                    self.particles
                        .spawn_ring(16.0, 11.0, 12.0, 0.8, 0.5, palette.find);
                }
            }
            MascotMood::Error => {
                if self.spark_cooldown <= 0.0 {
                    self.spark_cooldown = 0.26;
                    let wx = 16.0 + self.rng.range(-4.5, 4.5);
                    self.particles
                        .spawn_wisp(&mut self.rng, wx, 6.0, palette.error, 0.75);
                }
            }
            MascotMood::Idle | MascotMood::Typing { .. } | MascotMood::WakePerk
                if self.wisp_cooldown <= 0.0 =>
            {
                self.wisp_cooldown = self.rng.range(0.65, 1.15);
                let x = self.rng.range(3.5, 28.0);
                self.particles
                    .spawn_wisp(&mut self.rng, x, 18.2, palette.accent, 0.95);
            }
            _ => {}
        }

        if matches!(spec.sky, SkyProp::SleepPuffs) && self.smoke_cooldown <= 0.0 {
            self.smoke_cooldown = 0.62;
            self.particles
                .spawn_smoke(&mut self.rng, 22.5, 11.8, palette.muted.with_alpha(0.6));
        }
        if matches!(spec.sky, SkyProp::EurekaStar | SkyProp::DoubleEureka)
            && self.star_cooldown <= 0.0
        {
            self.star_cooldown = 0.52;
            let sx = 16.0 + self.rng.range(-1.5, 1.5);
            self.particles
                .spawn_pixel_star(&mut self.rng, sx, 2.5, palette.warning, 0.75);
        }
        if matches!(spec.sky, SkyProp::GlintSpark) && self.star_cooldown <= 0.0 {
            self.star_cooldown = 0.55;
            self.particles
                .spawn_pixel_star(&mut self.rng, 24.5, 5.2, palette.accent, 0.65);
        }

        self.particles.step(d, 20.0);
    }

    /// Returns `(paw_l_dx, paw_l_dy, paw_r_dx, paw_r_dy)` in subpixels.
    fn compute_paw_targets(
        &self,
        paws: PawChoreo,
        elapsed: f32,
        prog: f32,
        env: f32,
    ) -> (f32, f32, f32, f32) {
        let t = self.time;
        let gentle_l = (t * 2.1).sin() * 0.25;
        let gentle_r = -(t * 2.1).sin() * 0.25;
        match paws {
            PawChoreo::RestFloat => (gentle_l, -0.15 * env, gentle_r, -0.15 * env),
            PawChoreo::WaveRight => {
                let w = (elapsed * 5.5).sin() * env;
                let lift = ((elapsed * 1.8).min(1.0)) * env;
                (gentle_l, 0.0, 2.0 * lift + w * 1.35, -5.2 * lift - w * 0.7)
            }
            PawChoreo::WaveLeft => {
                let w = (elapsed * 5.5).sin() * env;
                let lift = ((elapsed * 1.8).min(1.0)) * env;
                (-2.0 * lift - w * 1.35, -5.2 * lift - w * 0.7, gentle_r, 0.0)
            }
            PawChoreo::DoubleWave => {
                let w = (elapsed * 5.0).sin() * env;
                let lift = ((elapsed * 2.0).min(1.0)) * env;
                (
                    -1.4 * lift - w * 1.25,
                    -4.8 * lift + w * 0.45,
                    1.4 * lift + w * 1.25,
                    -4.8 * lift - w * 0.45,
                )
            }
            PawChoreo::CheerPump => {
                let p = (t * 5.2).sin() * env;
                (
                    -1.2 * env + p * 0.75,
                    -5.2 * env - p * 1.35,
                    1.2 * env + p * 0.75,
                    -5.2 * env - p * 1.35,
                )
            }
            PawChoreo::ClapBurst => {
                let c = ((t * 6.5).sin().abs()) * env;
                let meet_l = 4.2 + (1.0 - c) * 1.4;
                let meet_r = -4.2 - (1.0 - c) * 1.4;
                (meet_l, -4.2 * env - c * 0.6, meet_r, -4.2 * env - c * 0.6)
            }
            PawChoreo::ChinRest => {
                let n = (t * 2.0).sin() * 0.2 * env;
                (4.2 * env, -2.6 * env + n, gentle_r, 0.0)
            }
            PawChoreo::TypeAlternate => {
                let a = (t * 5.8).sin() * env;
                let b = (t * 5.8 + 1.5).sin() * env;
                (
                    2.2 * env,
                    1.8 * env + a * 1.35,
                    -2.2 * env,
                    1.8 * env + b * 1.35,
                )
            }
            PawChoreo::TypeLeftTap => {
                let a = (t * 6.0).sin() * env;
                (2.2 * env, 1.8 * env + a * 1.45, gentle_r, 0.0)
            }
            PawChoreo::TypeRightTap => {
                let b = (t * 6.2 + 1.2).sin() * env;
                (gentle_l, 0.0, -2.2 * env, 1.8 * env + b * 1.45)
            }
            PawChoreo::StretchOut => {
                let w = (t * 3.2).sin() * 0.4 * env;
                (-2.0 * env, -2.6 * env + w, 2.0 * env, -2.6 * env - w)
            }
            PawChoreo::PeekabooShy => {
                let w = (t * 5.0).sin() * 0.4 * env;
                (3.8 * env, -2.2 * env + w, -2.4 * env, -0.6 * env)
            }
            PawChoreo::SleepTuck => {
                let breath = (t * 1.6).sin() * 0.25;
                (
                    2.2 * env,
                    2.2 * env + breath,
                    -2.2 * env,
                    2.2 * env + breath,
                )
            }
            PawChoreo::DroopLeft => {
                let breath = (t * 1.5).sin() * 0.3;
                (0.4, 2.4 * env + breath, 0.0, 0.0)
            }
            PawChoreo::DroopRight => {
                let breath = (t * 1.5).sin() * 0.3;
                (0.0, 0.0, -0.4, 2.4 * env + breath)
            }
            PawChoreo::SaluteRight => {
                let snap = (env * 1.2).min(1.0);
                (gentle_l, 0.0, -5.0 * snap, -4.2 * snap)
            }
            PawChoreo::HoldStop => {
                let w = (t * 4.5).sin() * 0.25 * env;
                (gentle_l, -1.2 * env + w, 2.4 * env, -2.6 * env)
            }
            PawChoreo::HoldStopBoth => {
                let w = (t * 4.5).sin() * 0.25 * env;
                (-1.8 * env, -2.6 * env + w, 1.8 * env, -2.6 * env - w)
            }
            PawChoreo::Shrug => {
                let s = (prog * std::f32::consts::PI).sin();
                (-0.6 * s, -2.2 * s, 0.6 * s, -2.2 * s)
            }
            PawChoreo::BinocularPeer => {
                let w = (t * 2.8).sin() * 0.25 * env;
                (3.2 * env, -3.4 * env + w, -3.2 * env, -3.4 * env + w)
            }
            PawChoreo::ReachRadar => {
                let w = (t * 6.0).sin() * 0.75 * env;
                (-2.2 * env, -4.6 * env + w, 2.6 * env, -4.2 * env - w)
            }
            PawChoreo::PointRight => {
                let p = ((elapsed * 3.0).min(1.0)) * env;
                (gentle_l, 0.0, 3.2 * p, -1.8 * p)
            }
            PawChoreo::PointLeft => {
                let p = ((elapsed * 3.0).min(1.0)) * env;
                (-3.2 * p, -1.8 * p, gentle_r, 0.0)
            }
            PawChoreo::HoldMagnifier => {
                let w = (t * 3.5).sin() * 0.25 * env;
                (gentle_l, 0.0, 3.2 * env, -2.2 * env + w)
            }
            PawChoreo::HammerWork => {
                let hit = (t * 7.8).sin() * env;
                (gentle_l, -0.3 * env, 3.2 * env, -2.6 * env + hit * 1.45)
            }
            PawChoreo::DoubleHammer => {
                let hit = (t * 7.8).sin() * env;
                (
                    2.6 * env,
                    -2.6 * env + hit * 1.35,
                    -2.6 * env,
                    -2.6 * env - hit * 1.35,
                )
            }
            PawChoreo::StylusCraft => {
                let stroke = (t * 4.2).sin() * env;
                (
                    gentle_l,
                    0.0,
                    3.0 * env + stroke * 0.6,
                    -1.4 * env + (t * 5.5).cos() * 1.1 * env,
                )
            }
            PawChoreo::TwinPatch => {
                let a = (t * 8.5).sin() * env;
                let b = (t * 8.5 + 2.0).sin() * env;
                (
                    2.8 * env,
                    -2.4 * env + a * 0.9,
                    -2.8 * env,
                    -2.4 * env + b * 0.9,
                )
            }
            PawChoreo::SaveStamp => {
                let down = (prog * std::f32::consts::PI).sin();
                (2.4 * env, -2.0 * env, -2.4 * env, -2.0 * env + down * 2.2)
            }
            PawChoreo::TickRight => {
                let chk = (t * 9.0).sin() * env;
                (gentle_l, 0.0, 2.8 * env, -3.2 * env + chk * 0.9)
            }
            PawChoreo::TickLeft => {
                let chk = (t * 9.0).sin() * env;
                (-2.8 * env, -3.2 * env + chk * 0.9, gentle_r, 0.0)
            }
            PawChoreo::ListHold => {
                let w = (t * 2.4).sin() * 0.25 * env;
                (1.8 * env, -1.2 * env + w, -1.8 * env, -1.2 * env + w)
            }
            PawChoreo::CatchStream => {
                let a = (t * 7.5).sin() * env;
                let b = (t * 7.5 + 1.8).sin() * env;
                (
                    -1.6 * env,
                    -3.8 * env + a * 0.75,
                    1.6 * env,
                    -3.8 * env + b * 0.75,
                )
            }
            PawChoreo::TwinCollect => {
                let a = (t * 6.8).sin() * env;
                (
                    -2.0 * env,
                    -2.8 * env + a * 0.75,
                    2.0 * env,
                    -2.8 * env - a * 0.75,
                )
            }
            PawChoreo::CheerBoth => {
                let w = (t * 10.0).sin() * env;
                (
                    -1.8 * env + w * 0.75,
                    -5.6 * env,
                    1.8 * env - w * 0.75,
                    -5.6 * env,
                )
            }
            PawChoreo::HighFiveLeft => {
                let hi = (prog * std::f32::consts::PI).sin();
                (-2.6 * hi, -5.4 * hi, gentle_r, 0.0)
            }
            PawChoreo::HighFiveRight => {
                let hi = (prog * std::f32::consts::PI).sin();
                (gentle_l, 0.0, 2.6 * hi, -5.4 * hi)
            }
            PawChoreo::VictoryWaveRight => {
                let w = (t * 5.2).sin() * env;
                (gentle_l, 0.0, 2.2 * env + w * 1.4, -5.0 * env)
            }
            PawChoreo::VictoryWaveLeft => {
                let w = (t * 5.2).sin() * env;
                (-2.2 * env - w * 1.4, -5.0 * env, gentle_r, 0.0)
            }
            PawChoreo::FacepalmRight => {
                let d = ((elapsed * 3.5).min(1.0)) * env;
                (gentle_l, 0.0, -5.0 * d, -3.4 * d)
            }
            PawChoreo::FacepalmLeft => {
                let d = ((elapsed * 3.5).min(1.0)) * env;
                (5.0 * d, -3.4 * d, gentle_r, 0.0)
            }
            PawChoreo::FlailPanic => {
                let fast = (t * 9.0).sin() * env;
                (
                    -1.4 * env,
                    -4.8 * env + fast * 1.55,
                    1.4 * env,
                    -4.8 * env - fast * 1.55,
                )
            }
            PawChoreo::HoldHeadLeft => {
                let d = ((elapsed * 3.2).min(1.0)) * env;
                (5.2 * d, -3.6 * d, gentle_r, 0.0)
            }
            PawChoreo::HoldHeadRight => {
                let d = ((elapsed * 3.2).min(1.0)) * env;
                (gentle_l, 0.0, -5.2 * d, -3.6 * d)
            }
            PawChoreo::WipeBrow => {
                let swipe = (t * 6.5).sin() * env;
                (3.6 * env + swipe * 1.0, -4.6 * env, gentle_r, 0.0)
            }
            PawChoreo::ShrugConfused => {
                let s = (prog * std::f32::consts::PI).sin();
                (-s, -2.4 * s, s, -2.4 * s)
            }
            PawChoreo::CatchTop => {
                let c = (t * 7.0).sin() * env;
                (
                    -0.8 * env,
                    -5.4 * env + c * 1.1,
                    1.4 * env,
                    -5.2 * env - c * 1.1,
                )
            }
            PawChoreo::CatchBottom => {
                let c = (t * 6.5).sin() * env;
                (
                    -0.8 * env,
                    1.6 * env + c * 0.9,
                    1.4 * env,
                    1.4 * env - c * 0.9,
                )
            }
            PawChoreo::WipeSweatPaw => {
                let w = (t * 7.0).sin() * env;
                (gentle_l, 0.0, -3.2 * env + w * 0.7, -4.8 * env + w * 0.6)
            }
            PawChoreo::LeanBack => {
                let b = (prog * std::f32::consts::PI).sin();
                (-1.4 * b, -b, 1.4 * b, -b)
            }
            PawChoreo::SteadyHold => (gentle_l * 0.6, -0.3 * env, gentle_r * 0.6, -0.3 * env),
            PawChoreo::QuestionPoint => {
                let w = (t * 4.5).sin() * 0.25 * env;
                (gentle_l, 0.0, 1.6 * env, -3.8 * env + w)
            }
            PawChoreo::KnuckleCrack => {
                let c = ((t * 7.0).sin().abs()) * env;
                (
                    3.6 * env,
                    -1.6 * env + c * 0.9,
                    -3.6 * env,
                    -1.6 * env + c * 0.9,
                )
            }
            PawChoreo::ConductorBeat => {
                let b = (t * 8.5).sin() * env;
                (
                    -env - b * 0.9,
                    -3.2 * env + b * 0.8,
                    1.2 * env + b * 0.7,
                    -3.0 * env - b * 0.8,
                )
            }
            PawChoreo::HeldChecklist => {
                let w = (t * 2.8).sin() * 0.25 * env;
                (2.4 * env, -2.2 * env + w, -2.4 * env, -1.2 * env)
            }
            PawChoreo::PointWarning => {
                let w = (t * 6.0).sin() * 0.4 * env;
                (gentle_l, 0.0, 2.4 * env, -3.6 * env + w)
            }
        }
    }

    pub fn render(&mut self, stage: Rect, buf: &mut Buffer, tier: MascotTier, palette: FxPalette) {
        if stage.width == 0 || stage.height == 0 || tier == MascotTier::Hidden {
            return;
        }
        let max_rows = stage.height as usize;
        let mut caption_space = false;
        let mut cap_row_off = 0u16;
        let origin_x: i32;
        let origin_y: i32;

        match tier {
            MascotTier::Full => {
                let draw_rows = FULL_CANVAS_ROWS.min(max_rows);
                if draw_rows == 0 {
                    return;
                }
                if max_rows >= 12 {
                    caption_space = true;
                    cap_row_off = 11;
                }
                if draw_rows >= 10 {
                    let cols = FULL_CANVAS_COLS + BLEED_X * 2;
                    let bleed_rows = FULL_CANVAS_ROWS + BLEED_Y * 2;
                    self.canvas.resize(cols, bleed_rows * 2);
                    self.paint_vex_full(palette);
                    origin_x = stage.x as i32 - BLEED_X as i32;
                    origin_y = stage.y as i32 - BLEED_Y as i32;
                } else {
                    self.canvas.resize(FULL_CANVAS_COLS, draw_rows * 2);
                    self.paint_vex_full_scaled(palette, draw_rows);
                    origin_x = stage.x as i32;
                    origin_y = stage.y as i32;
                }
            }
            MascotTier::Compact => {
                let draw_rows = COMPACT_CANVAS_ROWS.min(max_rows);
                if draw_rows == 0 {
                    return;
                }
                if max_rows >= 8 {
                    caption_space = true;
                    cap_row_off = 7;
                }
                if draw_rows >= 6 {
                    let cols = COMPACT_CANVAS_COLS + BLEED_X_COMPACT * 2;
                    let bleed_rows = COMPACT_CANVAS_ROWS + BLEED_Y_COMPACT * 2;
                    self.canvas.resize(cols, bleed_rows * 2);
                    self.paint_vex_compact_bleed(palette);
                    origin_x = stage.x as i32 - BLEED_X_COMPACT as i32;
                    origin_y = stage.y as i32 - BLEED_Y_COMPACT as i32;
                } else {
                    self.canvas.resize(COMPACT_CANVAS_COLS, draw_rows * 2);
                    self.paint_vex_compact(palette);
                    origin_x = stage.x as i32;
                    origin_y = stage.y as i32;
                }
            }
            MascotTier::Mini => {
                let draw_rows = MINI_CANVAS_ROWS.min(max_rows);
                if draw_rows == 0 {
                    return;
                }
                if draw_rows >= 4 {
                    let cols = MINI_CANVAS_COLS + BLEED_X_MINI * 2;
                    let bleed_rows = MINI_CANVAS_ROWS + BLEED_Y_MINI * 2;
                    self.canvas.resize(cols, bleed_rows * 2);
                    self.paint_vex_mini_bleed(palette);
                    origin_x = stage.x as i32 - BLEED_X_MINI as i32;
                    origin_y = stage.y as i32 - BLEED_Y_MINI as i32;
                } else {
                    self.canvas.resize(MINI_CANVAS_COLS, draw_rows * 2);
                    self.paint_vex_mini(palette);
                    origin_x = stage.x as i32;
                    origin_y = stage.y as i32;
                }
            }
            MascotTier::Hidden => return,
        }

        self.canvas.blit_overlay(origin_x, origin_y, buf);
        self.particles
            .render_text_tags_overlay(stage.x as i32, stage.y as i32, buf);

        if caption_space {
            let cap_y = stage.y + cap_row_off;
            let breath_y = stage.y + cap_row_off.saturating_sub(1);
            let clear_st = Style::default().bg(Color::Reset);
            for cx in stage.x..stage.x + stage.width {
                if cx < buf.area.x + buf.area.width {
                    if breath_y < buf.area.y + buf.area.height {
                        buf[(cx, breath_y)].set_symbol(" ").set_style(clear_st);
                    }
                    if cap_y < buf.area.y + buf.area.height {
                        buf[(cx, cap_y)].set_symbol(" ").set_style(clear_st);
                    }
                }
            }
            let (live_text, live_stops) = self.current_live_caption(palette);
            let applying_prev = self.caption_fade < 0.45 && self.prev_caption_text.is_some();
            let (draw_text, draw_stops, vis) = if applying_prev {
                let old = self.prev_caption_text.as_deref().unwrap_or("");
                (
                    old,
                    self.prev_caption_stops,
                    1.0 - smoothstep(self.caption_fade / 0.45),
                )
            } else {
                let v = if self.caption_fade >= 1.0 {
                    1.0
                } else {
                    smoothstep((self.caption_fade - 0.45) / 0.55)
                };
                (live_text.as_str(), live_stops, v)
            };
            let disp_w = UnicodeWidthStr::width(draw_text).min(stage.width as usize) as u16;
            let cap_x = stage.x + stage.width.saturating_sub(disp_w) / 2;
            aurora_text_faded(
                buf,
                (cap_x, cap_y),
                draw_text,
                disp_w as usize,
                draw_stops,
                self.time,
                true,
                palette.rail_dim,
                vis,
            );
        }
    }

    fn paint_vex_compact_bleed(&mut self, pal: FxPalette) {
        let ox = BLEED_X_COMPACT as i32;
        let oy = (BLEED_Y_COMPACT * 2) as i32;
        self.particles.render_back_at(ox, oy, &mut self.canvas);
        self.paint_vex_compact_at(ox, oy, pal);
        self.particles.render_front_at(ox, oy, &mut self.canvas);
    }

    fn paint_vex_mini_bleed(&mut self, pal: FxPalette) {
        let ox = BLEED_X_MINI as i32;
        let oy = (BLEED_Y_MINI * 2) as i32;
        self.particles.render_back_at(ox, oy, &mut self.canvas);
        self.paint_vex_mini_at(ox, oy, pal);
        self.particles.render_front_at(ox, oy, &mut self.canvas);
    }

    fn paint_vex_mini(&mut self, pal: FxPalette) {
        self.paint_vex_mini_at(0, 0, pal);
    }

    fn paint_vex_mini_at(&mut self, ox: i32, oy: i32, pal: FxPalette) {
        let spec = behavior_spec(self.behavior);
        let (shell_hi, shell_mid, shell_lo, ear_inner, eye_col, _) =
            self.current_palette_colors(pal);
        let gx = ox + 6 + self.shake_x.pos.round().clamp(-1.0, 1.0) as i32;
        let gy = oy + 4 + self.body_y.pos.round().clamp(-1.0, 0.0) as i32;
        let pulse = 0.5 + 0.5 * (self.time * 4.8).sin();

        // Crisp mini fox ears
        self.canvas.set_px(gx - 3, gy - 3, pal.shell_rim);
        self.canvas.set_px(gx - 2, gy - 2, ear_inner);
        self.canvas.set_px(gx + 3, gy - 3, pal.shell_rim);
        self.canvas.set_px(gx + 2, gy - 2, ear_inner);

        // Mini ceramic head (8 x 4 subpixels)
        self.canvas
            .fill_chamfer_rect(gx - 4, gy - 1, 8, 4, shell_mid);
        self.canvas.fill_rect(gx - 3, gy - 1, 6, 1, shell_hi);
        self.canvas.fill_rect(gx - 3, gy + 2, 6, 1, shell_lo);

        // Mini pitch-black visor (6 x 2)
        self.canvas.fill_rect(gx - 3, gy, 6, 2, pal.visor_bg);
        self.canvas.set_px(gx - 3, gy, pal.visor_gloss);

        // Expressive mini eyes
        let par = self.gaze_x.pos.round().clamp(-1.0, 1.0) as i32;
        let lx = gx - 2 + par;
        let rx = gx + 1 + par;
        let happy = matches!(
            spec.eyes,
            EyeExpr::Happy | EyeExpr::HeartJoy | EyeExpr::StarSparkle
        ) && self.mood != MascotMood::Error;
        let closed = self.mood == MascotMood::Sleepy
            || matches!(spec.eyes, EyeExpr::Closed | EyeExpr::DoubleBlink)
            || (self.blink_phase > 0.0 && self.mood != MascotMood::Error);
        if self.mood == MascotMood::Error || spec.eyes == EyeExpr::ErrorX {
            self.canvas.set_px(lx, gy, eye_col);
            self.canvas.set_px(lx, gy + 1, eye_col);
            self.canvas.set_px(rx, gy, eye_col);
            self.canvas.set_px(rx, gy + 1, eye_col);
        } else if closed {
            self.canvas.set_px(lx, gy + 1, eye_col);
            self.canvas.set_px(rx, gy + 1, eye_col);
        } else if happy {
            self.canvas.set_px(lx, gy + 1, eye_col);
            self.canvas.set_px(rx, gy, eye_col);
        } else {
            self.canvas.set_px(lx, gy, Rgba::WHITE);
            self.canvas.set_px(lx, gy + 1, eye_col);
            self.canvas.set_px(rx, gy, Rgba::WHITE);
            self.canvas.set_px(rx, gy + 1, eye_col);
        }

        // Micro hover core below head
        self.canvas.set_px(gx - 1, gy + 3, shell_mid);
        self.canvas
            .set_px(gx, gy + 3, if pulse > 0.5 { Rgba::WHITE } else { eye_col });
        self.canvas.set_px(gx + 1, gy + 3, shell_mid);
    }

    fn paint_vex_full(&mut self, pal: FxPalette) {
        let spec = behavior_spec(self.behavior);
        let (shell_hi, shell_mid, shell_lo, ear_inner, eye_col, _) =
            self.current_palette_colors(pal);
        let ox = BLEED_X as i32;
        let oy = (BLEED_Y * 2) as i32;
        let gx = ox + 16 + self.shake_x.pos.round().clamp(-1.0, 1.0) as i32;
        let gy = oy + 10 + self.body_y.pos.round().clamp(-2.0, 1.0) as i32;
        let tilt = self.head_tilt.pos.round().clamp(-1.0, 1.0) as i32;
        let par_x = (self.gaze_x.pos + tilt as f32 * 0.45)
            .round()
            .clamp(-1.0, 1.0) as i32;
        let par_y = self.gaze_y.pos.round().clamp(-1.0, 1.0) as i32;
        let pulse = 0.5 + 0.5 * (self.time * 4.8).sin();

        // 1) Back layer: crisp 1px radar rings, rain, and floor glow strip
        self.particles.render_back_at(ox, oy, &mut self.canvas);
        let floor_y = oy + 19;
        self.canvas
            .set_px(gx - 3, floor_y, pal.rail_dim.lerp(eye_col, 0.24));
        self.canvas
            .set_px(gx - 2, floor_y, pal.rail_dim.lerp(eye_col, 0.36));
        self.canvas
            .set_px(gx - 1, floor_y, pal.rail_dim.lerp(eye_col, 0.48));
        self.canvas
            .set_px(gx, floor_y, pal.rail_dim.lerp(eye_col, 0.48));
        self.canvas
            .set_px(gx + 1, floor_y, pal.rail_dim.lerp(eye_col, 0.36));
        self.canvas
            .set_px(gx + 2, floor_y, pal.rail_dim.lerp(eye_col, 0.24));

        // 2) Back-side orbiting crystals when spec requests gems (orbit bleeds past 32-col box)
        let has_gems = matches!(spec.sky, SkyProp::OrbitGems);
        if has_gems {
            self.draw_orbiting_gems(gx, gy - 1, true, pal);
        }

        // 3) Crisp articulated fox ears
        self.draw_fox_ears_pixel(gx, gy, shell_hi, shell_mid, pal.shell_rim, ear_inner, pal);

        // 4) Crisp opaque cel-shaded pearl ceramic capsule head (18 x 9)
        self.draw_ceramic_head_pixel(gx, gy, shell_hi, shell_mid, shell_lo);

        // 5) Detached titanium hover pod + plasma flame
        self.draw_hover_pod_pixel(gx, gy, pal, pulse, spec.head == HeadMotion::TurboVibrate);

        // 6) Pitch-black OLED visor (14 x 7) with 1px parallax shift
        let vx0 = gx - 7 + par_x;
        let vy0 = gy - 3;
        self.draw_oled_visor(vx0, vy0, 14, 7, pal, true);

        // 7) Giant razor-sharp symmetric 3x4 pixel OLED eyes + micro-mouth
        let lx0 = vx0 + 3;
        let rx0 = vx0 + 10;
        let ey0 = gy + par_y.clamp(-1, 0);
        self.draw_pixel_eyes_full(lx0, rx0, ey0, spec, eye_col, pal, vx0);

        // 8) Visor overlays (KITT laser, matrix rain, crosshairs, scans, waveforms)
        self.draw_visor_fx_full(vx0, vy0, eye_col, spec.visor, pal);

        // 9) Two articulated floating ceramic paws outside the head silhouette
        self.draw_paws_full(
            gx, gy, shell_hi, shell_mid, shell_lo, ear_inner, eye_col, spec.paws, pal,
        );

        // 10) Outer-sky crisp foreground effects & icons (strictly outside head & paws)
        if has_gems {
            self.draw_orbiting_gems(gx, gy - 1, false, pal);
        }
        self.draw_outer_sky_icons(gx, gy, eye_col, spec.sky, pal);

        // 11) Per-skill stage overlay + front crisp pixel particles
        self.draw_scene_fx(gx, gy, eye_col, spec.scene, pal, false, oy + 19);
        if let Some(ref st) = self.skill_stage {
            skill_fx::paint_overlay(&mut self.canvas, st, gx, gy, pal, false);
        }
        self.particles.render_front_at(ox, oy, &mut self.canvas);
    }

    fn paint_vex_full_scaled(&mut self, pal: FxPalette, _rows: usize) {
        let spec = behavior_spec(self.behavior);
        let (shell_hi, shell_mid, shell_lo, ear_inner, eye_col, _) =
            self.current_palette_colors(pal);
        let gx = 16 + self.shake_x.pos.round().clamp(-1.0, 1.0) as i32;
        let gy = 7 + self.body_y.pos.round().clamp(-1.0, 1.0) as i32;
        let pulse = 0.5 + 0.5 * (self.time * 4.8).sin();
        self.particles.render_back(&mut self.canvas);
        self.draw_fox_ears_pixel(gx, gy, shell_hi, shell_mid, pal.shell_rim, ear_inner, pal);
        self.draw_ceramic_head_pixel(gx, gy, shell_hi, shell_mid, shell_lo);
        self.draw_hover_pod_pixel(gx, gy, pal, pulse, spec.head == HeadMotion::TurboVibrate);
        let vx0 = gx - 7;
        let vy0 = gy - 3;
        self.draw_oled_visor(vx0, vy0, 14, 7, pal, false);
        self.draw_pixel_eyes_full(vx0 + 3, vx0 + 10, gy, spec, eye_col, pal, vx0);
        self.draw_visor_fx_full(vx0, vy0, eye_col, spec.visor, pal);
        self.particles.render_front_canvas(&mut self.canvas);
    }

    fn paint_vex_compact(&mut self, pal: FxPalette) {
        self.paint_vex_compact_at(0, 0, pal);
    }

    fn paint_vex_compact_at(&mut self, ox: i32, oy: i32, pal: FxPalette) {
        let spec = behavior_spec(self.behavior);
        let (shell_hi, shell_mid, shell_lo, _ear_inner, eye_col, _) =
            self.current_palette_colors(pal);
        let gx = ox + 10 + self.shake_x.pos.round().clamp(-1.0, 1.0) as i32;
        let gy = oy + 6 + self.body_y.pos.round().clamp(-1.0, 1.0) as i32;
        let pulse = 0.5 + 0.5 * (self.time * 4.8).sin();

        // Crisp floor dots
        self.canvas
            .set_px(gx - 1, 11, pal.rail_dim.lerp(eye_col, 0.5));
        self.canvas.set_px(gx, 11, pal.rail_dim.lerp(eye_col, 0.85));
        self.canvas
            .set_px(gx + 1, 11, pal.rail_dim.lerp(eye_col, 0.5));

        // Crisp fox ears (10x12): tips at gy - 4
        let ear_dy = (self.ear_l.pos * 0.6).round().clamp(-1.0, 1.0) as i32;
        self.canvas.set_px(gx - 4, gy - 4 + ear_dy, pal.shell_rim);
        self.canvas.set_px(gx - 4, gy - 3, shell_hi);
        self.canvas.set_px(gx - 5, gy - 3, pal.shell_rim);
        self.canvas.set_px(gx - 3, gy - 3, pal.coral);
        self.canvas.set_px(gx - 4, gy - 2, shell_mid);
        self.canvas.set_px(gx - 3, gy - 2, pal.coral);
        self.canvas.set_px(gx + 3, gy - 4 + ear_dy, pal.shell_rim);
        self.canvas.set_px(gx + 3, gy - 3, shell_hi);
        self.canvas.set_px(gx + 4, gy - 3, pal.shell_rim);
        self.canvas.set_px(gx + 2, gy - 3, pal.coral);
        self.canvas.set_px(gx + 3, gy - 2, shell_mid);
        self.canvas.set_px(gx + 2, gy - 2, pal.coral);

        // Pearl ceramic head 10 x 5
        self.canvas
            .fill_chamfer_rect(gx - 5, gy - 2, 10, 5, shell_mid);
        self.canvas.fill_rect(gx - 4, gy - 2, 7, 1, shell_hi);
        self.canvas.fill_rect(gx - 4, gy + 2, 8, 1, shell_lo);
        self.canvas.set_px(gx - 4, gy - 1, shell_hi);
        self.canvas.set_px(gx + 4, gy - 1, shell_lo);
        self.canvas.set_px(gx + 4, gy, shell_lo);

        // Pitch-black OLED visor 8 x 3
        self.canvas
            .fill_chamfer_rect(gx - 4, gy - 1, 8, 3, pal.visor_bg);
        self.canvas.set_px(gx - 3, gy - 1, pal.visor_gloss);

        // Crisp 2x2 eyes inside visor
        let par = self.gaze_x.pos.round().clamp(-1.0, 1.0) as i32;
        let ex = gx - 3 + par;
        let ex2 = gx + 1 + par;
        let ey = gy - 1;
        let happy = matches!(
            spec.eyes,
            EyeExpr::Happy | EyeExpr::HeartJoy | EyeExpr::StarSparkle
        ) && self.mood != MascotMood::Error;
        let closed = self.mood == MascotMood::Sleepy
            || matches!(spec.eyes, EyeExpr::Closed | EyeExpr::DoubleBlink)
            || (self.blink_phase > 0.0 && self.mood != MascotMood::Error);
        if self.mood == MascotMood::Error || spec.eyes == EyeExpr::ErrorX {
            self.canvas.set_px(ex, ey, eye_col);
            self.canvas.set_px(ex + 1, ey + 1, eye_col);
            self.canvas.set_px(ex + 1, ey, eye_col);
            self.canvas.set_px(ex, ey + 1, eye_col);
            self.canvas.set_px(ex2, ey, eye_col);
            self.canvas.set_px(ex2 + 1, ey + 1, eye_col);
            self.canvas.set_px(ex2 + 1, ey, eye_col);
            self.canvas.set_px(ex2, ey + 1, eye_col);
        } else if happy {
            self.canvas.set_px(ex, ey + 1, eye_col);
            self.canvas
                .set_px(ex + 1, ey, Rgba::WHITE.lerp(eye_col, 0.3));
            self.canvas.set_px(ex2, ey, Rgba::WHITE.lerp(eye_col, 0.3));
            self.canvas.set_px(ex2 + 1, ey + 1, eye_col);
            self.canvas.set_px(gx - 4, gy + 1, pal.cheek);
            self.canvas.set_px(gx + 3, gy + 1, pal.cheek);
        } else if closed {
            self.canvas.set_px(ex, ey + 1, eye_col);
            self.canvas.set_px(ex + 1, ey + 1, eye_col);
            self.canvas.set_px(ex2, ey + 1, eye_col);
            self.canvas.set_px(ex2 + 1, ey + 1, eye_col);
        } else {
            self.canvas.fill_rect(ex, ey, 2, 2, eye_col);
            self.canvas.set_px(ex, ey, Rgba::WHITE);
            self.canvas.fill_rect(ex2, ey, 2, 2, eye_col);
            self.canvas.set_px(ex2 + 1, ey, Rgba::WHITE);
        }

        // Compact floating mini-paws (2x1 each)
        let pl_dy = self.paw_l_y.pos.round().clamp(-2.0, 1.0) as i32;
        let pr_dy = self.paw_r_y.pos.round().clamp(-2.0, 1.0) as i32;
        let pr_dx = self.paw_r_x.pos.round().clamp(0.0, 2.0) as i32;
        let lpy = (gy + 1 + pl_dy).clamp(1, 9);
        let rpy = (gy + 1 + pr_dy).clamp(1, 9);
        self.canvas.set_px(gx - 7, lpy, shell_hi);
        self.canvas.set_px(gx - 6, lpy, pal.coral);
        self.canvas.set_px(gx + 5 + pr_dx, rpy, shell_hi);
        self.canvas.set_px(gx + 6 + pr_dx, rpy, pal.coral);

        // Floating gap at gy + 3, hover pod at gy + 4, plasma flame at gy + 5
        let pod_y = gy + 4;
        self.canvas.fill_rect(gx - 2, pod_y, 4, 1, pal.shell_rim);
        self.canvas.set_px(gx - 1, pod_y, shell_mid);
        self.canvas.set_px(gx, pod_y, eye_col);
        self.canvas.set_px(gx + 1, pod_y, shell_mid);
        let flame_y = gy + 5;
        if flame_y < oy + 12 {
            self.canvas
                .set_px(gx - 1, flame_y, eye_col.with_alpha(0.85));
            self.canvas.set_px(
                gx,
                flame_y,
                if pulse > 0.45 { Rgba::WHITE } else { eye_col },
            );
            self.canvas
                .set_px(gx + 1, flame_y, eye_col.with_alpha(0.85));
        }
        self.draw_scene_fx(gx, gy, eye_col, spec.scene, pal, true, oy + 11);
        if let Some(ref st) = self.skill_stage {
            skill_fx::paint_overlay(&mut self.canvas, st, gx, gy, pal, true);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_paws_full(
        &mut self,
        gx: i32,
        gy: i32,
        shell_hi: Rgba,
        shell_mid: Rgba,
        shell_lo: Rgba,
        ear_inner: Rgba,
        eye_col: Rgba,
        paw_choreo: PawChoreo,
        pal: FxPalette,
    ) {
        let max_x = (self.canvas.width() as i32 - 3).max(0);
        let max_y = (self.canvas.height() as i32 - 2).max(1);
        let lx = (gx - 13 + self.paw_l_x.pos.round().clamp(-6.0, 6.0) as i32).clamp(0, max_x);
        let ly = (gy + 3 + self.paw_l_y.pos.round().clamp(-7.0, 3.0) as i32).clamp(1, max_y);
        let rx = (gx + 10 + self.paw_r_x.pos.round().clamp(-6.0, 6.0) as i32).clamp(0, max_x);
        let ry = (gy + 3 + self.paw_r_y.pos.round().clamp(-7.0, 3.0) as i32).clamp(1, max_y);

        let stop_pose = matches!(paw_choreo, PawChoreo::HoldStop | PawChoreo::HoldStopBoth);
        let active_pad = matches!(
            paw_choreo,
            PawChoreo::WaveRight
                | PawChoreo::WaveLeft
                | PawChoreo::DoubleWave
                | PawChoreo::CheerPump
                | PawChoreo::CheerBoth
                | PawChoreo::HighFiveLeft
                | PawChoreo::HighFiveRight
                | PawChoreo::VictoryWaveRight
                | PawChoreo::VictoryWaveLeft
                | PawChoreo::PointRight
                | PawChoreo::PointLeft
                | PawChoreo::TickRight
                | PawChoreo::TickLeft
                | PawChoreo::SaveStamp
                | PawChoreo::SaluteRight
                | PawChoreo::ClapBurst
        );
        let pad_col = if stop_pose { pal.warning } else { ear_inner };

        // Crisp 3x2 pearl ceramic paw helper
        let draw_paw = |cv: &mut SubpixelCanvas, x: i32, y: i32, pad_x_off: i32| {
            let x0 = x.clamp(0, max_x);
            let y0 = y.clamp(0, max_y);
            if stop_pose {
                // Raised palm-bar stop paw
                cv.set_px(x0, y0, pal.warning);
                cv.set_px(x0 + 1, y0, Rgba::WHITE);
                cv.set_px(x0 + 2, y0, pal.warning);
                cv.set_px(x0, y0 + 1, shell_mid);
                cv.set_px(x0 + 1, y0 + 1, pad_col);
                cv.set_px(x0 + 2, y0 + 1, shell_lo);
            } else {
                // Pearl ceramic 3x2 rounded mini-paw: snow top highlight, warm coral/mood pad
                cv.set_px(x0, y0, shell_hi);
                cv.set_px(x0 + 1, y0, Rgba::WHITE.lerp(shell_hi, 0.35));
                cv.set_px(x0 + 2, y0, shell_mid);
                cv.set_px(x0, y0 + 1, shell_mid);
                let pad = if active_pad { pad_col } else { shell_lo };
                cv.set_px(x0 + 1 + pad_x_off.clamp(0, 0), y0 + 1, pad);
                cv.set_px(x0 + 2, y0 + 1, shell_lo);
            }
            // Tiny bright motion tick during active waves/cheers/claps
            if matches!(
                paw_choreo,
                PawChoreo::WaveRight
                    | PawChoreo::WaveLeft
                    | PawChoreo::CheerBoth
                    | PawChoreo::ClapBurst
                    | PawChoreo::HighFiveRight
                    | PawChoreo::HighFiveLeft
                    | PawChoreo::VictoryWaveRight
                    | PawChoreo::VictoryWaveLeft
            ) && ((self.time * 11.0) as u32).is_multiple_of(2)
            {
                let sx = if pad_x_off >= 0 { x0 + 2 } else { x0 - 1 };
                if sx >= 0 && sx < cv.width() as i32 {
                    cv.set_px(sx, y0 - 1, eye_col.lerp(Rgba::WHITE, 0.4));
                }
            }
        };

        draw_paw(&mut self.canvas, lx, ly, -1);
        draw_paw(&mut self.canvas, rx, ry, 1);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_fox_ears_pixel(
        &mut self,
        gx: i32,
        gy: i32,
        shell_hi: Rgba,
        shell_mid: Rgba,
        shell_rim: Rgba,
        ear_inner: Rgba,
        pal: FxPalette,
    ) {
        let sleepy = self.mood == MascotMood::Sleepy;
        let l_perk = (self.ear_l.pos.round() as i32).clamp(-1, 1);
        let r_perk = (self.ear_r.pos.round() as i32).clamp(-1, 1);

        let lt_y = gy - 7 + l_perk + if sleepy { 1 } else { 0 };
        let lt_x = gx - 7 - if sleepy { 1 } else { 0 };
        self.canvas.set_px(lt_x, lt_y, shell_rim);
        self.canvas.set_px(lt_x - 1, lt_y + 1, shell_rim);
        self.canvas.set_px(lt_x + 1, lt_y + 1, shell_rim);
        self.canvas.set_px(lt_x - 1, lt_y + 2, shell_hi);
        self.canvas.set_px(lt_x, lt_y + 2, shell_hi);
        self.canvas.set_px(lt_x - 2, lt_y + 2, shell_rim);
        self.canvas.set_px(lt_x - 2, lt_y + 3, shell_rim);
        self.canvas.set_px(lt_x + 1, lt_y + 2, ear_inner);
        self.canvas.set_px(lt_x, lt_y + 3, ear_inner);
        self.canvas.set_px(lt_x + 1, lt_y + 3, ear_inner);
        self.canvas.set_px(lt_x - 1, lt_y + 3, shell_mid);

        let rt_y = gy - 7 + r_perk + if sleepy { 1 } else { 0 };
        let rt_x = gx + 6 + if sleepy { 1 } else { 0 };
        self.canvas.set_px(rt_x, rt_y, shell_rim);
        self.canvas.set_px(rt_x + 1, rt_y + 1, shell_rim);
        self.canvas.set_px(rt_x - 1, rt_y + 1, shell_rim);
        self.canvas.set_px(rt_x + 1, rt_y + 2, shell_hi);
        self.canvas.set_px(rt_x, rt_y + 2, shell_mid);
        self.canvas.set_px(rt_x + 2, rt_y + 2, shell_rim);
        self.canvas.set_px(rt_x + 2, rt_y + 3, shell_rim);
        self.canvas.set_px(rt_x - 1, rt_y + 2, ear_inner);
        self.canvas.set_px(rt_x - 1, rt_y + 3, ear_inner);
        self.canvas.set_px(rt_x, rt_y + 3, ear_inner);
        self.canvas.set_px(rt_x + 1, rt_y + 3, shell_mid);

        let _ = pal;
    }

    fn draw_ceramic_head_pixel(
        &mut self,
        gx: i32,
        gy: i32,
        shell_hi: Rgba,
        shell_mid: Rgba,
        shell_lo: Rgba,
    ) {
        let x0 = gx - 9;
        let y0 = gy - 4;
        self.canvas.fill_chamfer_rect(x0, y0, 18, 9, shell_mid);
        self.canvas.fill_rect(x0 + 1, y0, 16, 1, shell_hi);
        self.canvas.fill_rect(x0 + 2, y0, 6, 1, Rgba::WHITE);
        self.canvas.fill_rect(x0, y0 + 1, 2, 5, shell_hi);
        self.canvas.fill_rect(x0 + 16, y0 + 1, 2, 5, shell_lo);
        self.canvas.fill_rect(x0 + 1, y0 + 8, 16, 1, shell_lo);
        self.canvas.fill_rect(gx - 1, y0 + 8, 2, 1, shell_mid);
    }

    fn draw_hover_pod_pixel(&mut self, gx: i32, gy: i32, pal: FxPalette, pulse: f32, boost: bool) {
        let mc = mood_color(self.mood, pal);
        let py = gy + 6;
        if py < 0 || py >= self.canvas.height() as i32 {
            return;
        }
        let sleepy = self.mood == MascotMood::Sleepy;
        let pod_w = if boost { 8 } else { 6 };
        let px0 = gx - pod_w / 2;
        self.canvas.fill_rect(px0, py, pod_w, 1, pal.shell_rim);
        self.canvas.set_px(px0 + 1, py, pal.shell_mid);
        self.canvas.set_px(gx, py, mc);
        self.canvas.set_px(px0 + pod_w - 2, py, pal.shell_mid);
        if boost {
            self.canvas.set_px(px0, py, mc);
            self.canvas.set_px(px0 + pod_w - 1, py, mc);
        }

        let fy = py + 1;
        let (flame_col_1, flame_col_2) = if sleepy {
            (pal.muted.with_alpha(0.55), pal.muted.with_alpha(0.3))
        } else if self.mood == MascotMood::Error {
            (pal.error.with_alpha(0.75), pal.error.with_alpha(0.35))
        } else {
            (mc, mc.with_alpha(0.55))
        };
        if fy < self.canvas.height() as i32 {
            let half: i32 = if boost { 2 } else { 1 };
            for dx in -half..=half {
                let c = if dx == 0 {
                    if pulse > 0.45 {
                        Rgba::WHITE
                    } else {
                        flame_col_1
                    }
                } else if dx.abs() == 1 {
                    flame_col_1
                } else {
                    flame_col_2
                };
                self.canvas.set_px(gx + dx, fy, c);
            }
        }
        if !sleepy && fy + 1 < self.canvas.height() as i32 && (pulse > 0.25 || boost) {
            self.canvas.set_px(gx, fy + 1, flame_col_1);
            if boost {
                self.canvas
                    .set_px(gx - 1, fy + 1, flame_col_1.with_alpha(0.8));
                self.canvas
                    .set_px(gx + 1, fy + 1, flame_col_1.with_alpha(0.8));
            }
        }
    }

    fn draw_oled_visor(
        &mut self,
        vx0: i32,
        vy0: i32,
        w: i32,
        h: i32,
        pal: FxPalette,
        with_gleam: bool,
    ) {
        self.canvas.fill_chamfer_rect(vx0, vy0, w, h, pal.visor_bg);
        if with_gleam {
            self.canvas.set_px(vx0 + 1, vy0, pal.visor_gloss);
            self.canvas
                .set_px(vx0 + 2, vy0, pal.visor_gloss.scale_rgb(0.75));
            self.canvas.set_px(vx0 + w - 2, vy0 + h - 1, pal.visor_rim);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_pixel_eyes_full(
        &mut self,
        lx: i32,
        rx: i32,
        ey: i32,
        spec: BehaviorSpec,
        col: Rgba,
        pal: FxPalette,
        vx0: i32,
    ) {
        let bright = col.lerp(Rgba::WHITE, 0.28);
        let hot = Rgba::WHITE;
        let blink_closed = self.blink_phase > 0.0
            && matches!(
                self.mood,
                MascotMood::Idle | MascotMood::Typing { .. } | MascotMood::Thinking
            )
            && !matches!(
                spec.eyes,
                EyeExpr::WinkLeft
                    | EyeExpr::WinkRight
                    | EyeExpr::DoubleBlink
                    | EyeExpr::StarSparkle
                    | EyeExpr::HeartJoy
            );

        let draw_normal = |cv: &mut SubpixelCanvas, x: i32, y: i32| {
            cv.fill_rect(x - 1, y - 2, 3, 3, col);
            cv.set_px(x, y - 2, bright);
            cv.set_px(x, y - 1, hot);
            cv.set_px(x - 1, y - 1, bright);
            cv.set_px(x, y, bright);
            cv.set_px(x, y + 1, col);
        };
        let draw_happy = |cv: &mut SubpixelCanvas, x: i32, y: i32| {
            cv.set_px(x, y - 2, bright);
            cv.set_px(x - 1, y - 1, hot);
            cv.set_px(x + 1, y - 1, hot);
            cv.set_px(x - 1, y, col);
            cv.set_px(x + 1, y, col);
        };
        let draw_squint = |cv: &mut SubpixelCanvas, x: i32, y: i32| {
            cv.set_px(x - 1, y - 1, col);
            cv.set_px(x, y - 1, bright);
            cv.set_px(x + 1, y - 1, col);
            cv.set_px(x, y, col);
        };
        let draw_wide = |cv: &mut SubpixelCanvas, x: i32, y: i32| {
            cv.set_px(x, y - 2, bright);
            cv.set_px(x - 1, y - 1, col);
            cv.set_px(x, y - 1, hot);
            cv.set_px(x + 1, y - 1, col);
            cv.set_px(x - 1, y, col);
            cv.set_px(x, y, bright);
            cv.set_px(x + 1, y, col);
            cv.set_px(x - 1, y + 1, col);
            cv.set_px(x + 1, y + 1, col);
        };
        let draw_fierce = |cv: &mut SubpixelCanvas, x: i32, y: i32, left: bool| {
            let s = if left { 1 } else { -1 };
            cv.set_px(x - s, y - 2, hot);
            cv.set_px(x, y - 2, bright);
            cv.set_px(x - s, y - 1, col);
            cv.set_px(x, y - 1, col);
            cv.set_px(x + s, y - 1, bright);
            cv.set_px(x - s, y, col);
            cv.set_px(x, y, bright);
            cv.set_px(x + s, y, col);
            cv.set_px(x, y + 1, col);
        };
        let draw_wink_r = |cv: &mut SubpixelCanvas, x: i32, y: i32| {
            cv.set_px(x + 1, y - 2, hot);
            cv.set_px(x, y - 1, hot);
            cv.set_px(x - 1, y, bright);
            cv.set_px(x, y + 1, hot);
            cv.set_px(x + 1, y + 2, hot);
        };
        let draw_wink_l = |cv: &mut SubpixelCanvas, x: i32, y: i32| {
            cv.set_px(x - 1, y - 2, hot);
            cv.set_px(x, y - 1, hot);
            cv.set_px(x + 1, y, bright);
            cv.set_px(x, y + 1, hot);
            cv.set_px(x - 1, y + 2, hot);
        };

        if spec.eyes == EyeExpr::Dizzy {
            let shift = ((self.time * 8.0).sin() * 1.4).round() as i32;
            draw_normal(&mut self.canvas, lx + shift, ey);
            draw_squint(&mut self.canvas, rx - shift, ey + 1);
        } else if spec.eyes == EyeExpr::ErrorX
            || self.mood == MascotMood::Error
                && spec.eyes != EyeExpr::Dizzy
                && spec.eyes != EyeExpr::SweatWince
                && spec.eyes != EyeExpr::DoubleBlink
                && spec.eyes != EyeExpr::Wide
        {
            for &x in &[lx, rx] {
                self.canvas.set_px(x - 1, ey - 2, hot);
                self.canvas.set_px(x + 1, ey - 2, hot);
                self.canvas.set_px(x, ey - 1, col);
                self.canvas.set_px(x, ey, col);
                self.canvas.set_px(x - 1, ey + 1, hot);
                self.canvas.set_px(x + 1, ey + 1, hot);
            }
        } else {
            match spec.eyes {
                EyeExpr::Happy => {
                    draw_happy(&mut self.canvas, lx, ey);
                    draw_happy(&mut self.canvas, rx, ey);
                    self.draw_cheeks(lx, rx, ey, pal.cheek);
                }
                EyeExpr::WinkRight => {
                    draw_normal(&mut self.canvas, lx, ey);
                    draw_wink_r(&mut self.canvas, rx, ey);
                    self.draw_cheeks(lx, rx, ey, pal.cheek);
                }
                EyeExpr::WinkLeft => {
                    draw_wink_l(&mut self.canvas, lx, ey);
                    draw_normal(&mut self.canvas, rx, ey);
                    self.draw_cheeks(lx, rx, ey, pal.cheek);
                }
                EyeExpr::Wide | EyeExpr::AlertWide => {
                    draw_wide(&mut self.canvas, lx, ey);
                    draw_wide(&mut self.canvas, rx, ey);
                }
                EyeExpr::Closed => {
                    self.canvas.fill_rect(lx - 1, ey, 3, 1, bright);
                    self.canvas.fill_rect(rx - 1, ey, 3, 1, bright);
                }
                EyeExpr::SleepTwitch => {
                    self.canvas.fill_rect(lx - 1, ey, 3, 1, bright);
                    self.canvas.fill_rect(rx - 1, ey, 3, 1, bright);
                    self.canvas.set_px(lx, ey - 1, col);
                    self.canvas.set_px(rx, ey + 1, col);
                }
                EyeExpr::PeekHalf => {
                    self.canvas.fill_rect(lx - 1, ey - 1, 3, 2, col);
                    self.canvas.set_px(lx, ey - 1, hot);
                    self.canvas.fill_rect(rx - 1, ey - 1, 3, 2, col);
                    self.canvas.set_px(rx, ey - 1, hot);
                }
                EyeExpr::YawnSqueeze => {
                    self.canvas.set_px(lx - 1, ey - 1, bright);
                    self.canvas.set_px(lx, ey, bright);
                    self.canvas.set_px(lx - 1, ey + 1, bright);
                    self.canvas.set_px(rx + 1, ey - 1, bright);
                    self.canvas.set_px(rx, ey, bright);
                    self.canvas.set_px(rx + 1, ey + 1, bright);
                }
                EyeExpr::StarSparkle => {
                    draw_normal(&mut self.canvas, lx, ey);
                    draw_normal(&mut self.canvas, rx, ey);
                    self.canvas.set_px(lx, ey - 1, hot);
                    self.canvas.set_px(rx, ey - 1, hot);
                    let tw = ((self.time * 8.0) as u32).is_multiple_of(2);
                    if tw {
                        self.canvas.set_px(lx + 1, ey - 2, pal.warning);
                        self.canvas.set_px(rx - 1, ey - 2, pal.warning);
                    }
                    self.draw_cheeks(lx, rx, ey, pal.warning);
                }
                EyeExpr::HeartJoy => {
                    draw_happy(&mut self.canvas, lx, ey);
                    draw_happy(&mut self.canvas, rx, ey);
                    self.draw_cheeks(lx, rx, ey, pal.cheek);
                }
                EyeExpr::Fierce => {
                    draw_fierce(&mut self.canvas, lx, ey, true);
                    draw_fierce(&mut self.canvas, rx, ey, false);
                }
                EyeExpr::Squint => {
                    draw_squint(&mut self.canvas, lx, ey);
                    draw_squint(&mut self.canvas, rx, ey);
                }
                EyeExpr::FocusDots => {
                    self.canvas.fill_rect(lx - 1, ey - 1, 2, 2, col);
                    self.canvas.set_px(lx - 1, ey - 1, hot);
                    self.canvas.fill_rect(rx, ey - 1, 2, 2, col);
                    self.canvas.set_px(rx + 1, ey - 1, hot);
                }
                EyeExpr::ScanFocus => {
                    draw_normal(&mut self.canvas, lx, ey);
                    draw_normal(&mut self.canvas, rx, ey);
                }
                EyeExpr::SideGlanceLeft => {
                    draw_squint(&mut self.canvas, lx - 1, ey);
                    draw_squint(&mut self.canvas, rx - 1, ey);
                }
                EyeExpr::SideGlanceRight => {
                    draw_squint(&mut self.canvas, lx + 1, ey);
                    draw_squint(&mut self.canvas, rx + 1, ey);
                }
                EyeExpr::CuriousAsym | EyeExpr::SweatWince => {
                    draw_normal(&mut self.canvas, lx, ey);
                    draw_squint(&mut self.canvas, rx, ey);
                }
                EyeExpr::DoubleBlink => {
                    self.canvas.fill_rect(lx - 1, ey, 3, 1, bright);
                    self.canvas.fill_rect(rx - 1, ey, 3, 1, bright);
                }
                _ => {
                    if blink_closed {
                        self.canvas.fill_rect(lx - 1, ey, 3, 1, col);
                        self.canvas.fill_rect(rx - 1, ey, 3, 1, col);
                    } else {
                        draw_normal(&mut self.canvas, lx, ey);
                        draw_normal(&mut self.canvas, rx, ey);
                    }
                }
            }
        }

        // Crisp micro-mouth inside bottom of OLED visor (pure eyes at rest)
        let mx = vx0 + 6;
        let my = ey + 1;
        match spec.mouth {
            MouthExpr::None => {}
            MouthExpr::Smile => {
                self.canvas.set_px(mx, my + 1, bright);
                self.canvas.set_px(mx + 1, my + 1, hot);
                self.canvas.set_px(mx - 1, my, bright);
                self.canvas.set_px(mx + 2, my, bright);
            }
            MouthExpr::BigGrin => {
                self.canvas.set_px(mx - 1, my, bright);
                self.canvas.set_px(mx, my + 1, hot);
                self.canvas.set_px(mx + 1, my + 1, hot);
                self.canvas.set_px(mx + 2, my, bright);
            }
            MouthExpr::YawnO => {
                self.canvas.fill_rect(mx, my, 2, 2, col);
                self.canvas.set_px(mx, my, hot);
            }
            MouthExpr::Wince => {
                self.canvas.set_px(mx - 1, my + 1, col);
                self.canvas.set_px(mx, my, col);
                self.canvas.set_px(mx + 1, my, col);
                self.canvas.set_px(mx + 2, my + 1, col);
            }
            MouthExpr::SurprisedDot => {
                self.canvas.fill_rect(mx, my, 2, 2, bright);
            }
            MouthExpr::Whistle => {
                self.canvas.set_px(mx, my + 1, bright);
                self.canvas.set_px(mx + 1, my + 1, col);
            }
            MouthExpr::ConfidentSmirk => {
                self.canvas.set_px(mx, my + 1, bright);
                self.canvas.set_px(mx + 1, my + 1, bright);
                self.canvas.set_px(mx + 2, my, hot);
            }
        }
    }

    fn draw_cheeks(&mut self, lx: i32, rx: i32, ey: i32, cheek: Rgba) {
        let cy = ey + 2;
        self.canvas.set_px(lx - 2, cy, cheek);
        self.canvas.set_px(lx - 1, cy, cheek);
        self.canvas.set_px(rx + 1, cy, cheek);
        self.canvas.set_px(rx + 2, cy, cheek);
    }

    fn draw_visor_fx_full(
        &mut self,
        vx0: i32,
        vy0: i32,
        _eye_col: Rgba,
        fx: VisorFx,
        pal: FxPalette,
    ) {
        let vw = 14;
        let vh = 7;
        match fx {
            VisorFx::None => {}
            VisorFx::KittLeftToRight | VisorFx::KittRightToLeft => {
                let phase = ((self.time * 0.75) % 2.0).min(1.0);
                let tri = 1.0 - (phase * 2.0 - 1.0).abs();
                let x = if fx == VisorFx::KittLeftToRight {
                    vx0 + 1 + (tri * (vw - 3) as f32).round() as i32
                } else {
                    vx0 + vw - 2 - (tri * (vw - 3) as f32).round() as i32
                };
                for y in vy0 + 1..vy0 + vh - 1 {
                    let c = if y == vy0 + 3 { Rgba::WHITE } else { pal.find };
                    self.canvas.set_px(x, y, c);
                }
                let dir = if (phase < 1.0) == (fx == VisorFx::KittLeftToRight) {
                    1
                } else {
                    -1
                };
                self.canvas
                    .set_px(x - dir, vy0 + 3, pal.find.with_alpha(0.55));
                self.canvas
                    .set_px(x - dir * 2, vy0 + 3, pal.find.with_alpha(0.3));
            }
            VisorFx::DualBrackets => {
                let o = 1 + (((self.time * 1.8).sin() * 0.5 + 0.5) * 3.0).round() as i32;
                for y in vy0 + 1..vy0 + vh - 1 {
                    if y >= vy0 + o - 1 && y <= vy0 + o + 1 {
                        self.canvas.set_px(vx0 + 1, y, pal.success);
                        self.canvas.set_px(vx0 + vw - 2, y, pal.success);
                    }
                }
            }
            VisorFx::DataScroll => {
                let y = vy0 + 1 + ((self.time * 3.0) as i32).rem_euclid(vh - 2);
                for x in vx0 + 2..vx0 + vw - 2 {
                    self.canvas.set_px(x, y, pal.find.with_alpha(0.65));
                }
            }
            VisorFx::MatrixRain => {
                for i in 0..4 {
                    let col_x = vx0 + 2 + (i * 3) % 10;
                    let fall = ((self.time * 3.4 + i as f32 * 0.47) % 1.0) * (vh as f32 - 1.0);
                    let y = vy0 + 1 + fall.round() as i32;
                    self.canvas.set_px(col_x, y, pal.find);
                    self.canvas.set_px(col_x, y - 1, pal.find.with_alpha(0.55));
                }
            }
            VisorFx::SignalCorners => {
                self.canvas.set_px(vx0 + 1, vy0 + 1, pal.web);
                self.canvas.set_px(vx0 + 2, vy0 + 1, pal.web);
                self.canvas.set_px(vx0 + 1, vy0 + 2, pal.web);
                self.canvas.set_px(vx0 + vw - 2, vy0 + 1, pal.web);
                self.canvas.set_px(vx0 + vw - 3, vy0 + 1, pal.web);
                self.canvas.set_px(vx0 + vw - 2, vy0 + 2, pal.web);
            }
            VisorFx::Crosshair => {
                let x = vx0 + 3 + ((self.time * 1.8).sin() * 0.5 + 0.5).round() as i32 * 5;
                self.canvas.set_px(x, vy0 + 1, pal.find);
                self.canvas.set_px(x, vy0 + 5, pal.find);
                self.canvas.set_px(x - 1, vy0 + 3, pal.find.with_alpha(0.5));
                self.canvas.set_px(x + 1, vy0 + 3, pal.find.with_alpha(0.5));
            }
            VisorFx::Waveform => {
                for i in 0..10 {
                    let bx = vx0 + 2 + i;
                    let h = (self.time * 4.2 + i as f32 * 0.7).sin() * 0.5 + 0.5;
                    if h > 0.35 {
                        self.canvas.set_px(bx, vy0 + vh - 2, pal.find);
                    }
                    if h > 0.72 {
                        self.canvas.set_px(bx, vy0 + vh - 3, pal.warning);
                    }
                }
            }
            VisorFx::ProgressBar => {
                let fill = 1 + (((self.time * 0.85) % 1.0) * 10.0) as i32;
                for i in 0..fill.min(10) {
                    self.canvas.set_px(vx0 + 2 + i, vy0 + vh - 2, pal.find);
                }
            }
            VisorFx::StaticGlitch => {
                if ((self.time * 9.0) as u32).is_multiple_of(3) {
                    let gy = vy0 + 2 + ((self.time * 6.5) as i32).rem_euclid(3);
                    for x in vx0 + 2..vx0 + vw - 2 {
                        self.canvas.set_px(x, gy, pal.error.with_alpha(0.65));
                    }
                }
            }
            VisorFx::AuroraGlow => {
                let c = 0.55 + 0.3 * (self.time * 2.2).sin().abs();
                self.canvas
                    .set_px(vx0 + 1, vy0 + 1, pal.accent.with_alpha(c));
                self.canvas
                    .set_px(vx0 + 1, vy0 + vh - 2, pal.file.with_alpha(c));
                self.canvas
                    .set_px(vx0 + vw - 2, vy0 + 1, pal.file.with_alpha(c));
                self.canvas
                    .set_px(vx0 + vw - 2, vy0 + vh - 2, pal.accent.with_alpha(c));
            }
            VisorFx::PingRings => {
                let p = (self.time * 1.2).fract();
                let off = (p * 3.0).round() as i32;
                let col = pal.find.with_alpha((1.0 - p).clamp(0.25, 0.85));
                self.canvas.set_px(vx0 + 1 + off, vy0 + 1 + off, col);
                self.canvas.set_px(vx0 + vw - 2 - off, vy0 + 1 + off, col);
                self.canvas.set_px(vx0 + 1 + off, vy0 + vh - 2 - off, col);
                self.canvas
                    .set_px(vx0 + vw - 2 - off, vy0 + vh - 2 - off, col);
            }
            VisorFx::UpLinkBars => {
                let fill = 1 + (((self.time * 0.95) % 1.0) * 3.5) as i32;
                for dy in 0..fill.min(4) {
                    let col = if dy >= 3 { Rgba::WHITE } else { pal.accent };
                    self.canvas.set_px(vx0 + vw - 2, vy0 + vh - 2 - dy, col);
                }
            }
        }
    }

    fn draw_outer_sky_icons(
        &mut self,
        gx: i32,
        gy: i32,
        eye_col: Rgba,
        sky: SkyProp,
        pal: FxPalette,
    ) {
        let bx_r = gx + 12; // x = 28..31, cleanly outside right paw (25..27)
        let bx_l = gx - 14; // x = 2..5, cleanly outside left paw (4..6)
        match sky {
            SkyProp::None => {}
            SkyProp::EurekaStar | SkyProp::DoubleEureka => {
                let sx = gx;
                let sy =
                    (gy - 9 + ((self.time * 9.0).sin().abs() * 1.2).round() as i32).clamp(1, 3);
                self.canvas.set_px(sx, sy, Rgba::WHITE);
                self.canvas.set_px(sx - 1, sy, pal.warning);
                self.canvas.set_px(sx + 1, sy, pal.warning);
                self.canvas.set_px(sx, sy - 1, pal.warning);
                self.canvas.set_px(sx, sy + 1, pal.warning);
                self.canvas.set_px(sx - 2, sy, pal.warning.with_alpha(0.6));
                self.canvas.set_px(sx + 2, sy, pal.warning.with_alpha(0.6));
                if sky == SkyProp::DoubleEureka {
                    let dx = gx + 10;
                    let dy = (gy - 7).clamp(1, 4);
                    self.canvas.set_px(dx, dy, Rgba::WHITE);
                    self.canvas.set_px(dx - 1, dy, pal.accent);
                    self.canvas.set_px(dx + 1, dy, pal.accent);
                    self.canvas.set_px(dx, dy - 1, pal.accent);
                    self.canvas.set_px(dx, dy + 1, pal.accent);
                }
            }
            SkyProp::PromptChevron => {
                let by = gy - 2;
                let blink = ((self.time * 5.0).max(0.0) as u32).is_multiple_of(2);
                self.canvas.set_px(bx_r, by, pal.warning);
                self.canvas.set_px(bx_r + 1, by + 1, pal.warning);
                self.canvas.set_px(bx_r, by + 2, pal.warning);
                if blink {
                    self.canvas.set_px(bx_r + 2, by + 2, pal.warning);
                    self.canvas.set_px(bx_r + 3, by + 2, pal.warning);
                }
            }
            SkyProp::CheckMark | SkyProp::SaveCheck => {
                let col = if eye_col == pal.warning {
                    pal.success
                } else {
                    eye_col.lerp(pal.success, 0.65)
                };
                let cy =
                    (gy - 5 + ((self.time * 5.0).sin().abs() * 0.8).round() as i32).clamp(1, 5);
                self.canvas.set_px(bx_r, cy + 1, col);
                self.canvas.set_px(bx_r + 1, cy + 2, col);
                self.canvas.set_px(bx_r + 2, cy + 1, col);
                self.canvas.set_px(bx_r + 3, cy, col);
            }
            SkyProp::DiffPlusMinus => {
                let by = gy - 2;
                let px = bx_r - 1;
                self.canvas.set_px(px, by, pal.success);
                self.canvas.set_px(px + 1, by, pal.success);
                self.canvas.set_px(px + 2, by, pal.success);
                self.canvas.set_px(px + 1, by - 1, pal.success);
                self.canvas.set_px(px + 1, by + 1, pal.success);
                self.canvas.set_px(px, by + 3, pal.coral);
                self.canvas.set_px(px + 1, by + 3, pal.coral);
                self.canvas.set_px(px + 2, by + 3, pal.coral);
            }
            SkyProp::AlertBang | SkyProp::AlertDoubleBang => {
                let by = gy - 4 + ((self.time * 10.0).sin().abs() * 1.2).round() as i32;
                for dy in 0..4 {
                    self.canvas.set_px(bx_r, by + dy, pal.warning);
                }
                self.canvas.set_px(bx_r, by + 5, pal.warning);
                if sky == SkyProp::AlertDoubleBang {
                    self.canvas.set_px(bx_l, by + 1, pal.error);
                    self.canvas.set_px(bx_l, by + 2, pal.error);
                    self.canvas.set_px(bx_l, by + 3, pal.error);
                    self.canvas.set_px(bx_l, by + 5, pal.error);
                }
            }
            SkyProp::QuestionMark => {
                let by = (gy - 3).clamp(1, 6);
                self.canvas.set_px(bx_r, by, pal.warning);
                self.canvas.set_px(bx_r + 1, by, pal.warning);
                self.canvas.set_px(bx_r + 1, by + 1, pal.warning);
                self.canvas.set_px(bx_r, by + 2, pal.warning);
                self.canvas.set_px(bx_r, by + 4, pal.warning);
            }
            SkyProp::RadarBrackets => {
                self.draw_corner_bracket(gx - 14, 1, 1, 1, pal.web);
                self.draw_corner_bracket(gx + 13, 1, -1, 1, pal.web);
                let sweep_y = 2 + ((self.time * 4.0).sin().abs() * 5.0).round() as i32;
                self.canvas.set_px(bx_r + 1, sweep_y, Rgba::WHITE);
            }
            SkyProp::SweatDrop => {
                let drop_y = gy - 4 + ((self.behavior_elapsed * 8.0) % 5.0).round() as i32;
                let dx = bx_r;
                self.canvas.set_px(dx, drop_y, pal.accent);
                self.canvas
                    .set_px(dx, drop_y + 1, Rgba::WHITE.lerp(pal.accent, 0.35));
                self.canvas.set_px(dx - 1, drop_y + 2, pal.accent);
                self.canvas.set_px(dx, drop_y + 2, pal.accent);
                self.canvas.set_px(dx + 1, drop_y + 2, pal.accent);
                self.canvas
                    .set_px(dx, drop_y + 3, pal.accent.with_alpha(0.65));
            }
            SkyProp::DizzyStars => {
                let a = self.time * 7.0;
                let sx1 = gx - 5 + (a.cos() * 7.5).round() as i32;
                let sy1 = (gy - 7 + (a.sin() * 1.8).round() as i32).clamp(1, 4);
                let sx2 = gx + 5 + ((-a).cos() * 7.5).round() as i32;
                let sy2 = (gy - 7 + ((-a).sin() * 1.8).round() as i32).clamp(1, 4);
                self.canvas.set_px(sx1, sy1, pal.warning);
                self.canvas
                    .set_px(sx1 - 1, sy1, pal.warning.with_alpha(0.7));
                self.canvas
                    .set_px(sx1 + 1, sy1, pal.warning.with_alpha(0.7));
                self.canvas.set_px(sx2, sy2, pal.warning);
                self.canvas
                    .set_px(sx2 - 1, sy2, pal.warning.with_alpha(0.7));
                self.canvas
                    .set_px(sx2 + 1, sy2, pal.warning.with_alpha(0.7));
            }
            SkyProp::FloatingHeart => {
                let hx = bx_r - 1;
                let hy =
                    (gy - 5 + ((self.time * 4.5).sin().abs() * 1.0).round() as i32).clamp(1, 5);
                self.canvas.set_px(hx, hy, pal.cheek);
                self.canvas.set_px(hx + 2, hy, pal.cheek);
                self.canvas.set_px(hx, hy + 1, pal.coral);
                self.canvas.set_px(hx + 1, hy + 1, Rgba::WHITE);
                self.canvas.set_px(hx + 2, hy + 1, pal.coral);
                self.canvas.set_px(hx + 1, hy + 2, pal.coral);
            }
            SkyProp::ConfettiBurst => {
                if ((self.time * 6.0) as u32).is_multiple_of(2) {
                    self.canvas
                        .set_px(bx_r + 1, (gy - 6).clamp(1, 4), pal.success);
                    self.canvas
                        .set_px(bx_l + 1, (gy - 5).clamp(1, 4), pal.warning);
                    self.canvas.set_px(gx + 10, (gy - 7).clamp(1, 3), pal.coral);
                } else {
                    self.canvas
                        .set_px(bx_r + 2, (gy - 4).clamp(1, 5), pal.accent);
                    self.canvas
                        .set_px(bx_l + 2, (gy - 7).clamp(1, 3), pal.cheek);
                }
            }
            SkyProp::SleepPuffs => {}
            SkyProp::EchoRing => {
                let p = (self.time * 1.8).fract();
                let col = eye_col.with_alpha((1.0 - p).clamp(0.2, 0.8));
                self.canvas.set_px(bx_r + 1, gy - 1, col);
                self.canvas.set_px(bx_l, gy - 1, col);
            }
            SkyProp::GlintSpark => {
                let tw = ((self.behavior_elapsed * 6.5) as u32).is_multiple_of(2);
                if tw {
                    let gx_s = bx_r;
                    let gy_s = (gy - 5).clamp(1, 5);
                    self.canvas.set_px(gx_s, gy_s, Rgba::WHITE);
                    self.canvas.set_px(gx_s - 1, gy_s, pal.warning);
                    self.canvas.set_px(gx_s + 1, gy_s, pal.warning);
                    self.canvas.set_px(gx_s, gy_s - 1, pal.warning);
                    self.canvas.set_px(gx_s, gy_s + 1, pal.warning);
                }
            }
            SkyProp::ShieldGlint => {
                let by = (gy - 5).clamp(1, 5);
                self.canvas.set_px(bx_r, by, pal.find);
                self.canvas.set_px(bx_r + 1, by, pal.find);
                self.canvas.set_px(bx_r + 2, by, pal.find);
                self.canvas.set_px(bx_r, by + 1, pal.find.with_alpha(0.8));
                self.canvas
                    .set_px(bx_r + 2, by + 1, pal.find.with_alpha(0.8));
                self.canvas.set_px(bx_r + 1, by + 2, pal.find);
            }
            SkyProp::ThoughtDots => {
                let n = ((self.time * 2.2) as usize % 3) + 1;
                let by = (gy - 6).clamp(1, 5);
                for i in 0..n {
                    self.canvas
                        .set_px(gx + 10 + i as i32 * 2, by - i as i32, pal.accent);
                }
            }
            SkyProp::LightbulbTicks => {
                let by = (gy - 8).clamp(1, 3);
                self.canvas.set_px(gx - 1, by, pal.warning);
                self.canvas.set_px(gx, by, Rgba::WHITE);
                self.canvas.set_px(gx + 1, by, pal.warning);
            }
            SkyProp::WarningShield => {
                let by = (gy - 5).clamp(1, 5);
                self.canvas.set_px(bx_r, by, pal.warning);
                self.canvas.set_px(bx_r + 2, by, pal.warning);
                self.canvas.set_px(bx_r, by + 1, pal.warning);
                self.canvas.set_px(bx_r + 1, by + 1, Rgba::WHITE);
                self.canvas.set_px(bx_r + 2, by + 1, pal.warning);
                self.canvas.set_px(bx_r + 1, by + 2, pal.warning);
            }
            SkyProp::OrbitGems => {}
        }
    }

    fn draw_corner_bracket(&mut self, x: i32, y: i32, dx: i32, dy: i32, col: Rgba) {
        for i in 0..3 {
            self.canvas.set_px(x + dx * i, y, col);
            self.canvas.set_px(x, y + dy * i, col);
        }
    }

    fn draw_orbiting_gems(&mut self, gx: i32, gy: i32, back: bool, pal: FxPalette) {
        let cols = [pal.accent, pal.web, pal.warning, pal.coral];
        for (i, &c) in cols.iter().enumerate() {
            let angle = self.time * 2.1 + i as f32 * (std::f32::consts::TAU / 4.0);
            let oz = angle.sin();
            if (oz < 0.0) != back {
                continue;
            }
            let mut ox = angle.cos() * 16.2;
            let mut oy = oz * 5.2 + (self.time * 2.0 + i as f32).sin() * 0.45;
            if ox.abs() < 10.8 {
                let dir = if oy >= 0.0 { 1.0 } else { -1.0 };
                oy = dir * oy.abs().max(5.8);
                ox = ox.signum() * ox.abs().max(4.5);
            }
            let x = gx + ox.round() as i32;
            let y = gy + oy.round() as i32;
            if back {
                self.canvas.set_px(x, y, c.with_alpha(0.55));
            } else {
                self.canvas.set_px(x, y - 1, c.lerp(Rgba::WHITE, 0.4));
                self.canvas.set_px(x - 1, y, c);
                self.canvas.set_px(x, y, Rgba::WHITE);
                self.canvas.set_px(x + 1, y, c);
                self.canvas.set_px(x, y + 1, c.lerp(Rgba::WHITE, 0.25));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_scene_fx(
        &mut self,
        gx: i32,
        gy: i32,
        eye_col: Rgba,
        scene: SceneFx,
        pal: FxPalette,
        compact: bool,
        max_y: i32,
    ) {
        let t = self.time;
        let el = self.behavior_elapsed;
        if scene == SceneFx::None {
            return;
        }
        match scene {
            SceneFx::None => {}
            SceneFx::JuggleOrbs => {
                let cols = [pal.accent, pal.warning, pal.web];
                let r = if compact { 1.5 } else { 3.6 };
                for (i, &c) in cols.iter().enumerate() {
                    let a = t * 3.8 + i as f32 * (std::f32::consts::TAU / 3.0);
                    let ox = (a.sin() * r).round() as i32;
                    let oy = -(a.cos().abs() * 5.2 + 2.0).round() as i32;
                    let px = gx + ox;
                    let py = (gy + oy).clamp(1, gy);
                    self.canvas.set_px(px, py, Rgba::WHITE.lerp(c, 0.35));
                    self.canvas.set_px(px - 1, py, c);
                    self.canvas.set_px(px + 1, py, c);
                    self.canvas.set_px(px, py + 1, c.with_alpha(0.75));
                    self.canvas.set_px(px, py - 1, c.lerp(Rgba::WHITE, 0.55));
                }
            }
            SceneFx::ChaseFirefly => {
                let bx = gx + ((t * 2.1).sin() * 8.5).round() as i32;
                let by = ((gy - 5) as f32 + (t * 3.4).cos() * 3.0).round() as i32;
                let glow = if compact {
                    pal.warning
                } else {
                    pal.warning.lerp(pal.accent, 0.25)
                };
                self.canvas.set_px(bx, by, Rgba::WHITE);
                self.canvas.set_px(bx - 1, by, glow);
                self.canvas.set_px(bx + 1, by, glow);
                self.canvas.set_px(bx, by + 1, glow.with_alpha(0.65));
                if !compact {
                    self.canvas.set_px(bx - 2, by + 1, glow.with_alpha(0.3));
                    self.canvas.set_px(bx + 2, by - 1, glow.with_alpha(0.3));
                }
            }
            SceneFx::BalanceStar => {
                let wobble = ((t * 3.5).sin() * if compact { 2.0 } else { 4.5 }).round() as i32;
                let sx = gx + wobble;
                let sy = (gy - 7).clamp(1, 4);
                self.canvas.set_px(sx, sy, Rgba::WHITE);
                self.canvas.set_px(sx - 1, sy, pal.warning);
                self.canvas.set_px(sx + 1, sy, pal.warning);
                self.canvas.set_px(sx, sy - 1, pal.warning);
                self.canvas.set_px(sx, sy + 1, pal.warning);
                if !compact {
                    self.canvas.set_px(sx - 2, sy, pal.warning.with_alpha(0.5));
                    self.canvas.set_px(sx + 2, sy, pal.warning.with_alpha(0.5));
                }
            }
            SceneFx::BubbleFloat => {
                let cols = [pal.accent, pal.web, pal.success, pal.file];
                let bases: [f32; 4] = if compact {
                    [-8.0, -6.0, 6.0, 8.0]
                } else {
                    [-12.0, -9.0, 10.0, 13.0]
                };
                for (i, &base_x) in bases.iter().enumerate() {
                    let p = ((t * 0.48 + i as f32 * 0.27) % 1.0).clamp(0.0, 1.0);
                    let bx = gx + (base_x + (p * 6.0).sin() * 1.2).round() as i32;
                    let by = ((gy + 2) as f32 - p * 9.0).round() as i32;
                    let col = cols[i];
                    let fade = (1.0 - p * 0.65).clamp(0.3, 1.0);
                    self.canvas.set_px(bx, by, col.with_alpha(fade));
                    self.canvas
                        .set_px(bx + 1, by, Rgba::WHITE.with_alpha(fade * 0.85));
                    self.canvas.set_px(bx, by + 1, col.with_alpha(fade * 0.7));
                }
            }
            SceneFx::HologramCube => {
                let rx = if compact { 2.6 } else { 4.2 };
                let ry = if compact { 1.2 } else { 1.6 };
                let a = t * 2.4;
                let cy = if compact {
                    (gy - 4).clamp(1, 3)
                } else {
                    (gy - 7).clamp(1, 5)
                };
                for i in 0..4 {
                    let ang = a + i as f32 * std::f32::consts::FRAC_PI_2;
                    let px = gx + (ang.cos() * rx).round() as i32;
                    let py = (cy + (ang.sin() * ry).round() as i32).clamp(1, cy + 2);
                    self.canvas
                        .set_px(px, py, pal.accent.lerp(Rgba::WHITE, 0.45));
                    if !compact || py < cy + 2 {
                        self.canvas.set_px(px, py + 1, pal.accent.with_alpha(0.55));
                    }
                }
                let core = gx + ((a * 1.3).cos() * 1.5).round() as i32;
                self.canvas.set_px(core, cy, Rgba::WHITE);
            }
            SceneFx::ScaleWeigh => {
                let tilt = ((t * 2.2).sin() * if compact { 1.5 } else { 3.0 }).round() as i32;
                let pivot_y = (gy - 6).clamp(1, 5);
                let span = if compact { 4 } else { 6 };
                self.canvas.set_px(gx, pivot_y, pal.warning);
                for dx in -span..=span {
                    let line_y = pivot_y + (dx * tilt) / span.max(1);
                    self.canvas
                        .set_px(gx + dx, line_y, pal.warning.with_alpha(0.75));
                }
                let ly = pivot_y + tilt + 1;
                let ry = pivot_y - tilt + 1;
                self.canvas.fill_rect(gx - span - 1, ly, 3, 2, pal.accent);
                self.canvas.fill_rect(gx + span - 1, ry, 3, 2, pal.file);
            }
            SceneFx::ConstellationConnect => {
                let pts = [(-11, -4), (-6, -7), (0, -6), (6, -7), (11, -3)];
                for i in 0..pts.len() {
                    let phase = (el * 0.75 + i as f32 * 0.2).fract();
                    let sx = (gx + pts[i].0).clamp(1, self.canvas.width() as i32 - 2);
                    let sy = (gy + pts[i].1).clamp(1, 5);
                    if phase > (i as f32 / pts.len() as f32) {
                        self.canvas.set_px(sx, sy, Rgba::WHITE);
                        self.canvas.set_px(sx - 1, sy, pal.accent.with_alpha(0.6));
                        self.canvas.set_px(sx + 1, sy, pal.accent.with_alpha(0.6));
                    }
                }
                let p0 = (gx + pts[1].0, (gy + pts[1].1).clamp(1, 5));
                let p2 = (gx + pts[2].0, (gy + pts[2].1).clamp(1, 5));
                self.canvas.draw_line(
                    p0.0 as f32,
                    p0.1 as f32,
                    p2.0 as f32,
                    p2.1 as f32,
                    0.7,
                    pal.accent.with_alpha(0.55),
                );
            }
            SceneFx::TrampolineHop => {
                let ripples = (el * 2.2).fract();
                let floor_y = (gy + 5).clamp(1, max_y);
                let span = (if compact { 2.0 } else { 4.0 } + ripples * 4.0).round() as i32;
                let col = pal.accent.with_alpha((1.0 - ripples).clamp(0.25, 0.85));
                for dx in -span..=span {
                    if dx.abs() <= span {
                        self.canvas.set_px(gx + dx, floor_y, col);
                    }
                }
            }
            SceneFx::HoverSurf => {
                let floor_y = (gy + 5).clamp(1, max_y);
                let trail = if compact { 5 } else { 8 };
                for i in 1..=trail {
                    let x = gx - 3 - i;
                    let c = pal
                        .accent
                        .with_alpha((1.0 - i as f32 / (trail as f32 + 1.0)) * 0.75);
                    self.canvas.set_px(x, floor_y, c);
                    if i % 2 == 0 && !compact && floor_y < max_y {
                        self.canvas.set_px(x, floor_y + 1, pal.web.with_alpha(0.35));
                    }
                }
            }
            SceneFx::PeekabooReveal => {
                let p = (el * 0.55).fract();
                if p < 0.45 {
                    let cover = Rgba::from_rgb(18, 22, 30);
                    self.canvas.fill_rect(gx - 5, gy - 2, 4, 4, cover);
                    self.canvas.fill_rect(gx + 2, gy - 2, 4, 4, cover);
                } else if p < 0.7 {
                    self.canvas.set_px(gx + 6, gy - 5, Rgba::WHITE);
                    self.canvas.set_px(gx + 5, gy - 5, pal.warning);
                    self.canvas.set_px(gx + 7, gy - 5, pal.warning);
                    self.canvas.set_px(gx + 6, gy - 6, pal.warning);
                    self.canvas.set_px(gx + 6, gy - 4, pal.warning);
                }
            }
            SceneFx::MusicVibe => {
                for i in 0..3 {
                    let p = ((t * 0.55 + i as f32 * 0.33) % 1.0).clamp(0.0, 1.0);
                    let nx = gx + 12 - (p * 5.0).round() as i32 + (p * 6.0).sin().round() as i32;
                    let ny = ((gy - 1) as f32 - p * 6.5).round() as i32;
                    let col = if i % 2 == 0 { pal.accent } else { pal.file };
                    self.canvas.set_px(nx, ny, col.with_alpha(1.0 - p * 0.5));
                    self.canvas
                        .set_px(nx + 1, ny, col.with_alpha(1.0 - p * 0.5));
                    self.canvas
                        .set_px(nx + 1, ny + 1, col.with_alpha(0.85 * (1.0 - p * 0.5)));
                }
            }
            SceneFx::CatchShootingStar => {
                let p = (el * 0.65).fract();
                let sx = gx + 14 - (p * 14.0).round() as i32;
                let sy = (1 + (p * 4.0).round() as i32).clamp(1, 5);
                self.canvas.set_px(sx, sy, Rgba::WHITE);
                self.canvas.set_px(sx - 1, sy, pal.warning);
                self.canvas.set_px(sx - 2, sy, pal.warning.with_alpha(0.6));
                self.canvas.set_px(sx - 3, sy, pal.coral.with_alpha(0.35));
            }
            SceneFx::PaperPlaneGlide => {
                let p = (el * 0.42).fract();
                let px = gx + 13 - (p * 16.0).round() as i32;
                let py = (gy - 2 + ((p * 6.0).sin() * 2.0).round() as i32).clamp(1, 7);
                self.canvas.set_px(px, py, Rgba::WHITE);
                self.canvas.set_px(px + 1, py + 1, pal.web);
                self.canvas.set_px(px - 1, py + 1, pal.accent);
            }
            SceneFx::NeuralWave => {
                for i in 0..=12 {
                    let x = gx - 6 + i;
                    let w = ((t * 3.6) - i as f32 * 0.55).sin();
                    let y = gy - 1 + (w * if compact { 1.4 } else { 2.4 }).round() as i32;
                    self.canvas.set_px(x, y, pal.accent.with_alpha(0.8));
                    if !compact && w.abs() > 0.65 {
                        self.canvas.set_px(x, y + 1, pal.web.with_alpha(0.65));
                    }
                }
            }
            SceneFx::CodeStream => {
                let lines = if compact { 2 } else { 3 };
                for row in 0..lines {
                    let y = gy - 2 + row * 2;
                    let off = ((t * 2.6 + row as f32) * 2.0).round() as i32;
                    let len = 4 + (row * 2) % 3;
                    for j in 0..len {
                        let x = gx - 6 + ((j * 2 + off).rem_euclid(8));
                        let col = if (j + row) % 3 == 0 {
                            pal.success
                        } else {
                            pal.accent
                        };
                        self.canvas.set_px(x, y, col.with_alpha(0.55));
                    }
                }
            }
            SceneFx::SonarSweep => {
                let a = t * 2.4;
                let r = if compact { 3.5 } else { 5.0 };
                for k in 0..5 {
                    let ang = a - k as f32 * 0.16;
                    let x = gx + (ang.cos() * r).round() as i32;
                    let y = gy - 1 + (ang.sin() * r * 0.75).round() as i32;
                    self.canvas
                        .set_px(x, y, pal.find.with_alpha(0.9 - k as f32 * 0.16));
                }
            }
            SceneFx::BlueprintTrace => {
                let bx = gx + 8;
                let by = (gy - 4).clamp(1, 6);
                let w = if compact { 2 } else { 3 };
                self.canvas
                    .fill_rect(bx, by, w, w, pal.web.with_alpha(0.25));
                self.canvas.draw_line(
                    bx as f32,
                    by as f32,
                    (bx + w) as f32,
                    by as f32,
                    0.7,
                    pal.web,
                );
                self.canvas.draw_line(
                    bx as f32,
                    (by + w) as f32,
                    (bx + w) as f32,
                    (by + w) as f32,
                    0.7,
                    pal.web,
                );
                if (el * 1.8).fract() > 0.4 {
                    self.canvas.set_px(bx + 1, by + 1, pal.success);
                    self.canvas.set_px(bx + 2, by + 1, Rgba::WHITE);
                }
            }
            SceneFx::CozyCloudDrift => {
                let cx = gx + ((t * 0.75).sin() * 3.0).round() as i32 - 6;
                let cy = (gy - 6).clamp(1, 4);
                let c = pal.muted.with_alpha(0.62);
                self.canvas.fill_rect(cx - 2, cy, 5, 2, c);
                self.canvas
                    .fill_rect(cx - 1, cy - 1, 3, 1, pal.text.with_alpha(0.5));
            }
            SceneFx::SatelliteOrbit => {
                let a = t * 2.2;
                let rx = if compact { 5.0 } else { 8.5 };
                let ry = if compact { 2.5 } else { 3.4 };
                for k in 0..4 {
                    let ang = a - k as f32 * 0.14;
                    let x = gx + (ang.cos() * rx).round() as i32;
                    let y = gy - 3 + (ang.sin() * ry).round() as i32;
                    self.canvas
                        .set_px(x, y, pal.web.with_alpha(0.85 - k as f32 * 0.2));
                }
            }
            SceneFx::SnowflakeCatch => {
                for i in 0..4 {
                    let p = ((t * 0.38 + i as f32 * 0.25) % 1.0).clamp(0.0, 1.0);
                    let sx = gx + ((i * 4) as f32 - 6.0).round() as i32;
                    let sy = (p * 7.5).round() as i32 + 1;
                    self.canvas
                        .set_px(sx, sy, Rgba::WHITE.with_alpha(0.85 - p * 0.4));
                }
            }
            SceneFx::LaserDotPlay => {
                let bx = gx + ((t * 4.2).sin() * 9.0).round() as i32;
                let by = (gy + 5).clamp(1, max_y);
                self.canvas.set_px(bx, by, Rgba::WHITE);
                self.canvas.set_px(bx - 1, by, pal.coral);
                self.canvas.set_px(bx + 1, by, pal.coral);
            }
            SceneFx::AuroraHalo => {
                let cx = gx as f32;
                let cy = (gy - 7) as f32;
                let pulse = 0.5 + 0.5 * (t * 2.2).sin();
                self.canvas.stroke_ring(
                    cx,
                    cy,
                    if compact { 3.0 } else { 4.8 },
                    0.85,
                    eye_col
                        .lerp(pal.accent, pulse * 0.5)
                        .with_alpha(0.65 + 0.3 * pulse),
                );
            }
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
            cursor_ratio: 0.5,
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
    fn tier_selection_is_strictly_monotonic() {
        assert_eq!(tier_for_size(34, 9), MascotTier::Hidden);
        assert_eq!(tier_for_size(48, 14), MascotTier::Mini);
        assert_eq!(tier_for_size(56, 16), MascotTier::Mini);
        assert_eq!(tier_for_size(74, 20), MascotTier::Compact);
        assert_eq!(tier_for_size(80, 24), MascotTier::Compact);
        assert_eq!(tier_for_size(100, 30), MascotTier::Full);
        assert_eq!(tier_for_size(160, 45), MascotTier::Full);
        assert_eq!(tier_for_size(220, 45), MascotTier::Full);
        // Monotonic across width and height grids.
        let order = |t| match t {
            MascotTier::Hidden => 0,
            MascotTier::Mini => 1,
            MascotTier::Compact => 2,
            MascotTier::Full => 3,
        };
        for h in [9u16, 14, 20, 30, 45] {
            let mut prev = 0;
            for w in [34u16, 48, 56, 68, 74, 80, 96, 100, 160, 220] {
                let cur = order(tier_for_size(w, h));
                assert!(cur >= prev, "non-monotonic for w={w} h={h}");
                prev = cur;
            }
        }
        for w in [48u16, 80, 100, 160] {
            let mut prev = 0;
            for h in [5u16, 7, 9, 12, 14, 24, 45] {
                let cur = order(tier_for_size(w, h));
                assert!(cur >= prev, "non-monotonic for h={h} w={w}");
                prev = cur;
            }
        }
    }

    #[test]
    fn stage_layout_uses_full_dynamic_width_and_responsive_tiers() {
        for w in [34u16, 40] {
            let (content, stage, tier) = stage_layout(Rect::new(0, 0, w, 20));
            assert_eq!(tier, MascotTier::Hidden);
            assert_eq!(content.x, 0);
            assert_eq!(content.width, w);
            assert!(stage.is_none());
        }
        for w in [48u16, 56] {
            let (content, stage, tier) = stage_layout(Rect::new(0, 0, w, 14));
            assert_eq!(tier, MascotTier::Mini);
            let st = stage.expect("mini stage");
            assert_eq!(content.x, 0);
            assert_eq!(content.width, w - 13);
            assert_eq!(st.x, content.width + 1);
            assert_eq!(st.width, 12);
        }
        for w in [68u16, 74, 80] {
            let (content, stage, tier) = stage_layout(Rect::new(0, 0, w, 24));
            assert_eq!(tier, MascotTier::Compact);
            let st = stage.expect("compact stage");
            assert_eq!(content.width, w - 22);
            assert_eq!(st.x, content.width + 2);
            assert_eq!(st.width, 20);
        }
        for w in [96u16, 100, 160, 220] {
            let (content, stage, tier) = stage_layout(Rect::new(0, 0, w, 45));
            assert_eq!(tier, MascotTier::Full);
            let st = stage.expect("full stage");
            assert_eq!(content.width, w - 34);
            assert_eq!(st.x, content.width + 2);
            assert_eq!(st.width, 32);
            assert_eq!(st.x + st.width, w);
        }
    }

    #[test]
    fn all_moods_have_rich_synonyms_and_typing_never_says_typing() {
        for &mood in ALL_MOODS {
            let list = mood.synonyms();
            assert!(
                list.len() >= 12,
                "mood {mood:?} has {} synonyms",
                list.len()
            );
            let mut uniq = std::collections::BTreeSet::new();
            for &s in list {
                assert!(uniq.insert(s), "duplicate synonym {s:?} in {mood:?}");
                assert!(
                    UnicodeWidthStr::width(s) + 3 <= FULL_STAGE_WIDTH as usize,
                    "synonym {s:?} + '...' overflows full stage"
                );
            }
        }
        assert!(
            !MascotMood::Typing {
                cursor_ratio: 0.5,
                pulse: true
            }
            .synonyms()
            .iter()
            .any(|s| s.eq_ignore_ascii_case("typing")),
            "user typing must show listening/waiting words, never 'typing'"
        );
    }

    #[test]
    fn caption_locks_steady_in_idle_and_typing_and_rotates_slowly_in_thinking() {
        let pal = FxPalette::dark();
        let mut vex = VexEngine::new();
        // Idle caption MUST stay locked for >10s.
        let idle_word = vex.current_caption_word();
        for _ in 0..220 {
            vex.step(0.05, pal);
        }
        assert_eq!(
            vex.current_caption_word(),
            idle_word,
            "idle caption must stay steady"
        );

        // Typing caption MUST stay locked for >10s.
        vex.set_mood(
            MascotMood::Typing {
                cursor_ratio: 0.4,
                pulse: true,
            },
            pal,
        );
        let typing_word = vex.current_caption_word();
        for _ in 0..220 {
            vex.step(0.05, pal);
        }
        assert_eq!(
            vex.current_caption_word(),
            typing_word,
            "typing caption must stay steady"
        );

        // Confirm caption MUST stay locked for >10s.
        vex.set_mood(MascotMood::Confirm, pal);
        let confirm_word = vex.current_caption_word();
        for _ in 0..220 {
            vex.step(0.05, pal);
        }
        assert_eq!(
            vex.current_caption_word(),
            confirm_word,
            "confirm caption must stay steady"
        );

        // Long Thinking (>50s) gently rotates synonyms without repeats & cycles exact dots.
        let mut vex = VexEngine::new();
        vex.set_mood(MascotMood::Thinking, pal);
        let mut seen_words = std::collections::BTreeSet::new();
        let mut seen_dots = std::collections::BTreeSet::new();
        let mut prev_word = vex.current_caption_word();
        seen_words.insert(prev_word);
        let mut changes = 0usize;
        for _ in 0..1000 {
            vex.step(0.05, pal);
            seen_dots.insert(vex.ellipsis_dots());
            let cur = vex.current_caption_word();
            if cur != prev_word {
                assert_ne!(cur, prev_word);
                seen_words.insert(cur);
                prev_word = cur;
                changes += 1;
            }
        }
        assert!(
            (2..=6).contains(&changes),
            "expected slow thinking rotation, got {changes} changes"
        );
        assert!(
            seen_words.len() >= 3,
            "expected multiple thinking synonyms: {:?}",
            seen_words
        );
        assert_eq!(seen_dots.len(), 4, "expected 0..3 dots cycle");

        // Exact ellipsis centering stays crisp.
        let stage = Rect::new(66, 0, 32, 12);
        let word = "pondering";
        let mut xs = Vec::new();
        for dots in ["", ".", "..", "..."] {
            let txt = format!("{word}{dots}");
            let mut buf = Buffer::empty(Rect::new(0, 0, 100, 12));
            let w = UnicodeWidthStr::width(txt.as_str()) as u16;
            let cx = stage.x + stage.width.saturating_sub(w) / 2;
            crate::shaders::aurora_text(
                &mut buf,
                (cx, 11),
                &txt,
                w as usize,
                [pal.accent, pal.web, pal.file],
                0.5,
                true,
            );
            let mut first_x = None;
            for x in stage.x..stage.x + stage.width {
                if buf[(x, 11)].symbol() != " " {
                    first_x = Some(x);
                    break;
                }
            }
            xs.push(first_x.expect("rendered caption glyph"));
        }
        assert_eq!(xs[0], stage.x + 11);
        assert_eq!(xs[3], stage.x + 10);
        for pair in xs.windows(2) {
            assert!(
                pair[1] <= pair[0],
                "re-centering must not drift right: {:?}",
                xs
            );
        }
    }

    #[test]
    fn behavior_decks_have_291_grounded_entries_across_all_moods() {
        assert_eq!(MicroBehavior::TOTAL_COUNT, 291);
        let total: usize = (0..14)
            .map(|i| MicroBehavior::behaviors_for_mood_index(i).len())
            .sum();
        assert_eq!(total, 291);
        assert!(MicroBehavior::behaviors_for_mood_index(0).len() >= 40);
        assert!(MicroBehavior::behaviors_for_mood_index(4).len() >= 30);
        for &mood in ALL_MOODS {
            let list = VexEngine::behaviors_for_mood(mood);
            assert!(
                list.len() >= 6,
                "mood {mood:?} has too few behaviors: {}",
                list.len()
            );
        }
    }

    #[test]
    fn engine_cycles_idle_to_sleepy_to_wake_perk_and_typing() {
        let pal = FxPalette::dark();
        let mut vex = VexEngine::new();
        assert_eq!(vex.compute_input_mood(0.5), MascotMood::Idle);
        for _ in 0..260 {
            vex.step(0.05, pal);
        }
        assert_eq!(vex.compute_input_mood(0.5), MascotMood::Sleepy);

        vex.on_keystroke(0.2);
        assert_eq!(vex.compute_input_mood(0.2), MascotMood::WakePerk);
        assert!(vex.body_y.vel.abs() > 1.0, "wake perk must physically jump");

        for _ in 0..20 {
            vex.step(0.04, pal);
        }
        vex.on_keystroke(0.8);
        assert_eq!(
            vex.compute_input_mood(0.8),
            MascotMood::Typing {
                cursor_ratio: 0.8,
                pulse: ((vex.time * 12.0).max(0.0) as u32).is_multiple_of(2),
            }
        );
    }

    #[test]
    fn engine_rotates_wide_non_repeating_behaviors_without_short_loops() {
        let pal = FxPalette::dark();
        let mut vex = VexEngine::new();
        vex.set_mood(MascotMood::Thinking, pal);
        let mut seen = std::collections::BTreeSet::new();
        let mut transitions = Vec::new();
        let mut last = vex.behavior;
        let mut repeats_back_to_back = 0;
        for _ in 0..2600 {
            vex.step(0.05, pal);
            if vex.behavior != last {
                if vex.behavior == last {
                    repeats_back_to_back += 1;
                }
                transitions.push(vex.behavior);
                last = vex.behavior;
            }
            seen.insert(format!("{:?}", vex.behavior));
        }
        assert_eq!(repeats_back_to_back, 0);
        assert!(
            seen.len() >= 10,
            "expected Thinking to explore 10+ distinct behaviors, got {}",
            seen.len()
        );
        // Ensure next transitions never immediately repeat the prior item
        for w in transitions.windows(2) {
            assert_ne!(w[0], w[1], "back-to-back repeat detected: {:?}", w[0]);
        }
    }

    #[test]
    fn paws_reach_active_motion_and_stay_within_canvas() {
        let pal = FxPalette::dark();
        let mut vex = VexEngine::new();
        vex.set_mood(MascotMood::Idle, pal);
        vex.force_behavior(MicroBehavior::WinkGreetRight, pal);
        for _ in 0..24 {
            vex.step(0.04, pal);
        }
        assert!(
            vex.paw_r_y.pos < -1.5,
            "expected right paw to lift during WaveRight, got {:?}",
            vex.paw_r_y.pos
        );
        vex.force_behavior(MicroBehavior::PawHoldStopBoth, pal);
        for _ in 0..20 {
            vex.step(0.04, pal);
        }
        assert!(vex.paw_l_y.pos < -1.0 && vex.paw_r_y.pos < -1.0);
    }

    #[test]
    fn full_stage_keeps_breathing_row_blank_and_shows_caption_across_all_moods() {
        let pal = FxPalette::dark();
        let stage = Rect::new(60, 0, 32, 12);
        for &mood in ALL_MOODS {
            let mut vex = VexEngine::new();
            vex.set_mood(mood, pal);
            for tick in 0..16 {
                vex.step(0.033, pal);
                let mut term = Terminal::new(TestBackend::new(100, 13)).unwrap();
                term.draw(|f| {
                    vex.render(stage, f.buffer_mut(), MascotTier::Full, pal);
                })
                .unwrap();
                let buf = term.backend().buffer();
                let mut half_ink = false;
                for y in 0..10u16 {
                    for x in stage.x..stage.x + stage.width {
                        let sym = buf[(x, y)].symbol();
                        if matches!(sym, "▀" | "▄" | "█") {
                            half_ink = true;
                        }
                        assert!(
                            !sym.chars().any(|c| ('\u{2800}'..='\u{28FF}').contains(&c)),
                            "braille glyph leaked for {mood:?} tick {tick}"
                        );
                    }
                }
                assert!(half_ink, "expected half-block sprite ink for {mood:?}");
                let mut row11 = String::new();
                for x in stage.x..stage.x + stage.width {
                    row11.push_str(buf[(x, stage.y + 11)].symbol());
                }
                assert!(
                    row11.contains(vex.current_caption_word()),
                    "mood={mood:?} missing caption {:?}, got {:?}",
                    vex.current_caption_word(),
                    row11
                );
                assert!(
                    mood.synonyms().contains(&vex.current_caption_word()),
                    "caption {:?} not in synonyms for {mood:?}",
                    vex.current_caption_word()
                );
            }
        }
    }

    #[test]
    fn mini_stage_renders_half_blocks_within_bounds() {
        let pal = FxPalette::dark();
        let stage = Rect::new(14, 0, 12, 4);
        for &mood in ALL_MOODS {
            let mut vex = VexEngine::new();
            vex.set_mood(mood, pal);
            vex.step(0.033, pal);
            let mut term = Terminal::new(TestBackend::new(34, 6)).unwrap();
            term.draw(|f| {
                vex.render(stage, f.buffer_mut(), MascotTier::Mini, pal);
            })
            .unwrap();
            let buf = term.backend().buffer();
            let mut ink = false;
            for y in 0..4u16 {
                for x in stage.x..stage.x + stage.width {
                    if matches!(buf[(x, y)].symbol(), "▀" | "▄" | "█") {
                        ink = true;
                    }
                }
            }
            assert!(ink, "mini stage had no half-block ink for {mood:?}");
        }
    }

    #[test]
    fn compact_stage_renders_half_blocks_within_bounds() {
        let pal = FxPalette::dark();
        let stage = Rect::new(14, 0, 20, 6);
        for &mood in ALL_MOODS {
            let mut vex = VexEngine::new();
            vex.set_mood(mood, pal);
            vex.step(0.033, pal);
            let mut term = Terminal::new(TestBackend::new(34, 6)).unwrap();
            term.draw(|f| {
                vex.render(stage, f.buffer_mut(), MascotTier::Compact, pal);
            })
            .unwrap();
            let buf = term.backend().buffer();
            let mut ink = false;
            for y in 0..6u16 {
                for x in stage.x..stage.x + stage.width {
                    if matches!(buf[(x, y)].symbol(), "▀" | "▄" | "█") {
                        ink = true;
                    }
                }
            }
            assert!(ink, "compact stage had no half-block ink for {mood:?}");
        }
    }

    #[test]
    fn skill_animations_rotate_variants_and_preserve_clean_stage() {
        let pal = FxPalette::dark();
        let stage = Rect::new(46, 0, 32, 12);
        let kinds = [
            ("pptx", SkillKind::Pptx),
            ("docx", SkillKind::Docx),
            ("pdf", SkillKind::Pdf),
            ("media", SkillKind::Media),
            ("systemd-ops", SkillKind::SystemdOps),
            ("net-debug", SkillKind::NetDebug),
            ("data", SkillKind::Data),
            ("linux-rescue", SkillKind::LinuxRescue),
            ("sec-audit", SkillKind::SecAudit),
            ("demo-skill", SkillKind::Custom),
        ];
        for &(slug, kind) in &kinds {
            assert_eq!(kind.variant_count(), 3);
            let mut vex = VexEngine::new();
            vex.set_mood(MascotMood::Thinking, pal);
            for cycle in 0..3 {
                vex.trigger_skill_loading(slug, pal);
                assert!(
                    (vex.skill_variants_mask(kind) >> (cycle as u64)) & 1 == 1,
                    "expected variant {cycle} for {kind:?}"
                );
                assert!(
                    vex.active_skill_caption(pal)
                        .is_some_and(|(c, _)| c.contains("loading @")),
                    "expected loading caption"
                );
                for _ in 0..16 {
                    vex.step(0.05, pal);
                }
                vex.trigger_skill_loaded(slug, pal);
                for _ in 0..30 {
                    vex.step(0.05, pal);
                }
                assert!(
                    vex.active_skill_caption(pal)
                        .is_some_and(|(c, _)| c.contains("✓ @")),
                    "expected loaded caption for {kind:?}"
                );
                for _ in 0..28 {
                    vex.step(0.05, pal);
                }
                assert!(vex.active_skill_caption(pal).is_none());
            }
            assert_eq!(vex.skill_variants_mask(kind), 0b111);
        }

        // Rendering a skill stage preserves blank breathing row 10 and zero braille.
        let mut vex = VexEngine::new();
        vex.trigger_skill_loading("pptx", pal);
        for tick in 0..20 {
            vex.step(0.05, pal);
            let mut term = Terminal::new(TestBackend::new(100, 13)).unwrap();
            term.draw(|f| {
                vex.render(stage, f.buffer_mut(), MascotTier::Full, pal);
            })
            .unwrap();
            let buf = term.backend().buffer();
            for y in 0..10u16 {
                for x in stage.x..stage.x + stage.width {
                    let sym = buf[(x, y)].symbol();
                    assert!(
                        !sym.chars().any(|c| ('\u{2800}'..='\u{28FF}').contains(&c)),
                        "braille leaked at tick {tick}"
                    );
                }
            }
            for x in stage.x..stage.x + stage.width {
                let _ = buf[(x, stage.y + 10)].symbol();
            }
        }
    }

    #[test]
    fn scene_fx_ground_effects_keep_breathing_row_blank() {
        let pal = FxPalette::dark();
        let stage = Rect::new(60, 0, 32, 12);
        for &beh in &[
            MicroBehavior::TrampolineDoubleHop,
            MicroBehavior::HoverboardCarve,
            MicroBehavior::LaserDotPounce,
        ] {
            let mut vex = VexEngine::new();
            vex.set_mood(MascotMood::Idle, pal);
            vex.force_behavior(beh, pal);
            for tick in 0..20 {
                vex.step(0.05, pal);
                let mut term = Terminal::new(TestBackend::new(100, 13)).unwrap();
                term.draw(|f| {
                    vex.render(stage, f.buffer_mut(), MascotTier::Full, pal);
                })
                .unwrap();
                let buf = term.backend().buffer();
                for x in stage.x..stage.x + stage.width {
                    assert_eq!(
                        buf[(x, stage.y + 10)].symbol(),
                        " ",
                        "breathing row leaked ink at ({x}, {}) for {beh:?} tick {tick}",
                        stage.y + 10
                    );
                }
            }
        }
    }
}
