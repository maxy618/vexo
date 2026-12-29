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

pub fn rail_color(
    row: u16,
    total_rows: u16,
    time: f32,
    mood: MascotMood,
    palette: FxPalette,
) -> Color {
    let span = total_rows.max(1) as f32;
    let wave = ((time * 0.62) % 1.0) * (span + 2.5) - 1.2;
    let dist = (row as f32 - wave).abs();
    let intensity = (-(dist * dist) / 1.9).exp();
    let base = palette.rail_dim;
    let glow = mood_color(mood, palette);
    base.lerp(glow, (0.18 + intensity * 0.82).clamp(0.0, 1.0))
        .to_color()
}

pub fn rail_style(
    row: u16,
    total_rows: u16,
    time: f32,
    mood: MascotMood,
    palette: FxPalette,
) -> Style {
    let col = rail_color(row, total_rows, time, mood, palette);
    if row == ((time * 5.5) as u16) % total_rows.max(1) {
        Style::default()
            .fg(col)
            .bg(Color::Reset)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(col).bg(Color::Reset)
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
    let span = max_w.max(text.chars().count().max(1)) as f32;
    let sweep = ((time * 0.9) % 1.35) * (span + 6.0) - 3.0;
    let mut used = 0usize;
    for (idx, ch) in text.chars().enumerate() {
        let cw = if (ch as u32) < 0x20 { 0 } else { 1 };
        if used + cw > max_w {
            break;
        }
        let d = (idx as f32 - sweep).abs();
        let boost = (-(d * d) / 3.2).exp();
        let col = base.lerp(Rgba::WHITE, boost * 0.85).to_color();
        let mut st = Style::default().fg(col).bg(Color::Reset);
        if bold {
            st = st.add_modifier(Modifier::BOLD);
        }
        let mut b = [0u8; 4];
        let s = ch.encode_utf8(&mut b);
        buf.set_stringn(pos.0 + used as u16, pos.1, s, cw, st);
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
    let pulse = 0.5 + 0.5 * (time * 6.0).sin();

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
        let mut st = Style::default().fg(col.to_color()).bg(Color::Reset);
        if i <= filled && (i < filled || partial || (done_c == total && total > 0)) {
            st = st.add_modifier(Modifier::BOLD);
        }
        buf.set_stringn(pos.0 + i as u16, pos.1, sym, 1, st);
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
        let mut buf = Buffer::empty(Rect::new(0, 0, 20, 2));
        shimmer_text(&mut buf, (0, 0), "thinking...", 20, p.accent, 0.3, true);
        render_gradient_progress_bar(&mut buf, (0, 1), 2, 4, 6, 0.4, p);
        assert!(buf[(0, 1)].symbol() == "━");
        assert!(buf[(5, 1)].symbol() == "─");
    }
}
