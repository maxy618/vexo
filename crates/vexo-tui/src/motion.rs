//! Small, dependency-free motion primitives for the inline TUI.
//!
//! Every helper is a pure function of the view time/theme and writes only
//! inside the supplied buffer bounds.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use vexo_fx::{FxPalette, MascotMood, Rgba, shaders::rail_style_on};

use crate::text::marquee_view;
use crate::theme::Theme;

const WHITE: Color = Color::Rgb(255, 255, 255);

/// 0..1 breathing wave.
pub fn pulse(time: f32, speed: f32, phase: f32) -> f32 {
    let v = 0.5 + 0.5 * (time * speed + phase).sin();
    v.clamp(0.0, 1.0)
}

/// Blend two colors. `Reset` is treated as transparent: blending into it
/// yields the other color so callers can still get an RGB result.
pub fn mix(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    if a == Color::Reset {
        return b;
    }
    if b == Color::Reset {
        return a;
    }
    match (a, b) {
        (Color::Rgb(ar, ag, ab), Color::Rgb(br, bg, bb)) => {
            let l = |x: u8, y: u8| -> u8 { (x as f32 + (y as f32 - x as f32) * t).round() as u8 };
            Color::Rgb(l(ar, br), l(ag, bg), l(ab, bb))
        }
        _ if t >= 0.5 => b,
        _ => a,
    }
}

/// Brighten `base` toward `glow` with a breathing wave.
#[allow(clippy::too_many_arguments)]
pub fn pulse_color(
    base: Color,
    glow: Color,
    time: f32,
    speed: f32,
    phase: f32,
    strength: f32,
    _theme: Theme,
) -> Color {
    let wave = pulse(time, speed, phase);
    mix(base, glow, (0.18 + 0.4 * wave) * strength)
}

/// Background used for selected rows/cards: the base token with a subtle
/// moving accent tint.
pub fn selection_glow_bg(
    base: Color,
    accent: Color,
    time: f32,
    phase: f32,
    _theme: Theme,
) -> Color {
    if base == Color::Reset {
        return base;
    }
    let wave = pulse(time, 2.1, phase);
    mix(base, accent, 0.055 + 0.085 * wave)
}

/// Column of the traveling comet head on a line of `width` cells.
pub fn comet_head(time: f32, width: u16) -> f32 {
    let w = width as f32;
    let cycle = w + 14.0;
    (((time * 0.42) + 0.18) % 1.0) * cycle - 7.0
}

/// Hairline separator with a single visible comet: a white-hot head and a
/// fading tail, on top of a quiet base line.
pub fn paint_aurora_hairline(
    buf: &mut Buffer,
    x0: u16,
    y: u16,
    width: u16,
    time: f32,
    pal: FxPalette,
    theme: Theme,
) {
    if width == 0 || y < buf.area.y || y >= buf.area.y + buf.area.height {
        return;
    }
    let area = buf.area;
    let width_f = width as f32;
    let head = comet_head(time, width);
    for dx in 0..width {
        let x = x0.saturating_add(dx);
        if x < area.x || x >= area.x + area.width {
            continue;
        }
        let t = dx as f32 / width_f.max(1.0);
        let tint = pal.accent.lerp(pal.find, t);
        let base = mix(theme.border_dim, tint.to_color(), 0.22 + 0.20 * t);
        let dist = dx as f32 - head;
        let core = (-(dist * dist) / 2.2).exp();
        let tail = if dist < 0.0 {
            (-(-dist) / 10.0).exp() * 0.65
        } else {
            (-(dist * dist) / 24.0).exp() * 0.25
        };
        let lit = mix(base, tint.to_color(), (0.35 + 0.55 * tail).min(0.9));
        let fg = mix(lit, WHITE, (core * 0.96).clamp(0.0, 1.0));
        let mut st = Style::default().fg(fg).bg(theme.bg);
        if core > 0.4 {
            st = st.add_modifier(Modifier::BOLD);
        }
        buf[(x, y)].set_symbol("─").set_style(st);
    }
}

/// Brightens existing glyphs near a moving focus beam without moving them.
pub fn apply_focus_beam(buf: &mut Buffer, x: u16, y: u16, width: u16, time: f32, theme: Theme) {
    if width == 0 || y < buf.area.y || y >= buf.area.y + buf.area.height {
        return;
    }
    let area = buf.area;
    let head = comet_head(time * 1.35 + 0.23, width);
    for dx in 0..width {
        let px = x.saturating_add(dx);
        if px < area.x || px >= area.x + area.width {
            continue;
        }
        let cell = &mut buf[(px, y)];
        if cell.symbol() == " " || cell.symbol().trim().is_empty() {
            continue;
        }
        let dist = dx as f32 - head;
        let core = (-(dist * dist) / 1.6).exp();
        let tail = if dist < 0.0 {
            (-(-dist) / 5.0).exp() * 0.45
        } else {
            0.0
        };
        let strength = (core * 0.85 + tail).clamp(0.0, 0.92);
        if strength < 0.02 {
            continue;
        }
        let base = if cell.fg == Color::Reset {
            theme.text
        } else {
            cell.fg
        };
        cell.fg = mix(base, WHITE, strength);
        if core > 0.35 {
            cell.modifier.insert(Modifier::BOLD);
        }
    }
}

/// Subtle moving aurora tint over an existing lifted surface. Only cells
/// whose current background is exactly `theme.input_bg` are tinted, so
/// pills, text colors and transparency stay untouched.
pub fn apply_surface_wash(buf: &mut Buffer, rect: Rect, time: f32, pal: FxPalette, theme: Theme) {
    if theme.input_bg == Color::Reset {
        return;
    }
    let area = buf.area;
    let x_start = rect.x.max(area.x);
    let x_end = rect.x.saturating_add(rect.width).min(area.x + area.width);
    let y_start = rect.y.max(area.y);
    let y_end = rect.y.saturating_add(rect.height).min(area.y + area.height);
    for y in y_start..y_end {
        for x in x_start..x_end {
            let cell = &mut buf[(x, y)];
            if cell.bg != theme.input_bg {
                continue;
            }
            let row_phase = (y - rect.y) as f32 * 0.37;
            let phase = x as f32 * 0.17 - time * 1.45 + row_phase;
            let band = (phase.sin() * 0.5 + 0.5).powi(2);
            let hue_mix = (x as f32 * 0.08 + time * 0.55).sin() * 0.5 + 0.5;
            let tint = pal.accent.lerp(pal.web, hue_mix.clamp(0.0, 1.0)).to_color();
            let amount = 0.04 + 0.12 * band;
            cell.set_bg(mix(theme.input_bg, tint, amount));
        }
    }
}

pub fn rail_glyph(active: bool) -> &'static str {
    if active { "┃▎" } else { "┃ " }
}

/// Style for an inline rail cell. Active rows get a brighter breathing
/// accent.
pub fn rail_style(
    row: u16,
    total: u16,
    time: f32,
    active: bool,
    mood: MascotMood,
    pal: FxPalette,
    theme: Theme,
) -> Style {
    let base = rail_style_on(row, total, time, mood, pal, theme.bg);
    if !active {
        return base;
    }
    let base_col = base.fg.unwrap_or(theme.accent);
    let wave = pulse(time, 2.3, row as f32 * 0.23);
    let fg = mix(
        base_col,
        pal.accent.lerp(Rgba::WHITE, 0.35).to_color(),
        0.35 + 0.4 * wave,
    );
    Style::default()
        .fg(fg)
        .bg(theme.bg)
        .add_modifier(Modifier::BOLD)
}

#[allow(clippy::too_many_arguments)]
pub fn paint_rail(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    row: u16,
    total: u16,
    time: f32,
    active: bool,
    mood: MascotMood,
    pal: FxPalette,
    theme: Theme,
) {
    if y < buf.area.y || y >= buf.area.y + buf.area.height {
        return;
    }
    let style = rail_style(row, total, time, active, mood, pal, theme);
    let glyph = rail_glyph(active);
    let max_w = (buf.area.x + buf.area.width).saturating_sub(x) as usize;
    if max_w > 0 {
        buf.set_stringn(x, y, glyph, max_w.min(2), style);
    }
}

/// Paint one colored diff line with a lifted surface and gutter glyph.
/// Layout: `┃` rail, tinted surface from column 2, `▎ ` gutter, then text.
#[allow(clippy::too_many_arguments)]
pub fn paint_diff_row(
    buf: &mut Buffer,
    x0: u16,
    y: u16,
    width: u16,
    line: &str,
    add: bool,
    time: f32,
    pal: FxPalette,
    theme: Theme,
) {
    if width < 6 || y < buf.area.y || y >= buf.area.y + buf.area.height {
        return;
    }
    let area = buf.area;
    let base_bg = if add {
        theme.diff_add_bg
    } else {
        theme.diff_del_bg
    };
    let base_fg = if add { theme.success } else { theme.error };
    let pal_fg = if add {
        pal.success.to_color()
    } else {
        pal.error.to_color()
    };
    let wave = pulse(time, 2.4, 0.0);
    let bright_fg = mix(base_fg, pal_fg, 0.35 + 0.2 * wave);
    let rail_fg = pulse_color(pal_fg, WHITE, time, 2.4, 0.0, 0.6, theme);

    let end = x0.saturating_add(width);
    // Rail + transparent gap.
    if x0 >= area.x && x0 < area.x + area.width {
        buf[(x0, y)]
            .set_symbol("┃")
            .set_style(Style::default().fg(rail_fg).bg(theme.bg));
    }
    if x0 + 1 >= area.x && x0 + 1 < area.x + area.width {
        buf[(x0 + 1, y)]
            .set_symbol(" ")
            .set_style(Style::default().fg(theme.text).bg(theme.bg));
    }
    // Lifted diff surface.
    for x in (x0 + 2)..end {
        if x >= area.x && x < area.x + area.width {
            buf[(x, y)]
                .set_symbol(" ")
                .set_style(Style::default().fg(bright_fg).bg(base_bg));
        }
    }
    if x0 + 2 >= area.x && x0 + 2 < area.x + area.width {
        buf[(x0 + 2, y)].set_symbol("▎").set_style(
            Style::default()
                .fg(rail_fg)
                .bg(base_bg)
                .add_modifier(Modifier::BOLD),
        );
    }
    let text_x = x0 + 4;
    let text_w = width.saturating_sub(6) as usize;
    if text_x < area.x + area.width && text_w > 0 {
        let seed = line
            .bytes()
            .fold(41u32, |acc, b| acc.wrapping_mul(31).wrapping_add(b as u32));
        let shown = marquee_view(line.trim(), text_w, time, seed);
        buf.set_stringn(
            text_x,
            y,
            &shown,
            text_w,
            Style::default().fg(bright_fg).bg(base_bg),
        );
    }
}

#[cfg(test)]
mod tests {
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use ratatui::style::{Color, Modifier, Style};
    use vexo_fx::MascotMood;

    use super::*;
    use crate::theme::Theme;

    fn text_of(buf: &Buffer) -> String {
        let mut s = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                s.push_str(buf[(x, y)].symbol());
            }
        }
        s
    }

    #[test]
    fn mix_blends_rgb_and_handles_reset() {
        assert_eq!(
            mix(Color::Rgb(0, 0, 0), Color::Rgb(100, 200, 50), 0.5),
            Color::Rgb(50, 100, 25)
        );
        assert_eq!(
            mix(Color::Rgb(80, 80, 80), Color::Rgb(0, 0, 0), 2.0),
            Color::Rgb(0, 0, 0)
        );
        assert_eq!(
            mix(Color::Rgb(80, 80, 80), Color::Rgb(0, 0, 0), -1.0),
            Color::Rgb(80, 80, 80)
        );
        assert_eq!(
            mix(Color::Reset, Color::Rgb(1, 2, 3), 0.5),
            Color::Rgb(1, 2, 3)
        );
    }

    #[test]
    fn motion_helpers_are_always_live() {
        let theme = Theme::dark();
        let pal = theme.fx_palette();
        let base = theme.popup_selected_bg;
        let a = selection_glow_bg(base, theme.accent, 0.0, 0.0, theme);
        let b = selection_glow_bg(base, theme.accent, 8.0, 0.0, theme);
        assert_ne!(a, base);
        assert_ne!(a, b);
        let p0 = pulse_color(theme.accent, WHITE, 0.0, 2.0, 0.0, 1.0, theme);
        let p1 = pulse_color(theme.accent, WHITE, 4.0, 2.0, 0.0, 1.0, theme);
        assert_ne!(p0, p1);

        let mut buf = Buffer::empty(Rect::new(0, 0, 20, 1));
        paint_aurora_hairline(&mut buf, 0, 0, 20, 0.0, pal, theme);
        let first: Vec<_> = (0..20).map(|x| buf[(x, 0)].fg).collect();
        let mut buf2 = Buffer::empty(Rect::new(0, 0, 20, 1));
        paint_aurora_hairline(&mut buf2, 0, 0, 20, 5.0, pal, theme);
        let second: Vec<_> = (0..20).map(|x| buf2[(x, 0)].fg).collect();
        assert_ne!(first, second);
        assert!(first.iter().all(|c| *c != theme.border_dim));
        assert!(text_of(&buf).chars().all(|c| c == '─'));

        let mut wash = Buffer::empty(Rect::new(0, 0, 8, 1));
        for x in 0..8 {
            wash[(x, 0)].set_bg(theme.input_bg);
        }
        apply_surface_wash(&mut wash, Rect::new(0, 0, 8, 1), 2.0, pal, theme);
        assert!((0..8).any(|x| wash[(x, 0)].bg != theme.input_bg));
    }

    #[test]
    fn wash_tints_only_input_surface_and_preserves_text() {
        let theme = Theme::dark();
        let pal = theme.fx_palette();
        let mut buf = Buffer::empty(Rect::new(0, 0, 12, 1));
        for x in 0..8 {
            buf[(x, 0)]
                .set_style(Style::default().bg(theme.input_bg).fg(theme.text))
                .set_symbol("x");
        }
        buf[(8, 0)]
            .set_style(Style::default().bg(theme.pill_bg).fg(theme.success))
            .set_symbol("p");
        buf[(9, 0)].set_style(Style::default().bg(Color::Reset));

        apply_surface_wash(&mut buf, Rect::new(0, 0, 8, 1), 1.7, pal, theme);
        assert!((0..8).any(|x| buf[(x, 0)].bg != theme.input_bg));
        assert!((0..8).all(|x| buf[(x, 0)].fg == theme.text));
        assert!((0..8).all(|x| buf[(x, 0)].symbol() == "x"));
        assert_eq!(buf[(8, 0)].bg, theme.pill_bg);
        assert_eq!(buf[(8, 0)].fg, theme.success);
        assert_eq!(buf[(9, 0)].bg, Color::Reset);
        assert_eq!(buf[(10, 0)].bg, Color::Reset);
    }

    #[test]
    fn hairline_animates_in_full_mode_and_clips_to_buffer() {
        let theme = Theme::dark();
        let pal = theme.fx_palette();
        let mut a = Buffer::empty(Rect::new(0, 0, 30, 1));
        let mut b = Buffer::empty(Rect::new(0, 0, 30, 1));
        for x in 0..30 {
            a[(x, 0)].set_symbol(".");
            b[(x, 0)].set_symbol(".");
        }
        paint_aurora_hairline(&mut a, 2, 0, 10, 0.0, pal, theme);
        paint_aurora_hairline(&mut b, 2, 0, 10, 1.3, pal, theme);
        let colors_a: Vec<_> = (2..12).map(|x| a[(x, 0)].fg).collect();
        let colors_b: Vec<_> = (2..12).map(|x| b[(x, 0)].fg).collect();
        assert_ne!(colors_a, colors_b);
        assert!((2..12).all(|x| a[(x, 0)].symbol() == "─"));
        assert_eq!(a[(0, 0)].symbol(), ".");
        assert_eq!(a[(1, 0)].symbol(), ".");
        assert_eq!(a[(12, 0)].symbol(), ".");
        let mut small = Buffer::empty(Rect::new(0, 0, 8, 2));
        paint_aurora_hairline(&mut small, 6, 0, 10, 0.4, pal, theme);
        assert_eq!(small[(6, 0)].symbol(), "─");
        assert_eq!(small[(7, 0)].symbol(), "─");
        assert_eq!(small[(7, 1)].symbol(), " ");
    }

    #[test]
    fn hairline_has_a_bright_moving_comet_head() {
        let theme = Theme::dark();
        let pal = theme.fx_palette();
        let mut buf = Buffer::empty(Rect::new(0, 0, 40, 1));
        paint_aurora_hairline(&mut buf, 0, 0, 40, 0.0, pal, theme);
        let peak = (0..40)
            .map(|x| match buf[(x, 0)].fg {
                Color::Rgb(r, g, b) => r as u32 + g as u32 + b as u32,
                _ => 0,
            })
            .max()
            .unwrap_or(0);
        assert!(peak > 420, "comet head should be bright, peak={peak}");
        let mut buf2 = Buffer::empty(Rect::new(0, 0, 40, 1));
        paint_aurora_hairline(&mut buf2, 0, 0, 40, 3.0, pal, theme);
        assert_ne!(buf[(0, 0)].fg, buf2[(0, 0)].fg);
    }

    #[test]
    fn focus_beam_whitens_glyphs_under_the_head() {
        let theme = Theme::dark();
        let mut a = Buffer::empty(Rect::new(0, 0, 60, 1));
        let mut b = Buffer::empty(Rect::new(0, 0, 60, 1));
        for x in 0..60 {
            a[(x, 0)]
                .set_symbol("x")
                .set_style(Style::default().fg(theme.text));
            b[(x, 0)]
                .set_symbol("x")
                .set_style(Style::default().fg(theme.text));
        }
        apply_focus_beam(&mut a, 0, 0, 60, 0.0, theme);
        apply_focus_beam(&mut b, 0, 0, 60, 1.7, theme);
        let bright = |buf: &Buffer| (0..60).filter(|x| buf[(*x, 0)].fg != theme.text).count();
        assert!(bright(&a) + bright(&b) >= 1, "beam should brighten cells");
        assert_ne!(a[(10, 0)].fg, b[(10, 0)].fg);
    }

    #[test]
    fn active_rail_uses_focus_glyph_and_breathing_glow() {
        let full = Theme::dark();
        let pal = full.fx_palette();
        assert_eq!(rail_glyph(true), "┃▎");
        assert_eq!(rail_glyph(false), "┃ ");
        let mut a = Buffer::empty(Rect::new(0, 0, 4, 1));
        paint_rail(
            &mut a,
            0,
            0,
            0,
            4,
            0.6,
            true,
            MascotMood::Thinking,
            pal,
            full,
        );
        assert_eq!(a[(0, 0)].symbol(), "┃");
        assert_eq!(a[(1, 0)].symbol(), "▎");
        assert!(a[(0, 0)].style().add_modifier.contains(Modifier::BOLD));
        let t0 = rail_style(0, 4, 0.0, true, MascotMood::Thinking, pal, full);
        let t9 = rail_style(0, 4, 9.0, true, MascotMood::Thinking, pal, full);
        assert_ne!(t0.fg, t9.fg);
    }

    #[test]
    fn diff_row_paints_add_and_del_surfaces() {
        let theme = Theme::dark();
        let pal = theme.fx_palette();
        let mut add = Buffer::empty(Rect::new(0, 0, 30, 1));
        paint_diff_row(
            &mut add,
            0,
            0,
            30,
            "+ server_name foo;",
            true,
            0.6,
            pal,
            theme,
        );
        let add_text = text_of(&add);
        assert!(add_text.contains("+ server_name foo;"), "{add_text}");
        assert_eq!(add[(2, 0)].bg, theme.diff_add_bg);
        assert_eq!(add[(4, 0)].bg, theme.diff_add_bg);
        assert_eq!(add[(0, 0)].symbol(), "┃");

        let mut del = Buffer::empty(Rect::new(0, 0, 30, 1));
        paint_diff_row(
            &mut del,
            0,
            0,
            30,
            "- server_name foo;;",
            false,
            0.6,
            pal,
            theme,
        );
        assert!(text_of(&del).contains("- server_name foo;;"));
        assert_eq!(del[(2, 0)].bg, theme.diff_del_bg);
    }

    #[test]
    fn selection_glow_moves_with_time_in_full_but_stays_subtle() {
        let theme = Theme::dark();
        let base = theme.focus_bg;
        let a = selection_glow_bg(base, theme.accent, 0.0, 0.0, theme);
        let b = selection_glow_bg(base, theme.accent, 1.2, 0.0, theme);
        assert_ne!(a, b);
        assert_ne!(a, base);
        let Color::Rgb(r, g, b) = a else {
            panic!("expected rgb");
        };
        let Color::Rgb(br, bg, bb) = base else {
            panic!("expected rgb base");
        };
        assert!(
            (r as i32 - br as i32).abs()
                + (g as i32 - bg as i32).abs()
                + (b as i32 - bb as i32).abs()
                < 80
        );
    }
}
