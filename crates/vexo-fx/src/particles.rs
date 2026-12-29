use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

use crate::canvas::SubpixelCanvas;
use crate::color::Rgba;
use crate::spring::Rng;

const MAX_PARTICLES: usize = 64;

#[derive(Debug, Clone)]
pub enum ParticleKind {
    Spark { heat: f32, floor_y: f32 },
    Wisp,
    Rain { length: f32 },
    ShockRing { max_r: f32, thickness: f32 },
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
        palette_mix: [Rgba; 3],
        count: usize,
    ) {
        let n = count.min(18);
        for i in 0..n {
            let angle =
                (i as f32 / n.max(1) as f32) * std::f32::consts::TAU + rng.range(-0.18, 0.18);
            let radius = rng.range(7.2, 9.6);
            let speed = rng.range(4.5, 10.5);
            let col = palette_mix[i % palette_mix.len()];
            self.push(Particle {
                kind: ParticleKind::Spark { heat: 1.0, floor_y },
                x: ox + angle.cos() * radius,
                y: oy + angle.sin() * radius,
                vx: angle.cos() * speed,
                vy: angle.sin() * speed - 5.0,
                age: 0.0,
                life: rng.range(0.55, 1.15),
                size: rng.range(0.55, 0.85),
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
                x: burst.origin.0 + rng.range(-0.8, 0.8),
                y: burst.origin.1 + rng.range(-0.6, 0.6),
                vx,
                vy,
                age: 0.0,
                life: rng.range(0.35, 0.85),
                size: rng.range(0.6, 1.05),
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
            kind: ParticleKind::ShockRing { max_r, thickness },
            x: cx,
            y: cy,
            vx: 0.0,
            vy: 0.0,
            age: 0.0,
            life,
            size: 1.0,
            color,
            phase: 0.0,
        });
    }

    pub fn spawn_wisp(&mut self, rng: &mut Rng, x: f32, y: f32, color: Rgba, life: f32) {
        self.push(Particle {
            kind: ParticleKind::Wisp,
            x,
            y,
            vx: rng.range(-2.5, 2.5),
            vy: rng.range(-5.5, -2.0),
            age: 0.0,
            life,
            size: rng.range(0.55, 0.95),
            color,
            phase: rng.range(0.0, std::f32::consts::TAU),
        });
    }

    pub fn spawn_rain(&mut self, rng: &mut Rng, x: f32, y_start: f32, color: Rgba) {
        self.push(Particle {
            kind: ParticleKind::Rain {
                length: rng.range(1.8, 3.2),
            },
            x,
            y: y_start,
            vx: 0.0,
            vy: rng.range(19.0, 28.0),
            age: 0.0,
            life: rng.range(0.32, 0.52),
            size: 0.8,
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
            vx: rng.range(1.8, 4.0),
            vy: rng.range(-5.5, -3.2),
            age: 0.0,
            life: rng.range(1.0, 1.75),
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
                    p.vy += 26.0 * d;
                    p.x += p.vx * d;
                    p.y += p.vy * d;
                    *heat = (*heat - d * 1.15).max(0.0);
                    if p.y >= *floor_y && p.vy > 0.0 {
                        p.y = *floor_y;
                        p.vy = -p.vy * 0.52;
                        p.vx *= 0.72;
                    }
                }
                ParticleKind::Wisp => {
                    p.x += (p.vx + (p.age * 5.0 + p.phase).sin() * 2.0) * d;
                    p.y += p.vy * d;
                }
                ParticleKind::Rain { .. } => {
                    p.y += p.vy * d;
                    if p.y > canvas_h + 1.0 {
                        p.age = p.life;
                    }
                }
                ParticleKind::ShockRing { .. } => {}
                ParticleKind::TextTag { .. } => {
                    p.x += p.vx * d;
                    p.y += p.vy * d;
                }
            }
            i += 1;
        }
    }

    pub fn render_back(&self, canvas: &mut SubpixelCanvas) {
        for p in &self.particles {
            let t = (p.age / p.life).clamp(0.0, 1.0);
            match p.kind {
                ParticleKind::ShockRing { max_r, thickness } => {
                    let eased = 1.0 - (1.0 - t).powi(2);
                    let r = max_r * (0.18 + 0.82 * eased);
                    let alpha = (1.0 - t).powf(1.4) * p.color.a;
                    if alpha > 0.02 {
                        canvas.stroke_ring(
                            p.x,
                            p.y,
                            r,
                            thickness * (1.0 - 0.35 * t),
                            p.color.with_alpha(alpha),
                        );
                    }
                }
                ParticleKind::Rain { length } => {
                    let alpha = ((1.0 - t * 0.65) * p.color.a).clamp(0.0, 1.0);
                    let head = p.color.with_alpha(alpha);
                    let tail = p.color.with_alpha(alpha * 0.35);
                    canvas.draw_line(p.x, p.y - length, p.x, p.y, 0.65, tail);
                    canvas.blend_px(p.x.round() as i32, p.y.round() as i32, head);
                }
                _ => {}
            }
        }
    }

    pub fn render_front_canvas(&self, canvas: &mut SubpixelCanvas) {
        for p in &self.particles {
            let t = (p.age / p.life).clamp(0.0, 1.0);
            match p.kind {
                ParticleKind::Spark { heat, .. } => {
                    let life_fade = (1.0 - t).powf(1.3);
                    let alpha = life_fade.clamp(0.0, 1.0);
                    let hot = Rgba::WHITE.lerp(p.color, (1.0 - heat).clamp(0.0, 1.0));
                    let c = hot.with_alpha(alpha * 0.16);
                    canvas.fill_circle_glow(p.x, p.y, p.size * 1.65, c);
                    canvas.fill_circle(p.x, p.y, p.size * 0.55, hot.with_alpha(alpha));
                }
                ParticleKind::Wisp => {
                    let alpha = ((1.0 - t).sin() * 0.85).clamp(0.0, 1.0) * p.color.a;
                    canvas.fill_circle_glow(
                        p.x,
                        p.y,
                        p.size * 1.6,
                        p.color.with_alpha(alpha * 0.45),
                    );
                    canvas.fill_circle(p.x, p.y, p.size * 0.5, p.color.with_alpha(alpha));
                }
                _ => {}
            }
        }
    }

    pub fn render_text_tags(&self, area: Rect, buf: &mut Buffer) {
        for p in &self.particles {
            if let ParticleKind::TextTag { glyph } = p.kind {
                let t = (p.age / p.life).clamp(0.0, 1.0);
                if t > 0.82 {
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
                let brightness = if t > 0.55 { 0.55 } else { 1.0 };
                let color = p.color.scale_rgb(brightness).to_color();
                let st = Style::default()
                    .fg(color)
                    .bg(Color::Reset)
                    .add_modifier(Modifier::BOLD);
                buf.set_stringn(col as u16, row as u16, glyph, 1, st);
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
        sys.spawn_fireworks(&mut rng, 12.0, 6.0, 12.0, [Rgba::WHITE; 3], 8);
        sys.spawn_ring(12.0, 6.0, 10.0, 0.8, 0.7, Rgba::WHITE);
        assert_eq!(sys.count(), 9);
        for _ in 0..30 {
            sys.step(0.05, 14.0);
        }
        assert_eq!(sys.count(), 0);
    }
}
