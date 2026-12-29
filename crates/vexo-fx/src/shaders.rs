use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier, Style};

use crate::color::{FxPalette, Rgba};
use crate::vex::MascotMood;

pub fn mood_color(mood: MascotMood, palette: FxPalette) -> Rgba {
    match mood {
        MascotMood::Idle
        | MascotMood::Typing { .. }
        | MascotMood::WakePerk
        | MascotMood::Updating
        | MascotMood::Thinking => palette.accent,
        MascotMood::WebSearch => palette.web,
        MascotMood::SysSearch => palette.find,
        MascotMood::RunningBash | MascotMood::Confirm => palette.warning,
        MascotMood::EditingFile => palette.file,
        MascotMood::TodoPlan | MascotMood::Celebrate => palette.success,
        MascotMood::Sleepy => palette.muted,
        MascotMood::Error => palette.error,
    }
}

pub fn mood_aurora(mood: MascotMood, p: FxPalette) -> [Rgba; 3] {
    match mood {
        MascotMood::Idle
        | MascotMood::Typing { .. }
        | MascotMood::WakePerk
        | MascotMood::Thinking => [p.accent, p.web, p.file],
        MascotMood::WebSearch => [p.web, p.accent, p.file],
        MascotMood::SysSearch => [p.find, p.accent, p.success],
        MascotMood::RunningBash | MascotMood::Confirm => [p.warning, p.coral, Rgba::WHITE],
        MascotMood::EditingFile => [p.file, p.cheek, p.web],
        MascotMood::TodoPlan | MascotMood::Celebrate => [p.success, p.accent, p.warning],
        MascotMood::Updating => [p.accent, p.find, p.success],
        MascotMood::Error => [p.error, p.coral, p.warning],
        MascotMood::Sleepy => [p.muted, p.rail_dim, p.muted],
    }
}

pub fn rail_color(
    row: u16,
    total_rows: u16,
    time: f32,
    mood: MascotMood,
    palette: FxPalette,
) -> Color {
    let span = total_rows.max(1) as f32;
    let wave = ((time * 0.30) % 1.0) * (span + 2.5) - 1.2;
    let dist = (row as f32 - wave).abs();
    let intensity = (-(dist * dist) / 1.75).exp();
    let aurora = mood_aurora(mood, palette);
    let frac = (row as f32 / span) * 0.65 + ((time * 0.14) % 1.0) * 0.35;
    let grad = grad3_pingpong(aurora[0], aurora[1], aurora[2], frac);
    let base = palette.rail_dim;
    base.lerp(grad, (0.22 + intensity * 0.78).clamp(0.0, 1.0))
        .to_color()
}

pub fn rail_style(
    row: u16,
    total_rows: u16,
    time: f32,
    mood: MascotMood,
    palette: FxPalette,
) -> Style {
    rail_style_on(row, total_rows, time, mood, palette, Color::Reset)
}

pub fn rail_style_on(
    row: u16,
    total_rows: u16,
    time: f32,
    mood: MascotMood,
    palette: FxPalette,
    bg: Color,
) -> Style {
    let col = rail_color(row, total_rows, time, mood, palette);
    if row == ((time * 2.0) as u16) % total_rows.max(1) {
        Style::default().fg(col).bg(bg).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(col).bg(bg)
    }
}

pub fn shimmer_text(
    buf: &mut Buffer,
    pos: (u16, u16),
    text: &str,
    max_w: usize,
    base: Rgba,
    time: f32,
    bold: bool,
) {
    if max_w == 0 || text.is_empty() {
        return;
    }
    let actual_len = text.chars().count().min(max_w).max(1);
    let span = actual_len as f32;
    let sweep = ((time * 0.45) % 1.85) * (span + 2.0) - 1.0;
    let mut used = 0usize;
    for (idx, ch) in text.chars().enumerate() {
        let cw = if (ch as u32) < 0x20 { 0 } else { 1 };
        if used + cw > max_w {
            break;
        }
        let d = (idx as f32 - sweep).abs();
        let boost = (-(d * d) / 1.8).exp();
        let col = base.lerp(Rgba::WHITE, boost * 0.88).to_color();
        let px = pos.0 + used as u16;
        let cell_bg = if px < buf.area.x + buf.area.width && pos.1 < buf.area.y + buf.area.height {
            buf[(px, pos.1)].bg
        } else {
            Color::Reset
        };
        let mut st = Style::default().fg(col).bg(cell_bg);
        if bold {
            st = st.add_modifier(Modifier::BOLD);
        }
        let mut b = [0u8; 4];
        let s = ch.encode_utf8(&mut b);
        buf.set_stringn(px, pos.1, s, cw, st);
        used += cw;
    }
}

pub fn blend_aurora(a: [Rgba; 3], b: [Rgba; 3], t: f32) -> [Rgba; 3] {
    let k = t.clamp(0.0, 1.0);
    [a[0].lerp(b[0], k), a[1].lerp(b[1], k), a[2].lerp(b[2], k)]
}

pub fn aurora_text(
    buf: &mut Buffer,
    pos: (u16, u16),
    text: &str,
    max_w: usize,
    stops: [Rgba; 3],
    time: f32,
    bold: bool,
) {
    aurora_text_faded(buf, pos, text, max_w, stops, time, bold, stops[0], 1.0);
}

#[allow(clippy::too_many_arguments)]
pub fn aurora_text_faded(
    buf: &mut Buffer,
    pos: (u16, u16),
    text: &str,
    max_w: usize,
    stops: [Rgba; 3],
    time: f32,
    bold: bool,
    fade_base: Rgba,
    visibility: f32,
) {
    if max_w == 0 || text.is_empty() {
        return;
    }
    let v = visibility.clamp(0.0, 1.0);
    let actual_len = text.chars().count().min(max_w).max(1) as f32;
    let glint = ((time * 0.40) % 1.9) * (actual_len + 1.6) - 0.8;
    let freq = (2.5 / actual_len).clamp(0.45, 1.25);
    let mut used = 0usize;
    for (idx, ch) in text.chars().enumerate() {
        let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + cw > max_w {
            break;
        }
        let fi = idx as f32;
        let wave = 0.5 + 0.5 * (fi * freq - time * 1.15).sin();
        let base = grad3_pingpong(stops[0], stops[1], stops[2], wave);
        let d = (fi - glint).abs();
        let spark = (-(d * d) / 1.35).exp() * 0.78;
        let col = base.lerp(Rgba::WHITE, spark);
        let faded = fade_base.lerp(col, v).to_color();
        let px = pos.0 + used as u16;
        let cell_bg = if px < buf.area.x + buf.area.width && pos.1 < buf.area.y + buf.area.height {
            buf[(px, pos.1)].bg
        } else {
            Color::Reset
        };
        let mut st = Style::default().fg(faded).bg(cell_bg);
        if bold && v >= 0.40 {
            st = st.add_modifier(Modifier::BOLD);
        }
        let mut b = [0u8; 4];
        let s = ch.encode_utf8(&mut b);
        buf.set_stringn(px, pos.1, s, cw, st);
        used += cw;
    }
}

pub fn render_gradient_progress_bar(
    buf: &mut Buffer,
    pos: (u16, u16),
    done: usize,
    total: usize,
    width: usize,
    time: f32,
    palette: FxPalette,
) {
    let w = width.max(4);
    let done_c = done.min(total);
    let exact = (done_c * w).checked_div(total).unwrap_or(0);
    let rem = (done_c * w).checked_rem(total).unwrap_or(0);
    let filled = if total > 0 && done_c == total {
        w
    } else {
        exact
    };
    let partial = rem > 0 && filled < w;
    let c_start = palette.accent;
    let c_mid = palette.find;
    let c_end = palette.success;
    let pulse = 0.5 + 0.5 * (time * 2.4).sin();

    for i in 0..w {
        let t = i as f32 / (w - 1).max(1) as f32;
        let (sym, col) = if i < filled {
            ("━", grad3(c_start, c_mid, c_end, t))
        } else if partial && i == filled {
            let glow = grad3(c_start, c_mid, c_end, t).lerp(Rgba::WHITE, 0.35 + 0.35 * pulse);
            ("╸", glow)
        } else {
            ("─", palette.rail_dim)
        };
        let px = pos.0 + i as u16;
        let cell_bg = if px < buf.area.x + buf.area.width && pos.1 < buf.area.y + buf.area.height {
            buf[(px, pos.1)].bg
        } else {
            Color::Reset
        };
        let mut st = Style::default().fg(col.to_color()).bg(cell_bg);
        if i <= filled && (i < filled || partial || (done_c == total && total > 0)) {
            st = st.add_modifier(Modifier::BOLD);
        }
        buf.set_stringn(px, pos.1, sym, 1, st);
    }
}

pub fn keystroke_accent(base: Rgba, glow: f32) -> Color {
    let g = glow.clamp(0.0, 1.0);
    base.lerp(Rgba::WHITE, g * 0.78).to_color()
}

pub fn completion_ripple(age_secs: f32, ok: bool, palette: FxPalette) -> Option<Rgba> {
    if age_secs < 0.0 || age_secs > 0.42 {
        return None;
    }
    let t = age_secs / 0.42;
    let bright = if ok { palette.success } else { palette.error };
    Some(bright.lerp(Rgba::WHITE, (1.0 - t) * 0.65))
}

fn grad3(a: Rgba, b: Rgba, c: Rgba, t: f32) -> Rgba {
    let k = t.clamp(0.0, 1.0);
    if k < 0.5 {
        a.lerp(b, k * 2.0)
    } else {
        b.lerp(c, (k - 0.5) * 2.0)
    }
}

fn grad3_pingpong(a: Rgba, b: Rgba, c: Rgba, t: f32) -> Rgba {
    let k = (t.rem_euclid(2.0) / 2.0).clamp(0.0, 1.0);
    grad3(a, b, c, k)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::layout::Rect;

    #[test]
    fn shaders_render_within_buffer_and_stay_in_rgb_range() {
        let p = FxPalette::dark();
        let c = rail_color(2, 8, 1.2, MascotMood::Thinking, p);
        assert!(matches!(c, Color::Rgb(_, _, _)));
        assert!(completion_ripple(0.1, true, p).is_some());
        assert!(completion_ripple(0.9, true, p).is_none());
        let mut buf = Buffer::empty(Rect::new(0, 0, 20, 3));
        shimmer_text(&mut buf, (0, 0), "thinking...", 20, p.accent, 0.3, true);
        aurora_text(
            &mut buf,
            (0, 1),
            "vexo",
            20,
            mood_aurora(MascotMood::Thinking, p),
            0.6,
            true,
        );
        render_gradient_progress_bar(&mut buf, (0, 2), 2, 4, 6, 0.4, p);
        assert_eq!(buf[(0, 2)].symbol(), "━");
        assert_eq!(buf[(5, 2)].symbol(), "─");
        assert_ne!(buf[(0, 1)].fg, buf[(3, 1)].fg);
    }
}
