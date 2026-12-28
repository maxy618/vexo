use std::io::{self, Write};

use crossterm::cursor::{Hide, MoveToColumn, MoveUp, Show};
use crossterm::style::{
    Attribute, Color as CtColor, Print, ResetColor, SetAttribute, SetBackgroundColor,
    SetForegroundColor,
};
use crossterm::terminal::{self, BeginSynchronizedUpdate, Clear, ClearType, EndSynchronizedUpdate};
use crossterm::{execute, queue};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};
use ratatui::text::Line;

pub fn restore_terminal() {
    let mut out = io::stdout();
    let _ = execute!(out, ResetColor, SetAttribute(Attribute::Reset), Show,);
    let _ = terminal::disable_raw_mode();
}

pub struct InlineTerminal {
    raw_mode: Option<()>,
    active_height: u16,
    cursor_row: u16,
    cursor_visible: bool,
    stdout: io::Stdout,
}

impl InlineTerminal {
    pub fn enter() -> io::Result<Self> {
        let raw_mode = terminal::enable_raw_mode().ok();
        Ok(Self {
            raw_mode,
            active_height: 0,
            cursor_row: 0,
            cursor_visible: true,
            stdout: io::stdout(),
        })
    }

    pub fn terminal_size() -> (u16, u16) {
        let (w, h) = terminal::size().unwrap_or((80, 24));
        (w.max(20), h.max(6))
    }

    pub fn draw(
        &mut self,
        desired_height: u16,
        cursor: Option<(u16, u16)>,
        render: impl FnOnce(&mut Buffer),
    ) -> io::Result<()> {
        let (width, term_rows) = Self::terminal_size();
        let max_height = term_rows.saturating_sub(2).max(1);
        let height = desired_height.clamp(1, max_height);

        let mut buf = Buffer::empty(Rect::new(0, 0, width, height));
        render(&mut buf);

        queue!(self.stdout, BeginSynchronizedUpdate)?;

        match self.active_height {
            0 => {
                if height > 1 {
                    for _ in 0..(height - 1) {
                        queue!(self.stdout, Print("\n"))?;
                    }
                    queue!(self.stdout, MoveUp(height - 1), MoveToColumn(0))?;
                } else {
                    queue!(self.stdout, MoveToColumn(0))?;
                }
            }
            prev => {
                let up = rows_to_top(prev, self.cursor_row);
                if up > 0 {
                    queue!(self.stdout, MoveUp(up))?;
                }
                queue!(self.stdout, MoveToColumn(0))?;
                if height > prev {
                    for _ in 0..(height - 1) {
                        queue!(self.stdout, Print("\r\n"))?;
                    }
                    queue!(self.stdout, MoveUp(height - 1), MoveToColumn(0))?;
                }
            }
        }

        paint_buffer(&mut self.stdout, &buf, width, height)?;

        if height < self.active_height {
            queue!(self.stdout, Clear(ClearType::FromCursorDown))?;
        }
        self.active_height = height;

        if let Some((cx, cy)) = cursor {
            let cy = cy.min(height.saturating_sub(1));
            let cx = cx.min(width.saturating_sub(1));
            let up = height.saturating_sub(1).saturating_sub(cy);
            queue!(self.stdout, MoveToColumn(0))?;
            if up > 0 {
                queue!(self.stdout, MoveUp(up))?;
            }
            if cx > 0 {
                queue!(self.stdout, crossterm::cursor::MoveRight(cx))?;
            }
            if !self.cursor_visible {
                queue!(self.stdout, Show)?;
                self.cursor_visible = true;
            }
            self.cursor_row = cy;
        } else {
            if self.cursor_visible {
                queue!(self.stdout, Hide)?;
                self.cursor_visible = false;
            }
            self.cursor_row = height.saturating_sub(1);
        }

        queue!(self.stdout, EndSynchronizedUpdate)?;
        self.stdout.flush()
    }

    pub fn commit_and_collapse(&mut self, lines: &[Line<'_>]) -> io::Result<()> {
        queue!(self.stdout, BeginSynchronizedUpdate)?;
        if self.active_height > 0 {
            let up = rows_to_top(self.active_height, self.cursor_row);
            if up > 0 {
                queue!(self.stdout, MoveUp(up))?;
            }
            queue!(
                self.stdout,
                MoveToColumn(0),
                Clear(ClearType::FromCursorDown)
            )?;
        }
        if self.cursor_visible {
            queue!(self.stdout, Hide)?;
            self.cursor_visible = false;
        }

        for line in lines {
            queue!(self.stdout, SetAttribute(Attribute::Reset))?;
            let mut active_fg: Option<CtColor> = None;
            let mut active_mod = Modifier::empty();
            for span in &line.spans {
                let fg = span.style.fg.map(to_ct_color);
                if fg != active_fg {
                    if let Some(c) = fg {
                        queue!(self.stdout, SetForegroundColor(c))?;
                    } else {
                        queue!(self.stdout, ResetColor)?;
                    }
                    active_fg = fg;
                }
                let add = span.style.add_modifier;
                if add.contains(Modifier::BOLD) {
                    queue!(self.stdout, SetAttribute(Attribute::Bold))?;
                } else if active_mod.contains(Modifier::BOLD) {
                    queue!(self.stdout, SetAttribute(Attribute::NormalIntensity))?;
                }
                if add.contains(Modifier::ITALIC) {
                    queue!(self.stdout, SetAttribute(Attribute::Italic))?;
                } else if active_mod.contains(Modifier::ITALIC) {
                    queue!(self.stdout, SetAttribute(Attribute::NoItalic))?;
                }
                active_mod = add;
                queue!(self.stdout, Print(span.content.as_ref()))?;
            }
            queue!(
                self.stdout,
                SetAttribute(Attribute::Reset),
                ResetColor,
                Print("\r\n"),
            )?;
        }

        queue!(self.stdout, EndSynchronizedUpdate, Show)?;
        self.stdout.flush()?;
        self.cursor_visible = true;
        self.active_height = 0;
        self.cursor_row = 0;

        if self.raw_mode.take().is_some() {
            let _ = terminal::disable_raw_mode();
        }
        Ok(())
    }

    pub fn clear_active(&mut self) -> io::Result<()> {
        if self.active_height > 0 {
            queue!(self.stdout, BeginSynchronizedUpdate)?;
            let up = rows_to_top(self.active_height, self.cursor_row);
            if up > 0 {
                queue!(self.stdout, MoveUp(up))?;
            }
            queue!(
                self.stdout,
                MoveToColumn(0),
                Clear(ClearType::FromCursorDown),
                EndSynchronizedUpdate
            )?;
            self.active_height = 0;
            self.cursor_row = 0;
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

impl Drop for InlineTerminal {
    fn drop(&mut self) {
        let _ = self.clear_active();
        restore_terminal();
    }
}

fn paint_buffer(out: &mut io::Stdout, buf: &Buffer, width: u16, height: u16) -> io::Result<()> {
    for y in 0..height {
        if y > 0 {
            queue!(out, Print("\r\n"))?;
        }
        queue!(out, MoveToColumn(0))?;
        let mut cur_fg: Option<CtColor> = None;
        let mut cur_bg: Option<CtColor> = None;
        let mut cur_bold = false;
        let mut cur_italic = false;
        let mut used_width: usize = 0;

        for x in 0..width {
            let cell = &buf[(x, y)];
            let sym = cell.symbol();
            if sym.is_empty() {
                continue;
            }
            let cell_w = unicode_width::UnicodeWidthStr::width(sym);
            if cell_w == 0 {
                continue;
            }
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
            queue!(out, Print(sym))?;
            used_width += cell_w;
        }

        if used_width < width as usize {
            let remaining = (width as usize).saturating_sub(used_width);
            queue!(out, Print(" ".repeat(remaining)))?;
        }
        queue!(out, ResetColor, SetAttribute(Attribute::Reset),)?;
    }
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
    fn simulated_multi_frame_draw_and_collapse_stays_aligned() {
        let mut active_height = 0u16;
        let mut cursor_row = 0u16;

        // Frame 1: composer opens with height 6, editing cursor on row 1.
        let h1 = 6u16;
        assert_eq!(rows_to_top(active_height, cursor_row), 0);
        active_height = h1;
        cursor_row = 1;
        assert_eq!(rows_to_top(active_height, cursor_row), 1);

        // Frame 2: same height 6, cursor on row 1.
        let up = rows_to_top(active_height, cursor_row);
        assert_eq!(up, 1, "must move up 1 row to top, not height-1=5");
        cursor_row = 1;

        // Frame 3: height shrinks from 6 to 3, cursor row 2.
        let h3 = 3u16;
        assert_eq!(rows_to_top(active_height, cursor_row), 1);
        active_height = h3;
        cursor_row = 2;
        assert_eq!(rows_to_top(active_height, cursor_row), 2);

        // Collapse from middle cursor row moves up by cursor_row, resetting state.
        let up_collapse = rows_to_top(active_height, cursor_row);
        assert_eq!(up_collapse, 2);
        active_height = 0;
        cursor_row = 0;
        assert_eq!(rows_to_top(active_height, cursor_row), 0);
    }

    #[test]
    fn cursor_hidden_state_rests_on_bottom_row() {
        let height = 6u16;
        let cursor_row = height.saturating_sub(1);
        assert_eq!(rows_to_top(height, cursor_row), 5);
    }
}
