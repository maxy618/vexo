use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use vexo_protocol::ToolBadge;

use crate::canvas::SubpixelCanvas;
use crate::color::{FxPalette, Rgba};
use crate::particles::{ParticleSystem, SparkBurst};
use crate::shaders::{aurora_text, mood_aurora, mood_color};
use crate::spring::{Rng, Spring};

pub const SLEEPY_AFTER_SECS: f32 = 12.0;
const WAKE_PERK_SECS: f32 = 0.65;
const TODO_FLASH_SECS: f32 = 0.85;
const TYPING_HOLD_SECS: f32 = 0.55;

const FULL_STAGE_WIDTH: u16 = 32;
const COMPACT_STAGE_WIDTH: u16 = 20;
const GUTTER_FULL: u16 = 2;
const GUTTER_COMPACT: u16 = 1;

pub const FULL_CANVAS_COLS: usize = 32;
pub const FULL_CANVAS_ROWS: usize = 10; // 20 subpixels tall
pub const COMPACT_CANVAS_COLS: usize = 20;
pub const COMPACT_CANVAS_ROWS: usize = 6; // 12 subpixels tall

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MascotTier {
    Full,
    Compact,
    Hidden,
}

pub fn tier_for_width(width: u16) -> MascotTier {
    if width >= 80 {
        MascotTier::Full
    } else if width >= 56 {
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
    if tier == MascotTier::Hidden || area.width <= stage_w + gutter + 14 {
        return (area, None, MascotTier::Hidden);
    }
    let left_w = area.width.saturating_sub(stage_w + gutter);
    let left = Rect::new(area.x, area.y, left_w, area.height);
    let right = Rect::new(area.x + left_w + gutter, area.y, stage_w, area.height);
    (left, Some(right), tier)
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
        match self {
            Self::Idle => "ready",
            Self::Typing { .. } => "typing",
            Self::WakePerk => "awake!",
            Self::Sleepy => "dozing",
            Self::Thinking => "thinking",
            Self::WebSearch => "radar",
            Self::SysSearch => "scanning",
            Self::RunningBash => "running",
            Self::EditingFile => "editing",
            Self::TodoPlan => "planning",
            Self::Confirm => "confirm",
            Self::Updating => "updating",
            Self::Celebrate => "done!",
            Self::Error => "oops",
        }
    }
}

/// Choreographed autonomous micro-behaviors (43 distinct states across 14 moods).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicroBehavior {
    CuriousLook,
    DoubleBlink,
    HappyBounce,
    EarWiggle,
    YawnStretch,
    WinkGreet,
    CursorTrack,
    ExcitedNod,
    CuriousTilt,
    RhythmBob,
    DeepDoze,
    SleepTwitch,
    SnorePuff,
    StartleJump,
    OrbitGems,
    IdeaSpark,
    DeepSquint,
    MatrixPulse,
    SonarSweep,
    SignalLock,
    SatelliteTrack,
    VisorLaser,
    DualTargetScan,
    DataStream,
    WeldSparks,
    TurboBoost,
    CheckPulse,
    DiffCraft,
    PrecisionStitch,
    SaveFlash,
    CheckJump,
    PlanNod,
    AlertPulse,
    CautiousGlance,
    ReadyHover,
    DataRain,
    UpgradeCharge,
    FireworksHop,
    SpinCheer,
    DoubleJumpStar,
    GlitchShudder,
    DizzySpiral,
    SweatDrop,
}

#[derive(Debug, Clone)]
pub struct VexEngine {
    pub time: f32,
    pub mood: MascotMood,
    pub behavior: MicroBehavior,
    behavior_elapsed: f32,
    behavior_dur: f32,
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
    paw_l: Spring,
    paw_r: Spring,
    shake_x: Spring,
    head_tilt: Spring,

    ring_cooldown: f32,
    spark_cooldown: f32,
    wisp_cooldown: f32,
    rain_cooldown: f32,
    zwisp_cooldown: f32,
    star_cooldown: f32,
    smoke_cooldown: f32,

    particles: ParticleSystem,
    rng: Rng,
    canvas: SubpixelCanvas,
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
            behavior: MicroBehavior::CuriousLook,
            behavior_elapsed: 0.0,
            behavior_dur: 1.85,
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
            look_target: (0.55, 0.0),
            typing_side: false,
            body_y: Spring::new(0.0, 160.0, 18.0),
            squash: Spring::new(0.0, 210.0, 17.0),
            ear_l: Spring::new(0.0, 260.0, 15.0),
            ear_r: Spring::new(0.0, 260.0, 15.0),
            gaze_x: Spring::new(0.0, 190.0, 21.0),
            gaze_y: Spring::new(0.0, 190.0, 21.0),
            antenna_x: Spring::new(0.0, 155.0, 14.0),
            antenna_y: Spring::new(0.0, 155.0, 14.0),
            paw_l: Spring::new(0.0, 200.0, 16.0),
            paw_r: Spring::new(0.0, 200.0, 16.0),
            shake_x: Spring::new(0.0, 420.0, 20.0),
            head_tilt: Spring::new(0.0, 190.0, 16.0),
            ring_cooldown: 0.2,
            spark_cooldown: 0.0,
            wisp_cooldown: 0.35,
            rain_cooldown: 0.0,
            zwisp_cooldown: 0.25,
            star_cooldown: 0.0,
            smoke_cooldown: 0.0,
            particles: ParticleSystem::new(),
            rng: Rng::new(0x56_45_58_33),
            canvas: SubpixelCanvas::new(FULL_CANVAS_COLS, FULL_CANVAS_ROWS * 2),
        }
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
            self.activate_behavior(MicroBehavior::StartleJump, FxPalette::dark());
        }
        self.typing_combo = self.typing_combo.saturating_add(1);
        if self.time >= self.wake_until && self.typing_combo == 6 {
            // Trigger an excited nod burst inside typing
            self.behavior = MicroBehavior::ExcitedNod;
            self.behavior_elapsed = 0.0;
            self.behavior_dur = 0.9;
            self.squash.impulse(0.45);
            self.body_y.impulse(-9.0);
        }
        self.typing_side = cursor_ratio >= 0.5;
    }

    pub fn notify_todo(&mut self) {
        self.todo_flash_until = self.time + TODO_FLASH_SECS;
        self.body_y.impulse(-15.0);
        self.squash.impulse(0.45);
        self.ear_l.impulse(-13.0);
        self.ear_r.impulse(-13.0);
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
        self.particles
            .spawn_text_tag(&mut self.rng, 24.5, 2.0, "✓", pal.success);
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
            Some(ToolBadge::Find | ToolBadge::Ctx | ToolBadge::Logs) => MascotMood::SysSearch,
            Some(ToolBadge::Bash) => MascotMood::RunningBash,
            Some(ToolBadge::File) => MascotMood::EditingFile,
            Some(ToolBadge::Todo) => MascotMood::TodoPlan,
            Some(ToolBadge::Finish) => MascotMood::Celebrate,
            None => MascotMood::Thinking,
        }
    }

    fn behaviors_for_mood(mood: MascotMood) -> &'static [MicroBehavior] {
        use MicroBehavior::*;
        match mood {
            MascotMood::Idle => &[
                CuriousLook,
                DoubleBlink,
                HappyBounce,
                EarWiggle,
                YawnStretch,
                WinkGreet,
            ],
            MascotMood::Typing { .. } => &[CursorTrack, ExcitedNod, CuriousTilt, RhythmBob],
            MascotMood::WakePerk => &[StartleJump],
            MascotMood::Sleepy => &[DeepDoze, SleepTwitch, SnorePuff],
            MascotMood::Thinking => &[OrbitGems, IdeaSpark, DeepSquint, MatrixPulse],
            MascotMood::WebSearch => &[SonarSweep, SignalLock, SatelliteTrack],
            MascotMood::SysSearch => &[VisorLaser, DualTargetScan, DataStream],
            MascotMood::RunningBash => &[WeldSparks, TurboBoost, CheckPulse],
            MascotMood::EditingFile => &[DiffCraft, PrecisionStitch, SaveFlash],
            MascotMood::TodoPlan => &[CheckJump, PlanNod],
            MascotMood::Confirm => &[AlertPulse, CautiousGlance, ReadyHover],
            MascotMood::Updating => &[DataRain, UpgradeCharge],
            MascotMood::Celebrate => &[FireworksHop, SpinCheer, DoubleJumpStar],
            MascotMood::Error => &[GlitchShudder, DizzySpiral, SweatDrop],
        }
    }

    fn behavior_duration(behavior: MicroBehavior) -> f32 {
        use MicroBehavior::*;
        match behavior {
            IdeaSpark => 1.45,
            DeepSquint => 1.85,
            MatrixPulse => 1.55,
            SignalLock => 1.35,
            DualTargetScan => 1.5,
            TurboBoost => 1.25,
            SpinCheer => 1.2,
            DoubleJumpStar => 1.15,
            SweatDrop => 1.65,
            DizzySpiral => 1.45,
            WinkGreet => 1.2,
            YawnStretch => 1.75,
            SnorePuff => 1.65,
            SaveFlash => 1.25,
            _ => 1.75,
        }
    }

    fn trigger_behavior_effect(&mut self, behavior: MicroBehavior, pal: FxPalette) {
        use MicroBehavior::*;
        let mc = mood_color(self.mood, pal);
        match behavior {
            HappyBounce | CheckJump => {
                self.body_y.impulse(-12.0);
                self.squash.impulse(0.35);
            }
            EarWiggle | CuriousTilt | PlanNod => {}
            DoubleBlink => {
                self.blink_phase = 0.11;
                self.double_blink = true;
            }
            YawnStretch => {
                self.squash.impulse(-0.38);
                self.body_y.impulse(-7.0);
                self.particles
                    .spawn_smoke(&mut self.rng, 22.0, 8.5, pal.muted.with_alpha(0.65));
                self.particles
                    .spawn_text_tag(&mut self.rng, 23.0, 3.0, "z", pal.muted);
            }
            WinkGreet => {
                self.ear_l.impulse(-14.0);
                self.body_y.impulse(-8.0);
                self.particles
                    .spawn_pixel_star(&mut self.rng, 24.5, 6.0, pal.accent, 0.85);
            }
            ExcitedNod => {
                self.squash.impulse(0.4);
                self.body_y.impulse(-8.0);
                self.particles
                    .spawn_pixel_star(&mut self.rng, 6.5, 5.5, pal.warning, 0.75);
            }
            SnorePuff => {
                self.particles
                    .spawn_smoke(&mut self.rng, 23.0, 12.0, pal.muted.with_alpha(0.65));
            }
            StartleJump => {
                self.body_y.impulse(-20.0);
                self.squash.impulse(0.5);
                self.ear_l.impulse(-15.0);
                self.ear_r.impulse(-15.0);
                self.particles
                    .spawn_ring(16.0, 11.0, 12.0, 0.8, 0.48, pal.warning);
                self.particles
                    .spawn_text_tag(&mut self.rng, 24.0, 1.5, "!", pal.warning);
            }
            OrbitGems => {
                self.body_y.impulse(-5.0);
            }
            IdeaSpark => {
                self.body_y.impulse(-16.0);
                self.squash.impulse(0.45);
                self.ear_l.impulse(-16.0);
                self.ear_r.impulse(-16.0);
                self.particles
                    .spawn_pixel_star(&mut self.rng, 16.0, 2.0, pal.warning, 1.05);
                self.particles
                    .spawn_pixel_star(&mut self.rng, 23.5, 5.0, pal.accent, 0.9);
                self.particles
                    .spawn_ring(16.0, 11.0, 12.0, 0.8, 0.45, pal.warning);
            }
            DeepSquint => {
                self.head_tilt.impulse(8.0);
            }
            MatrixPulse => {
                self.ring_cooldown = 0.0;
            }
            SonarSweep => {
                self.particles
                    .spawn_ring(16.0, 11.0, 13.0, 0.8, 0.65, pal.web);
            }
            SignalLock => {
                self.body_y.impulse(-6.0);
                self.particles
                    .spawn_pixel_star(&mut self.rng, 25.0, 6.0, pal.web, 0.9);
            }
            SatelliteTrack => {
                self.antenna_x.impulse(10.0);
            }
            VisorLaser => {
                self.ear_l.impulse(-8.0);
            }
            DualTargetScan => {
                self.antenna_y.impulse(-7.0);
            }
            DataStream => {
                self.particles
                    .spawn_ring(16.0, 11.0, 12.0, 0.8, 0.55, pal.find);
            }
            WeldSparks | TurboBoost | PrecisionStitch => {
                self.squash.impulse(0.35);
                self.spark_cooldown = 0.0;
            }
            CheckPulse => {
                self.body_y.impulse(-10.0);
                self.particles
                    .spawn_pixel_star(&mut self.rng, 24.5, 6.0, pal.success, 0.85);
            }
            DiffCraft => {
                self.spark_cooldown = 0.0;
            }
            SaveFlash => {
                self.body_y.impulse(-8.0);
                self.particles
                    .spawn_text_tag(&mut self.rng, 24.5, 4.0, "✓", pal.success);
                self.particles
                    .spawn_pixel_star(&mut self.rng, 24.5, 5.0, pal.success, 0.85);
            }
            AlertPulse => {
                self.body_y.impulse(-9.0);
                self.ear_l.impulse(-12.0);
                self.ear_r.impulse(-12.0);
                self.particles
                    .spawn_ring(16.0, 11.0, 12.0, 0.8, 0.45, pal.warning);
                self.particles
                    .spawn_text_tag(&mut self.rng, 24.0, 2.0, "!", pal.warning);
            }
            CautiousGlance => {
                self.head_tilt.impulse(-6.0);
            }
            ReadyHover => {
                self.body_y.impulse(-6.0);
            }
            UpgradeCharge => {
                self.particles
                    .spawn_ring(16.0, 11.0, 13.0, 0.8, 0.55, pal.accent);
            }
            FireworksHop => {
                self.body_y.impulse(-18.0);
                self.squash.impulse(0.55);
                self.ear_l.impulse(-15.0);
                self.ear_r.impulse(-15.0);
                self.particles
                    .spawn_ring(16.0, 11.0, 13.0, 0.85, 0.55, pal.success);
                self.particles.spawn_fireworks(
                    &mut self.rng,
                    16.0,
                    10.5,
                    18.5,
                    [pal.success, pal.warning, pal.coral, pal.accent],
                    14,
                );
            }
            SpinCheer => {
                self.body_y.impulse(-12.0);
                self.particles
                    .spawn_ring(16.0, 11.0, 13.0, 0.85, 0.55, pal.accent);
                self.particles.spawn_fireworks(
                    &mut self.rng,
                    16.0,
                    10.5,
                    18.5,
                    [pal.accent, pal.success, pal.warning, pal.cheek],
                    12,
                );
            }
            DoubleJumpStar => {
                self.body_y.impulse(-22.0);
                self.squash.impulse(0.62);
                self.particles
                    .spawn_pixel_star(&mut self.rng, 7.0, 4.0, pal.warning, 0.95);
                self.particles
                    .spawn_pixel_star(&mut self.rng, 25.0, 4.0, pal.success, 0.95);
                self.particles.spawn_fireworks(
                    &mut self.rng,
                    16.0,
                    10.0,
                    18.5,
                    [pal.success, pal.warning, pal.coral, pal.accent],
                    14,
                );
            }
            GlitchShudder | DizzySpiral => {
                self.shake_x.impulse(22.0);
                self.body_y.impulse(7.0);
                self.ear_l.impulse(12.0);
                self.ear_r.impulse(12.0);
                for _ in 0..4 {
                    let x = 16.0 + self.rng.range(-4.5, 4.5);
                    let life = self.rng.range(0.55, 0.95);
                    self.particles
                        .spawn_wisp(&mut self.rng, x, 6.0, pal.error, life);
                }
            }
            SweatDrop => {
                self.body_y.impulse(5.0);
                self.head_tilt.impulse(-7.0);
                self.particles
                    .spawn_smoke(&mut self.rng, 23.0, 15.0, pal.muted.with_alpha(0.55));
            }
            _ => {
                let _ = mc;
            }
        }
    }

    pub fn set_mood(&mut self, next: MascotMood, pal: FxPalette) {
        if self.mood_is_same_variant(next) {
            self.mood = next;
            return;
        }
        self.mood = next;
        self.typing_combo = 0;
        let first = Self::behaviors_for_mood(next)[0];
        self.activate_behavior(first, pal);
    }

    pub fn steer_mood(&mut self, next: MascotMood, pal: FxPalette) {
        if !self.mood_is_same_variant(next) {
            self.set_mood(next, pal);
        } else {
            self.mood = next;
        }
    }

    fn activate_behavior(&mut self, behavior: MicroBehavior, pal: FxPalette) {
        self.behavior = behavior;
        self.behavior_elapsed = 0.0;
        self.behavior_dur = Self::behavior_duration(behavior);
        self.trigger_behavior_effect(behavior, pal);
    }

    fn pick_next_behavior(&mut self, pal: FxPalette) {
        let list = Self::behaviors_for_mood(self.mood);
        if list.len() <= 1 {
            self.activate_behavior(list[0], pal);
            return;
        }
        let idx_raw = self.rng.range(0.0, list.len() as f32) as usize;
        let mut idx = idx_raw.min(list.len() - 1);
        if list[idx] == self.behavior {
            idx = (idx + 1) % list.len();
        }
        self.activate_behavior(list[idx], pal);
    }

    fn mood_is_same_variant(&self, next: MascotMood) -> bool {
        std::mem::discriminant(&self.mood) == std::mem::discriminant(&next)
    }

    pub fn step(&mut self, dt: f32, palette: FxPalette) {
        let d = dt.clamp(0.0, 0.05);
        if d <= 0.0 {
            return;
        }
        self.time += d;
        self.keystroke_glow = (self.keystroke_glow - d * 3.4).max(0.0);
        self.behavior_elapsed += d;

        if self.behavior_elapsed >= self.behavior_dur {
            self.pick_next_behavior(palette);
        }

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
                self.blink_timer = self.rng.range(2.4, 4.8);
            }
        }

        // Independent ear flicks & gaze targets
        self.ear_timer -= d;
        if self.ear_timer <= 0.0 {
            self.ear_timer = self.rng.range(1.0, 2.4);
            if self.rng.bool_with(0.5) {
                self.ear_l.impulse(-11.0);
            } else {
                self.ear_r.impulse(-11.0);
            }
        }
        self.look_timer -= d;
        if self.look_timer <= 0.0 {
            self.look_timer = self.rng.range(1.1, 2.2);
            self.look_target = match &self.mood {
                MascotMood::Idle | MascotMood::Sleepy => {
                    let r = self.rng.range(0.0, 1.0);
                    if r < 0.35 {
                        (-1.0, 0.0)
                    } else if r < 0.70 {
                        (1.0, 0.0)
                    } else if r < 0.85 {
                        (0.0, -1.0)
                    } else {
                        (0.0, 1.0)
                    }
                }
                MascotMood::Typing { cursor_ratio, .. } => {
                    let gx = (*cursor_ratio * 2.0 - 1.0).clamp(-1.0, 1.0) * 1.0;
                    (
                        gx,
                        if self.behavior == MicroBehavior::CuriousTilt {
                            -1.0
                        } else {
                            1.0
                        },
                    )
                }
                MascotMood::Thinking => {
                    let a = self.time * 2.1;
                    (a.cos() * 1.0, a.sin() * 0.7 - 0.3)
                }
                MascotMood::WebSearch => {
                    let a = self.time * 3.0;
                    (a.cos() * 1.0, a.sin() * 0.5)
                }
                MascotMood::SysSearch => ((self.time * 4.4).sin() * 1.0, 0.0),
                MascotMood::RunningBash => (0.4, 1.0),
                MascotMood::EditingFile => ((self.time * 2.8).sin() * 0.8, 0.7),
                MascotMood::TodoPlan | MascotMood::Celebrate => (0.0, -0.4),
                MascotMood::Confirm | MascotMood::WakePerk => (0.0, 0.0),
                MascotMood::Updating => (0.0, 1.0),
                MascotMood::Error => (self.rng.range(-1.0, 1.0), 0.5),
            };
        }

        // Behavior-specific motion targets
        let (ear_target, bob_target, tilt_target) = match (self.mood, self.behavior) {
            (MascotMood::Sleepy, _) | (_, MicroBehavior::DeepDoze) => (1.0, 1.45, 5.0),
            (_, MicroBehavior::SleepTwitch) => (0.45, 1.0, -4.0),
            (_, MicroBehavior::SnorePuff) => (1.0, 1.05 + 0.25 * (self.time * 2.2).sin(), 3.0),
            (MascotMood::Idle, MicroBehavior::HappyBounce) => {
                (-0.7, -(self.time * 6.0).sin().abs() * 1.25, 0.0)
            }
            (MascotMood::Idle, MicroBehavior::YawnStretch) => (-1.0, -0.4, 0.0),
            (MascotMood::Idle, MicroBehavior::CuriousTilt) => (-0.6, -0.3, -6.0),
            (MascotMood::Idle, MicroBehavior::WinkGreet) => {
                (-0.9, -(self.time * 5.2).sin().abs() * 0.8, -4.0)
            }
            (MascotMood::Thinking, MicroBehavior::IdeaSpark) => {
                (-1.0, -1.4 + (self.time * 9.0).sin() * 0.35, -5.0)
            }
            (MascotMood::Thinking, MicroBehavior::DeepSquint) => (0.25, 0.2, 6.0),
            (MascotMood::Thinking, MicroBehavior::MatrixPulse) => (-0.4, -0.4, 0.0),
            (MascotMood::WebSearch, _) => (-0.5, (self.time * 5.0).sin() * 0.65, 0.0),
            (MascotMood::RunningBash, MicroBehavior::TurboBoost) => {
                (-0.8, -0.8 + (self.time * 18.0).sin() * 0.35, 0.0)
            }
            (MascotMood::RunningBash, _) => (-0.35, (self.time * 15.0).sin() * 0.25, 0.0),
            (MascotMood::EditingFile, MicroBehavior::PrecisionStitch) => (-0.5, 0.1, -5.0),
            (MascotMood::TodoPlan | MascotMood::Celebrate, MicroBehavior::SpinCheer) => {
                (-0.9, -(self.time * 8.5).sin().abs() * 1.5, 4.0)
            }
            (MascotMood::TodoPlan | MascotMood::Celebrate, MicroBehavior::DoubleJumpStar) => {
                (-0.9, -(self.time * 7.8).sin().abs() * 1.7, -3.0)
            }
            (MascotMood::TodoPlan | MascotMood::Celebrate, _) => {
                (-0.7, -(self.time * 6.5).sin().abs() * 1.25, 0.0)
            }
            (MascotMood::Confirm | MascotMood::WakePerk, _) => {
                (-0.8, (self.time * 5.0).sin() * 0.7, 0.0)
            }
            (MascotMood::Error, MicroBehavior::SweatDrop) => (0.35, 0.75, -4.0),
            (MascotMood::Error, _) => (0.85, 0.85, (self.time * 17.0).sin() * 4.5),
            (MascotMood::Typing { .. }, MicroBehavior::CuriousTilt) => (-0.4, -0.2, -5.0),
            (MascotMood::Typing { .. }, _) => (0.0, 0.0, 0.0),
            _ => (0.0, (self.time * 2.2).sin() * 0.45, 0.0),
        };
        self.ear_l.target = ear_target;
        self.ear_r.target = ear_target;
        self.body_y.target = bob_target;
        self.head_tilt.target = tilt_target;

        self.squash.target = match (self.mood, self.behavior) {
            (_, MicroBehavior::YawnStretch) => -0.22,
            (MascotMood::Typing { .. }, _) if self.keystroke_glow > 0.4 => 0.16,
            (MascotMood::Sleepy, _) => 0.14 + (self.time * 1.4).sin() * 0.04,
            _ => 0.0,
        };

        self.gaze_x.target = self.look_target.0;
        self.gaze_y.target = self.look_target.1;
        self.antenna_x.target = ((self.time * 3.2).sin() * 0.6) - self.body_y.vel * 0.04;
        self.antenna_y.target = ((self.time * 2.4).cos() * 0.4) - self.body_y.vel * 0.03;

        let (p_l, p_r) = match self.mood {
            MascotMood::Celebrate | MascotMood::TodoPlan => {
                let w = (self.time * 11.0).sin() * 1.0;
                (-2.5 + w, -2.5 - w)
            }
            MascotMood::Sleepy => (1.4, 1.4),
            MascotMood::Error => (1.6, 1.6),
            MascotMood::RunningBash => {
                let tap = (self.time * 18.0).sin() * 0.6;
                (-0.9 + tap, -0.9 - tap)
            }
            _ => {
                let w = (self.time * 2.5).sin() * 0.35;
                (w, -w)
            }
        };
        self.paw_l.target = p_l;
        self.paw_r.target = p_r;
        self.shake_x.target = 0.0;

        // Step all springs
        self.body_y.step(d);
        self.squash.step(d);
        self.ear_l.step(d);
        self.ear_r.step(d);
        self.gaze_x.step(d);
        self.gaze_y.step(d);
        self.antenna_x.step(d);
        self.antenna_y.step(d);
        self.paw_l.step(d);
        self.paw_r.step(d);
        self.shake_x.step(d);
        self.head_tilt.step(d);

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
                    self.ring_cooldown = 0.72;
                    self.particles
                        .spawn_ring(16.0, 11.0, 13.0, 0.8, 0.68, palette.web);
                }
            }
            MascotMood::SysSearch => {
                if self.ring_cooldown <= 0.0 && self.behavior == MicroBehavior::DataStream {
                    self.ring_cooldown = 0.45;
                    self.particles
                        .spawn_ring(16.0, 11.0, 12.5, 0.8, 0.55, palette.find);
                }
            }
            MascotMood::Confirm => {
                if self.ring_cooldown <= 0.0 {
                    self.ring_cooldown = 0.85;
                    self.particles
                        .spawn_ring(16.0, 11.0, 12.0, 0.8, 0.62, palette.warning);
                }
            }
            MascotMood::RunningBash => {
                let cd = if self.behavior == MicroBehavior::TurboBoost {
                    0.05
                } else {
                    0.12
                };
                if self.spark_cooldown <= 0.0 {
                    self.spark_cooldown = cd;
                    self.particles.spawn_sparks(
                        &mut self.rng,
                        SparkBurst {
                            origin: (19.5, 15.2),
                            floor_y: 18.6,
                            count: 2,
                            color: palette.warning,
                            spread: 1.1,
                            speed: 12.5,
                        },
                    );
                }
            }
            MascotMood::EditingFile => {
                if self.spark_cooldown <= 0.0 {
                    self.spark_cooldown = 0.14;
                    self.particles.spawn_sparks(
                        &mut self.rng,
                        SparkBurst {
                            origin: (24.0, 11.0),
                            floor_y: 18.4,
                            count: 2,
                            color: if self.behavior == MicroBehavior::SaveFlash {
                                palette.success
                            } else {
                                palette.file
                            },
                            spread: 0.9,
                            speed: 8.0,
                        },
                    );
                }
            }
            MascotMood::Updating => {
                if self.rain_cooldown <= 0.0 {
                    self.rain_cooldown = 0.08;
                    let x = self.rng.range(1.5, 29.5);
                    self.particles
                        .spawn_rain(&mut self.rng, x, -0.5, palette.accent);
                }
            }
            MascotMood::Sleepy => {
                if self.zwisp_cooldown <= 0.0 {
                    self.zwisp_cooldown = 0.85;
                    let glyph = if self.rng.bool_with(0.5) { "z" } else { "Z" };
                    let zx = 24.0 + self.rng.range(-0.6, 0.6);
                    self.particles
                        .spawn_text_tag(&mut self.rng, zx, 4.0, glyph, palette.muted);
                }
            }
            MascotMood::Thinking => {
                if self.behavior == MicroBehavior::MatrixPulse && self.ring_cooldown <= 0.0 {
                    self.ring_cooldown = 0.35;
                    self.particles
                        .spawn_ring(16.0, 11.0, 12.0, 0.8, 0.5, palette.find);
                }
            }
            MascotMood::Error => {
                if self.spark_cooldown <= 0.0 {
                    self.spark_cooldown = 0.22;
                    let wx = 16.0 + self.rng.range(-5.0, 5.0);
                    self.particles
                        .spawn_wisp(&mut self.rng, wx, 6.5, palette.error, 0.8);
                }
            }
            MascotMood::Idle | MascotMood::Typing { .. } | MascotMood::WakePerk
                if self.wisp_cooldown <= 0.0 =>
            {
                self.wisp_cooldown = self.rng.range(0.55, 0.95);
                let x = self.rng.range(3.5, 28.0);
                self.particles
                    .spawn_wisp(&mut self.rng, x, 18.0, palette.accent, 1.0);
            }
            _ => {}
        }

        if self.behavior == MicroBehavior::SnorePuff && self.smoke_cooldown <= 0.0 {
            self.smoke_cooldown = 0.55;
            self.particles
                .spawn_smoke(&mut self.rng, 22.5, 11.5, palette.muted.with_alpha(0.65));
        }
        if self.behavior == MicroBehavior::IdeaSpark && self.star_cooldown <= 0.0 {
            self.star_cooldown = 0.42;
            let sx = 16.0 + self.rng.range(-1.5, 1.5);
            self.particles
                .spawn_pixel_star(&mut self.rng, sx, 2.5, palette.warning, 0.75);
        }
        if self.behavior == MicroBehavior::WinkGreet && self.star_cooldown <= 0.0 {
            self.star_cooldown = 0.48;
            self.particles
                .spawn_pixel_star(&mut self.rng, 24.0, 5.5, palette.accent, 0.7);
        }

        self.particles.step(d, 20.0);
    }

    pub fn render(&mut self, stage: Rect, buf: &mut Buffer, tier: MascotTier, palette: FxPalette) {
        if stage.width == 0 || stage.height == 0 || tier == MascotTier::Hidden {
            return;
        }
        let cols = match tier {
            MascotTier::Full => FULL_CANVAS_COLS,
            MascotTier::Compact => COMPACT_CANVAS_COLS,
            MascotTier::Hidden => return,
        };
        let rows = match tier {
            MascotTier::Full => FULL_CANVAS_ROWS,
            MascotTier::Compact => COMPACT_CANVAS_ROWS,
            MascotTier::Hidden => return,
        };

        let max_rows = stage.height as usize;
        let mut draw_rows = rows.min(max_rows);
        let caption_space = if tier == MascotTier::Full && stage.height >= 12 {
            draw_rows = draw_rows.min(10);
            true
        } else if tier == MascotTier::Full && stage.height == 11 {
            draw_rows = draw_rows.min(10);
            false
        } else {
            false
        };
        if draw_rows == 0 {
            return;
        }

        self.canvas.resize(cols, draw_rows * 2);
        if tier == MascotTier::Full && draw_rows >= 10 {
            self.paint_vex_full(palette);
        } else if tier == MascotTier::Compact {
            self.paint_vex_compact(palette);
        } else {
            self.paint_vex_full_scaled(palette, draw_rows);
        }

        let blit_rect = Rect::new(stage.x, stage.y, stage.width, draw_rows as u16);
        self.canvas.blit_to_buffer(blit_rect, buf);
        self.particles.render_text_tags(blit_rect, buf);

        // Row stage.y + 10 is guaranteed blank breathing gap when stage.height >= 12.
        if caption_space {
            let cap = self.mood.caption();
            let cap_w = cap.chars().count() as u16;
            let cap_x = stage.x + stage.width.saturating_sub(cap_w) / 2;
            let cap_y = stage.y + 11;
            aurora_text(
                buf,
                (cap_x, cap_y),
                cap,
                cap_w as usize,
                mood_aurora(self.mood, palette),
                self.time,
                true,
            );
        }
    }

    fn current_palette_colors(&self, pal: FxPalette) -> (Rgba, Rgba, Rgba, Rgba, Rgba, Rgba) {
        let sleepy = self.mood == MascotMood::Sleepy;
        let dark_err = self.mood == MascotMood::Error;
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
        let eye_col = match self.mood {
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
        let mood_mc = mood_color(self.mood, pal);
        (shell_hi, shell_mid, shell_lo, ear_inner, eye_col, mood_mc)
    }

    fn paint_vex_full(&mut self, pal: FxPalette) {
        let (shell_hi, shell_mid, shell_lo, ear_inner, eye_col, _) =
            self.current_palette_colors(pal);
        let gx = 16 + self.shake_x.pos.round().clamp(-1.0, 1.0) as i32;
        let gy = 10 + self.body_y.pos.round().clamp(-2.0, 1.0) as i32;
        let par_x = self.gaze_x.pos.round().clamp(-1.0, 1.0) as i32;
        let par_y = self.gaze_y.pos.round().clamp(-1.0, 1.0) as i32;
        let pulse = 0.5 + 0.5 * (self.time * 4.8).sin();

        // 1) Back layer: crisp 1px radar rings, rain, and floor glow strip at y = 19
        self.particles.render_back(&mut self.canvas);
        self.canvas
            .set_px(gx - 3, 19, pal.rail_dim.lerp(eye_col, 0.24));
        self.canvas
            .set_px(gx - 2, 19, pal.rail_dim.lerp(eye_col, 0.36));
        self.canvas
            .set_px(gx - 1, 19, pal.rail_dim.lerp(eye_col, 0.48));
        self.canvas.set_px(gx, 19, pal.rail_dim.lerp(eye_col, 0.48));
        self.canvas
            .set_px(gx + 1, 19, pal.rail_dim.lerp(eye_col, 0.36));
        self.canvas
            .set_px(gx + 2, 19, pal.rail_dim.lerp(eye_col, 0.24));

        // 2) Back-side orbiting crystals in Thinking::OrbitGems or MatrixPulse
        if self.mood == MascotMood::Thinking
            && matches!(
                self.behavior,
                MicroBehavior::OrbitGems | MicroBehavior::MatrixPulse
            )
        {
            self.draw_orbiting_gems(gx, 9, true, pal);
        }

        // 3) Crisp articulated fox ears
        self.draw_fox_ears_pixel(gx, gy, shell_hi, shell_mid, pal.shell_rim, ear_inner, pal);

        // 4) Crisp opaque cel-shaded pearl ceramic capsule head (18 x 9)
        self.draw_ceramic_head_pixel(gx, gy, shell_hi, shell_mid, shell_lo);

        // 5) Detached titanium hover pod + plasma flame
        self.draw_hover_pod_pixel(gx, gy, pal, pulse);

        // 6) Pitch-black OLED visor (14 x 7) with 1px parallax shift
        let vx0 = gx - 7 + par_x;
        let vy0 = gy - 3;
        self.draw_oled_visor(vx0, vy0, 14, 7, pal, true);

        // 7) Giant razor-sharp symmetric 3x4 pixel OLED eyes inside visor
        let lx0 = vx0 + 3;
        let rx0 = vx0 + 10;
        let ey0 = gy + par_y.clamp(-1, 0);
        self.draw_pixel_eyes_full(lx0, rx0, ey0, eye_col, pal, vx0);

        // 8) Visor overlays (scanner lasers, dual brackets, data pulses, sonar)
        self.draw_visor_fx_full(vx0, vy0, gx, gy, eye_col, pal);

        // 9) Outer-sky crisp foreground effects & icons
        if self.mood == MascotMood::Thinking
            && matches!(
                self.behavior,
                MicroBehavior::OrbitGems | MicroBehavior::MatrixPulse
            )
        {
            self.draw_orbiting_gems(gx, 9, false, pal);
        }
        self.draw_outer_sky_icons(gx, gy, eye_col, pal);

        // 10) Front crisp pixel particles
        self.particles.render_front_canvas(&mut self.canvas);
    }

    fn paint_vex_full_scaled(&mut self, pal: FxPalette, _rows: usize) {
        // Fallback when Full width is available but terminal height < 12.
        let (shell_hi, shell_mid, shell_lo, ear_inner, eye_col, _) =
            self.current_palette_colors(pal);
        let gx = 16 + self.shake_x.pos.round().clamp(-1.0, 1.0) as i32;
        let gy = 7 + self.body_y.pos.round().clamp(-1.0, 1.0) as i32;
        let pulse = 0.5 + 0.5 * (self.time * 4.8).sin();
        self.particles.render_back(&mut self.canvas);
        self.draw_fox_ears_pixel(gx, gy, shell_hi, shell_mid, pal.shell_rim, ear_inner, pal);
        self.draw_ceramic_head_pixel(gx, gy, shell_hi, shell_mid, shell_lo);
        self.draw_hover_pod_pixel(gx, gy, pal, pulse);
        let vx0 = gx - 7;
        let vy0 = gy - 3;
        self.draw_oled_visor(vx0, vy0, 14, 7, pal, false);
        self.draw_pixel_eyes_full(vx0 + 3, vx0 + 10, gy, eye_col, pal, vx0);
        self.draw_visor_fx_full(vx0, vy0, gx, gy, eye_col, pal);
        self.particles.render_front_canvas(&mut self.canvas);
    }

    fn paint_vex_compact(&mut self, pal: FxPalette) {
        let (shell_hi, shell_mid, shell_lo, ear_inner, eye_col, _) =
            self.current_palette_colors(pal);
        let gx = 10 + self.shake_x.pos.round().clamp(-1.0, 1.0) as i32;
        let gy = 6 + self.body_y.pos.round().clamp(-1.0, 1.0) as i32;
        let pulse = 0.5 + 0.5 * (self.time * 4.8).sin();

        // Crisp floor dots
        self.canvas
            .set_px(gx - 1, 11, pal.rail_dim.lerp(eye_col, 0.5));
        self.canvas.set_px(gx, 11, pal.rail_dim.lerp(eye_col, 0.85));
        self.canvas
            .set_px(gx + 1, 11, pal.rail_dim.lerp(eye_col, 0.5));

        // Crisp fox ears (10x12): tips at gy - 4 (y=2)
        let ear_dy = (self.ear_l.pos * 0.6).round().clamp(-1.0, 1.0) as i32;
        // Left ear (mirrored center gx - 0.5)
        self.canvas.set_px(gx - 4, gy - 4 + ear_dy, pal.shell_rim);
        self.canvas.set_px(gx - 4, gy - 3, shell_hi);
        self.canvas.set_px(gx - 5, gy - 3, pal.shell_rim);
        self.canvas.set_px(gx - 3, gy - 3, ear_inner);
        self.canvas.set_px(gx - 4, gy - 2, shell_mid);
        self.canvas.set_px(gx - 3, gy - 2, ear_inner);
        // Right ear
        self.canvas.set_px(gx + 3, gy - 4 + ear_dy, pal.shell_rim);
        self.canvas.set_px(gx + 3, gy - 3, shell_hi);
        self.canvas.set_px(gx + 4, gy - 3, pal.shell_rim);
        self.canvas.set_px(gx + 2, gy - 3, ear_inner);
        self.canvas.set_px(gx + 3, gy - 2, shell_mid);
        self.canvas.set_px(gx + 2, gy - 2, ear_inner);

        // Pearl ceramic head 10 x 5 (x = gx - 5 .. gx + 4, y = gy - 2 .. gy + 2)
        self.canvas
            .fill_chamfer_rect(gx - 5, gy - 2, 10, 5, shell_mid);
        self.canvas.fill_rect(gx - 4, gy - 2, 7, 1, shell_hi);
        self.canvas.fill_rect(gx - 4, gy + 2, 8, 1, shell_lo);
        self.canvas.set_px(gx - 4, gy - 1, shell_hi);
        self.canvas.set_px(gx + 4, gy - 1, shell_lo);
        self.canvas.set_px(gx + 4, gy, shell_lo);

        // Pitch-black OLED visor 8 x 3 (x = gx - 4 .. gx + 3, y = gy - 1 .. gy + 1)
        self.canvas
            .fill_chamfer_rect(gx - 4, gy - 1, 8, 3, pal.visor_bg);
        self.canvas.set_px(gx - 3, gy - 1, pal.visor_gloss);

        // Crisp 2x2 eyes inside visor
        let par = self.gaze_x.pos.round().clamp(-1.0, 1.0) as i32;
        let ex = gx - 3 + par;
        let ex2 = gx + 1 + par;
        let ey = gy - 1;
        let happy = matches!(
            (self.mood, self.behavior),
            (MascotMood::TodoPlan | MascotMood::Celebrate, _)
                | (
                    MascotMood::Idle,
                    MicroBehavior::HappyBounce | MicroBehavior::WinkGreet
                )
        );
        let closed = self.mood == MascotMood::Sleepy
            || (self.blink_phase > 0.0 && self.mood != MascotMood::Error);
        if self.mood == MascotMood::Error {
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

        // Floating gap at gy + 3, hover pod at gy + 4, plasma flame at gy + 5
        let pod_y = gy + 4;
        self.canvas.fill_rect(gx - 2, pod_y, 4, 1, pal.shell_rim);
        self.canvas.set_px(gx - 1, pod_y, shell_mid);
        self.canvas.set_px(gx, pod_y, eye_col);
        self.canvas.set_px(gx + 1, pod_y, shell_mid);
        let flame_y = gy + 5;
        if flame_y < 12 {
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

        // Left ear (crisp pointed triangle ~4px wide, meets head top gy - 4 cleanly)
        let lt_y = gy - 7 + l_perk + if sleepy { 1 } else { 0 };
        let lt_x = gx - 7 - if sleepy { 1 } else { 0 };
        // Outer dark tip
        self.canvas.set_px(lt_x, lt_y, shell_rim);
        self.canvas.set_px(lt_x - 1, lt_y + 1, shell_rim);
        self.canvas.set_px(lt_x + 1, lt_y + 1, shell_rim);
        // Ceramic outer edges
        self.canvas.set_px(lt_x - 1, lt_y + 2, shell_hi);
        self.canvas.set_px(lt_x, lt_y + 2, shell_hi);
        self.canvas.set_px(lt_x - 2, lt_y + 2, shell_rim);
        self.canvas.set_px(lt_x - 2, lt_y + 3, shell_rim);
        // Vibrant coral inner ear
        self.canvas.set_px(lt_x + 1, lt_y + 2, ear_inner);
        self.canvas.set_px(lt_x, lt_y + 3, ear_inner);
        self.canvas.set_px(lt_x + 1, lt_y + 3, ear_inner);
        self.canvas.set_px(lt_x - 1, lt_y + 3, shell_mid);

        // Right ear (exact pixel mirror around gx - 0.5)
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
        // 18 x 9 chamfered pearl capsule (x = gx - 9 .. gx + 8, y = gy - 4 .. gy + 4)
        let x0 = gx - 9;
        let y0 = gy - 4;
        self.canvas.fill_chamfer_rect(x0, y0, 18, 9, shell_mid);
        // Crisp snow-white top bevel
        self.canvas.fill_rect(x0 + 1, y0, 16, 1, shell_hi);
        self.canvas.fill_rect(x0 + 2, y0, 6, 1, Rgba::WHITE);
        // Left rim snow highlight
        self.canvas.fill_rect(x0, y0 + 1, 2, 5, shell_hi);
        // Right rim cool shadow
        self.canvas.fill_rect(x0 + 16, y0 + 1, 2, 5, shell_lo);
        // Bottom cel-shaded chin rim
        self.canvas.fill_rect(x0 + 1, y0 + 8, 16, 1, shell_lo);
        // Subtle center pearl chin accent
        self.canvas.fill_rect(gx - 1, y0 + 8, 2, 1, shell_mid);
    }

    fn draw_hover_pod_pixel(&mut self, gx: i32, gy: i32, pal: FxPalette, pulse: f32) {
        let mc = mood_color(self.mood, pal);
        // Crisp 1px black floating gap at gy + 5 (y = 15 when gy = 10)
        // Pod sits at y = gy + 6 (16), flame at gy + 7..gy + 8 (17..18)
        let py = gy + 6;
        if py < 0 || py >= self.canvas.height() as i32 {
            return;
        }
        let boost = self.behavior == MicroBehavior::TurboBoost;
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

        // Crisp 2-tone plasma thruster flame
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
            // Tiny crisp top-left glass glint
            self.canvas.set_px(vx0 + 1, vy0, pal.visor_gloss);
            self.canvas
                .set_px(vx0 + 2, vy0, pal.visor_gloss.scale_rgb(0.75));
            // Subtle inner edge line at bottom-right
            self.canvas.set_px(vx0 + w - 2, vy0 + h - 1, pal.visor_rim);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_pixel_eyes_full(
        &mut self,
        lx: i32,
        rx: i32,
        ey: i32,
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
                self.behavior,
                MicroBehavior::WinkGreet | MicroBehavior::IdeaSpark | MicroBehavior::DoubleBlink
            );

        let draw_normal = |cv: &mut SubpixelCanvas, x: i32, y: i32| {
            // Bold 3 x 4 iconic glowing OLED pill:
            // ###
            // #W#
            // ###
            // .#.
            cv.fill_rect(x - 1, y - 2, 3, 3, col);
            cv.set_px(x, y - 2, bright);
            cv.set_px(x, y - 1, hot);
            cv.set_px(x - 1, y - 1, bright);
            cv.set_px(x, y, bright);
            cv.set_px(x, y + 1, col);
        };

        let draw_happy = |cv: &mut SubpixelCanvas, x: i32, y: i32| {
            // Crisp ^ arch
            cv.set_px(x, y - 2, bright);
            cv.set_px(x - 1, y - 1, hot);
            cv.set_px(x + 1, y - 1, hot);
            cv.set_px(x - 1, y, col);
            cv.set_px(x + 1, y, col);
        };

        let draw_squint = |cv: &mut SubpixelCanvas, x: i32, y: i32| {
            // Narrowed horizontal eye bar
            cv.set_px(x - 1, y - 1, col);
            cv.set_px(x, y - 1, bright);
            cv.set_px(x + 1, y - 1, col);
            cv.set_px(x, y, col);
        };

        let draw_wide = |cv: &mut SubpixelCanvas, x: i32, y: i32| {
            // 3 x 4 alert bright ring eye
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

        match (self.mood, self.behavior) {
            (MascotMood::TodoPlan | MascotMood::Celebrate, _) => {
                draw_happy(&mut self.canvas, lx, ey);
                draw_happy(&mut self.canvas, rx, ey);
                self.draw_cheeks(lx, rx, ey, pal.cheek);
            }
            (MascotMood::Error, MicroBehavior::DizzySpiral) => {
                // Spiral/dizzy mismatched sizes
                let shift = ((self.time * 8.0).sin() * 1.4).round() as i32;
                draw_normal(&mut self.canvas, lx + shift, ey);
                draw_squint(&mut self.canvas, rx - shift, ey + 1);
            }
            (MascotMood::Error, _) | (_, MicroBehavior::GlitchShudder) => {
                // Sharp crimson X X
                for &x in &[lx, rx] {
                    self.canvas.set_px(x - 1, ey - 2, hot);
                    self.canvas.set_px(x + 1, ey - 2, hot);
                    self.canvas.set_px(x, ey - 1, col);
                    self.canvas.set_px(x, ey, col);
                    self.canvas.set_px(x - 1, ey + 1, hot);
                    self.canvas.set_px(x + 1, ey + 1, hot);
                }
            }
            (MascotMood::Confirm | MascotMood::WakePerk, _)
            | (_, MicroBehavior::AlertPulse | MicroBehavior::StartleJump) => {
                draw_wide(&mut self.canvas, lx, ey);
                draw_wide(&mut self.canvas, rx, ey);
            }
            (MascotMood::Sleepy, _) | (_, MicroBehavior::DeepDoze) => {
                // Peaceful closed - - with subtle breathing
                self.canvas.fill_rect(lx - 1, ey, 3, 1, bright);
                self.canvas.fill_rect(rx - 1, ey, 3, 1, bright);
                if self.behavior == MicroBehavior::SleepTwitch {
                    self.canvas.set_px(lx, ey - 1, col);
                    self.canvas.set_px(rx, ey + 1, col);
                }
            }
            (_, MicroBehavior::WinkGreet) => {
                draw_normal(&mut self.canvas, lx, ey);
                // Right eye happy wink >
                self.canvas.set_px(rx + 1, ey - 2, hot);
                self.canvas.set_px(rx, ey - 1, hot);
                self.canvas.set_px(rx - 1, ey, bright);
                self.canvas.set_px(rx, ey + 1, hot);
                self.canvas.set_px(rx + 1, ey + 2, hot);
                self.draw_cheeks(lx, rx, ey, pal.cheek);
            }
            (_, MicroBehavior::HappyBounce | MicroBehavior::CheckJump | MicroBehavior::PlanNod)
                if self.mood == MascotMood::Idle || self.mood == MascotMood::TodoPlan =>
            {
                draw_happy(&mut self.canvas, lx, ey);
                draw_happy(&mut self.canvas, rx, ey);
                self.draw_cheeks(lx, rx, ey, pal.cheek);
            }
            (_, MicroBehavior::YawnStretch) => {
                // > < squeezed cute yawn eyes
                self.canvas.set_px(lx - 1, ey - 1, bright);
                self.canvas.set_px(lx, ey, bright);
                self.canvas.set_px(lx - 1, ey + 1, bright);
                self.canvas.set_px(rx + 1, ey - 1, bright);
                self.canvas.set_px(rx, ey, bright);
                self.canvas.set_px(rx + 1, ey + 1, bright);
            }
            (_, MicroBehavior::IdeaSpark) => {
                draw_wide(&mut self.canvas, lx, ey);
                draw_wide(&mut self.canvas, rx, ey);
                self.draw_cheeks(lx, rx, ey, pal.warning);
            }
            (_, MicroBehavior::DeepSquint | MicroBehavior::CautiousGlance)
                if self.mood == MascotMood::Thinking || self.mood == MascotMood::Confirm =>
            {
                // Asymmetric curious squint O -
                draw_normal(&mut self.canvas, lx, ey);
                draw_squint(&mut self.canvas, rx, ey);
            }
            (_, MicroBehavior::SweatDrop) | (_, MicroBehavior::CuriousTilt)
                if matches!(
                    self.mood,
                    MascotMood::Error | MascotMood::Idle | MascotMood::Typing { .. }
                ) =>
            {
                draw_normal(&mut self.canvas, lx, ey);
                draw_squint(&mut self.canvas, rx, ey);
            }
            (MascotMood::RunningBash, _) | (_, MicroBehavior::TurboBoost)
                if self.mood == MascotMood::RunningBash =>
            {
                // Fierce determined slanted brows \ /
                self.canvas.set_px(lx - 1, ey - 2, hot);
                self.canvas.set_px(lx, ey - 2, bright);
                self.canvas.set_px(lx - 1, ey - 1, col);
                self.canvas.set_px(lx, ey - 1, col);
                self.canvas.set_px(lx + 1, ey - 1, bright);
                self.canvas.set_px(lx - 1, ey, col);
                self.canvas.set_px(lx, ey, bright);
                self.canvas.set_px(lx + 1, ey, col);
                self.canvas.set_px(lx, ey + 1, col);

                self.canvas.set_px(rx + 1, ey - 2, hot);
                self.canvas.set_px(rx, ey - 2, bright);
                self.canvas.set_px(rx - 1, ey - 1, bright);
                self.canvas.set_px(rx, ey - 1, col);
                self.canvas.set_px(rx + 1, ey - 1, col);
                self.canvas.set_px(rx - 1, ey, col);
                self.canvas.set_px(rx, ey, col);
                self.canvas.set_px(rx + 1, ey, col);
                self.canvas.set_px(rx, ey + 1, col);
            }
            (MascotMood::EditingFile, _) => {
                draw_normal(&mut self.canvas, lx, ey);
                // Periodic crisp wink on right eye
                if ((self.time / 0.55).max(0.0) as u32).is_multiple_of(2) {
                    self.canvas.set_px(rx + 1, ey - 2, hot);
                    self.canvas.set_px(rx, ey - 1, hot);
                    self.canvas.set_px(rx - 1, ey, bright);
                    self.canvas.set_px(rx, ey + 1, hot);
                    self.canvas.set_px(rx + 1, ey + 2, hot);
                    self.draw_cheeks(lx, rx, ey, pal.cheek);
                } else {
                    draw_normal(&mut self.canvas, rx, ey);
                }
            }
            (_, MicroBehavior::DoubleBlink) => {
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

        // Crisp micro-mouth inside bottom of OLED visor (pure eyes at rest)
        let mx = vx0 + 6;
        let my = ey + 1;
        match (self.mood, self.behavior) {
            (MascotMood::TodoPlan | MascotMood::Celebrate, _)
            | (MascotMood::Idle, MicroBehavior::HappyBounce | MicroBehavior::WinkGreet) => {
                // Cute 4px smile
                self.canvas.set_px(mx, my + 1, bright);
                self.canvas.set_px(mx + 1, my + 1, hot);
                self.canvas.set_px(mx - 1, my, bright);
                self.canvas.set_px(mx + 2, my, bright);
            }
            (_, MicroBehavior::YawnStretch) => {
                // Round sleepy yawn 'o'
                self.canvas.fill_rect(mx, my, 2, 2, col);
                self.canvas.set_px(mx, my, hot);
            }
            (MascotMood::Error, _) | (_, MicroBehavior::GlitchShudder) => {
                // Downturned wince
                self.canvas.set_px(mx - 1, my + 1, col);
                self.canvas.set_px(mx, my, col);
                self.canvas.set_px(mx + 1, my, col);
                self.canvas.set_px(mx + 2, my + 1, col);
            }
            _ => {}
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
        gx: i32,
        gy: i32,
        eye_col: Rgba,
        pal: FxPalette,
    ) {
        let vw = 14;
        let vh = 7;
        match (self.mood, self.behavior) {
            (MascotMood::Thinking, MicroBehavior::MatrixPulse) => {
                // Crisp falling binary pixel columns inside visor + green pulse bar
                for i in 0..4 {
                    let col_x = vx0 + 2 + (i * 3) % 10;
                    let fall = ((self.time * 7.5 + i as f32 * 0.47) % 1.0) * (vh as f32 - 1.0);
                    let y = vy0 + 1 + fall.round() as i32;
                    self.canvas.set_px(col_x, y, pal.find);
                    self.canvas.set_px(col_x, y - 1, pal.find.with_alpha(0.55));
                }
            }
            (MascotMood::SysSearch, MicroBehavior::VisorLaser) => {
                // Sleek 1px neon-mint KITT/EVE scanner sweeping STRICTLY inside visor
                let phase = ((self.time * 1.45) % 2.0).min(1.0);
                let tri = 1.0 - (phase * 2.0 - 1.0).abs();
                let x = vx0 + 1 + (tri * (vw - 3) as f32).round() as i32;
                for y in vy0 + 1..vy0 + vh - 1 {
                    let c = if y == vy0 + 3 { Rgba::WHITE } else { pal.find };
                    self.canvas.set_px(x, y, c);
                }
                // Subtle dim trail
                let dir = if phase < 1.0 { 1 } else { -1 };
                self.canvas
                    .set_px(x - dir, vy0 + 3, pal.find.with_alpha(0.55));
                self.canvas
                    .set_px(x - dir * 2, vy0 + 3, pal.find.with_alpha(0.3));
            }
            (MascotMood::SysSearch, MicroBehavior::DualTargetScan) => {
                // Vertical sweeps on both left & right edges of visor
                let o = 1 + (((self.time * 3.2).sin() * 0.5 + 0.5) * 3.0).round() as i32;
                for y in vy0 + 1..vy0 + vh - 1 {
                    if y >= vy0 + o - 1 && y <= vy0 + o + 1 {
                        self.canvas.set_px(vx0 + 1, y, pal.success);
                        self.canvas.set_px(vx0 + vw - 2, y, pal.success);
                    }
                }
            }
            (MascotMood::SysSearch, MicroBehavior::DataStream) => {
                // Horizontal fast scanlines scrolling down
                let y = vy0 + 1 + ((self.time * 6.5) as i32).rem_euclid(vh - 2);
                for x in vx0 + 2..vx0 + vw - 2 {
                    self.canvas.set_px(x, y, pal.find.with_alpha(0.65));
                }
            }
            (MascotMood::WebSearch, MicroBehavior::SignalLock) => {
                // Subtle blue corner lock ticks inside visor corners
                self.canvas.set_px(vx0 + 1, vy0 + 1, pal.web);
                self.canvas.set_px(vx0 + 2, vy0 + 1, pal.web);
                self.canvas.set_px(vx0 + 1, vy0 + 2, pal.web);
                self.canvas.set_px(vx0 + vw - 2, vy0 + 1, pal.web);
                self.canvas.set_px(vx0 + vw - 3, vy0 + 1, pal.web);
                self.canvas.set_px(vx0 + vw - 2, vy0 + 2, pal.web);
            }
            _ => {}
        }
        let _ = (gx, gy, eye_col);
    }

    fn draw_outer_sky_icons(&mut self, gx: i32, gy: i32, eye_col: Rgba, pal: FxPalette) {
        match (self.mood, self.behavior) {
            (MascotMood::RunningBash, _) => {
                // Crisp >_ prompt floating in right sky
                let bx = gx + 10;
                let by = gy - 2;
                let blink_cursor = ((self.time * 5.0).max(0.0) as u32).is_multiple_of(2);
                self.canvas.set_px(bx, by, pal.warning);
                self.canvas.set_px(bx + 1, by + 1, pal.warning);
                self.canvas.set_px(bx, by + 2, pal.warning);
                if blink_cursor {
                    self.canvas.set_px(bx + 2, by + 2, pal.warning);
                    self.canvas.set_px(bx + 3, by + 2, pal.warning);
                }
                if self.behavior == MicroBehavior::CheckPulse {
                    let chk_x = gx + 10;
                    let chk_y = gy - 4;
                    self.canvas.set_px(chk_x, chk_y + 1, pal.success);
                    self.canvas.set_px(chk_x + 1, chk_y + 2, pal.success);
                    self.canvas.set_px(chk_x + 2, chk_y + 1, pal.success);
                    self.canvas.set_px(chk_x + 3, chk_y, pal.success);
                }
            }
            (MascotMood::EditingFile, _) => {
                // Crisp + (add) and - (remove) floating in sky beside head
                let bx = gx + 10;
                let by = gy - 2;
                // + sign
                self.canvas.set_px(bx, by, pal.success);
                self.canvas.set_px(bx + 1, by, pal.success);
                self.canvas.set_px(bx + 2, by, pal.success);
                self.canvas.set_px(bx + 1, by - 1, pal.success);
                self.canvas.set_px(bx + 1, by + 1, pal.success);
                // - sign
                self.canvas.set_px(bx, by + 3, pal.coral);
                self.canvas.set_px(bx + 1, by + 3, pal.coral);
                self.canvas.set_px(bx + 2, by + 3, pal.coral);
                if self.behavior == MicroBehavior::SaveFlash && self.behavior_elapsed < 0.7 {
                    self.canvas.set_px(gx + 9, gy - 5, Rgba::WHITE);
                    self.canvas.set_px(gx + 10, gy - 5, pal.success);
                    self.canvas.set_px(gx + 11, gy - 5, Rgba::WHITE);
                }
            }
            (MascotMood::Confirm, MicroBehavior::CautiousGlance) => {
                // Question mark / warning ticks
                let bx = gx + 10;
                let by = gy - 3;
                self.canvas.set_px(bx, by, pal.warning);
                self.canvas.set_px(bx + 1, by, pal.warning);
                self.canvas.set_px(bx + 1, by + 1, pal.warning);
                self.canvas.set_px(bx, by + 2, pal.warning);
                self.canvas.set_px(bx, by + 4, pal.warning);
            }
            (MascotMood::Confirm | MascotMood::WakePerk, _) => {
                // Crisp golden ! in right sky
                let bx = gx + 10;
                let by = gy - 4 + ((self.time * 10.0).sin().abs() * 1.2).round() as i32;
                for dy in 0..4 {
                    self.canvas.set_px(bx, by + dy, pal.warning);
                }
                self.canvas.set_px(bx, by + 5, pal.warning);
            }
            (MascotMood::WebSearch, _) => {
                // Crisp radar scanning reticle corner brackets around satellite sky
                self.draw_corner_bracket(gx - 13, 2, 1, 1, pal.web);
                self.draw_corner_bracket(gx + 12, 2, -1, 1, pal.web);
                let sweep_y = 3 + ((self.time * 4.0).sin().abs() * 6.0).round() as i32;
                self.canvas.set_px(gx + 11, sweep_y, pal.web);
                self.canvas.set_px(gx + 12, sweep_y, Rgba::WHITE);
            }
            (MascotMood::SysSearch, MicroBehavior::DualTargetScan) => {
                // Target brackets on left & right edges
                self.draw_corner_bracket(gx - 14, 4, 1, 1, pal.find);
                self.draw_corner_bracket(gx + 12, 4, -1, 1, pal.find);
            }
            (MascotMood::Error, MicroBehavior::SweatDrop) => {
                // Crisp cyan anime sweat drop sliding down right temple
                let drop_y = gy - 4 + ((self.behavior_elapsed * 8.0) % 5.0).round() as i32;
                let dx = gx + 10;
                self.canvas.set_px(dx, drop_y, pal.accent);
                self.canvas
                    .set_px(dx, drop_y + 1, Rgba::WHITE.lerp(pal.accent, 0.35));
                self.canvas.set_px(dx - 1, drop_y + 2, pal.accent);
                self.canvas.set_px(dx, drop_y + 2, pal.accent);
                self.canvas.set_px(dx + 1, drop_y + 2, pal.accent);
                self.canvas
                    .set_px(dx, drop_y + 3, pal.accent.with_alpha(0.65));
            }
            (MascotMood::Error, MicroBehavior::DizzySpiral) => {
                // Two tiny swirling stars orbiting head
                let a = self.time * 7.0;
                let sx1 = gx - 6 + (a.cos() * 8.0).round() as i32;
                let sy1 = (gy - 7 + (a.sin() * 2.0).round() as i32).clamp(1, 5);
                let sx2 = gx + 6 + ((-a).cos() * 8.0).round() as i32;
                let sy2 = (gy - 7 + ((-a).sin() * 2.0).round() as i32).clamp(1, 5);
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
            (MascotMood::Error, _) => {
                // Crisp red ! in right sky
                let bx = gx + 10;
                let by = gy - 4;
                for dy in 0..4 {
                    self.canvas.set_px(bx, by + dy, pal.error);
                }
                self.canvas.set_px(bx, by + 5, pal.error);
            }
            (MascotMood::Thinking, MicroBehavior::IdeaSpark) => {
                // Big crisp golden 4-point pixel star hovering above ears
                let sx = gx;
                let sy = gy - 9 + ((self.time * 9.0).sin().abs() * 1.2).round() as i32;
                let sy = sy.clamp(1, 3);
                self.canvas.set_px(sx, sy, Rgba::WHITE);
                self.canvas.set_px(sx - 1, sy, pal.warning);
                self.canvas.set_px(sx + 1, sy, pal.warning);
                self.canvas.set_px(sx, sy - 1, pal.warning);
                self.canvas.set_px(sx, sy + 1, pal.warning);
                self.canvas.set_px(sx - 2, sy, pal.warning.with_alpha(0.6));
                self.canvas.set_px(sx + 2, sy, pal.warning.with_alpha(0.6));
            }
            _ => {}
        }
        let _ = eye_col;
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
            let angle = self.time * 2.4 + i as f32 * (std::f32::consts::TAU / 4.0);
            let oz = angle.sin();
            if (oz < 0.0) != back {
                continue;
            }
            let mut ox = angle.cos() * 12.8;
            let mut oy = oz * 4.4 + (self.time * 2.2 + i as f32).sin() * 0.5;
            // Never overlap the central ceramic head / visor / thruster corridor
            if ox.abs() < 10.6 {
                let dir = if oy >= 0.0 { 1.0 } else { -1.0 };
                oy = dir * oy.abs().max(5.6);
                ox = ox.signum() * ox.abs().max(4.2);
            }
            let x = gx + ox.round() as i32;
            let y = gy + oy.round() as i32;
            let alpha = if back { 0.55 } else { 1.0 };
            let col = c.with_alpha(alpha);
            if back {
                self.canvas.set_px(x, y, col);
            } else {
                // Crisp 3x3 pixel diamond gem
                self.canvas.set_px(x, y - 1, col.lerp(Rgba::WHITE, 0.4));
                self.canvas.set_px(x - 1, y, col);
                self.canvas.set_px(x, y, Rgba::WHITE);
                self.canvas.set_px(x + 1, y, col);
                self.canvas.set_px(x, y + 1, col.lerp(Rgba::WHITE, 0.25));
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
        assert_eq!(tier_for_width(34), MascotTier::Hidden);
        assert_eq!(tier_for_width(48), MascotTier::Hidden);
        assert_eq!(tier_for_width(55), MascotTier::Hidden);
        assert_eq!(tier_for_width(56), MascotTier::Compact);
        assert_eq!(tier_for_width(74), MascotTier::Compact);
        assert_eq!(tier_for_width(79), MascotTier::Compact);
        assert_eq!(tier_for_width(80), MascotTier::Full);
        assert_eq!(tier_for_width(100), MascotTier::Full);
        assert_eq!(tier_for_width(160), MascotTier::Full);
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
    fn engine_autonomously_rotates_micro_behaviors_within_same_mood() {
        let pal = FxPalette::dark();
        let mut vex = VexEngine::new();
        vex.set_mood(MascotMood::Thinking, pal);
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..240 {
            vex.step(0.05, pal);
            seen.insert(format!("{:?}", vex.behavior));
        }
        assert!(
            seen.len() >= 3,
            "expected Thinking to cycle across 3+ distinct micro-behaviors, got {seen:?}"
        );
    }

    #[test]
    fn full_stage_keeps_breathing_row_blank_and_shows_caption_across_all_moods() {
        let pal = FxPalette::dark();
        let stage = Rect::new(46, 0, 32, 12);
        for &mood in ALL_MOODS {
            let mut vex = VexEngine::new();
            vex.set_mood(mood, pal);
            for tick in 0..12 {
                vex.step(0.033, pal);
                let mut term = Terminal::new(TestBackend::new(80, 13)).unwrap();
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
                for x in stage.x..stage.x + stage.width {
                    assert_eq!(
                        buf[(x, stage.y + 10)].symbol(),
                        " ",
                        "mood={mood:?} tick={tick} polluted breathing row 10 at x={x}"
                    );
                }
                let mut row11 = String::new();
                for x in stage.x..stage.x + stage.width {
                    row11.push_str(buf[(x, stage.y + 11)].symbol());
                }
                assert!(
                    row11.contains(mood.caption()),
                    "mood={mood:?} missing caption {:?}, got {:?}",
                    mood.caption(),
                    row11
                );
            }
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
}
