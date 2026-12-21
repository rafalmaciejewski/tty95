//! Owns the real terminal: set-up, restore, and drawing frames to it.

pub mod caps;
pub mod gfx;
pub mod input;
pub mod reader;

use crate::canvas::Canvas;
use crate::theme::to_rgb;
use caps::Caps;
use gfx::{Gfx, Protocol};
use ratatui::{buffer::Buffer, buffer::Cell, style::Color, style::Modifier};
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};

static ACTIVE: AtomicBool = AtomicBool::new(false);

/// Undoes everything `Terminal::start` did. Safe to call more than once, and
/// from a panic hook.
pub fn restore() {
    if ACTIVE.swap(false, Ordering::SeqCst) {
        let mut out = io::stdout();
        let _ = out.write_all(
            b"\x1b[?2026l\x1b_Ga=d,d=A,q=2\x1b\\\x1b[<u\x1b[?1016l\x1b[?1006l\x1b[?1003l\x1b[?1004l\x1b[?2004l\x1b[0m\x1b[?25h\x1b[?1049l",
        );
        let _ = out.flush();
        let _ = crossterm::terminal::disable_raw_mode();
    }
}

pub struct Terminal {
    pub caps: Caps,
    gfx: Gfx,
    prev: Buffer,
}

impl Terminal {
    /// Enters raw mode and the alternate screen, and asks for the capabilities.
    pub fn start(reader: &mut reader::Reader, forced: Option<Protocol>) -> io::Result<Terminal> {
        crossterm::terminal::enable_raw_mode()?;
        ACTIVE.store(true, Ordering::SeqCst);
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore();
            hook(info);
        }));
        let mut out = io::stdout();
        out.write_all(b"\x1b[?1049h\x1b[?25l\x1b[2J")?;
        out.flush()?;
        let caps = caps::detect(reader, forced);
        out.write_all(b"\x1b[?1003h\x1b[?1006h\x1b[?1004h\x1b[?2004h")?;
        if caps.pixel_mouse && caps.cell.is_some() {
            out.write_all(b"\x1b[?1016h")?;
        }
        if caps.kitty_keyboard {
            // Tell keys apart (1), and say what Shift makes of them (4).
            out.write_all(b"\x1b[>5u")?;
        }
        out.flush()?;
        let gfx = Gfx::new(caps.graphics, caps.is_wezterm());
        Ok(Terminal { caps, gfx, prev: Buffer::empty(ratatui::layout::Rect::ZERO) })
    }

    /// Columns, rows and cell size in pixels, read again on every call so that
    /// window and font size changes are noticed.
    pub fn size(&self) -> (i32, i32, (u32, u32)) {
        let fallback = self.caps.cell.unwrap_or((8, 16));
        match crossterm::terminal::window_size() {
            Ok(s) if s.columns > 0 && s.rows > 0 => {
                let px = (s.width as u32 / s.columns as u32, s.height as u32 / s.rows as u32);
                let cell = if px.0 > 0 && px.1 > 0 && self.caps.cell.is_some() { px } else { fallback };
                (s.columns as i32, s.rows as i32, cell)
            }
            _ => (80, 24, fallback),
        }
    }

    /// Sends the difference between the last frame and this one.
    pub fn draw(&mut self, c: &mut Canvas) -> io::Result<()> {
        let mut out = Vec::with_capacity(16 * 1024);
        if self.prev.area != c.buf.area {
            out.extend_from_slice(b"\x1b[0m\x1b[2J");
            self.gfx.reset(&mut out);
            self.prev = Buffer::empty(c.buf.area);
            self.invalidate();
        }
        for i in self.gfx.before_text(c) {
            mark_stale(&mut self.prev.content[i]);
        }
        let written = write_cells(&self.prev, &c.buf, self.caps.truecolor, &mut out);
        self.gfx.after_text(c, &written, &mut out);
        match c.cursor {
            Some((x, y)) if c.bounds().contains(x, y) => {
                write!(out, "\x1b[{};{}H\x1b[?25h", y + 1, x + 1)?;
            }
            _ if !out.is_empty() => out.extend_from_slice(b"\x1b[?25l"),
            _ => out.extend_from_slice(b"\x1b[?25l"),
        }
        self.prev = c.buf.clone();

        let mut stdout = io::stdout().lock();
        if self.caps.sync {
            stdout.write_all(b"\x1b[?2026h")?;
        }
        stdout.write_all(&out)?;
        if self.caps.sync {
            stdout.write_all(b"\x1b[?2026l")?;
        }
        stdout.flush()
    }

    fn invalidate(&mut self) {
        self.prev.content.iter_mut().for_each(mark_stale);
    }
}

/// Makes a remembered cell differ from anything we draw, so it is sent again.
fn mark_stale(cell: &mut Cell) {
    cell.modifier = Modifier::all();
}

/// Writes changed cells and returns their indices.
fn write_cells(prev: &Buffer, next: &Buffer, truecolor: bool, out: &mut Vec<u8>) -> Vec<usize> {
    let mut written = Vec::new();
    let mut pen: Option<(Color, Color, Modifier)> = None;
    let mut at = None;
    let width = next.area.width as usize;
    for (x, y, cell) in prev.diff(next) {
        if at != Some((x, y)) {
            let _ = write!(out, "\x1b[{};{}H", y + 1, x + 1);
        }
        let want = (cell.fg, cell.bg, cell.modifier);
        if pen != Some(want) {
            set_pen(want, truecolor, out);
            pen = Some(want);
        }
        out.extend_from_slice(cell.symbol().as_bytes());
        let i = y as usize * width + x as usize;
        written.push(i);
        let w = cell_width(cell);
        if w == 2 {
            written.push(i + 1);
        }
        at = Some((x + w, y));
    }
    if pen.is_some() {
        out.extend_from_slice(b"\x1b[0m");
    }
    written
}

fn cell_width(c: &Cell) -> u16 {
    crate::canvas::text_width(c.symbol()).max(1) as u16
}

fn set_pen((fg, bg, m): (Color, Color, Modifier), truecolor: bool, out: &mut Vec<u8>) {
    out.extend_from_slice(b"\x1b[0");
    for (flag, code) in [
        (Modifier::BOLD, ";1"),
        (Modifier::DIM, ";2"),
        (Modifier::ITALIC, ";3"),
        (Modifier::UNDERLINED, ";4"),
        (Modifier::CROSSED_OUT, ";9"),
    ] {
        if m.contains(flag) {
            out.extend_from_slice(code.as_bytes());
        }
    }
    for (base, color) in [(38, fg), (48, bg)] {
        let (r, g, b) = to_rgb(color);
        let _ = if truecolor {
            write!(out, ";{base};2;{r};{g};{b}")
        } else {
            write!(out, ";{base};5;{}", nearest_256(r, g, b))
        };
    }
    out.push(b'm');
}

/// Closest colour in the 256-colour cube or its grey ramp.
fn nearest_256(r: u8, g: u8, b: u8) -> u8 {
    const STEPS: [i32; 6] = [0, 95, 135, 175, 215, 255];
    let dist = |c: [i32; 3]| {
        (c[0] - r as i32).pow(2) + (c[1] - g as i32).pow(2) + (c[2] - b as i32).pow(2)
    };
    let near = |v: u8| (0..6).min_by_key(|i| (STEPS[*i] - v as i32).abs()).unwrap_or(0);
    let (ri, gi, bi) = (near(r), near(g), near(b));
    let cube = [STEPS[ri], STEPS[gi], STEPS[bi]];
    let avg = (r as i32 + g as i32 + b as i32) / 3;
    let gray = ((avg - 3) / 10).clamp(0, 23);
    let gv = 8 + gray * 10;
    if dist([gv, gv, gv]) < dist(cube) {
        (232 + gray) as u8
    } else {
        (16 + 36 * ri + 6 * gi + bi) as u8
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::Style;

    #[test]
    fn only_changed_cells_are_written() {
        let mut a = Canvas::new(10, 2, (8, 16));
        let mut b = Canvas::new(10, 2, (8, 16));
        a.text(0, 0, "hello", Style::new());
        b.text(0, 0, "hexlo", Style::new());
        let mut out = Vec::new();
        assert_eq!(write_cells(&a.buf, &b.buf, true, &mut out), vec![2]);
        assert!(String::from_utf8_lossy(&out).contains("\x1b[1;3H"));
    }

    #[test]
    fn stale_cells_are_sent_again() {
        let c = Canvas::new(5, 2, (8, 16));
        let mut prev = c.buf.clone();
        prev.content.iter_mut().for_each(mark_stale);
        assert_eq!(write_cells(&prev, &c.buf, true, &mut Vec::new()).len(), 10);
    }

    #[test]
    fn colours_fall_back_to_256() {
        assert_eq!(nearest_256(0, 0, 0), 16);
        assert_eq!(nearest_256(255, 255, 255), 231);
        assert_eq!(nearest_256(192, 192, 192), 250);
        assert_eq!(nearest_256(0, 0, 135), 18);
    }
}
