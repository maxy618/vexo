use crate::canvas::SubpixelCanvas;
use crate::color::{FxPalette, Rgba};

pub const SKILL_LOADING_DUR: f32 = 1.45;
pub const SKILL_LOADED_DUR: f32 = 1.25;
pub const SKILL_VARIANTS: u8 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillKind {
    Pptx,
    Docx,
    Pdf,
    Media,
    SystemdOps,
    NetDebug,
    Data,
    LinuxRescue,
    SecAudit,
    Custom,
}

impl SkillKind {
    pub fn from_slug(name: &str) -> Self {
        match name
            .trim()
            .trim_start_matches('@')
            .to_ascii_lowercase()
            .as_str()
        {
            "pptx" => Self::Pptx,
            "docx" => Self::Docx,
            "pdf" => Self::Pdf,
            "media" => Self::Media,
            "systemd-ops" | "systemd" => Self::SystemdOps,
            "net-debug" | "net" => Self::NetDebug,
            "data" => Self::Data,
            "linux-rescue" | "rescue" => Self::LinuxRescue,
            "sec-audit" | "sec" => Self::SecAudit,
            _ => Self::Custom,
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::Pptx => 0,
            Self::Docx => 1,
            Self::Pdf => 2,
            Self::Media => 3,
            Self::SystemdOps => 4,
            Self::NetDebug => 5,
            Self::Data => 6,
            Self::LinuxRescue => 7,
            Self::SecAudit => 8,
            Self::Custom => 9,
        }
    }

    pub fn variant_count(self) -> u8 {
        SKILL_VARIANTS
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillPhase {
    Loading,
    Loaded,
}

#[derive(Debug, Clone)]
pub struct SkillStage {
    pub name: String,
    pub kind: SkillKind,
    pub variant: u8,
    pub phase: SkillPhase,
    pub elapsed: f32,
    pub loading_dur: f32,
    pub loaded_dur: f32,
    pub transitioned_loaded: bool,
}

impl SkillStage {
    pub fn new_loading(name: &str, variant: u8) -> Self {
        let clean = name.trim().trim_start_matches('@').to_string();
        let kind = SkillKind::from_slug(&clean);
        Self {
            name: clean,
            kind,
            variant: variant % SKILL_VARIANTS,
            phase: SkillPhase::Loading,
            elapsed: 0.0,
            loading_dur: SKILL_LOADING_DUR,
            loaded_dur: SKILL_LOADED_DUR,
            transitioned_loaded: false,
        }
    }

    pub fn new_loaded(name: &str, variant: u8) -> Self {
        let mut s = Self::new_loading(name, variant);
        s.phase = SkillPhase::Loaded;
        s.loading_dur = 0.0;
        s.transitioned_loaded = true;
        s
    }

    pub fn progress(&self) -> f32 {
        let dur = match self.phase {
            SkillPhase::Loading => self.loading_dur.max(0.01),
            SkillPhase::Loaded => self.loaded_dur.max(0.01),
        };
        (self.elapsed / dur).clamp(0.0, 1.0)
    }

    pub fn is_finished(&self) -> bool {
        match self.phase {
            SkillPhase::Loading => false,
            SkillPhase::Loaded => self.elapsed >= self.loaded_dur,
        }
    }
}

pub fn accent_stops(kind: SkillKind, pal: FxPalette) -> [Rgba; 3] {
    let amber = Rgba::from_rgb(255, 168, 76);
    let cobalt = Rgba::from_rgb(102, 168, 255);
    let crimson = Rgba::from_rgb(255, 98, 118);
    let magenta = Rgba::from_rgb(232, 121, 249);
    let emerald = Rgba::from_rgb(74, 242, 176);
    let cyan = Rgba::from_rgb(56, 226, 255);
    let gold = Rgba::from_rgb(250, 204, 72);
    let pearl = Rgba::from_rgb(240, 246, 255);
    match kind {
        SkillKind::Pptx => [amber, pal.coral, cyan],
        SkillKind::Docx => [cobalt, pearl, pal.accent],
        SkillKind::Pdf => [crimson, amber, pearl],
        SkillKind::Media => [magenta, pal.file, cyan],
        SkillKind::SystemdOps => [emerald, pal.warning, cyan],
        SkillKind::NetDebug => [cyan, cobalt, emerald],
        SkillKind::Data => [emerald, gold, cyan],
        SkillKind::LinuxRescue => [amber, emerald, pal.coral],
        SkillKind::SecAudit => [emerald, cyan, pearl],
        SkillKind::Custom => [pal.accent, pal.file, emerald],
    }
}

pub fn paw_offsets(stage: &SkillStage) -> (f32, f32, f32, f32) {
    let t = stage.elapsed;
    let p = stage.progress();
    let lift = match stage.phase {
        SkillPhase::Loading => (p * std::f32::consts::PI).sin(),
        SkillPhase::Loaded => ((1.0 - p) * std::f32::consts::PI).sin(),
    };
    match (stage.kind, stage.variant) {
        (SkillKind::Pptx, 0) => (
            -2.4 * lift,
            -3.2 * lift + (t * 6.0).sin() * 0.6,
            2.4 * lift,
            -3.2 * lift - (t * 6.0).sin() * 0.6,
        ),
        (SkillKind::Pptx, 1) => (0.6, 0.4, 3.6 * lift, -4.8 * lift),
        (SkillKind::Docx, 1) => (-3.8 * lift, -2.4 * lift, 3.8 * lift, -2.4 * lift),
        (SkillKind::Docx, 2) => (0.5, 0.3, 1.8 * lift, -5.2 * lift),
        (SkillKind::Pdf, 1) => (-3.2 * lift, -1.8 * lift, 3.2 * lift, -1.8 * lift),
        (SkillKind::Media, 0) => (
            -1.6 * lift,
            -4.2 * lift + (t * 8.5).sin() * 1.2,
            1.6 * lift,
            -4.2 * lift - (t * 8.5).sin() * 1.2,
        ),
        (SkillKind::SystemdOps, 0) => (
            (t * 6.4).cos() * 2.6 * lift,
            -3.0 * lift + (t * 6.4).sin() * 1.6,
            -(t * 6.4).cos() * 2.6 * lift,
            -3.0 * lift - (t * 6.4).sin() * 1.6,
        ),
        (SkillKind::NetDebug, 0) => (
            -2.0 * lift,
            -3.4 * lift,
            3.2 * (t * 7.0).sin().abs() * lift,
            -4.4 * ((t * 7.0).sin().abs()) * lift,
        ),
        (SkillKind::Data, 0) => (-1.2 * lift, -3.8 * lift, -1.2 * lift, -1.1 * lift),
        (SkillKind::SecAudit, 0) => (
            -0.8 * lift,
            -4.6 * lift + (t * 10.0).sin() * 0.8,
            0.8 * lift,
            -4.6 * lift - (t * 10.0).sin() * 0.8,
        ),
        (_, 1) => {
            let c = (t * 6.5).sin().abs() * lift;
            (-2.8 * c, -4.4 * c, 2.8 * c, -4.4 * c)
        }
        (_, 2) => (
            -1.8 * lift + (t * 5.0).sin() * 0.9,
            -4.0 * lift,
            1.8 * lift - (t * 5.0).sin() * 0.9,
            -4.0 * lift,
        ),
        (_, _) => {
            let w = (t * 5.4).sin() * lift;
            (-1.6 * lift, -3.8 * lift + w, 1.6 * lift, -3.8 * lift - w)
        }
    }
}

fn clamp_y(y: i32, compact: bool) -> Option<i32> {
    // Canvas y in subpixel rows: full 0..19 (row 10 is subpixels 20..21 which is outside 0..19),
    // compact 0..11. Keep strictly above/around sprite without touching footer.
    if compact {
        if (0..12).contains(&y) { Some(y) } else { None }
    } else if (0..20).contains(&y) {
        Some(y)
    } else {
        None
    }
}

fn px(c: &mut SubpixelCanvas, x: i32, y: i32, col: Rgba, compact: bool) {
    if let Some(cy) = clamp_y(y, compact) {
        c.set_px(x, cy, col);
    }
}

fn glow(c: &mut SubpixelCanvas, x: i32, y: i32, col: Rgba, compact: bool) {
    if let Some(cy) = clamp_y(y, compact) {
        c.add_glow_px(x, cy, col);
    }
}

fn rect_stroke(c: &mut SubpixelCanvas, x0: i32, y0: i32, w: i32, h: i32, col: Rgba, compact: bool) {
    if w <= 0 || h <= 0 {
        return;
    }
    for dx in 0..w {
        px(c, x0 + dx, y0, col, compact);
        px(c, x0 + dx, y0 + h - 1, col, compact);
    }
    for dy in 0..h {
        px(c, x0, y0 + dy, col, compact);
        px(c, x0 + w - 1, y0 + dy, col, compact);
    }
}

fn rect_fill(c: &mut SubpixelCanvas, x0: i32, y0: i32, w: i32, h: i32, col: Rgba, compact: bool) {
    if w <= 0 || h <= 0 {
        return;
    }
    let y_max = if compact { 12 } else { 20 };
    let x_end = (x0 + w).min(c.width() as i32);
    let y_end = (y0 + h).min(y_max).min(c.height() as i32);
    let x_start = x0.max(0);
    let y_start = y0.max(0);
    for yy in y_start..y_end {
        for xx in x_start..x_end {
            c.set_px(xx, yy, col);
        }
    }
}

pub fn paint_overlay(
    canvas: &mut SubpixelCanvas,
    stage: &SkillStage,
    gx: i32,
    gy: i32,
    pal: FxPalette,
    compact: bool,
) {
    let p = stage.progress();
    let t = stage.elapsed;
    let loaded = stage.phase == SkillPhase::Loaded;
    let stops = accent_stops(stage.kind, pal);
    let c0 = stops[0];
    let c1 = stops[1];
    let c2 = stops[2];
    let hi = if loaded { pal.success } else { c2 };
    let scale_y = if compact { 0.6 } else { 1.0 };
    let up_y = |dy: f32| -> i32 { gy + (dy * scale_y).round() as i32 };

    match (stage.kind, stage.variant) {
        // --- PPTX: Slides / deck choreography ---
        (SkillKind::Pptx, 0) => {
            // Carousel Flip: two glowing 16:9 mini slides orbiting & flipping across top
            let orbit = p * std::f32::consts::PI * 2.0;
            for k in 0..2 {
                let ang = orbit + k as f32 * std::f32::consts::PI;
                let cx = gx + (ang.cos() * 11.5).round() as i32;
                let cy = up_y(-8.0) + (ang.sin() * 2.4).round() as i32;
                let w = 6 + ((ang.sin().abs()) * 2.0).round() as i32;
                rect_stroke(canvas, cx - w / 2, cy - 2, w.max(3), 5, c0, compact);
                if w >= 5 {
                    px(canvas, cx - w / 2 + 1, cy - 1, hi, compact);
                    px(canvas, cx - w / 2 + 2, cy - 1, c2, compact);
                    px(canvas, cx - w / 2 + 1, cy + 1, pal.muted, compact);
                }
                glow(canvas, cx, cy, c0.with_alpha(0.45), compact);
            }
        }
        (SkillKind::Pptx, 1) => {
            // Projector Beam: cone from Vex antenna projecting floating bar-chart frame
            let bx = gx + 8;
            let by = up_y(-8.0);
            for i in 0..=10 {
                let frac = i as f32 / 10.0;
                let x = (gx as f32 + (bx - gx) as f32 * frac).round() as i32;
                let y = (gy as f32 - 7.0 + (by as f32 - (gy as f32 - 7.0)) * frac).round() as i32;
                let col = c0.with_alpha(0.25 + 0.65 * frac);
                px(canvas, x, y, col, compact);
                px(canvas, x, y + 1, col.with_alpha(0.35), compact);
                px(canvas, x, y - 1, col.with_alpha(0.35), compact);
            }
            rect_stroke(
                canvas,
                bx - 4,
                by - 3,
                9,
                6,
                c0.lerp(Rgba::WHITE, 0.35),
                compact,
            );
            let bars = [2, 4, 3, 5];
            for (bi, &bh) in bars.iter().enumerate() {
                let bar_h = ((bh as f32 * (0.4 + 0.6 * p)).round() as i32).max(1);
                rect_fill(
                    canvas,
                    bx - 2 + bi as i32 * 2,
                    by + 2 - bar_h,
                    1,
                    bar_h,
                    if loaded { hi } else { c2 },
                    compact,
                );
            }
        }
        (SkillKind::Pptx, 2) => {
            // Deck Fan: 3 overlapping mini cards fanning out above ears and locking in
            let spread = ((p * 1.4).min(1.0) * 10.0).round() as i32;
            for k in -1..=1 {
                let cx = gx + k * ((3 + spread) / 2).max(2);
                let cy = up_y(-8.0) + (1 - k.abs()) * 2;
                let col = if loaded {
                    hi
                } else if k == 0 {
                    c0
                } else {
                    c2
                };
                rect_stroke(canvas, cx - 3, cy - 2, 7, 5, col, compact);
                if k == 0 {
                    px(canvas, cx - 1, cy, Rgba::WHITE, compact);
                    px(canvas, cx, cy, pal.coral, compact);
                    px(canvas, cx + 1, cy, pal.coral, compact);
                }
            }
        }

        // --- DOCX: Page / GOST / Seal ---
        (SkillKind::Docx, 0) => {
            // Typewriter carriage: sheet with margin ticks + sweeping carriage bar
            let sx = gx + 7;
            let sy = up_y(-8.0);
            rect_stroke(canvas, sx - 4, sy - 3, 9, 7, c0, compact);
            for row in 0..3i32 {
                let len = 2 + ((row + (t * 5.0) as i32) % 3);
                for dx in 0..len {
                    px(
                        canvas,
                        sx - 2 + dx,
                        sy - 1 + row,
                        c1.with_alpha(0.85),
                        compact,
                    );
                }
            }
            let sweep = ((t * 5.0).sin() * 3.0).round() as i32;
            rect_fill(
                canvas,
                sx - 2 + sweep,
                sy - 2,
                1,
                4,
                if loaded { hi } else { c2 },
                compact,
            );
            // Margin ticks on left
            px(canvas, sx - 5, sy - 3, c2, compact);
            px(canvas, sx - 5, sy + 3, c2, compact);
        }
        (SkillKind::Docx, 1) => {
            // GOST Caliper: twin calipers clamping exact margins
            let clamp = ((p * 1.6).min(1.0) * 8.0).round() as i32;
            let lx = gx - 12 + clamp;
            let rx = gx + 12 - clamp;
            let ty = up_y(-9.0);
            let col = if loaded { hi } else { c0 };
            for dy in -3..=5 {
                px(
                    canvas,
                    lx,
                    up_y(-9.0) + (dy as f32 * scale_y) as i32,
                    col,
                    compact,
                );
                px(
                    canvas,
                    rx,
                    up_y(-9.0) + (dy as f32 * scale_y) as i32,
                    col,
                    compact,
                );
            }
            rect_stroke(canvas, lx, ty, (rx - lx + 1).max(2), 3, c1, compact);
            // Center 30mm / 15mm gold highlight
            px(canvas, gx, ty + 1, pal.success, compact);
            px(canvas, gx - 1, ty + 1, pal.success, compact);
            px(canvas, gx + 1, ty + 1, pal.success, compact);
        }
        (SkillKind::Docx, 2) => {
            // Wax Seal Stamp: scroll unrolling + crimson/gold seal drop
            let sx = gx - 8;
            let sy = up_y(-8.0);
            let unroll = ((p * 9.0).round() as i32).max(3);
            rect_stroke(canvas, sx, sy - 2, unroll, 6, c0, compact);
            // Vertical wax seal dropping onto right side of rolled page
            let drop_y = gy - 9 + ((1.0 - p).max(0.0) * 4.0).round() as i32;
            let wx = sx + unroll + 3;
            let seal_col = if loaded || p > 0.75 { hi } else { pal.error };
            rect_fill(canvas, wx - 1, drop_y - 1, 3, 3, seal_col, compact);
            px(canvas, wx, drop_y, pal.warning, compact);
            glow(canvas, wx, drop_y, seal_col.with_alpha(0.5), compact);
        }

        // --- PDF: Crimson crystallization / press / glyph bind ---
        (SkillKind::Pdf, 0) => {
            // Laser Bind: vertical crimson scanline crystallizing a page
            let ox = gx - 8;
            let oy = up_y(-8.0);
            let scan_x = ox + (p * 11.0).round() as i32;
            let h = if compact { 5 } else { 7 };
            rect_stroke(canvas, ox, oy, 12, h, c0.with_alpha(0.8), compact);
            for yy in (oy + 1)..(oy + h - 1) {
                for xx in (ox + 1)..=(scan_x.min(ox + 10)) {
                    if (xx + yy) % 2 == 0 {
                        px(canvas, xx, yy, c1.with_alpha(0.75), compact);
                    }
                }
            }
            rect_fill(
                canvas,
                scan_x,
                oy - 1,
                1,
                h + 2,
                if loaded { hi } else { pal.error },
                compact,
            );
            glow(canvas, scan_x, oy + h / 2, c0.with_alpha(0.65), compact);
        }
        (SkillKind::Pdf, 1) => {
            // Origami Press: top/bottom plates compressing sparks into PDF badge
            let squeeze = ((1.0 - ((p * 1.8).min(1.0))) * 4.0).round() as i32;
            let top_y = up_y(-9.5) + squeeze;
            let bot_y = up_y(-4.5) - squeeze;
            let x0 = gx - 4;
            let w = 9;
            rect_fill(canvas, x0, top_y, w, 2, c0, compact);
            rect_fill(
                canvas,
                x0,
                bot_y,
                w,
                2,
                if loaded { hi } else { c1 },
                compact,
            );
            let mid = (top_y + bot_y) / 2;
            px(canvas, gx, mid, Rgba::WHITE, compact);
            px(canvas, gx - 2, mid, pal.warning, compact);
            px(canvas, gx + 2, mid, pal.warning, compact);
        }
        (SkillKind::Pdf, 2) => {
            // Glyph Rain converging into bound PDF frame
            let fx = gx - 5;
            let fy = up_y(-8.5);
            for i in 0..6 {
                let prog = ((t * 1.6 + i as f32 * 0.15) % 1.0).min(1.0);
                let start_x = gx - 10 + i * 4;
                let gx_pos = (start_x as f32 + (gx - start_x) as f32 * prog).round() as i32;
                let gy_pos =
                    (up_y(-11.0) as f32 + (fy as f32 - up_y(-11.0) as f32) * prog).round() as i32;
                px(canvas, gx_pos, gy_pos, c0.lerp(Rgba::WHITE, 0.35), compact);
                px(canvas, gx_pos + 1, gy_pos, c1, compact);
            }
            rect_stroke(canvas, fx, fy, 11, 6, if loaded { hi } else { c0 }, compact);
            px(canvas, gx - 1, fy + 3, pal.error, compact);
            px(canvas, gx, fy + 3, pal.error, compact);
            px(canvas, gx + 1, fy + 3, pal.error, compact);
        }

        // --- MEDIA: Equalizer / Filmstrip / Wave ribbon ---
        (SkillKind::Media, 0) => {
            // Neon Spectrum Equalizer
            let heights = [3.0, 6.0, 4.0, 7.0, 5.0, 6.5, 3.5];
            for (i, &base_h) in heights.iter().enumerate() {
                let wave = 0.45 + 0.55 * ((t * 9.0 + i as f32 * 1.1).sin().abs());
                let bh = (base_h * wave * (if compact { 0.6 } else { 1.0 }))
                    .round()
                    .max(1.0) as i32;
                let bx = gx - 15 + i as i32 * 4 + 1;
                let by = up_y(2.0);
                let col = if loaded {
                    hi
                } else if i % 2 == 0 {
                    c0
                } else {
                    c2
                };
                rect_fill(canvas, bx, by - bh, 2, bh, col, compact);
                if i == 3 && !compact {
                    px(canvas, bx, by - bh - 1, Rgba::WHITE, compact);
                }
            }
        }
        (SkillKind::Media, 1) => {
            // Filmstrip Reel streaming across top
            let shift = ((t * 16.0).round() as i32) % 8;
            let y = up_y(-9.0);
            for i in -1..5 {
                let fx = gx - 16 + i * 8 + shift;
                if fx + 6 < 0 || fx >= canvas.width() as i32 {
                    continue;
                }
                rect_stroke(canvas, fx, y, 7, 4, c0, compact);
                px(canvas, fx + 2, y + 1, if loaded { hi } else { c2 }, compact);
                px(canvas, fx + 3, y + 1, c1, compact);
                px(canvas, fx + 4, y + 2, c0, compact);
            }
        }
        (SkillKind::Media, 2) => {
            // Soundwave Orbit ribbon
            let y0 = up_y(-8.5);
            for x in 1..(canvas.width() as i32 - 1) {
                let phase = x as f32 * 0.55 - t * 11.0;
                let amp =
                    (2.6 * (if compact { 0.6 } else { 1.0 }) * (0.5 + 0.5 * p.sin())).max(1.0);
                let y = y0 + (phase.sin() * amp).round() as i32;
                let col = if x % 3 == 0 {
                    c0
                } else if x % 3 == 1 {
                    c2
                } else {
                    c1
                };
                px(canvas, x, y, col, compact);
                if loaded && x % 4 == 0 {
                    px(canvas, x, y - 1, hi, compact);
                }
            }
        }

        // --- SYSTEMD-OPS: Gears / ECG / Power ignition ---
        (SkillKind::SystemdOps, 0) => {
            // Interlocking counter-rotating pixel gears
            let draw_gear = |c: &mut SubpixelCanvas,
                             cx: i32,
                             cy: i32,
                             r: i32,
                             teeth: usize,
                             phase: f32,
                             col: Rgba,
                             compact_flag: bool| {
                for dy in -r..=r {
                    for dx in -r..=r {
                        let dist = ((dx * dx + dy * dy) as f32).sqrt();
                        if (dist - r as f32).abs() <= 0.7 || dist <= 1.2 {
                            px(c, cx + dx, cy + dy, col, compact_flag);
                        }
                    }
                }
                for i in 0..teeth {
                    let a = phase + i as f32 * (std::f32::consts::TAU / teeth as f32);
                    let tx = cx + (a.cos() * (r as f32 + 1.3)).round() as i32;
                    let ty = cy
                        + (a.sin() * (r as f32 + 1.3) * (if compact_flag { 0.6 } else { 1.0 }))
                            .round() as i32;
                    px(c, tx, ty, col, compact_flag);
                    glow(c, tx, ty, col.with_alpha(0.4), compact_flag);
                }
            };
            let y = up_y(-8.2);
            draw_gear(
                canvas,
                gx - 4,
                y,
                3,
                8,
                t * 5.0,
                if loaded { hi } else { c0 },
                compact,
            );
            draw_gear(canvas, gx + 4, y, 3, 8, -t * 5.0 + 0.4, c2, compact);
        }
        (SkillKind::SystemdOps, 1) => {
            // Heartbeat ECG oscilloscope
            let y0 = up_y(-8.5);
            let shift = ((t * 18.0).round() as i32) % 16;
            for x in 1..(canvas.width() as i32 - 1) {
                let local = (x + shift) % 16;
                let dy = match local {
                    5 | 6 => -1,
                    7 => -4,
                    8 => 3,
                    9 | 10 => 0,
                    _ => 0,
                };
                let col = if local == 7 {
                    Rgba::WHITE
                } else if loaded {
                    hi
                } else {
                    c0
                };
                px(canvas, x, y0 + dy, col, compact);
                if local == 7 {
                    px(canvas, x, y0 + dy - 1, c2, compact);
                }
            }
        }
        (SkillKind::SystemdOps, 2) => {
            // Unit Ignition vertical power bars charging bottom-to-top
            let bars = 5;
            let fill_p = (p * 1.4).min(1.0);
            for i in 0..bars {
                let local_p = ((fill_p * bars as f32 - i as f32) / 1.5).clamp(0.0, 1.0);
                let bh = (local_p * 6.0 * scale_y).round().max(1.0) as i32;
                let bx = gx - 8 + i * 4;
                let by = up_y(-6.0);
                let col = if loaded {
                    hi
                } else if local_p >= 1.0 {
                    c0
                } else {
                    c2
                };
                rect_fill(canvas, bx, by - bh, 2, bh, col, compact);
            }
        }

        // --- NET-DEBUG: Packet hop / Sonar sweep / Tunnel gate ---
        (SkillKind::NetDebug, 0) => {
            // Packet Ping-Pong between 3 glowing nodes
            let ny = up_y(-8.2);
            let nodes = [gx - 10, gx, gx + 10];
            for &nx in &nodes {
                rect_fill(canvas, nx - 1, ny - 1, 3, 3, c1, compact);
                rect_stroke(canvas, nx - 2, ny - 2, 5, 5, c0, compact);
            }
            let hop = (t * 2.8).fract();
            let seg = ((t * 2.8).floor() as usize) % 2;
            let ax = nodes[seg] as f32;
            let bx = nodes[seg + 1] as f32;
            let cx = (ax + (bx - ax) * hop).round() as i32;
            let cy = ny + ((hop * std::f32::consts::PI).sin() * 3.0 * scale_y).round() as i32;
            rect_fill(
                canvas,
                cx - 1,
                cy - 1,
                3,
                2,
                if loaded { hi } else { Rgba::WHITE },
                compact,
            );
            glow(canvas, cx, cy, c0.with_alpha(0.7), compact);
        }
        (SkillKind::NetDebug, 1) => {
            // Sonar Sweep rotating radar arm
            let cx = gx;
            let cy = up_y(-8.2);
            let rx = 11.0;
            let ry = 3.2 * scale_y;
            let sweep = t * 7.0;
            for i in 0..=24 {
                let a = (i as f32 / 24.0) * std::f32::consts::TAU;
                let x = cx + (a.cos() * rx).round() as i32;
                let y = cy + (a.sin() * ry).round() as i32;
                px(canvas, x, y, c0.with_alpha(0.55), compact);
            }
            for k in 0..4 {
                let a = sweep - k as f32 * 0.22;
                let x = cx + (a.cos() * rx * (1.0 - k as f32 * 0.08)).round() as i32;
                let y = cy + (a.sin() * ry * (1.0 - k as f32 * 0.08)).round() as i32;
                let col = c2.with_alpha(1.0 - k as f32 * 0.2);
                rect_fill(canvas, x - 1, y, 2, 2, col, compact);
            }
            for &(bx, by) in &[(cx - 6, cy - 1), (cx + 5, cy + 1), (cx + 2, cy - 2)] {
                if ((sweep + bx as f32 * 0.3).sin().abs()) > 0.7 || loaded {
                    px(canvas, bx, by, hi, compact);
                    glow(canvas, bx, by, hi.with_alpha(0.5), compact);
                }
            }
        }
        (SkillKind::NetDebug, 2) => {
            // WireGuard Tunnel Gate + streaming encrypted bits
            let gx0 = gx - 6;
            let gy0 = up_y(-9.5);
            rect_stroke(canvas, gx0, gy0, 13, 2, c0, compact);
            rect_stroke(canvas, gx0, up_y(-5.0), 13, 2, c0, compact);
            let bits = 5;
            for i in 0..bits {
                let bt = (t * 2.2 + i as f32 / bits as f32).fract();
                let x = gx - 5 + (bt * 11.0).round() as i32;
                let y = up_y(-8.2) + if i % 2 == 0 { -1 } else { 1 };
                let col = if loaded {
                    hi
                } else if i % 2 == 0 {
                    Rgba::WHITE
                } else {
                    c2
                };
                px(canvas, x, y, col, compact);
                glow(canvas, x, y, col.with_alpha(0.45), compact);
            }
        }

        // --- DATA: Rising bars / Matrix sifter / Scatter constellation ---
        (SkillKind::Data, 0) => {
            // Rising bar chart balancing
            let vals = [2.0, 3.5, 5.5, 4.2, 6.5];
            let base_y = up_y(-6.5);
            for (i, &v) in vals.iter().enumerate() {
                let h = ((v * (0.35 + 0.65 * p)) * scale_y).round().max(1.0) as i32;
                let bx = gx - 9 + (i as i32) * 4;
                let col = if loaded {
                    hi
                } else if v > 5.0 {
                    pal.warning
                } else {
                    c0
                };
                rect_fill(canvas, bx, base_y - h, 2, h, col, compact);
                px(canvas, bx, base_y - h, Rgba::WHITE, compact);
            }
            rect_fill(
                canvas,
                gx - 10,
                base_y + 1,
                21,
                1,
                c1.with_alpha(0.75),
                compact,
            );
        }
        (SkillKind::Data, 1) => {
            // Matrix Sifter falling rows converging into cubes
            let top_y = up_y(-10.5);
            let bot_y = up_y(-6.8);
            for col_i in 0..7 {
                let sx = gx - 10 + col_i * 3;
                let prog = ((t * 2.1 + col_i as f32 * 0.19) % 1.0).min(1.0);
                let x = (sx as f32 + (gx - 4 + (col_i / 3) * 4 - sx) as f32 * prog).round() as i32;
                let y = (top_y as f32 + (bot_y - top_y) as f32 * prog).round() as i32;
                let col = if prog > 0.8 {
                    if loaded { hi } else { pal.warning }
                } else {
                    c0
                };
                px(canvas, x, y, col, compact);
                px(canvas, x + 1, y, col.with_alpha(0.65), compact);
            }
            rect_stroke(canvas, gx - 5, bot_y - 1, 11, 3, c1, compact);
        }
        (SkillKind::Data, 2) => {
            // Scatter Constellation + trendline
            let pts = [(-9, -7), (-5, -8), (0, -9), (4, -8), (8, -6), (10, -7)];
            for i in 0..pts.len().saturating_sub(1) {
                let (x1, y1) = pts[i];
                let (x2, y2) = pts[i + 1];
                let steps = 6;
                for s in 0..=steps {
                    let f = s as f32 / steps as f32;
                    let xx = gx + (x1 as f32 + (x2 - x1) as f32 * f).round() as i32;
                    let yy = up_y(y1 as f32 + (y2 - y1) as f32 * f);
                    px(canvas, xx, yy, c0.with_alpha(0.55), compact);
                }
            }
            let active_dot = ((t * 2.5).floor() as usize) % pts.len();
            for (idx, &(dx, dy)) in pts.iter().enumerate() {
                let col = if idx == active_dot || loaded { hi } else { c2 };
                let x = gx + dx;
                let y = up_y(dy as f32);
                rect_fill(canvas, x - 1, y - 1, 2, 2, col, compact);
                if idx == active_dot {
                    glow(canvas, x, y, col.with_alpha(0.6), compact);
                }
            }
        }

        // --- LINUX-RESCUE: Beacon / Defib pulse / Med cross ---
        (SkillKind::LinuxRescue, 0) => {
            // Beacon Strobe alternating amber/emerald lasers
            let pulse = ((t * 4.5).sin().abs()).clamp(0.2, 1.0);
            let y_base = up_y(-9.0);
            let col = if loaded { hi } else { c0 };
            for i in 0..=10 {
                let f = i as f32 / 10.0;
                let xl = (gx as f32 - f * 15.0).round() as i32;
                let xr = (gx as f32 + f * 15.0).round() as i32;
                let yy = y_base - (f * 2.2 * scale_y).round() as i32;
                px(
                    canvas,
                    xl,
                    yy,
                    col.with_alpha(pulse * (1.0 - f * 0.6)),
                    compact,
                );
                px(
                    canvas,
                    xr,
                    yy,
                    col.with_alpha(pulse * (1.0 - f * 0.6)),
                    compact,
                );
            }
            px(canvas, gx, gy - 8, Rgba::WHITE, compact);
        }
        (SkillKind::LinuxRescue, 1) => {
            // Defib Recovery Shock-Ring flipping sparks emerald
            let r = (3.0 + p * 9.0).round() as i32;
            let cy = up_y(-8.3);
            let col = if p > 0.5 || loaded { hi } else { pal.error };
            for i in 0..20 {
                let a = i as f32 / 20.0 * std::f32::consts::TAU;
                let x = gx + (a.cos() * r as f32).round() as i32;
                let y = cy + (a.sin() * r as f32 * 0.45 * scale_y).round() as i32;
                px(canvas, x, y, col, compact);
            }
            // Lightning tick at center
            rect_fill(canvas, gx, cy - 3, 2, 3, col, compact);
            rect_fill(canvas, gx - 1, cy, 2, 3, col, compact);
        }
        (SkillKind::LinuxRescue, 2) => {
            // Med-Cross Hologram
            let cx = gx + 8;
            let cy = up_y(-8.5);
            let col = if loaded { hi } else { c0 };
            rect_fill(canvas, cx - 1, cy - 3, 3, 7, col, compact);
            rect_fill(canvas, cx - 3, cy - 1, 7, 3, col, compact);
            px(canvas, cx, cy, Rgba::WHITE, compact);
            glow(canvas, cx, cy, col.with_alpha(0.45), compact);
        }

        // --- SEC-AUDIT: Hex Shield / Retina Lock / Perimeter sweep ---
        (SkillKind::SecAudit, 0) => {
            // Hex Shield assembling + glint
            let cx = gx;
            let cy = up_y(-8.4);
            let col = if loaded { hi } else { c0 };
            let segments = 12usize;
            let visible = ((p * 1.3).min(1.0) * segments as f32).ceil() as usize;
            for i in 0..visible.min(segments) {
                let a = i as f32 / segments as f32 * std::f32::consts::TAU;
                let x = cx + (a.cos() * 11.0).round() as i32;
                let y = cy + (a.sin() * 3.6 * scale_y).round() as i32;
                px(canvas, x, y, col, compact);
                px(canvas, x + 1, y, col.with_alpha(0.7), compact);
            }
            // Center shield core checkmark
            if p > 0.55 || loaded {
                px(canvas, cx - 1, cy, Rgba::WHITE, compact);
                px(canvas, cx, cy + 1, Rgba::WHITE, compact);
                px(canvas, cx + 1, cy - 1, Rgba::WHITE, compact);
            }
        }
        (SkillKind::SecAudit, 1) => {
            // Retina Lock: 4 corner brackets snapping inward
            let gap = ((1.0 - ((p * 1.6).min(1.0))) * 5.0).round() as i32;
            let cx = gx;
            let cy = up_y(-8.4);
            let hw = 6 + gap;
            let hh = (2 + gap / 2).max(2);
            let col = if loaded { hi } else { c0 };
            for &sx in &[-1i32, 1] {
                for &sy in &[-1i32, 1] {
                    for d in 0..4 {
                        px(canvas, cx + sx * hw, cy + sy * hh, col, compact);
                        px(canvas, cx + sx * (hw - d), cy + sy * hh, col, compact);
                        px(canvas, cx + sx * hw, cy + sy * (hh - d / 2), col, compact);
                    }
                }
            }
            px(
                canvas,
                cx,
                cy,
                if loaded { hi } else { Rgba::WHITE },
                compact,
            );
            glow(canvas, cx, cy, col.with_alpha(0.45), compact);
        }
        (SkillKind::SecAudit, 2) => {
            // Perimeter Sweep dual laser lines
            let cy = up_y(-8.4);
            let sx = ((t * 14.0).sin() * 12.0).round() as i32;
            let col = if loaded { hi } else { c2 };
            for dy in -4..=4 {
                let yy = cy + (dy as f32 * scale_y).round() as i32;
                if (dy + (t * 8.0) as i32).abs() <= 2 {
                    px(canvas, gx + sx, yy, col, compact);
                    px(canvas, gx - sx, yy, c0, compact);
                } else {
                    px(canvas, gx + sx, yy, col.with_alpha(0.25), compact);
                }
            }
            rect_fill(canvas, gx - 1, cy - 1, 3, 3, Rgba::WHITE, compact);
        }

        // --- CUSTOM / DISTILLED SKILLS ---
        (SkillKind::Custom, 0) => {
            // Crystal Forge: spiraling runes converging into core orb
            let cx = gx + 7;
            let cy = up_y(-8.4);
            let spin = t * 6.5;
            for i in 0..4 {
                let a = spin + i as f32 * (std::f32::consts::PI * 0.5);
                let rad = 8.0 * (1.0 - p * 0.65);
                let x = cx + (a.cos() * rad).round() as i32;
                let y = cy + (a.sin() * rad * 0.48).round() as i32;
                rect_fill(
                    canvas,
                    x - 1,
                    y,
                    2,
                    2,
                    if loaded { hi } else { c0 },
                    compact,
                );
                glow(canvas, x, y, c2.with_alpha(0.45), compact);
            }
            rect_fill(canvas, cx - 1, cy - 1, 3, 3, Rgba::WHITE, compact);
        }
        (SkillKind::Custom, 1) => {
            // Cartridge Snap: pixel cartridge drops into head slot
            let cy = up_y(-10.5) + (p * 4.5).round() as i32;
            let cx = gx + 7;
            rect_stroke(
                canvas,
                cx - 3,
                cy - 2,
                7,
                4,
                if loaded { hi } else { c0 },
                compact,
            );
            rect_fill(canvas, cx - 2, cy, 5, 1, c2, compact);
            rect_fill(canvas, cx - 1, cy - 3, 3, 1, pal.warning, compact);
            glow(canvas, cx, cy, c0.with_alpha(0.45), compact);
        }
        (SkillKind::Custom, _) => {
            // Neural Bloom: branching pixel constellation blooming from antenna
            let cx = gx;
            let cy = up_y(-10.0);
            let rays = 7;
            for i in 0..rays {
                let a =
                    -std::f32::consts::PI + (i as f32 / (rays - 1) as f32) * std::f32::consts::PI;
                let len = (2.0 + p * 8.0) * if i % 2 == 0 { 1.0 } else { 0.72 };
                let x0 = cx + (a.cos() * len * 0.5).round() as i32;
                let y0 = cy + (a.sin() * len * 0.4 * scale_y).round() as i32;
                let x1 = gx + 7 + (a.cos() * len).round() as i32;
                let y1 = cy + (a.sin() * len * 0.42 * scale_y).round() as i32;
                px(canvas, x0, y0, c1, compact);
                px(canvas, x1, y1, if loaded { hi } else { c0 }, compact);
                glow(canvas, x1, y1, c2.with_alpha(0.45), compact);
            }
        }
        _ => {}
    }
}
