use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use vexo_protocol::ToolBadge;

use crate::canvas::SubpixelCanvas;
use crate::color::{FxPalette, Rgba};
use crate::particles::{ParticleSystem, SparkBurst};
use crate::spring::{Rng, Spring};

pub const SLEEPY_AFTER_SECS: f32 = 12.0;
const WAKE_PERK_SECS: f32 = 0.65;
const TODO_FLASH_SECS: f32 = 0.85;
const TYPING_HOLD_SECS: f32 = 0.55;

const FULL_STAGE_WIDTH: u16 = 28;
const COMPACT_STAGE_WIDTH: u16 = 16;
const GUTTER_FULL: u16 = 2;
const GUTTER_COMPACT: u16 = 1;

pub const FULL_CANVAS_COLS: usize = 28;
pub const FULL_CANVAS_ROWS: usize = 8; // 16 subpixels
pub const COMPACT_CANVAS_COLS: usize = 16;
pub const COMPACT_CANVAS_ROWS: usize = 5; // 10 subpixels

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MascotTier {
    Full,
    Compact,
    Hidden,
}

pub fn tier_for_width(width: u16) -> MascotTier {
    if width >= 78 {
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

#[derive(Debug, Clone)]
pub struct VexEngine {
    pub time: f32,
    pub mood: MascotMood,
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
    eye_open_l: Spring,
    eye_open_r: Spring,
    antenna_x: Spring,
    antenna_y: Spring,
    paw_l: Spring,
    paw_r: Spring,
    shake_x: Spring,

    ring_cooldown: f32,
    spark_cooldown: f32,
    wisp_cooldown: f32,
    rain_cooldown: f32,
    zwisp_cooldown: f32,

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
            last_input_time: None,
            wake_until: 0.0,
            todo_flash_until: 0.0,
            keystroke_glow: 0.0,
            blink_timer: 1.4,
            blink_phase: 0.0,
            double_blink: false,
            ear_timer: 1.7,
            look_timer: 2.4,
            look_target: (0.0, 0.0),
            typing_side: false,
            body_y: Spring::new(0.0, 190.0, 15.0),
            squash: Spring::new(0.0, 220.0, 16.0),
            ear_l: Spring::new(0.0, 260.0, 16.0),
            ear_r: Spring::new(0.0, 260.0, 16.0),
            gaze_x: Spring::new(0.0, 160.0, 18.0),
            gaze_y: Spring::new(0.0, 160.0, 18.0),
            eye_open_l: Spring::new(1.0, 380.0, 28.0),
            eye_open_r: Spring::new(1.0, 380.0, 28.0),
            antenna_x: Spring::new(0.0, 120.0, 9.0),
            antenna_y: Spring::new(0.0, 130.0, 10.0),
            paw_l: Spring::new(0.0, 280.0, 18.0),
            paw_r: Spring::new(0.0, 280.0, 18.0),
            shake_x: Spring::new(0.0, 240.0, 16.0),
            ring_cooldown: 0.0,
            spark_cooldown: 0.0,
            wisp_cooldown: 0.35,
            rain_cooldown: 0.0,
            zwisp_cooldown: 0.4,
            particles: ParticleSystem::new(),
            rng: Rng::new(0x56_45_58_4F_32_30_32_36),
            canvas: SubpixelCanvas::new(FULL_CANVAS_COLS, FULL_CANVAS_ROWS * 2),
        }
    }

    pub fn keystroke_glow(&self) -> f32 {
        self.keystroke_glow
    }

    pub fn on_keystroke(&mut self, cursor_ratio: f32) {
        let was_sleepy = self.compute_input_mood(cursor_ratio) == MascotMood::Sleepy;
        self.last_input_time = Some(self.time);
        self.keystroke_glow = 1.0;
        self.typing_side = !self.typing_side;
        if self.typing_side {
            self.paw_l.impulse(-11.0);
        } else {
            self.paw_r.impulse(-11.0);
        }
        self.ear_l.impulse(-8.5);
        self.ear_r.impulse(-8.5);
        self.antenna_x
            .impulse(if self.typing_side { 9.0 } else { -9.0 });

        if was_sleepy {
            self.wake_until = self.time + WAKE_PERK_SECS;
            self.body_y.impulse(-22.0);
            self.squash.impulse(0.55);
            self.eye_open_l.pos = 1.25;
            self.eye_open_r.pos = 1.25;
            self.particles
                .spawn_ring(12.5, 5.6, 10.5, 0.85, 0.48, FxPalette::dark().accent);
            self.particles
                .spawn_text_tag(&mut self.rng, 18.2, 2.0, "!", FxPalette::dark().accent);
            self.particles.spawn_sparks(
                &mut self.rng,
                SparkBurst {
                    origin: (12.5, 8.5),
                    floor_y: 12.0,
                    count: 4,
                    color: FxPalette::dark().accent,
                    spread: 1.0,
                    speed: 10.0,
                },
            );
            self.mood = MascotMood::WakePerk;
        } else {
            self.body_y.impulse(-2.2);
            self.squash.impulse(0.08);
            if self.rng.bool_with(0.45) {
                let sx = if self.typing_side { 7.0 } else { 18.0 };
                self.particles.spawn_sparks(
                    &mut self.rng,
                    SparkBurst {
                        origin: (sx, 9.2),
                        floor_y: 12.0,
                        count: 1,
                        color: FxPalette::dark().accent,
                        spread: 0.6,
                        speed: 6.0,
                    },
                );
            }
            self.mood = MascotMood::Typing {
                cursor_ratio,
                pulse: true,
            };
        }
    }

    pub fn notify_todo(&mut self) {
        self.todo_flash_until = self.time + TODO_FLASH_SECS;
        self.body_y.impulse(-12.0);
        self.squash.impulse(0.28);
        self.ear_l.impulse(-12.0);
        self.ear_r.impulse(-12.0);
        let pal = FxPalette::dark();
        self.particles
            .spawn_ring(13.5, 7.6, 9.5, 0.75, 0.55, pal.success);
        self.particles.spawn_sparks(
            &mut self.rng,
            SparkBurst {
                origin: (13.5, 9.2),
                floor_y: 14.4,
                count: 8,
                color: pal.success,
                spread: 1.4,
                speed: 11.0,
            },
        );
        self.particles
            .spawn_text_tag(&mut self.rng, 19.2, 3.0, "✓", pal.success);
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

    pub fn set_mood(&mut self, next: MascotMood, pal: FxPalette) {
        if self.mood_is_same_variant(next) {
            self.mood = next;
            return;
        }
        self.mood = next;

        match next {
            MascotMood::Celebrate => {
                self.body_y.impulse(-26.0);
                self.squash.impulse(0.65);
                self.ear_l.impulse(-16.0);
                self.ear_r.impulse(-16.0);
                self.paw_l.impulse(-18.0);
                self.paw_r.impulse(-18.0);
                self.particles
                    .spawn_ring(13.5, 7.6, 11.5, 0.95, 0.65, pal.success);
                self.particles.spawn_fireworks(
                    &mut self.rng,
                    13.5,
                    7.6,
                    14.4,
                    [pal.success, pal.accent, pal.warning],
                    16,
                );
            }
            MascotMood::TodoPlan => {
                self.body_y.impulse(-10.0);
                self.squash.impulse(0.24);
            }
            MascotMood::Error => {
                self.shake_x.impulse(24.0);
                self.body_y.impulse(8.0);
                self.ear_l.impulse(13.0);
                self.ear_r.impulse(13.0);
                for _ in 0..5 {
                    let x = 13.5 + self.rng.range(-3.5, 3.5);
                    let life = self.rng.range(0.6, 1.1);
                    self.particles
                        .spawn_wisp(&mut self.rng, x, 4.2, pal.error, life);
                }
            }
            MascotMood::Confirm => {
                self.body_y.impulse(-11.0);
                self.squash.impulse(0.3);
                self.ear_l.impulse(-11.0);
                self.ear_r.impulse(-11.0);
                self.particles
                    .spawn_ring(13.5, 7.6, 10.5, 0.85, 0.55, pal.warning);
                self.particles
                    .spawn_text_tag(&mut self.rng, 21.0, 2.5, "!", pal.warning);
            }
            MascotMood::WebSearch => {
                self.antenna_x.impulse(13.0);
                self.particles
                    .spawn_ring(13.5, 7.6, 11.5, 0.75, 0.65, pal.web);
                self.ring_cooldown = 0.55;
            }
            MascotMood::SysSearch => {
                self.antenna_y.impulse(-9.0);
                self.ear_l.impulse(-9.0);
            }
            MascotMood::RunningBash => {
                self.squash.impulse(-0.22);
                self.gaze_y.target = 0.5;
            }
            MascotMood::EditingFile => {
                self.antenna_x.impulse(-8.0);
                self.spark_cooldown = 0.0;
            }
            MascotMood::Thinking => {
                self.body_y.impulse(-4.0);
                self.ant_x_wobble();
            }
            MascotMood::Updating => {
                self.body_y.impulse(-7.0);
                self.rain_cooldown = 0.0;
            }
            MascotMood::Sleepy => {
                self.ear_l.target = 0.95;
                self.ear_r.target = 0.95;
            }
            _ => {}
        }
    }

    fn ant_x_wobble(&mut self) {
        self.antenna_x.impulse(7.0);
        self.antenna_y.impulse(-6.0);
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
        self.keystroke_glow = (self.keystroke_glow - d * 3.8).max(0.0);

        // Natural blinking cadence with occasional double-blink
        if self.blink_phase > 0.0 {
            self.blink_phase -= d;
            let closed = (self.blink_phase / 0.11).clamp(0.0, 1.0);
            let lift = 1.0 - closed;
            self.eye_open_l.target = lift;
            self.eye_open_r.target = lift;
            if self.blink_phase <= 0.0 && self.double_blink {
                self.double_blink = false;
                self.blink_phase = 0.11;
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
                self.blink_timer = self.rng.range(2.4, 5.2);
            }
            self.eye_open_l.target = 1.0;
            self.eye_open_r.target = 1.0;
        } else if matches!(self.mood, MascotMood::Sleepy | MascotMood::Error) {
            self.eye_open_l.target = 0.0;
            self.eye_open_r.target = 0.0;
        } else {
            self.eye_open_l.target = 1.0;
            self.eye_open_r.target = 1.0;
        }

        // Idle curious glances & independent ear flicks
        self.ear_timer -= d;
        if self.ear_timer <= 0.0 {
            self.ear_timer = self.rng.range(1.1, 2.9);
            if self.rng.bool_with(0.5) {
                self.ear_l.impulse(-11.0);
            } else {
                self.ear_r.impulse(-11.0);
            }
        }
        self.look_timer -= d;
        if self.look_timer <= 0.0 {
            self.look_timer = self.rng.range(1.6, 3.4);
            self.look_target = match &self.mood {
                MascotMood::Idle | MascotMood::Sleepy => {
                    let r = self.rng.range(0.0, 1.0);
                    if r < 0.45 {
                        (-0.75, 0.05)
                    } else if r < 0.75 {
                        (0.75, 0.05)
                    } else {
                        (0.0, -0.15)
                    }
                }
                MascotMood::Typing { cursor_ratio, .. } => {
                    let gx = (*cursor_ratio * 2.0 - 1.0).clamp(-1.0, 1.0) * 0.85;
                    (gx, 0.45)
                }
                MascotMood::Thinking => {
                    let a = self.time * 1.8;
                    (a.cos() * 0.72, a.sin() * 0.45 - 0.45)
                }
                MascotMood::WebSearch => {
                    let a = self.time * 3.2;
                    (a.cos() * 0.85, a.sin() * 0.3)
                }
                MascotMood::SysSearch => ((self.time * 3.4).sin() * 0.9, 0.1),
                MascotMood::RunningBash => (0.15, 0.55),
                MascotMood::EditingFile => ((self.time * 2.5).sin() * 0.45, 0.45),
                MascotMood::TodoPlan | MascotMood::Celebrate => (0.0, -0.45),
                MascotMood::Confirm | MascotMood::WakePerk => (0.0, -0.15),
                MascotMood::Updating => (0.0, 0.75),
                MascotMood::Error => (self.rng.range(-0.6, 0.6), 0.2),
            };
        }

        // Mood-specific spring targets
        let (ear_down, body_bob_target, eye_widen) = match self.mood {
            MascotMood::Sleepy => (1.0, 1.15, 1.0),
            MascotMood::Thinking => (0.0, ((self.time * 2.5).sin() * 0.65), 1.05),
            MascotMood::WebSearch => (0.0, ((self.time * 4.0).sin() * 0.45), 1.12),
            MascotMood::RunningBash => (-0.35, ((self.time * 14.0).sin() * 0.22), 0.95),
            MascotMood::Confirm | MascotMood::WakePerk => {
                (-0.65, ((self.time * 5.0).sin() * 0.6), 1.2)
            }
            MascotMood::TodoPlan | MascotMood::Celebrate => {
                (-0.45, -(self.time * 6.5).sin().abs() * 1.15, 1.0)
            }
            MascotMood::Error => (0.55, 0.45, 1.05),
            _ => (0.0, (self.time * 2.1).sin() * 0.42, 1.0),
        };
        self.eq_target_ear(ear_down);
        self.body_y.target = body_bob_target;
        self.squash.target = match self.mood {
            MascotMood::Typing { .. } => {
                if self.keystroke_glow > 0.35 {
                    0.12
                } else {
                    0.0
                }
            }
            MascotMood::Sleepy => 0.14 + (self.time * 1.4).sin() * 0.04,
            _ => 0.0,
        };
        self.gaze_x.target = self.look_target.0;
        self.gaze_y.target = self.look_target.1;
        self.eye_open_l.target *= eye_widen;
        self.eye_open_r.target *= eye_widen;

        self.antenna_x.target = ((self.time * 3.1).sin() * 0.7) - self.body_y.vel * 0.045;
        self.antenna_y.target = ((self.time * 2.3).cos() * 0.45) - self.body_y.vel * 0.035;

        // Paws
        let (p_l, p_r) = match self.mood {
            MascotMood::Celebrate | MascotMood::TodoPlan => {
                let w = (self.time * 11.0).sin() * 0.8;
                (-2.6 + w, -2.6 - w)
            }
            MascotMood::Sleepy => (1.3, 1.3),
            MascotMood::Error => (1.5, 1.5),
            MascotMood::RunningBash => {
                let tap = (self.time * 18.0).sin() * 0.55;
                (-0.7 + tap, -0.7 - tap)
            }
            MascotMood::Thinking => {
                let w = (self.time * 3.6).sin() * 0.45;
                (-0.5 + w, -0.5 - w)
            }
            _ => {
                let w = (self.time * 2.4).sin() * 0.35;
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
        self.eye_open_l.step(d);
        self.eye_open_r.step(d);
        self.antenna_x.step(d);
        self.antenna_y.step(d);
        self.paw_l.step(d);
        self.paw_r.step(d);
        self.shake_x.step(d);

        // Continuous particle emitters per mood
        self.ring_cooldown -= d;
        self.spark_cooldown -= d;
        self.wisp_cooldown -= d;
        self.rain_cooldown -= d;
        self.zwisp_cooldown -= d;

        match self.mood {
            MascotMood::WebSearch => {
                if self.ring_cooldown <= 0.0 {
                    self.ring_cooldown = 0.72;
                    let phase = (self.time * 2.5).sin() * 2.0;
                    self.particles
                        .spawn_ring(13.5 + phase, 7.6, 12.0, 0.65, 0.72, palette.web);
                }
            }
            MascotMood::Confirm => {
                if self.ring_cooldown <= 0.0 {
                    self.ring_cooldown = 0.85;
                    self.particles
                        .spawn_ring(13.5, 7.6, 11.0, 0.8, 0.62, palette.warning);
                }
            }
            MascotMood::RunningBash => {
                if self.spark_cooldown <= 0.0 {
                    self.spark_cooldown = self.rng.range(0.06, 0.13);
                    let sx = 13.5 + self.rng.range(-4.2, 4.2);
                    self.particles.spawn_sparks(
                        &mut self.rng,
                        SparkBurst {
                            origin: (sx, 10.6),
                            floor_y: 14.4,
                            count: 2,
                            color: palette.warning,
                            spread: 1.0,
                            speed: 14.0,
                        },
                    );
                }
            }
            MascotMood::EditingFile => {
                if self.spark_cooldown <= 0.0 {
                    self.spark_cooldown = self.rng.range(0.09, 0.17);
                    let side = if self.rng.bool_with(0.5) { 6.8 } else { 20.2 };
                    self.particles.spawn_sparks(
                        &mut self.rng,
                        SparkBurst {
                            origin: (side, 7.8),
                            floor_y: 14.4,
                            count: 2,
                            color: palette.file,
                            spread: 0.9,
                            speed: 8.5,
                        },
                    );
                }
            }
            MascotMood::Updating => {
                if self.rain_cooldown <= 0.0 {
                    self.rain_cooldown = 0.075;
                    let x = self.rng.range(1.5, 26.5);
                    self.particles
                        .spawn_rain(&mut self.rng, x, -0.5, palette.accent);
                }
            }
            MascotMood::Sleepy => {
                if self.zwisp_cooldown <= 0.0 {
                    self.zwisp_cooldown = 0.78;
                    let glyph = if self.rng.bool_with(0.5) { "z" } else { "Z" };
                    let zx = 19.0 + self.rng.range(-0.6, 0.6);
                    self.particles
                        .spawn_text_tag(&mut self.rng, zx, 3.8, glyph, palette.muted);
                }
            }
            MascotMood::Thinking => {
                if self.ring_cooldown <= 0.0 {
                    self.ring_cooldown = 1.1;
                    self.ant_x_wobble();
                }
            }
            MascotMood::Error => {
                if self.spark_cooldown <= 0.0 {
                    self.spark_cooldown = 0.22;
                    let wx = 13.5 + self.rng.range(-4.8, 4.8);
                    self.particles
                        .spawn_wisp(&mut self.rng, wx, 3.8, palette.error, 0.85);
                    if self.rng.bool_with(0.4) {
                        self.shake_x.impulse(-11.0);
                    }
                }
            }
            MascotMood::Idle | MascotMood::Typing { .. } | MascotMood::SysSearch
                if self.wisp_cooldown <= 0.0 =>
            {
                self.wisp_cooldown = self.rng.range(0.42, 0.72);
                let x = self.rng.range(3.2, 24.8);
                self.particles
                    .spawn_wisp(&mut self.rng, x, 13.6, palette.accent, 1.15);
            }
            _ => {}
        }

        self.particles.step(d, 16.0);
    }

    pub fn steer_mood(&mut self, next: MascotMood, pal: FxPalette) {
        if !self.mood_is_same_variant(next) {
            self.set_mood(next, pal);
        } else {
            self.mood = next;
        }
    }

    fn eq_target_ear(&mut self, v: f32) {
        self.ear_l.target = v;
        self.ear_r.target = v;
    }

    pub fn render(&mut self, stage: Rect, buf: &mut Buffer, tier: MascotTier, palette: FxPalette) {
        if stage.width == 0 || stage.height == 0 || tier == MascotTier::Hidden {
            return;
        }
        let (cols, rows, pixel_scale) = match tier {
            MascotTier::Full => (FULL_CANVAS_COLS, FULL_CANVAS_ROWS, 1.0f32),
            MascotTier::Compact => {
                if stage.height >= 5 {
                    (COMPACT_CANVAS_COLS, COMPACT_CANVAS_ROWS, 0.60f32)
                } else {
                    (COMPACT_CANVAS_COLS, 4, 0.54f32)
                }
            }
            MascotTier::Hidden => return,
        };

        let max_rows = stage.height as usize;
        let mut draw_rows = rows.min(max_rows);
        let caption_space = if tier == MascotTier::Full && stage.height >= 10 {
            draw_rows = draw_rows.min(8);
            true
        } else if tier == MascotTier::Full && stage.height == 9 {
            draw_rows = draw_rows.min(8);
            false
        } else {
            false
        };
        if draw_rows == 0 {
            return;
        }

        self.canvas.resize(cols, draw_rows * 2);
        self.paint_vex(pixel_scale, palette);

        let blit_rect = Rect::new(stage.x, stage.y, stage.width, draw_rows as u16);
        self.canvas.blit_to_buffer(blit_rect, buf);
        self.particles.render_text_tags(blit_rect, buf);

        // Row stage.y + 8 is guaranteed blank breathing gap when stage.height >= 10.
        if caption_space {
            let cap = self.mood.caption();
            let cap_w = cap.chars().count() as u16;
            let cap_x = stage.x + stage.width.saturating_sub(cap_w) / 2;
            let cap_y = stage.y + 9;
            let col = crate::shaders::mood_color(self.mood, palette).to_color();
            let st = Style::default()
                .fg(col)
                .bg(Color::Reset)
                .add_modifier(Modifier::BOLD);
            buf.set_stringn(cap_x, cap_y, cap, cap_w as usize, st);
        }
    }

    fn paint_vex(&mut self, scale: f32, pal: FxPalette) {
        let w = self.canvas.width() as f32;
        let h = self.canvas.height() as f32;
        let cx = w * 0.5 - 0.5;
        let cy = if scale >= 0.9 { 7.6 } else { 4.8 };
        let hx = cx + self.shake_x.pos * scale;
        let hy = cy + self.body_y.pos * scale;
        let sq = self.squash.pos;
        let inv_sq = 1.0 / (1.0 + sq * 0.35).max(0.55);
        let sq_f = 1.0 + sq * 0.45;

        let mc = crate::shaders::mood_color(self.mood, pal);
        let sleepy = self.mood == MascotMood::Sleepy;
        let dark_err = self.mood == MascotMood::Error;

        let shell_hi = if sleepy {
            pal.shell_mid.lerp(pal.muted, 0.45)
        } else {
            pal.shell_hi
        };
        let shell_mid = if sleepy {
            FxPalette::sleep_shell_mid()
        } else if dark_err {
            pal.shell_mid.lerp(pal.error, 0.18)
        } else {
            pal.shell_mid
        };
        let shell_lo = if sleepy {
            FxPalette::sleep_shell_lo()
        } else {
            pal.shell_lo
        };
        let shell_rim = pal.shell_rim;
        let body_alpha = if sleepy { 0.82 } else { 1.0 };

        // 1) Back layer: shockwaves, rain, ground shadow glow
        self.particles.render_back(&mut self.canvas);

        let ground_y = (h - 1.0) + self.body_y.pos * 0.10 * scale;
        let hover_lift = (-self.body_y.pos * 0.12).clamp(0.0, 0.45);
        let pulse = 0.5 + 0.5 * (self.time * 4.2).sin();
        self.canvas.fill_ellipse_glow(
            cx,
            ground_y,
            (6.8 + hover_lift * 2.2) * scale,
            1.25 * scale,
            mc.with_alpha((0.28 + 0.12 * pulse) * body_alpha),
        );

        // 2) Back-side (z < 0) orbiting 3D crystals in Thinking
        if self.mood == MascotMood::Thinking {
            self.draw_orbiting_crystals(hx, hy, scale, true, pal);
        }

        // 3) Hover pod + dynamic plasma thruster
        let pod_y = hy + 3.80 * scale;
        let pod_hw = 1.95 * scale * sq_f;
        let pod_hh = 0.80 * scale * inv_sq;
        self.canvas.fill_rounded_rect_shaded(
            hx,
            pod_y,
            pod_hw,
            pod_hh,
            0.65 * scale,
            |nx, ny, sd| {
                let rim = pal.shell_rim.with_alpha(0.95 * body_alpha);
                if sd > -0.25 * scale {
                    return rim;
                }
                let light = ((nx * -0.5 + ny * -0.7) * 0.5 + 0.5).clamp(0.0, 1.0);
                let base = Rgba::from_rgb(24, 38, 54).lerp(Rgba::from_rgb(86, 128, 164), light);
                base.lerp(mc, if ny > 0.3 { 0.28 } else { 0.08 })
                    .with_alpha(body_alpha)
            },
        );

        // Dynamic thruster flame (3 layer plasma cone)
        let flicker1 = (self.time * 27.0).sin();
        let flicker2 = (self.time * 41.0).sin() * 0.5;
        let thrust = if sleepy {
            0.45 + 0.1 * flicker1
        } else if self.mood == MascotMood::Error {
            0.35 + 0.35 * (flicker1.abs())
        } else {
            1.05 + 0.28 * flicker1 + 0.14 * flicker2
        };
        let flame_len = (1.15 * thrust * scale).max(0.35);
        self.canvas.fill_ellipse_glow(
            hx,
            pod_y + pod_hh + flame_len * 0.45,
            (1.8 * scale).max(0.85),
            flame_len * 1.25,
            mc.with_alpha(0.42 * body_alpha),
        );
        self.canvas.fill_ellipse(
            hx,
            pod_y + pod_hh + flame_len * 0.35,
            (1.0 * scale).max(0.5),
            flame_len * 0.68,
            mc.with_alpha(0.88 * body_alpha),
        );
        self.canvas.fill_ellipse(
            hx,
            pod_y + pod_hh + flame_len * 0.18,
            (0.48 * scale).max(0.28),
            flame_len * 0.40,
            Rgba::WHITE.with_alpha(0.95),
        );

        // 4) Articulated fox ears (shaded outer triangles + glowing inner ear)
        let ear_top = 5.0 * scale;
        let ear_l_y = self.ear_l.pos * scale * 0.9;
        let ear_r_y = self.ear_r.pos * scale * 0.9;
        self.draw_fox_ear(
            (hx - 4.2 * scale, hy - ear_top + ear_l_y),
            (hx - 4.8 * scale, hy - 1.6 * scale),
            (hx - 1.4 * scale, hy - 2.4 * scale),
            shell_hi,
            shell_mid,
            shell_rim,
            mc,
            body_alpha,
        );
        self.draw_fox_ear(
            (hx + 4.2 * scale, hy - ear_top + ear_r_y),
            (hx + 4.8 * scale, hy - 1.6 * scale),
            (hx + 1.4 * scale, hy - 2.4 * scale),
            shell_hi,
            shell_mid,
            shell_rim,
            mc,
            body_alpha,
        );

        // 5) Spring-trailing antenna + glowing orb
        let ant_base = (hx, hy - 2.65 * scale);
        let ant_tip = (
            hx + self.antenna_x.pos * scale * 0.75,
            hy - 5.05 * scale + self.antenna_y.pos * scale * 0.5,
        );
        self.canvas.draw_line(
            ant_base.0,
            ant_base.1,
            ant_tip.0,
            ant_tip.1,
            (0.85 * scale).max(0.6),
            pal.shell_mid.with_alpha(body_alpha),
        );
        let orb_r = (0.90 + 0.12 * pulse) * scale;
        self.canvas.fill_circle_glow(
            ant_tip.0,
            ant_tip.1,
            orb_r * 2.6,
            mc.with_alpha((0.58 + 0.18 * pulse) * body_alpha),
        );
        self.canvas.fill_circle(
            ant_tip.0,
            ant_tip.1,
            orb_r,
            mc.lerp(Rgba::WHITE, 0.45).with_alpha(body_alpha),
        );

        // 6) Sculpted cyber-fox head (SDF rounded box with directional 3D lighting)
        let head_hw = 5.25 * scale * sq_f;
        let head_hh = 2.80 * scale * inv_sq;
        let head_r = 1.85 * scale;
        let bounce_col = mc.scale_rgb(0.85);
        self.canvas
            .fill_rounded_rect_shaded(hx, hy, head_hw, head_hh, head_r, |nx, ny, sd| {
                if sd > -0.28 * scale {
                    return pal.shell_rim.with_alpha(0.98 * body_alpha);
                }
                let diffuse = ((nx * -0.52 + ny * -0.72) * 0.5 + 0.5).clamp(0.0, 1.0);
                let base = if diffuse > 0.55 {
                    shell_mid.lerp(shell_hi, (diffuse - 0.55) / 0.45)
                } else {
                    shell_lo.lerp(shell_mid, diffuse / 0.55)
                };
                let bottom_bounce =
                    ((ny - 0.68) / 0.32).clamp(0.0, 1.0) * 0.22 * if sleepy { 0.3 } else { 1.0 };
                let lit = base.lerp(bounce_col, bottom_bounce);
                // Crisp top-left specular highlight arc
                let spec_d = (nx + 0.58).powi(2) + (ny + 0.64).powi(2);
                let spec =
                    ((0.28 - spec_d) / 0.28).clamp(0.0, 1.0) * if sleepy { 0.25 } else { 1.0 };
                lit.lerp(pal.shell_spec, spec * 0.78).with_alpha(body_alpha)
            });

        // 7) Recessed glossy obsidian visor
        let v_hw = 4.10 * scale * sq_f;
        let v_hh = 1.78 * scale * inv_sq;
        let vy = hy + 0.08 * scale;
        self.canvas.fill_rounded_rect_shaded(
            hx,
            vy,
            v_hw + 0.32 * scale,
            v_hh + 0.32 * scale,
            1.55 * scale,
            |_, _, sd| {
                if sd > -0.2 {
                    pal.visor_rim.with_alpha(0.9 * body_alpha)
                } else {
                    Rgba::TRANSPARENT
                }
            },
        );
        self.canvas
            .fill_rounded_rect_shaded(hx, vy, v_hw, v_hh, 1.42 * scale, |nx, ny, _| {
                let glass = pal.visor_bg.lerp(
                    Rgba::from_rgb(18, 30, 48),
                    (ny * -0.5 + 0.5).clamp(0.0, 1.0) * 0.55,
                );
                let diag = ((nx * 0.75 + ny * 0.66) + 0.88).abs();
                let gloss = (-(diag * diag) / 0.045).exp() * 0.24;
                glass.lerp(pal.visor_gloss, gloss).with_alpha(body_alpha)
            });

        // 8) Procedural glowing LED eyes + catchlights
        let gx = self.gaze_x.pos.clamp(-1.0, 1.0) * 0.72 * scale;
        let gy = self.gaze_y.pos.clamp(-1.0, 1.0) * 0.42 * scale;
        let eye_sep = 1.95 * scale * sq_f;
        let lx = hx - eye_sep + gx;
        let rx = hx + eye_sep + gx;
        let ey = vy + gy;
        let open_l = self.eye_open_l.pos.clamp(0.0, 1.25);
        let open_r = self.eye_open_r.pos.clamp(0.0, 1.25);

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

        // Soft additive bloom behind both eyes
        self.canvas
            .fill_circle_glow(lx, ey, 2.1 * scale, eye_col.with_alpha(0.34 * body_alpha));
        self.canvas
            .fill_circle_glow(rx, ey, 2.1 * scale, eye_col.with_alpha(0.34 * body_alpha));

        let blink_wink = self.mood == MascotMood::EditingFile
            && ((self.time / 0.48).max(0.0) as u32).is_multiple_of(2);

        self.draw_eye(lx, ey, true, open_l * 1.22, eye_col, scale, body_alpha);
        self.draw_eye(
            rx,
            ey,
            false,
            if blink_wink { 0.12 } else { open_r * 1.22 },
            eye_col,
            scale,
            body_alpha,
        );

        // Extra mood-specific visor overlays
        match self.mood {
            MascotMood::Thinking => {
                // Soft shimmering scanline hint
                let sy = vy + ((self.time * 3.2) % 1.0 - 0.5) * v_hh * 1.6;
                self.canvas.draw_line(
                    hx - v_hw + 0.5,
                    sy,
                    hx + v_hw - 0.5,
                    sy,
                    0.5,
                    eye_col.with_alpha(0.22),
                );
            }
            MascotMood::WebSearch => {
                let pulse_r = 1.15 + 1.15 * ((self.time * 2.8) % 1.0);
                self.canvas.stroke_ring(
                    hx,
                    vy,
                    pulse_r * scale,
                    0.48,
                    pal.web.with_alpha((1.18 - pulse_r * 0.55).clamp(0.0, 0.8)),
                );
            }
            MascotMood::SysSearch => {
                // Holographic sweeping scanner laser across visor
                let scan_x = hx + ((self.time * 4.4).sin()) * (v_hw - 0.45);
                self.canvas.draw_line(
                    scan_x,
                    vy - v_hh,
                    scan_x,
                    vy + v_hh,
                    0.45,
                    pal.find.with_alpha(0.45),
                );
                self.canvas.draw_line(
                    scan_x,
                    vy - v_hh,
                    scan_x,
                    vy + v_hh,
                    0.2,
                    Rgba::WHITE.with_alpha(0.55),
                );
            }
            MascotMood::TodoPlan | MascotMood::Celebrate => {
                // Rosy cheek glow dots
                self.canvas.fill_circle(
                    hx - 3.25 * scale * sq_f,
                    vy + 1.15 * scale,
                    0.85 * scale,
                    eye_col.with_alpha(0.28 * body_alpha),
                );
                self.canvas.fill_circle(
                    hx + 3.25 * scale * sq_f,
                    vy + 1.15 * scale,
                    0.85 * scale,
                    eye_col.with_alpha(0.28 * body_alpha),
                );
            }
            MascotMood::Confirm | MascotMood::WakePerk => {
                let r = (0.75 + 0.35 * (self.time * 10.0).sin().abs()) * scale;
                self.canvas
                    .stroke_ring(lx, ey, r * 1.55, 0.44, eye_col.with_alpha(0.42));
                self.canvas
                    .stroke_ring(rx, ey, r * 1.55, 0.44, eye_col.with_alpha(0.42));
            }
            _ => {}
        }

        // 9) Minimal expressive micro-mouth on chin
        self.draw_mouth(hx, hy + 2.02 * scale, scale, eye_col, body_alpha);

        // 10) Floating side paws
        let paw_x = 7.15 * scale * sq_f;
        let paw_base_y = hy + 1.05 * scale;
        let paw_col = shell_mid.with_alpha(body_alpha);
        let paw_hi = shell_hi.with_alpha(body_alpha);
        let pl_y = paw_base_y + self.paw_l.pos * scale;
        let pr_y = paw_base_y + self.paw_r.pos * scale;
        self.canvas
            .fill_ellipse(hx - paw_x, pl_y, 0.85 * scale, 1.15 * scale, paw_col);
        self.canvas.fill_circle(
            hx - paw_x - 0.12 * scale,
            pl_y - 0.32 * scale,
            0.42 * scale,
            paw_hi,
        );
        self.canvas
            .fill_ellipse(hx + paw_x, pr_y, 0.85 * scale, 1.15 * scale, paw_col);
        self.canvas.fill_circle(
            hx + paw_x + 0.12 * scale,
            pr_y - 0.32 * scale,
            0.42 * scale,
            paw_hi,
        );

        // 11) Front-side (z >= 0) orbiting 3D crystals in Thinking
        if self.mood == MascotMood::Thinking {
            self.draw_orbiting_crystals(hx, hy, scale, false, pal);
        }

        // 12) Holographic full-body mint scanline sweep during SysSearch
        if self.mood == MascotMood::SysSearch {
            let sx = 1.2 + ((self.time * 1.65) % 1.0) * (w - 2.4);
            self.canvas
                .draw_line(sx, 0.5, sx, h - 1.5, 0.45, pal.find.with_alpha(0.14));
            self.canvas
                .draw_line(sx, 1.0, sx, h - 2.0, 0.2, Rgba::WHITE.with_alpha(0.18));
        }

        // 13) Error glitch tear slices
        if self.mood == MascotMood::Error {
            let phase = (self.time * 13.0).max(0.0) as u32;
            if phase.is_multiple_of(3) {
                let tear_y = ((self.time * 23.0) as usize
                    % self.canvas.height().saturating_sub(2).max(1))
                    + 1;
                for x in 2..(self.canvas.width() as i32 - 2) {
                    if (x as u32 * 3 + phase).is_multiple_of(5) {
                        self.canvas
                            .blend_px(x, tear_y as i32, pal.error.with_alpha(0.55));
                    }
                }
            }
        }

        // 14) Front particles (sparks, fireworks, wisps)
        self.particles.render_front_canvas(&mut self.canvas);

        // 15) Extra crisp status badge tags near aura outside head
        let tag_alpha = 0.65 + 0.35 * pulse;
        match self.mood {
            MascotMood::Confirm => {
                if pulse > 0.35 {
                    self.draw_badge_glyph(
                        (hx + 10.6 * scale) as i32,
                        (hy - 2.4 * scale) as i32,
                        pal.warning.with_alpha(tag_alpha),
                    );
                }
            }
            MascotMood::Error => {
                self.draw_badge_glyph(
                    (hx + 10.6 * scale) as i32,
                    (hy - 1.2 * scale) as i32,
                    pal.error.with_alpha(0.85),
                );
            }
            MascotMood::RunningBash => {
                let cur = ((self.time * 7.0) as i32) % 3;
                let dx = (hx + 10.6 * scale) as i32;
                let dy = (hy + 0.9 * scale) as i32;
                if cur != 2 {
                    self.canvas.blend_px(dx, dy - 1, pal.warning);
                    self.canvas.blend_px(dx + 1, dy, pal.warning);
                    if cur == 0 {
                        self.canvas.blend_px(dx, dy + 1, pal.warning);
                    }
                }
                self.canvas
                    .blend_px(dx + 1, dy + 2, pal.warning.with_alpha(0.85));
            }
            MascotMood::EditingFile => {
                let sym_phase = ((self.time * 5.2).max(0.0) as u32) % 4;
                let bx = (hx + 10.6 * scale) as i32;
                let by = (hy - 1.8 * scale) as i32;
                if sym_phase.is_multiple_of(2) {
                    self.canvas.blend_px(bx, by, pal.file);
                    self.canvas.blend_px(bx, by + 2, pal.file);
                    self.canvas.blend_px(bx - 1, by + 1, pal.file);
                    self.canvas.blend_px(bx + 1, by + 1, pal.file);
                } else {
                    self.canvas.blend_px(bx, by + 1, pal.file);
                    self.canvas.blend_px(bx - 1, by + 1, pal.file);
                    self.canvas.blend_px(bx + 1, by + 1, pal.file);
                }
            }
            _ => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_fox_ear(
        &mut self,
        tip: (f32, f32),
        outer_base: (f32, f32),
        inner_base: (f32, f32),
        shell_hi: Rgba,
        shell_mid: Rgba,
        shell_rim: Rgba,
        glow: Rgba,
        body_alpha: f32,
    ) {
        self.canvas
            .fill_triangle_shaded(tip, outer_base, inner_base, |w0, w1, w2| {
                let tip_w = w0;
                let base_w = w2.max(w1);
                if tip_w > 0.84 || base_w < 0.08 {
                    return shell_rim.with_alpha(0.95 * body_alpha);
                }
                shell_hi
                    .lerp(shell_mid, (1.0 - tip_w).clamp(0.0, 1.0) * 0.75)
                    .with_alpha(body_alpha)
            });
        // Inner lit ear triangle
        let c = (
            (tip.0 + outer_base.0 + inner_base.0) / 3.0,
            (tip.1 + outer_base.1 + inner_base.1) / 3.0,
        );
        let shrink = 0.56;
        let tip_in = (
            tip.0 + (c.0 - tip.0) * shrink,
            tip.1 + (c.1 - tip.1) * shrink,
        );
        let ob_in = (
            outer_base.0 + (c.0 - outer_base.0) * shrink,
            outer_base.1 + (c.1 - outer_base.1) * shrink,
        );
        let ib_in = (
            inner_base.0 + (c.0 - inner_base.0) * shrink,
            inner_base.1 + (c.1 - inner_base.1) * shrink,
        );
        self.canvas
            .fill_triangle_shaded(tip_in, ob_in, ib_in, |_, _, _| {
                glow.lerp(Rgba::WHITE, 0.25).with_alpha(0.62 * body_alpha)
            });
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_eye(
        &mut self,
        x: f32,
        y: f32,
        is_left: bool,
        open: f32,
        col: Rgba,
        scale: f32,
        body_alpha: f32,
    ) {
        let rx = 1.05 * scale;
        let ry = 1.18 * scale;
        let hot = col.lerp(Rgba::WHITE, 0.42).with_alpha(body_alpha);
        let base = col.with_alpha(body_alpha);

        match self.mood {
            MascotMood::TodoPlan | MascotMood::Celebrate => {
                // Happy arched ^ eyes
                for i in -3..=3 {
                    let t = i as f32 / 3.2;
                    let px = x + t * rx * 1.28;
                    let py = y + (t * t) * ry * 0.92 - ry * 0.18;
                    self.canvas
                        .fill_circle(px, py, (0.68 * scale).max(0.45), hot);
                }
            }
            MascotMood::Error => {
                // Crisp diagonal X eyes with subtle jitter
                let j = (self.time * 28.0).sin() * 0.35 * scale;
                let r = 1.35 * scale;
                self.canvas
                    .draw_line(x - r + j, y - r, x + r + j, y + r, 0.78 * scale, hot);
                self.canvas
                    .draw_line(x + r + j, y - r, x - r + j, y + r, 0.78 * scale, hot);
            }
            MascotMood::Confirm | MascotMood::WakePerk => {
                // Wide alert ring + bright core
                self.canvas
                    .stroke_ring(x, y, 1.28 * scale, 0.62 * scale, base);
                self.canvas.fill_circle(x, y, 0.86 * scale, hot);
            }
            _ => {
                if open < 0.26 {
                    // Closed / blinking smooth horizontal arc
                    self.canvas
                        .draw_line(x - rx, y, x + rx, y, 0.65 * scale, base);
                    return;
                }
                let ry_cur = ry * (open * 0.85 + 0.1).clamp(0.2, 1.22);
                self.canvas.fill_ellipse(x, y, rx, ry_cur, base);
                self.canvas
                    .fill_ellipse(x, y - 0.08 * scale, rx * 0.62, ry_cur * 0.55, hot);
                if open > 0.55 {
                    // Crisp catchlight pixel
                    self.canvas.fill_circle(
                        x - rx * 0.38,
                        y - ry_cur * 0.34,
                        (0.42 * scale).max(0.32),
                        Rgba::WHITE,
                    );
                }
                // Determined angled brow for bash
                if self.mood == MascotMood::RunningBash {
                    let dir = if is_left { 1.0 } else { -1.0 };
                    self.canvas.draw_line(
                        x - dir * rx * 1.25,
                        y - ry * 0.82,
                        x + dir * rx * 0.75,
                        y - ry * 1.45,
                        0.72 * scale,
                        col,
                    );
                }
            }
        }
    }

    fn draw_mouth(&mut self, hx: f32, my: f32, scale: f32, col: Rgba, body_alpha: f32) {
        let c = col.with_alpha(0.86 * body_alpha);
        match self.mood {
            MascotMood::TodoPlan | MascotMood::Celebrate => {
                for i in -2..=2 {
                    let t = i as f32 / 2.0;
                    let px = hx + t * 1.45 * scale;
                    let py = my + (t * t) * 0.72 * scale;
                    self.canvas.fill_circle(px, py, (0.5 * scale).max(0.35), c);
                }
            }
            MascotMood::Error => {
                for i in -2..=2 {
                    let t = i as f32 / 2.0;
                    let px = hx + t * 1.35 * scale;
                    let py = my + 0.55 * scale - (t * t) * 0.62 * scale;
                    self.canvas.fill_circle(px, py, (0.5 * scale).max(0.35), c);
                }
            }
            MascotMood::Thinking => {
                for i in 0..7 {
                    let t = i as f32 / 6.0;
                    let px = hx - 1.45 * scale + t * 2.9 * scale;
                    let py = my - 0.25 * scale + (t * std::f32::consts::TAU).sin() * 0.36 * scale;
                    self.canvas.fill_circle(px, py, (0.46 * scale).max(0.32), c);
                }
            }
            MascotMood::Confirm | MascotMood::Typing { .. } | MascotMood::WakePerk => {
                let r = if self.mood == MascotMood::Confirm {
                    (0.62 + 0.14 * (self.time * 9.0).sin().abs()) * scale
                } else {
                    0.56 * scale
                };
                self.canvas
                    .fill_circle(hx, my + 0.15 * scale, r.max(0.35), c);
            }
            MascotMood::Sleepy => {
                self.canvas
                    .fill_circle(hx, my + 0.15 * scale, 0.45 * scale, col.with_alpha(0.6));
            }
            _ => {
                self.canvas.draw_line(
                    hx - 1.15 * scale,
                    my,
                    hx + 1.15 * scale,
                    my,
                    0.56 * scale,
                    c,
                );
            }
        }
    }

    fn draw_orbiting_crystals(&mut self, hx: f32, hy: f32, scale: f32, back: bool, pal: FxPalette) {
        let cols = [pal.accent, pal.web, Rgba::WHITE];
        for (i, &base_col) in cols.iter().enumerate() {
            let angle = self.time * 2.6 + i as f32 * (std::f32::consts::TAU / 3.0);
            let oz = angle.sin();
            if (oz < 0.0) != back {
                continue;
            }
            let ox = angle.cos() * (8.6 * scale);
            let oy = oz * (1.75 * scale) + (self.time * 2.2 + i as f32).sin() * 0.55 * scale;
            let px = hx + ox;
            let py = hy - 1.1 * scale + oy;
            let size = if back { 0.95 } else { 1.35 } * scale;
            let alpha = if back { 0.48 } else { 0.98 };
            let c = base_col.with_alpha(alpha);
            if !back {
                self.canvas
                    .fill_circle_glow(px, py, size * 2.5, c.with_alpha(0.45));
            }
            // Diamond crystal shape (2 triangles)
            self.canvas.fill_triangle_shaded(
                (px, py - size * 1.25),
                (px - size * 0.85, py),
                (px + size * 0.85, py),
                |_, _, _| c,
            );
            self.canvas.fill_triangle_shaded(
                (px, py + size * 1.25),
                (px - size * 0.85, py),
                (px + size * 0.85, py),
                |_, _, _| c.lerp(Rgba::WHITE, 0.25).with_alpha(alpha * 0.85),
            );
            self.canvas
                .blend_px(px.round() as i32, py.round() as i32, Rgba::WHITE);
        }
    }

    fn draw_badge_glyph(&mut self, x: i32, y: i32, col: Rgba) {
        let h = self.canvas.height() as i32;
        let clamp_y = |yy: i32| yy.clamp(1, h - 2);
        for dy in 0..4 {
            self.canvas.blend_px(x, clamp_y(y + dy), col);
        }
        self.canvas.blend_px(x, clamp_y(y + 6), col);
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
        assert_eq!(tier_for_width(77), MascotTier::Compact);
        assert_eq!(tier_for_width(78), MascotTier::Full);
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
    fn full_stage_keeps_breathing_row_blank_and_shows_caption_across_all_moods() {
        let pal = FxPalette::dark();
        let stage = Rect::new(46, 0, 28, 10);
        for &mood in ALL_MOODS {
            let mut vex = VexEngine::new();
            vex.set_mood(mood, pal);
            for tick in 0..12 {
                vex.step(0.033, pal);
                let mut term = Terminal::new(TestBackend::new(80, 11)).unwrap();
                term.draw(|f| {
                    vex.render(stage, f.buffer_mut(), MascotTier::Full, pal);
                })
                .unwrap();
                let buf = term.backend().buffer();
                let mut half_ink = false;
                for y in 0..8u16 {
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
                        buf[(x, stage.y + 8)].symbol(),
                        " ",
                        "mood={mood:?} tick={tick} polluted breathing row 8 at x={x}"
                    );
                }
                let mut row9 = String::new();
                for x in stage.x..stage.x + stage.width {
                    row9.push_str(buf[(x, stage.y + 9)].symbol());
                }
                assert!(
                    row9.contains(mood.caption()),
                    "mood={mood:?} missing caption {:?}, got {:?}",
                    mood.caption(),
                    row9
                );
            }
        }
    }

    #[test]
    fn compact_stage_renders_half_blocks_within_bounds() {
        let pal = FxPalette::dark();
        let stage = Rect::new(14, 0, 16, 5);
        for &mood in ALL_MOODS {
            let mut vex = VexEngine::new();
            vex.set_mood(mood, pal);
            vex.step(0.033, pal);
            let mut term = Terminal::new(TestBackend::new(32, 6)).unwrap();
            term.draw(|f| {
                vex.render(stage, f.buffer_mut(), MascotTier::Compact, pal);
            })
            .unwrap();
            let buf = term.backend().buffer();
            let mut ink = false;
            for y in 0..5u16 {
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
