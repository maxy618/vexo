use std::io::{self, Write};

use crossterm::cursor::{Hide, MoveDown, MoveToColumn, MoveUp, Show};
use crossterm::style::{
    Attribute, Color as CtColor, Print, ResetColor, SetAttribute, SetBackgroundColor,
    SetForegroundColor,
};
use crossterm::terminal::{self, BeginSynchronizedUpdate, Clear, ClearType, EndSynchronizedUpdate};
use crossterm::{execute, queue};
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};
use ratatui::text::Line;

use crate::text::sanitize_inline;

const AUTOWRAP_OFF: &str = "\x1b[?7l";
const AUTOWRAP_ON: &str = "\x1b[?7h";

pub fn restore_terminal() {
    let mut out = io::stdout();
    let _ = write!(out, "{AUTOWRAP_ON}");
    let _ = execute!(out, ResetColor, SetAttribute(Attribute::Reset), Show);
    let _ = terminal::disable_raw_mode();
}

pub struct InlineTerminal {
    raw_mode: Option<()>,
    active_height: u16,
    cursor_row: u16,
    cursor_col: u16,
    cursor_visible: bool,
    last_term_size: (u16, u16),
    row_ink_lens: Vec<usize>,
    prev_buf: Option<Buffer>,
    scratch_buf: Option<Buffer>,
    stdout: io::Stdout,
}

impl InlineTerminal {
    pub fn enter() -> io::Result<Self> {
        let raw_mode = terminal::enable_raw_mode().ok();
        let size = Self::terminal_size();
        // Hide terminal cursor immediately on entry so it never flickers across the screen during initial layout.
        let mut stdout = io::stdout();
        let _ = execute!(stdout, Hide);
        Ok(Self {
            raw_mode,
            active_height: 0,
            cursor_row: 0,
            cursor_col: 0,
            cursor_visible: false,
            last_term_size: size,
            row_ink_lens: Vec::new(),
            prev_buf: None,
            scratch_buf: None,
            stdout,
        })
    }

    pub fn terminal_size() -> (u16, u16) {
        let (w, h) = terminal::size().unwrap_or((80, 24));
        (w.max(1), h.max(1))
    }

    /// Force next draw to perform a clean resize recovery even if OS size updates arrive a tick later.
    pub fn invalidate_for_resize(&mut self) {
        self.last_term_size = (0, 0);
        self.prev_buf = None;
    }

    pub fn draw(
        &mut self,
        desired_height: u16,
        cursor: Option<(u16, u16)>,
        render: impl FnOnce(&mut Buffer),
    ) -> io::Result<()> {
        let current_size = Self::terminal_size();
        let (width, term_rows) = current_size;
        let max_height = term_rows.saturating_sub(1).max(1);
        let height = desired_height.clamp(1, max_height);

        let rect = Rect::new(0, 0, width, height);
        let mut buf = match self.scratch_buf.take() {
            Some(mut scratch) if scratch.area == rect => {
                scratch.reset();
                scratch
            }
            _ => Buffer::empty(rect),
        };
        render(&mut buf);

        let mut out: Vec<u8> = Vec::with_capacity(4096);
        queue!(out, BeginSynchronizedUpdate, Print(AUTOWRAP_OFF))?;
        // Hide the hardware cursor during repaint so it never visibly races between cells.
        if self.cursor_visible {
            queue!(out, Hide)?;
            self.cursor_visible = false;
        }

        // If terminal dimensions changed (zoom / resize), reclaim the exact wrapped physical rows
        // above the cursor before clearing, preserving all earlier scrollback output.
        if self.active_height > 0 && current_size != self.last_term_size {
            let up = physical_rows_above_cursor(
                &self.row_ink_lens,
                self.cursor_row,
                self.cursor_col,
                width,
            )
            .min(term_rows.saturating_sub(1));
            if up > 0 {
                queue!(out, MoveUp(up))?;
            }
            queue!(out, MoveToColumn(0), Clear(ClearType::FromCursorDown))?;
            self.active_height = 0;
            self.cursor_row = 0;
            self.cursor_col = 0;
            self.prev_buf = None;
            self.row_ink_lens.clear();
        }
        self.last_term_size = current_size;

        let can_diff = self.active_height == height
            && self
                .prev_buf
                .as_ref()
                .is_some_and(|prev| prev.area == buf.area);

        if can_diff {
            let mut dirty_rows: Vec<(u16, usize, usize)> = Vec::new();
            if let Some(prev) = self.prev_buf.as_ref() {
                for y in 0..height {
                    if let Some((first_x, last_x)) = dirty_row_span(prev, &buf, y, width) {
                        dirty_rows.push((y, first_x, last_x));
                    }
                }
            }
            for (y, first_x, last_x) in dirty_rows {
                self.move_to(&mut out, first_x as u16, y)?;
                paint_span(&mut out, &buf, y, first_x, last_x)?;
                self.cursor_col = (last_x + 1).min(width.saturating_sub(1) as usize) as u16;
            }
        } else {
            let prev_height = self.active_height;
            match prev_height {
                0 => {
                    if height > 1 {
                        for _ in 0..(height - 1) {
                            queue!(out, Print("\r\n"))?;
                        }
                        queue!(out, MoveUp(height - 1), MoveToColumn(0))?;
                    } else {
                        queue!(out, MoveToColumn(0))?;
                    }
                }
                prev => {
                    if height > prev {
                        // Move to the bottom row of the existing frame before allocating only the extra rows.
                        let bottom = prev.saturating_sub(1);
                        if self.cursor_row < bottom {
                            queue!(out, MoveDown(bottom - self.cursor_row))?;
                        } else if self.cursor_row > bottom {
                            queue!(out, MoveUp(self.cursor_row - bottom))?;
                        }
                        queue!(out, MoveToColumn(0))?;
                        for _ in 0..(height - prev) {
                            queue!(out, Print("\r\n"))?;
                        }
                        if height > 1 {
                            queue!(out, MoveUp(height - 1))?;
                        }
                        queue!(out, MoveToColumn(0))?;
                    } else {
                        let up = rows_to_top(prev, self.cursor_row);
                        if up > 0 {
                            queue!(out, MoveUp(up))?;
                        }
                        queue!(out, MoveToColumn(0))?;
                    }
                }
            }

            for y in 0..height {
                if y > 0 {
                    queue!(out, Print("\r\n"))?;
                }
                queue!(out, MoveToColumn(0))?;
                let last_non_default = last_ink_col(&buf, y, width);
                match last_non_default {
                    Some(last_x) => {
                        paint_span(&mut out, &buf, y, 0, last_x)?;
                        queue!(out, ResetColor, SetAttribute(Attribute::Reset))?;
                    }
                    None => {
                        queue!(out, ResetColor, SetAttribute(Attribute::Reset))?;
                    }
                }
                queue!(out, Clear(ClearType::UntilNewLine))?;
            }
            self.cursor_row = height.saturating_sub(1);
            self.cursor_col = 0;

            if height < self.active_height {
                queue!(out, Clear(ClearType::FromCursorDown))?;
            }
            self.active_height = height;
        }

        self.row_ink_lens.clear();
        for y in 0..height {
            let len = last_ink_col(&buf, y, width).map(|c| c + 1).unwrap_or(0);
            self.row_ink_lens.push(len);
        }

        if let Some((cx, cy)) = cursor {
            let cy = cy.min(height.saturating_sub(1));
            let cx = cx.min(width.saturating_sub(1));
            self.move_to(&mut out, cx, cy)?;
            queue!(out, Show)?;
            self.cursor_visible = true;
        } else {
            let target_y = height.saturating_sub(1);
            self.move_to(&mut out, 0, target_y)?;
        }

        queue!(out, EndSynchronizedUpdate)?;
        // Alternate the two buffers: the old previous frame becomes next
        // frame's scratch space so steady-state drawing allocates nothing.
        self.scratch_buf = self.prev_buf.replace(buf);
        self.stdout.write_all(&out)?;
        self.stdout.flush()
    }

    fn move_to(&mut self, out: &mut Vec<u8>, col: u16, row: u16) -> io::Result<()> {
        if row < self.cursor_row {
            let delta = self.cursor_row - row;
            if delta == 1 {
                queue!(out, MoveUp(1))?;
            } else {
                queue!(out, MoveUp(delta))?;
            }
        } else if row > self.cursor_row {
            let delta = row - self.cursor_row;
            queue!(out, MoveDown(delta))?;
        }
        queue!(out, MoveToColumn(col))?;
        self.cursor_row = row;
        self.cursor_col = col;
        Ok(())
    }

    pub fn commit_lines(&mut self, lines: &[Line<'_>]) -> io::Result<()> {
        let mut out: Vec<u8> = Vec::with_capacity(1024);
        queue!(out, BeginSynchronizedUpdate)?;
        if self.active_height > 0 {
            let up = rows_to_top(self.active_height, self.cursor_row);
            if up > 0 {
                queue!(out, MoveUp(up))?;
            }
            queue!(out, MoveToColumn(0), Clear(ClearType::FromCursorDown))?;
        }
        if self.cursor_visible {
            queue!(out, Hide)?;
            self.cursor_visible = false;
        }

        for line in lines {
            queue!(out, SetAttribute(Attribute::Reset), ResetColor)?;
            let mut active_fg: Option<CtColor> = None;
            let mut active_mod = Modifier::empty();
            for span in &line.spans {
                let fg = span.style.fg.map(to_ct_color);
                if fg != active_fg {
                    match fg {
                        Some(c) => queue!(out, SetForegroundColor(c))?,
                        None => queue!(out, SetForegroundColor(CtColor::Reset))?,
                    }
                    active_fg = fg;
                }
                let add = span.style.add_modifier;
                if add.contains(Modifier::BOLD) {
                    queue!(out, SetAttribute(Attribute::Bold))?;
                } else if active_mod.contains(Modifier::BOLD) {
                    queue!(out, SetAttribute(Attribute::NormalIntensity))?;
                }
                if add.contains(Modifier::ITALIC) {
                    queue!(out, SetAttribute(Attribute::Italic))?;
                } else if active_mod.contains(Modifier::ITALIC) {
                    queue!(out, SetAttribute(Attribute::NoItalic))?;
                }
                active_mod = add;
                let clean = sanitize_inline(span.content.as_ref());
                queue!(out, Print(clean))?;
            }
            queue!(
                out,
                SetAttribute(Attribute::Reset),
                ResetColor,
                Print("\r\n")
            )?;
        }

        queue!(out, Print(AUTOWRAP_ON), EndSynchronizedUpdate)?;
        self.stdout.write_all(&out)?;
        self.stdout.flush()?;
        self.active_height = 0;
        self.cursor_row = 0;
        self.cursor_col = 0;
        self.row_ink_lens.clear();
        self.prev_buf = None;
        Ok(())
    }

    pub fn commit_and_collapse(&mut self, lines: &[Line<'_>]) -> io::Result<()> {
        self.commit_lines(lines)?;
        let mut out = io::stdout();
        let _ = write!(out, "{AUTOWRAP_ON}");
        let _ = execute!(out, Show);
        self.cursor_visible = true;

        if self.raw_mode.take().is_some() {
            let _ = terminal::disable_raw_mode();
        }
        Ok(())
    }

    pub fn clear_active(&mut self) -> io::Result<()> {
        if self.active_height > 0 {
            let mut out: Vec<u8> = Vec::with_capacity(128);
            queue!(out, BeginSynchronizedUpdate, Print(AUTOWRAP_OFF))?;
            let up = rows_to_top(self.active_height, self.cursor_row);
            if up > 0 {
                queue!(out, MoveUp(up))?;
            }
            queue!(
                out,
                MoveToColumn(0),
                Clear(ClearType::FromCursorDown),
                Print(AUTOWRAP_ON),
                EndSynchronizedUpdate
            )?;
            self.active_height = 0;
            self.cursor_row = 0;
            self.cursor_col = 0;
            self.row_ink_lens.clear();
            self.prev_buf = None;
            self.stdout.write_all(&out)?;
            self.stdout.flush()?;
        }
        Ok(())
    }
}

pub(crate) fn rows_to_top(active_height: u16, cursor_row: u16) -> u16 {
    if active_height == 0 {
        0
    } else {
        cursor_row.min(active_height.saturating_sub(1))
    }
}

/// Computes how many terminal rows the rendered inline frame wrapped onto above the current
/// cursor position when the terminal width changes to `new_width`.
pub(crate) fn physical_rows_above_cursor(
    row_ink_lens: &[usize],
    cursor_row: u16,
    cursor_col: u16,
    new_width: u16,
) -> u16 {
    if new_width == 0 || row_ink_lens.is_empty() {
        return cursor_row;
    }
    let w = new_width as usize;
    let cur_r = (cursor_row as usize).min(row_ink_lens.len());
    let mut rows_above = 0usize;
    for &ink_len in row_ink_lens.iter().take(cur_r) {
        // Each logical row occupies at least one physical row; a row wider than
        // the new terminal width wraps into extra physical rows.
        let wraps = ink_len.div_ceil(w).max(1);
        rows_above += wraps;
    }
    if cur_r < row_ink_lens.len() {
        rows_above += (cursor_col as usize) / w;
    }
    rows_above.min(u16::MAX as usize) as u16
}

impl Drop for InlineTerminal {
    fn drop(&mut self) {
        let _ = self.clear_active();
        restore_terminal();
    }
}

fn cells_equal(a: &Cell, b: &Cell) -> bool {
    a.symbol() == b.symbol() && a.style() == b.style()
}

fn dirty_row_span(prev: &Buffer, next: &Buffer, y: u16, width: u16) -> Option<(usize, usize)> {
    let mut first: Option<usize> = None;
    let mut last = 0usize;
    for x in 0..width {
        if !cells_equal(&prev[(x, y)], &next[(x, y)]) {
            if first.is_none() {
                first = Some(x as usize);
            }
            last = x as usize;
        }
    }
    first.map(|f| (f, last))
}

fn last_ink_col(buf: &Buffer, y: u16, width: u16) -> Option<usize> {
    for x in (0..width).rev() {
        let cell = &buf[(x, y)];
        let is_blank = cell.symbol() == " " && cell.style() == ratatui::style::Style::default();
        if !is_blank {
            return Some(x as usize);
        }
    }
    None
}

fn paint_span(
    out: &mut Vec<u8>,
    buf: &Buffer,
    y: u16,
    start_x: usize,
    end_x: usize,
) -> io::Result<()> {
    queue!(out, ResetColor, SetAttribute(Attribute::Reset))?;
    let mut cur_fg: Option<CtColor> = None;
    let mut cur_bg: Option<CtColor> = None;
    let mut cur_bold = false;
    let mut cur_italic = false;
    let mut skip = 0usize;

    for x in start_x..=end_x {
        if skip > 0 {
            skip -= 1;
            continue;
        }
        let cell = &buf[(x as u16, y)];
        let sym = cell.symbol();
        let (sym_str, cell_w) = if sym.is_empty() {
            (" ", 1usize)
        } else {
            let w = unicode_width::UnicodeWidthStr::width(sym);
            if w == 0 {
                continue;
            }
            (sym, w)
        };
        let style = cell.style();
        let fg = style.fg.map(to_ct_color);
        let bg = style.bg.map(to_ct_color);
        if fg != cur_fg {
            match fg {
                Some(c) => queue!(out, SetForegroundColor(c))?,
                None => queue!(out, SetForegroundColor(CtColor::Reset))?,
            }
            cur_fg = fg;
        }
        if bg != cur_bg {
            match bg {
                Some(c) => queue!(out, SetBackgroundColor(c))?,
                None => queue!(out, SetBackgroundColor(CtColor::Reset))?,
            }
            cur_bg = bg;
        }
        let bold = style.add_modifier.contains(Modifier::BOLD);
        if bold != cur_bold {
            if bold {
                queue!(out, SetAttribute(Attribute::Bold))?;
            } else {
                queue!(out, SetAttribute(Attribute::NormalIntensity))?;
            }
            cur_bold = bold;
        }
        let italic = style.add_modifier.contains(Modifier::ITALIC);
        if italic != cur_italic {
            if italic {
                queue!(out, SetAttribute(Attribute::Italic))?;
            } else {
                queue!(out, SetAttribute(Attribute::NoItalic))?;
            }
            cur_italic = italic;
        }
        queue!(out, Print(sym_str))?;
        if cell_w > 1 {
            skip = cell_w - 1;
        }
    }
    queue!(out, ResetColor, SetAttribute(Attribute::Reset))?;
    Ok(())
}

fn to_ct_color(c: Color) -> CtColor {
    match c {
        Color::Rgb(r, g, b) => CtColor::Rgb { r, g, b },
        Color::Reset => CtColor::Reset,
        Color::Black => CtColor::Black,
        Color::Red => CtColor::DarkRed,
        Color::Green => CtColor::DarkGreen,
        Color::Yellow => CtColor::DarkYellow,
        Color::Blue => CtColor::DarkBlue,
        Color::Magenta => CtColor::DarkMagenta,
        Color::Cyan => CtColor::DarkCyan,
        Color::Gray => CtColor::Grey,
        Color::DarkGray => CtColor::DarkGrey,
        Color::LightRed => CtColor::Red,
        Color::LightGreen => CtColor::Green,
        Color::LightYellow => CtColor::Yellow,
        Color::LightBlue => CtColor::Blue,
        Color::LightMagenta => CtColor::Magenta,
        Color::LightCyan => CtColor::Cyan,
        Color::White => CtColor::White,
        other => {
            let _ = other;
            CtColor::Rgb {
                r: 180,
                g: 180,
                b: 180,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_to_top_tracks_cursor_row_instead_of_height() {
        assert_eq!(rows_to_top(0, 0), 0);
        assert_eq!(rows_to_top(6, 1), 1);
        assert_eq!(rows_to_top(6, 5), 5);
        assert_eq!(rows_to_top(2, 0), 0);
        assert_eq!(rows_to_top(6, 99), 5);
    }

    #[test]
    fn physical_rows_above_cursor_handles_zoom_shrink_grow_and_clamp() {
        // 4 rows that each fit cleanly in 100 cols (ink lengths 80, 80, 80, 40).
        let lens = [80usize, 80, 80, 40];
        // At 100 cols: 0 extra wraps -> 3 rows above bottom cursor row.
        assert_eq!(physical_rows_above_cursor(&lens, 3, 0, 100), 3);
        // Zooms in to 40 cols: row0 wraps +1, row1 +1, row2 +1, row3 fits -> total 3+3 = 6.
        assert_eq!(physical_rows_above_cursor(&lens, 3, 0, 40), 6);
        // Zooms in to 20 cols: row0 4 rows, row1 4, row2 4 -> 12 rows above cursor.
        assert_eq!(physical_rows_above_cursor(&lens, 3, 0, 20), 12);
        // Cursor in the middle of the frame only reclaims rows above it.
        assert_eq!(physical_rows_above_cursor(&lens, 1, 0, 100), 1);
        assert_eq!(physical_rows_above_cursor(&lens, 1, 0, 40), 2);
        // Zooms out wider to 200 cols: 0 wraps -> 3.
        assert_eq!(physical_rows_above_cursor(&lens, 3, 0, 200), 3);
        // Empty buffer falls back gracefully.
        assert_eq!(physical_rows_above_cursor(&[], 2, 0, 120), 2);
    }

    #[test]
    fn paint_span_does_not_emit_extra_spaces_for_wide_glyphs() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 6, 1));
        buf.set_string(0, 0, "中a", ratatui::style::Style::default());
        let mut out = Vec::new();
        paint_span(&mut out, &buf, 0, 0, 3).unwrap();
        let text = String::from_utf8_lossy(&out);
        // "中" occupies 2 cells and "a" 1 cell; skip prevents trailing spaces from wide-cell padding.
        assert!(
            text.contains("中"),
            "expected wide glyph in output: {text:?}"
        );
        assert!(
            text.contains('a'),
            "expected ASCII glyph after wide char: {text:?}"
        );
        assert!(
            !text.ends_with("  \x1b[0m"),
            "unexpected trailing padded spaces: {text:?}"
        );
    }

    #[test]
    fn dirty_row_span_skips_unchanged_rows_and_bounds_changed_cells() {
        let mut a = Buffer::empty(Rect::new(0, 0, 10, 3));
        let mut b = Buffer::empty(Rect::new(0, 0, 10, 3));
        a.set_string(0, 0, "hello", ratatui::style::Style::default());
        b.set_string(0, 0, "hello", ratatui::style::Style::default());
        b.set_string(2, 1, "XY", ratatui::style::Style::default());

        assert_eq!(dirty_row_span(&a, &b, 0, 10), None);
        assert_eq!(dirty_row_span(&a, &b, 1, 10), Some((2, 3)));
        assert_eq!(dirty_row_span(&a, &b, 2, 10), None);
    }
}
