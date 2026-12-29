use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

use crate::canvas::SubpixelCanvas;
use crate::color::Rgba;
use crate::spring::Rng;

const MAX_PARTICLES: usize = 72;

#[derive(Debug, Clone)]
pub enum ParticleKind {
    Spark { heat: f32, floor_y: f32 },
    Wisp,
    Rain { length: f32 },
    ShockRing { max_r: f32 },
    PixelStar { size: i32 },
    Smoke,
    TextTag { glyph: &'static str },
}

#[derive(Debug, Clone)]
pub struct Particle {
    pub kind: ParticleKind,
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    pub age: f32,
    pub life: f32,
    pub size: f32,
    pub color: Rgba,
    pub phase: f32,
}

pub struct SparkBurst {
    pub origin: (f32, f32),
    pub floor_y: f32,
    pub count: usize,
    pub color: Rgba,
    pub spread: f32,
    pub speed: f32,
}

#[derive(Debug, Clone, Default)]
pub struct ParticleSystem {
    particles: Vec<Particle>,
}

impl ParticleSystem {
    pub fn new() -> Self {
        Self {
            particles: Vec::with_capacity(MAX_PARTICLES),
        }
    }

    pub fn count(&self) -> usize {
        self.particles.len()
    }

    fn push(&mut self, p: Particle) {
        if self.particles.len() >= MAX_PARTICLES {
            if let Some(pos) = self
                .particles
                .iter()
                .position(|q| !matches!(q.kind, ParticleKind::ShockRing { .. }))
            {
                self.particles.remove(pos);
            } else {
                self.particles.remove(0);
            }
        }
        self.particles.push(p);
    }

    pub fn spawn_fireworks(
        &mut self,
        rng: &mut Rng,
        ox: f32,
        oy: f32,
        floor_y: f32,
        palette_mix: [Rgba; 4],
        count: usize,
    ) {
        let n = count.min(18);
        for i in 0..n {
            let angle =
                (i as f32 / n.max(1) as f32) * std::f32::consts::TAU + rng.range(-0.18, 0.18);
            let radius = rng.range(10.4, 14.4);
            let speed = rng.range(4.0, 9.5);
            let col = palette_mix[i % palette_mix.len()];
            self.push(Particle {
                kind: ParticleKind::Spark { heat: 1.0, floor_y },
                x: ox + angle.cos() * radius,
                y: oy + angle.sin() * radius * 0.88,
                vx: angle.cos() * speed,
                vy: angle.sin() * speed - 5.5,
                age: 0.0,
                life: rng.range(0.6, 1.2),
                size: 1.0,
                color: col,
                phase: 0.0,
            });
        }
    }

    pub fn spawn_sparks(&mut self, rng: &mut Rng, burst: SparkBurst) {
        for _ in 0..burst.count {
            let vx = rng.range(-burst.spread, burst.spread) * burst.speed * 0.45;
            let vy = rng.range(-burst.speed, -burst.speed * 0.25);
            self.push(Particle {
                kind: ParticleKind::Spark {
                    heat: 1.0,
                    floor_y: burst.floor_y,
                },
                x: burst.origin.0 + rng.range(-1.0, 1.0),
                y: burst.origin.1 + rng.range(-0.6, 0.6),
                vx,
                vy,
                age: 0.0,
                life: rng.range(0.32, 0.72),
                size: 1.0,
                color: burst.color,
                phase: 0.0,
            });
        }
    }

    pub fn spawn_ring(
        &mut self,
        cx: f32,
        cy: f32,
        max_r: f32,
        thickness: f32,
        life: f32,
        color: Rgba,
    ) {
        self.push(Particle {
            kind: ParticleKind::ShockRing {
                max_r: max_r + thickness * 0.25,
            },
            x: cx,
            y: cy,
            vx: 0.0,
            vy: 0.0,
            age: 0.0,
            life,
            size: thickness,
            color,
            phase: 0.0,
        });
    }

    pub fn spawn_wisp(&mut self, rng: &mut Rng, x: f32, y: f32, color: Rgba, life: f32) {
        self.push(Particle {
            kind: ParticleKind::Wisp,
            x,
            y,
            vx: rng.range(-2.0, 2.0),
            vy: rng.range(-5.0, -2.0),
            age: 0.0,
            life,
            size: 1.0,
            color,
            phase: rng.range(0.0, std::f32::consts::TAU),
        });
    }

    pub fn spawn_rain(&mut self, rng: &mut Rng, x: f32, y_start: f32, color: Rgba) {
        self.push(Particle {
            kind: ParticleKind::Rain {
                length: rng.range(2.0, 3.2),
            },
            x,
            y: y_start,
            vx: 0.0,
            vy: rng.range(22.0, 30.0),
            age: 0.0,
            life: rng.range(0.28, 0.44),
            size: 1.0,
            color,
            phase: 0.0,
        });
    }

    pub fn spawn_pixel_star(&mut self, rng: &mut Rng, x: f32, y: f32, color: Rgba, life: f32) {
        self.push(Particle {
            kind: ParticleKind::PixelStar { size: 1 },
            x,
            y,
            vx: rng.range(-1.5, 1.5),
            vy: rng.range(-2.8, -1.2),
            age: 0.0,
            life,
            size: 1.0,
            color,
            phase: rng.range(0.0, std::f32::consts::TAU),
        });
    }

    pub fn spawn_smoke(&mut self, rng: &mut Rng, x: f32, y: f32, color: Rgba) {
        self.push(Particle {
            kind: ParticleKind::Smoke,
            x,
            y,
            vx: rng.range(0.6, 1.8),
            vy: rng.range(-3.0, -1.8),
            age: 0.0,
            life: rng.range(0.65, 1.0),
            size: 1.0,
            color,
            phase: 0.0,
        });
    }

    pub fn spawn_text_tag(
        &mut self,
        rng: &mut Rng,
        x: f32,
        y: f32,
        glyph: &'static str,
        color: Rgba,
    ) {
        self.push(Particle {
            kind: ParticleKind::TextTag { glyph },
            x,
            y,
            vx: rng.range(1.5, 3.2),
            vy: rng.range(-5.0, -3.0),
            age: 0.0,
            life: rng.range(0.95, 1.65),
            size: 1.0,
            color,
            phase: rng.range(0.0, std::f32::consts::TAU),
        });
    }

    pub fn step(&mut self, dt: f32, canvas_h: f32) {
        if dt <= 0.0 || self.particles.is_empty() {
            return;
        }
        let d = dt.clamp(0.0, 0.05);
        let mut i = 0;
        while i < self.particles.len() {
            let p = &mut self.particles[i];
            p.age += d;
            if p.age >= p.life {
                self.particles.swap_remove(i);
                continue;
            }
            match &mut p.kind {
                ParticleKind::Spark { heat, floor_y } => {
                    p.vy += 24.0 * d;
                    p.x += p.vx * d;
                    p.y += p.vy * d;
                    *heat = (*heat - d * 0.95).max(0.0);
                    if p.y >= *floor_y && p.vy > 0.0 {
                        p.y = *floor_y;
                        p.vy = -p.vy * 0.5;
                        p.vx *= 0.7;
                    }
                }
                ParticleKind::Wisp => {
                    p.x += (p.vx + (p.age * 5.0 + p.phase).sin() * 1.8) * d;
                    p.y += p.vy * d;
                }
                ParticleKind::Rain { .. } => {
                    p.y += p.vy * d;
                    if p.y > canvas_h + 1.0 {
                        p.age = p.life;
                    }
                }
                ParticleKind::ShockRing { .. } => {}
                ParticleKind::PixelStar { .. } => {
                    p.x += p.vx * d;
                    p.y += p.vy * d;
                }
                ParticleKind::Smoke => {
                    p.x += p.vx * d;
                    p.y += p.vy * d;
                }
                ParticleKind::TextTag { .. } => {
                    p.x += p.vx * d;
                    p.y += p.vy * d;
                }
            }
            i += 1;
        }
    }

    pub fn render_back(&self, canvas: &mut SubpixelCanvas) {
        self.render_back_at(0, 0, canvas);
    }

    pub fn render_back_at(&self, ox: i32, oy: i32, canvas: &mut SubpixelCanvas) {
        for p in &self.particles {
            let t = (p.age / p.life).clamp(0.0, 1.0);
            match p.kind {
                ParticleKind::ShockRing { max_r } => {
                    let base_r = 9.5f32;
                    let span = (max_r - base_r).max(3.5);
                    let r = (base_r + span * t).round() as i32;
                    let fade = (1.0 - t).powf(1.3);
                    let alpha = (fade * p.color.a).clamp(0.0, 1.0);
                    if alpha > 0.06 && r > 0 {
                        let faded_col = p.color.scale_rgb(0.28 + 0.52 * fade).with_alpha(alpha);
                        canvas.stroke_pixel_ring(
                            ox + p.x.round() as i32,
                            oy + p.y.round() as i32,
                            r,
                            faded_col,
                        );
                    }
                }
                ParticleKind::Rain { length } => {
                    let alpha = (1.0 - t * 0.55).clamp(0.0, 1.0) * p.color.a;
                    let x = ox + p.x.round() as i32;
                    let y_head = oy + p.y.round() as i32;
                    let len = (length.round() as i32).max(1);
                    if alpha > 0.08 {
                        canvas.blend_px(x, y_head, p.color.with_alpha(alpha.clamp(0.0, 1.0)));
                        if len >= 2 {
                            canvas.blend_px(
                                x,
                                y_head - 1,
                                p.color
                                    .scale_rgb(0.62)
                                    .with_alpha((alpha * 0.65).clamp(0.0, 1.0)),
                            );
                        }
                        if len >= 3 {
                            canvas.blend_px(
                                x,
                                y_head - 2,
                                p.color
                                    .scale_rgb(0.36)
                                    .with_alpha((alpha * 0.45).clamp(0.0, 1.0)),
                            );
                        }
                    }
                }
                _ => {}
            }
        }
    }

    pub fn render_front_canvas(&self, canvas: &mut SubpixelCanvas) {
        self.render_front_at(0, 0, canvas);
    }

    pub fn render_front_at(&self, ox: i32, oy: i32, canvas: &mut SubpixelCanvas) {
        for p in &self.particles {
            let t = (p.age / p.life).clamp(0.0, 1.0);
            match p.kind {
                ParticleKind::Spark { heat, .. } => {
                    let life_fade = (1.0 - t).powf(1.1);
                    let alpha = life_fade.clamp(0.0, 1.0);
                    let hot = Rgba::WHITE.lerp(p.color, (1.0 - heat).clamp(0.0, 1.0));
                    let x = ox + p.x.round() as i32;
                    let y = oy + p.y.round() as i32;
                    // Crisp 1px bright pixel + tiny trailing pixel along velocity
                    let tx = ox + (p.x - p.vx * 0.032).round() as i32;
                    let ty = oy + (p.y - p.vy * 0.032).round() as i32;
                    if (tx != x || ty != y) && alpha > 0.25 {
                        canvas.blend_px(
                            tx,
                            ty,
                            p.color
                                .scale_rgb(0.58)
                                .with_alpha((alpha * 0.7).clamp(0.0, 1.0)),
                        );
                    }
                    canvas.set_px(x, y, hot.with_alpha(alpha));
                }
                ParticleKind::Wisp => {
                    let alpha = ((1.0 - t).sin() * 0.9).clamp(0.0, 1.0) * p.color.a;
                    if alpha > 0.1 {
                        canvas.blend_px(
                            ox + p.x.round() as i32,
                            oy + p.y.round() as i32,
                            p.color.with_alpha(alpha),
                        );
                    }
                }
                ParticleKind::PixelStar { size } => {
                    let alpha = ((1.0 - t) * 1.15).clamp(0.0, 1.0);
                    let x = ox + p.x.round() as i32;
                    let y = oy + p.y.round() as i32;
                    let col = p.color.lerp(Rgba::WHITE, 0.35).with_alpha(alpha);
                    canvas.set_px(x, y, col);
                    if size >= 1 && t < 0.55 {
                        let arm = if t < 0.25 { 2 } else { 1 };
                        let dim = p.color.with_alpha(alpha * 0.72);
                        canvas.blend_px(x - arm, y, dim);
                        canvas.blend_px(x + arm, y, dim);
                        canvas.blend_px(x, y - arm, dim);
                        canvas.blend_px(x, y + arm, dim);
                    }
                }
                ParticleKind::Smoke => {
                    let alpha = ((1.0 - t) * 0.72).clamp(0.0, 1.0) * p.color.a;
                    if alpha > 0.1 {
                        let x = ox + p.x.round() as i32;
                        let y = oy + p.y.round() as i32;
                        let w = if t > 0.45 { 2 } else { 1 };
                        canvas.blend_px(x, y, p.color.with_alpha(alpha));
                        canvas.blend_px(x + 1, y, p.color.with_alpha(alpha * 0.75));
                        if w == 2 {
                            canvas.blend_px(x, y - 1, p.color.with_alpha(alpha * 0.55));
                        }
                    }
                }
                _ => {}
            }
        }
    }

    pub fn render_text_tags(&self, area: Rect, buf: &mut Buffer) {
        for p in &self.particles {
            if let ParticleKind::TextTag { glyph } = p.kind {
                let t = (p.age / p.life).clamp(0.0, 1.0);
                if t > 0.84 {
                    continue;
                }
                let col = area.x as i32 + (p.x / 2.0).round() as i32;
                let row = area.y as i32 + (p.y / 2.0).floor() as i32;
                if col < area.x as i32
                    || row < area.y as i32
                    || col >= (area.x + area.width) as i32
                    || row >= (area.y + area.height) as i32
                {
                    continue;
                }
                let brightness = if t > 0.58 { 0.6 } else { 1.0 };
                let color = p.color.scale_rgb(brightness).to_color();
                let st = Style::default()
                    .fg(color)
                    .bg(Color::Reset)
                    .add_modifier(Modifier::BOLD);
                buf.set_stringn(col as u16, row as u16, glyph, 1, st);
            }
        }
    }

    /// Screen-space overlay text tags that bleed outside a fixed canvas box while preserving cell bg.
    pub fn render_text_tags_overlay(&self, origin_x: i32, origin_y: i32, buf: &mut Buffer) {
        let area = buf.area;
        let min_x = area.x as i32;
        let min_y = area.y as i32;
        let max_x = (area.x + area.width) as i32;
        let max_y = (area.y + area.height) as i32;
        for p in &self.particles {
            if let ParticleKind::TextTag { glyph } = p.kind {
                let t = (p.age / p.life).clamp(0.0, 1.0);
                if t > 0.84 {
                    continue;
                }
                let col = origin_x + (p.x / 2.0).round() as i32;
                let row = origin_y + (p.y / 2.0).floor() as i32;
                if col < min_x || row < min_y || col >= max_x || row >= max_y {
                    continue;
                }
                let ux = col as u16;
                let uy = row as u16;
                let brightness = if t > 0.58 { 0.6 } else { 1.0 };
                let color = p.color.scale_rgb(brightness).to_color();
                let existing_bg = buf[(ux, uy)].bg;
                let st = Style::default()
                    .fg(color)
                    .bg(existing_bg)
                    .add_modifier(Modifier::BOLD);
                buf.set_stringn(ux, uy, glyph, 1, st);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn particles_expire_cleanly() {
        let mut sys = ParticleSystem::new();
        let mut rng = Rng::new(7);
        sys.spawn_fireworks(&mut rng, 16.0, 10.0, 18.0, [Rgba::WHITE; 4], 8);
        sys.spawn_ring(16.0, 10.0, 12.0, 0.8, 0.7, Rgba::WHITE);
        assert_eq!(sys.count(), 9);
        for _ in 0..35 {
            sys.step(0.05, 20.0);
        }
        assert_eq!(sys.count(), 0);
    }
}
