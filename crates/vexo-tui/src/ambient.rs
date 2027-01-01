//! Subtle, transparent ambient dust in otherwise empty terminal cells.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;
use vexo_fx::MascotMood;

use crate::motion::mix;
use crate::theme::Theme;

fn hash(x: i64, y: i64, salt: u32) -> u32 {
    let mut h = (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ ((y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F))
        ^ (salt as u64).wrapping_mul(0x1656_67B1_9E37_79F9);
    h ^= h >> 30;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 27;
    h = h.wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^= h >> 31;
    h as u32
}

fn active_mood(mood: MascotMood) -> bool {
    !matches!(mood, MascotMood::Idle | MascotMood::Sleepy)
}

/// Paints sparse low-contrast dust only into cells that are still untouched
/// (` ` symbol, default fg/bg). Existing UI glyphs and surfaces are never changed.
pub fn paint_ambient(buf: &mut Buffer, region: Rect, time: f32, theme: Theme, mood: MascotMood) {
    if region.width == 0 || region.height == 0 || theme.input_bg == Color::Reset {
        return;
    }
    let time = if time.is_finite() { time.max(0.0) } else { 0.0 };
    let active = active_mood(mood);
    let density_per_mille: u32 = if active { 16 } else { 11 };
    let drift_speed = if active { 0.10 } else { 0.05 };
    let drift = ((time * drift_speed).floor() as i64).clamp(-1_000_000, 1_000_000);
    let area = buf.area;
    let x0 = region.x.max(area.x);
    let x1 = region
        .x
        .saturating_add(region.width)
        .min(area.x.saturating_add(area.width));
    let y0 = region.y.max(area.y);
    let y1 = region
        .y
        .saturating_add(region.height)
        .min(area.y.saturating_add(area.height));
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let dim_tint = mix(
        theme.border_dim,
        theme.accent,
        if active { 0.50 } else { 0.30 },
    );
    let alt_tint = mix(
        theme.border_dim,
        theme.accent_alt,
        if active { 0.42 } else { 0.26 },
    );
    for y in y0..y1 {
        // Only completely empty rows get dust; never fill one-cell gaps inside text.
        let row_has_content = (x0..x1).any(|x| {
            let cell = &buf[(x, y)];
            cell.symbol() != " " || cell.bg != Color::Reset || cell.fg != Color::Reset
        });
        if row_has_content {
            continue;
        }
        for x in x0..x1 {
            let bx = (x as i64) - drift;
            let h = hash(bx, y as i64, 0xA11CE);
            if h % 1000 >= density_per_mille {
                continue;
            }
            let phase = (h % 997) as f32 * 0.017;
            let twinkle = 0.5 + 0.5 * (time * (if active { 0.85 } else { 0.45 }) + phase).sin();
            let base = if h & 1 == 0 { dim_tint } else { alt_tint };
            let strength = if active {
                0.10 + 0.14 * twinkle
            } else {
                0.07 + 0.10 * twinkle
            };
            let fg = mix(theme.border_dim, base, strength);
            let glyph = match h % 11 {
                0 => "˙",
                1 => "∙",
                _ => "·",
            };
            let cell = &mut buf[(x, y)];
            cell.set_symbol(glyph);
            cell.fg = fg;
            cell.bg = Color::Reset;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::Style;

    #[test]
    fn ambient_dust_only_touches_blank_cells_and_respects_bounds() {
        let theme = Theme::dark();
        let mut buf = Buffer::empty(Rect::new(0, 0, 80, 12));
        for x in 0..40 {
            buf[(x, 4)]
                .set_symbol("x")
                .set_style(Style::default().fg(theme.text));
        }
        buf[(60, 8)]
            .set_symbol("█")
            .set_style(Style::default().fg(theme.text));
        paint_ambient(
            &mut buf,
            Rect::new(0, 1, 80, 10),
            2.4,
            theme,
            MascotMood::Idle,
        );
        let mut dots = 0;
        let mut changed_text = false;
        for y in 0..12 {
            for x in 0..80 {
                let cell = &buf[(x, y)];
                if x < 40 && y == 4 && cell.symbol() != "x" {
                    changed_text = true;
                }
                if cell.symbol() != " " && cell.symbol() != "x" && y != 0 && y < 11 {
                    dots += 1;
                    assert_eq!(cell.bg, Color::Reset);
                    assert_ne!(cell.fg, Color::Reset);
                }
            }
        }
        assert!(!changed_text, "must never overwrite existing glyphs");
        assert!(dots > 0, "some ambient dust should be visible");
        assert!(dots < 60, "ambient dust must stay sparse ({dots})");
        assert_eq!(buf[(60, 8)].symbol(), "█");
    }

    #[test]
    fn ambient_twinkles_and_reacts_to_theme() {
        let dark = Theme::dark();
        let nord = Theme::by_name("nord");
        let mut a = Buffer::empty(Rect::new(0, 0, 60, 10));
        let mut b = Buffer::empty(Rect::new(0, 0, 60, 10));
        let mut c = Buffer::empty(Rect::new(0, 0, 60, 10));
        paint_ambient(
            &mut a,
            Rect::new(0, 0, 60, 10),
            1.0,
            dark,
            MascotMood::Thinking,
        );
        paint_ambient(
            &mut b,
            Rect::new(0, 0, 60, 10),
            2.7,
            dark,
            MascotMood::Thinking,
        );
        paint_ambient(
            &mut c,
            Rect::new(0, 0, 60, 10),
            1.0,
            nord,
            MascotMood::Thinking,
        );
        let colors = |buf: &Buffer| {
            (0..60)
                .flat_map(|x| (0..10).map(move |y| (x, y)))
                .filter_map(|(x, y)| {
                    if buf[(x, y)].symbol() != " " {
                        Some(buf[(x, y)].fg)
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>()
        };
        let ca = colors(&a);
        let cb = colors(&b);
        let cc = colors(&c);
        assert!(!ca.is_empty());
        assert_ne!(ca, cb, "dust should drift/twinkle over time");
        assert_ne!(ca, cc, "dust should follow the active theme");
    }
}
