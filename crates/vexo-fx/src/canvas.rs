use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

use crate::color::Rgba;

#[derive(Debug, Clone)]
pub struct SubpixelCanvas {
    width: usize,
    height: usize,
    pixels: Vec<Rgba>,
}

impl SubpixelCanvas {
    pub fn new(width: usize, height: usize) -> Self {
        let mut canvas = Self {
            width: 0,
            height: 0,
            pixels: Vec::new(),
        };
        canvas.resize(width, height);
        canvas
    }

    pub fn resize(&mut self, width: usize, height: usize) {
        if self.width == width && self.height == height {
            self.clear();
            return;
        }
        self.width = width;
        self.height = height;
        self.pixels = vec![Rgba::TRANSPARENT; width * height];
    }

    pub fn clear(&mut self) {
        self.pixels.fill(Rgba::TRANSPARENT);
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    #[inline]
    pub fn pixel(&self, x: usize, y: usize) -> Rgba {
        if x < self.width && y < self.height {
            self.pixels[y * self.width + x]
        } else {
            Rgba::TRANSPARENT
        }
    }

    #[inline]
    pub fn blend_px(&mut self, x: i32, y: i32, src: Rgba) {
        if x < 0 || y < 0 || x as usize >= self.width || y as usize >= self.height {
            return;
        }
        if src.a <= 0.001 {
            return;
        }
        let idx = y as usize * self.width + x as usize;
        let dst = self.pixels[idx];
        if src.a >= 0.999 || dst.a <= 0.001 {
            self.pixels[idx] = src.with_alpha(src.a.clamp(0.0, 1.0));
            return;
        }
        let a = src.a.clamp(0.0, 1.0);
        let out_a = a + dst.a * (1.0 - a);
        if out_a <= 0.001 {
            self.pixels[idx] = Rgba::TRANSPARENT;
            return;
        }
        let r = (src.r * a + dst.r * dst.a * (1.0 - a)) / out_a;
        let g = (src.g * a + dst.g * dst.a * (1.0 - a)) / out_a;
        let b = (src.b * a + dst.b * dst.a * (1.0 - a)) / out_a;
        self.pixels[idx] = Rgba::new(r, g, b, out_a);
    }

    #[inline]
    pub fn add_glow_px(&mut self, x: i32, y: i32, glow: Rgba) {
        if x < 0 || y < 0 || x as usize >= self.width || y as usize >= self.height {
            return;
        }
        if glow.a <= 0.001 {
            return;
        }
        let idx = y as usize * self.width + x as usize;
        let dst = self.pixels[idx];
        let k = glow.a.clamp(0.0, 1.0);
        let r = (dst.r + glow.r * k).clamp(0.0, 1.0);
        let g = (dst.g + glow.g * k).clamp(0.0, 1.0);
        let b = (dst.b + glow.b * k).clamp(0.0, 1.0);
        let a = dst.a.max(k.min(0.92));
        self.pixels[idx] = Rgba::new(r, g, b, a);
    }

    #[inline]
    pub fn set_px(&mut self, x: i32, y: i32, col: Rgba) {
        if col.a <= 0.001 || x < 0 || y < 0 {
            return;
        }
        let ux = x as usize;
        let uy = y as usize;
        if ux < self.width && uy < self.height {
            self.pixels[uy * self.width + ux] = col.with_alpha(col.a.clamp(0.0, 1.0));
        }
    }

    pub fn fill_rect(&mut self, x0: i32, y0: i32, w: i32, h: i32, col: Rgba) {
        if w <= 0 || h <= 0 || col.a <= 0.001 {
            return;
        }
        let x_end = (x0 + w).min(self.width as i32);
        let y_end = (y0 + h).min(self.height as i32);
        let x_start = x0.max(0);
        let y_start = y0.max(0);
        let c = col.with_alpha(col.a.clamp(0.0, 1.0));
        for y in y_start..y_end {
            let row = y as usize * self.width;
            for x in x_start..x_end {
                self.pixels[row + x as usize] = c;
            }
        }
    }

    pub fn fill_chamfer_rect(&mut self, x0: i32, y0: i32, w: i32, h: i32, col: Rgba) {
        if w <= 0 || h <= 0 || col.a <= 0.001 {
            return;
        }
        let c = col.with_alpha(col.a.clamp(0.0, 1.0));
        let chamfer = w >= 3 && h >= 3;
        for dy in 0..h {
            let yy = y0 + dy;
            if yy < 0 || yy >= self.height as i32 {
                continue;
            }
            let row = yy as usize * self.width;
            for dx in 0..w {
                if chamfer {
                    let corner = (dx == 0 || dx == w - 1) && (dy == 0 || dy == h - 1);
                    if corner {
                        continue;
                    }
                }
                let xx = x0 + dx;
                if xx >= 0 && xx < self.width as i32 {
                    self.pixels[row + xx as usize] = c;
                }
            }
        }
    }

    pub fn stroke_pixel_ring(&mut self, cx: i32, cy: i32, radius: i32, col: Rgba) {
        if radius <= 0 || col.a <= 0.001 {
            return;
        }
        let r = radius as f32;
        let r_outer = radius + 2;
        let min_x = (cx - r_outer).max(0);
        let max_x = (cx + r_outer).min(self.width as i32 - 1);
        let min_y = (cy - r_outer).max(0);
        let max_y = (cy + r_outer).min(self.height as i32 - 1);
        for y in min_y..=max_y {
            let dy = (y - cy) as f32;
            for x in min_x..=max_x {
                let dx = (x - cx) as f32;
                let d = (dx * dx + dy * dy).sqrt();
                if (d - r).abs() <= 0.55 {
                    self.blend_px(x, y, col);
                }
            }
        }
    }

    pub fn fill_circle(&mut self, cx: f32, cy: f32, radius: f32, col: Rgba) {
        if radius <= 0.0 || col.a <= 0.001 {
            return;
        }
        let min_x = ((cx - radius - 1.0).floor() as i32).max(0);
        let max_x = ((cx + radius + 1.0).ceil() as i32).min(self.width as i32 - 1);
        let min_y = ((cy - radius - 1.0).floor() as i32).max(0);
        let max_y = ((cy + radius + 1.0).ceil() as i32).min(self.height as i32 - 1);
        for y in min_y..=max_y {
            let dy = y as f32 - cy;
            for x in min_x..=max_x {
                let dx = x as f32 - cx;
                let d = (dx * dx + dy * dy).sqrt();
                let cov = (radius - d + 0.5).clamp(0.0, 1.0);
                if cov > 0.002 {
                    self.blend_px(x, y, col.with_alpha(col.a * cov));
                }
            }
        }
    }

    pub fn fill_circle_glow(&mut self, cx: f32, cy: f32, radius: f32, col: Rgba) {
        if radius <= 0.0 || col.a <= 0.001 {
            return;
        }
        let min_x = ((cx - radius).floor() as i32).max(0);
        let max_x = ((cx + radius).ceil() as i32).min(self.width as i32 - 1);
        let min_y = ((cy - radius).floor() as i32).max(0);
        let max_y = ((cy + radius).ceil() as i32).min(self.height as i32 - 1);
        for y in min_y..=max_y {
            let dy = (y as f32 - cy) / radius;
            for x in min_x..=max_x {
                let dx = (x as f32 - cx) / radius;
                let d2 = dx * dx + dy * dy;
                if d2 < 1.0 {
                    let falloff = (1.0 - d2).powi(2);
                    self.add_glow_px(x, y, col.with_alpha(col.a * falloff));
                }
            }
        }
    }

    pub fn fill_ellipse(&mut self, cx: f32, cy: f32, rx: f32, ry: f32, col: Rgba) {
        if rx <= 0.0 || ry <= 0.0 || col.a <= 0.001 {
            return;
        }
        let min_x = ((cx - rx - 1.0).floor() as i32).max(0);
        let max_x = ((cx + rx + 1.0).ceil() as i32).min(self.width as i32 - 1);
        let min_y = ((cy - ry - 1.0).floor() as i32).max(0);
        let max_y = ((cy + ry + 1.0).ceil() as i32).min(self.height as i32 - 1);
        let inv_rx = 1.0 / rx;
        let inv_ry = 1.0 / ry;
        for y in min_y..=max_y {
            let ny = (y as f32 - cy) * inv_ry;
            for x in min_x..=max_x {
                let nx = (x as f32 - cx) * inv_rx;
                let d = (nx * nx + ny * ny).sqrt();
                let edge = (1.0 - d) * rx.min(ry) + 0.5;
                let cov = edge.clamp(0.0, 1.0);
                if cov > 0.002 {
                    self.blend_px(x, y, col.with_alpha(col.a * cov));
                }
            }
        }
    }

    pub fn fill_ellipse_glow(&mut self, cx: f32, cy: f32, rx: f32, ry: f32, col: Rgba) {
        if rx <= 0.0 || ry <= 0.0 || col.a <= 0.001 {
            return;
        }
        let min_x = ((cx - rx).floor() as i32).max(0);
        let max_x = ((cx + rx).ceil() as i32).min(self.width as i32 - 1);
        let min_y = ((cy - ry).floor() as i32).max(0);
        let max_y = ((cy + ry).ceil() as i32).min(self.height as i32 - 1);
        let inv_rx = 1.0 / rx;
        let inv_ry = 1.0 / ry;
        for y in min_y..=max_y {
            let ny = (y as f32 - cy) * inv_ry;
            for x in min_x..=max_x {
                let nx = (x as f32 - cx) * inv_rx;
                let d2 = nx * nx + ny * ny;
                if d2 < 1.0 {
                    let falloff = (1.0 - d2).powi(2);
                    self.add_glow_px(x, y, col.with_alpha(col.a * falloff));
                }
            }
        }
    }

    pub fn stroke_ring(&mut self, cx: f32, cy: f32, radius: f32, thickness: f32, col: Rgba) {
        if radius <= 0.0 || thickness <= 0.0 || col.a <= 0.001 {
            return;
        }
        let outer = radius + thickness * 0.5;
        let min_x = ((cx - outer - 1.0).floor() as i32).max(0);
        let max_x = ((cx + outer + 1.0).ceil() as i32).min(self.width as i32 - 1);
        let min_y = ((cy - outer - 1.0).floor() as i32).max(0);
        let max_y = ((cy + outer + 1.0).ceil() as i32).min(self.height as i32 - 1);
        for y in min_y..=max_y {
            let dy = y as f32 - cy;
            for x in min_x..=max_x {
                let dx = x as f32 - cx;
                let d = (dx * dx + dy * dy).sqrt();
                let sd = (d - radius).abs() - thickness * 0.5;
                let cov = (0.5 - sd).clamp(0.0, 1.0);
                if cov > 0.002 {
                    self.blend_px(x, y, col.with_alpha(col.a * cov));
                }
            }
        }
    }

    pub fn fill_rounded_rect_shaded(
        &mut self,
        cx: f32,
        cy: f32,
        half_w: f32,
        half_h: f32,
        radius: f32,
        shader: impl Fn(f32, f32, f32) -> Rgba,
    ) {
        let min_x = ((cx - half_w - 1.0).floor() as i32).max(0);
        let max_x = ((cx + half_w + 1.0).ceil() as i32).min(self.width as i32 - 1);
        let min_y = ((cy - half_h - 1.0).floor() as i32).max(0);
        let max_y = ((cy + half_h + 1.0).ceil() as i32).min(self.height as i32 - 1);
        for y in min_y..=max_y {
            let dy = y as f32 - cy;
            for x in min_x..=max_x {
                let dx = x as f32 - cx;
                let sd = sd_round_box(dx, dy, half_w, half_h, radius);
                let cov = (0.5 - sd).clamp(0.0, 1.0);
                if cov > 0.002 {
                    let nx = (dx / half_w.max(0.5)).clamp(-1.0, 1.0);
                    let ny = (dy / half_h.max(0.5)).clamp(-1.0, 1.0);
                    let col = shader(nx, ny, sd);
                    if col.a > 0.001 {
                        self.blend_px(x, y, col.with_alpha(col.a * cov));
                    }
                }
            }
        }
    }

    pub fn fill_triangle_shaded(
        &mut self,
        a: (f32, f32),
        b: (f32, f32),
        c: (f32, f32),
        shader: impl Fn(f32, f32, f32) -> Rgba,
    ) {
        let min_x = (a.0.min(b.0).min(c.0) - 1.0).floor() as i32;
        let max_x = (a.0.max(b.0).max(c.0) + 1.0).ceil() as i32;
        let min_y = (a.1.min(b.1).min(c.1) - 1.0).floor() as i32;
        let max_y = (a.1.max(b.1).max(c.1) + 1.0).ceil() as i32;
        let min_x = min_x.max(0);
        let max_x = max_x.min(self.width as i32 - 1);
        let min_y = min_y.max(0);
        let max_y = max_y.min(self.height as i32 - 1);

        let area = edge_fn(a, b, c);
        if area.abs() < 1e-5 {
            return;
        }
        let inv_area = 1.0 / area;
        for y in min_y..=max_y {
            let py = y as f32;
            for x in min_x..=max_x {
                let px = x as f32;
                let w0 = edge_fn(b, c, (px, py)) * inv_area;
                let w1 = edge_fn(c, a, (px, py)) * inv_area;
                let w2 = edge_fn(a, b, (px, py)) * inv_area;
                let min_w = w0.min(w1).min(w2);
                let cov = (min_w * 1.4 + 0.5).clamp(0.0, 1.0);
                if cov > 0.002 {
                    let col = shader(w0, w1, w2);
                    if col.a > 0.001 {
                        self.blend_px(x, y, col.with_alpha(col.a * cov));
                    }
                }
            }
        }
    }

    pub fn draw_line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, thickness: f32, col: Rgba) {
        if col.a <= 0.001 {
            return;
        }
        let half_t = (thickness * 0.5).max(0.35);
        let pad = half_t + 1.5;
        let min_x = (x0.min(x1) - pad).floor().max(0.0) as i32;
        let max_x = (x0.max(x1) + pad).ceil().min(self.width as f32 - 1.0) as i32;
        let min_y = (y0.min(y1) - pad).floor().max(0.0) as i32;
        let max_y = (y0.max(y1) + pad).ceil().min(self.height as f32 - 1.0) as i32;
        for y in min_y..=max_y {
            for x in min_x..=max_x {
                let d = sd_segment((x as f32, y as f32), (x0, y0), (x1, y1));
                let cov = (0.5 + half_t - d).clamp(0.0, 1.0);
                if cov > 0.002 {
                    self.blend_px(x, y, col.with_alpha(col.a * cov));
                }
            }
        }
    }

    pub fn blit_to_buffer(&self, area: Rect, buf: &mut Buffer) {
        let rows = self.height / 2;
        let style_plain = Style::default().bg(Color::Reset);
        for row in 0..rows {
            let y = area.y + row as u16;
            if y >= area.y + area.height {
                break;
            }
            for x in 0..self.width {
                let col_x = area.x + x as u16;
                if col_x >= area.x + area.width {
                    break;
                }
                let top = self.pixel(x, row * 2);
                let bot = self.pixel(x, row * 2 + 1);
                let top_on = top.a >= 0.14;
                let bot_on = bot.a >= 0.14;
                match (top_on, bot_on) {
                    (false, false) => {}
                    (true, false) => {
                        let st = Style::default().fg(top.to_color()).bg(Color::Reset);
                        buf.set_stringn(col_x, y, "▀", 1, st);
                    }
                    (false, true) => {
                        let st = Style::default().fg(bot.to_color()).bg(Color::Reset);
                        buf.set_stringn(col_x, y, "▄", 1, st);
                    }
                    (true, true) => {
                        if top.rgb_distance(bot) <= 6 {
                            let st = Style::default().fg(top.to_color()).bg(Color::Reset);
                            buf.set_stringn(col_x, y, "█", 1, st);
                        } else {
                            let st = Style::default().fg(top.to_color()).bg(bot.to_color());
                            buf.set_stringn(col_x, y, "▀", 1, st);
                        }
                    }
                }
            }
        }
        let _ = (style_plain, Modifier::BOLD);
    }

    /// Non-destructive screen-space blit allowing particles/orbs to bleed freely
    /// over surrounding UI text and borders while preserving every untouched cell
    /// and keeping the existing cell background behind half-block glyphs.
    pub fn blit_overlay(&self, origin_x: i32, origin_y: i32, buf: &mut Buffer) {
        let rows = self.height / 2;
        let area = buf.area;
        let max_x = (area.x + area.width) as i32;
        let max_y = (area.y + area.height) as i32;
        let min_x = area.x as i32;
        let min_y = area.y as i32;

        for row in 0..rows {
            let sy = origin_y + row as i32;
            if sy < min_y || sy >= max_y {
                continue;
            }
            for x in 0..self.width {
                let sx = origin_x + x as i32;
                if sx < min_x || sx >= max_x {
                    continue;
                }
                let top = self.pixel(x, row * 2);
                let bot = self.pixel(x, row * 2 + 1);
                let top_on = top.a >= 0.14;
                let bot_on = bot.a >= 0.14;
                match (top_on, bot_on) {
                    (false, false) => {}
                    (true, false) => {
                        let ux = sx as u16;
                        let uy = sy as u16;
                        let existing_bg = buf[(ux, uy)].bg;
                        let st = Style::default().fg(top.to_color()).bg(existing_bg);
                        buf[(ux, uy)].set_symbol("▀").set_style(st);
                    }
                    (false, true) => {
                        let ux = sx as u16;
                        let uy = sy as u16;
                        let existing_bg = buf[(ux, uy)].bg;
                        let st = Style::default().fg(bot.to_color()).bg(existing_bg);
                        buf[(ux, uy)].set_symbol("▄").set_style(st);
                    }
                    (true, true) => {
                        let ux = sx as u16;
                        let uy = sy as u16;
                        if top.rgb_distance(bot) <= 6 {
                            let existing_bg = buf[(ux, uy)].bg;
                            let st = Style::default().fg(top.to_color()).bg(existing_bg);
                            buf[(ux, uy)].set_symbol("█").set_style(st);
                        } else {
                            let st = Style::default().fg(top.to_color()).bg(bot.to_color());
                            buf[(ux, uy)].set_symbol("▀").set_style(st);
                        }
                    }
                }
            }
        }
    }
}

fn sd_round_box(dx: f32, dy: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let r = r.min(hw).min(hh).max(0.0);
    let qx = dx.abs() - (hw - r);
    let qy = dy.abs() - (hh - r);
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
}

fn edge_fn(a: (f32, f32), b: (f32, f32), p: (f32, f32)) -> f32 {
    (p.0 - a.0) * (b.1 - a.1) - (p.1 - a.1) * (b.0 - a.0)
}

fn sd_segment(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let pax = p.0 - a.0;
    let pay = p.1 - a.1;
    let bax = b.0 - a.0;
    let bay = b.1 - a.1;
    let denom = bax * bax + bay * bay;
    let h = if denom > 1e-6 {
        ((pax * bax + pay * bay) / denom).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let dx = pax - bax * h;
    let dy = pay - bay * h;
    (dx * dx + dy * dy).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blits_half_blocks_and_preserves_transparency() {
        let mut canvas = SubpixelCanvas::new(3, 2);
        let red = Rgba::from_rgb(255, 0, 0);
        let blue = Rgba::from_rgb(0, 0, 255);
        canvas.blend_px(0, 0, red);
        canvas.blend_px(1, 1, blue);
        canvas.blend_px(2, 0, red);
        canvas.blend_px(2, 1, red);

        let mut buf = Buffer::empty(Rect::new(0, 0, 4, 2));
        canvas.blit_to_buffer(Rect::new(0, 0, 4, 2), &mut buf);

        assert_eq!(buf[(0, 0)].symbol(), "▀");
        assert_eq!(buf[(0, 0)].fg, Color::Rgb(255, 0, 0));
        assert_eq!(buf[(0, 0)].bg, Color::Reset);

        assert_eq!(buf[(1, 0)].symbol(), "▄");
        assert_eq!(buf[(1, 0)].fg, Color::Rgb(0, 0, 255));
        assert_eq!(buf[(1, 0)].bg, Color::Reset);

        assert_eq!(buf[(2, 0)].symbol(), "█");
        assert_eq!(buf[(2, 0)].fg, Color::Rgb(255, 0, 0));
        assert_eq!(buf[(2, 0)].bg, Color::Reset);

        assert_eq!(buf[(3, 0)].symbol(), " ");
    }

    #[test]
    fn blit_overlay_bleeds_and_restores_underlying_text() {
        let mut canvas = SubpixelCanvas::new(6, 2);
        canvas.blend_px(1, 1, Rgba::from_rgb(255, 80, 80));
        canvas.blend_px(4, 0, Rgba::from_rgb(80, 255, 80));

        let mut buf = Buffer::empty(Rect::new(0, 0, 10, 3));
        // Simulate frame 1: UI renders text first, then Vex overlay paints on top.
        let orig_bg = Style::default()
            .fg(Color::Rgb(220, 220, 220))
            .bg(Color::Rgb(15, 20, 29));
        buf.set_string(0, 0, "HELLO_WORLD", orig_bg);

        // Overlay placed at col 3 crosses cols 4..9 over existing "O_WORLD" text.
        canvas.blit_overlay(3, 0, &mut buf);
        // Col 4 top subpixel painted -> half-block keeps existing cell bg.
        assert_eq!(buf[(4, 0)].symbol(), "▄");
        assert_eq!(buf[(4, 0)].bg, Color::Rgb(15, 20, 29));
        // Untouched cols remain intact underneath.
        assert_eq!(buf[(5, 0)].symbol(), "_");
        assert_eq!(buf[(0, 0)].symbol(), "H");

        // Simulate next frame: UI redraws text underneath, then Vex has empty canvas (particle flew away).
        buf.set_string(0, 0, "HELLO_WORLD", orig_bg);
        let cleared = SubpixelCanvas::new(6, 2);
        cleared.blit_overlay(3, 0, &mut buf);
        assert_eq!(buf[(4, 0)].symbol(), "O");
        assert_eq!(buf[(4, 0)].fg, Color::Rgb(220, 220, 220));
        assert_eq!(buf[(4, 0)].bg, Color::Rgb(15, 20, 29));
    }

    #[test]
    fn draws_shaded_shapes_within_bounds() {
        let mut canvas = SubpixelCanvas::new(16, 12);
        canvas.fill_rounded_rect_shaded(8.0, 6.0, 5.0, 3.0, 1.5, |_, _, _| {
            Rgba::from_rgb(120, 180, 220)
        });
        canvas.stroke_ring(8.0, 6.0, 4.0, 0.8, Rgba::WHITE.with_alpha(0.5));
        canvas.fill_triangle_shaded((2.0, 2.0), (5.0, 1.0), (4.0, 4.0), |_, _, _| {
            Rgba::from_rgb(86, 212, 221)
        });
        assert!(canvas.pixel(8, 6).a > 0.8);
    }
}
