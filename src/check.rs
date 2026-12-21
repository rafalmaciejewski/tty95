//! `tty95 --check`: shows on one screen whether this terminal can do what the
//! desktop needs. Images must layer, move and disappear; pixel mouse and
//! shortcut keys must arrive.

use crate::assets::{self, Look};
use crate::canvas::Canvas;
use crate::geom::Rect;
use crate::term::{Terminal, input::Input, input::KeyCode, reader::Reader};
use std::collections::VecDeque;
use std::io;
use std::time::{Duration, Instant};

pub fn run(reader: &mut Reader, term: &mut Terminal, limit: Option<Duration>) -> io::Result<()> {
    let start = Instant::now();
    let (w, h, cell) = term.size();
    let mut c = Canvas::new(w, h, cell);
    c.coarse = term.caps.graphics == crate::term::gfx::Protocol::Blocks;
    let mut log: VecDeque<String> = VecDeque::new();
    let mut frames = 0u32;
    loop {
        let (w, h, cell) = term.size();
        c.begin(w, h, cell);
        let t = start.elapsed().as_millis() as i32;
        let th = c.theme;
        c.fill(c.bounds(), th.face().bg(th.desktop));
        crate::background::draw(&mut c, &Default::default(), Rect::new(0, 0, w, h));
        let (iw, ih, _) = assets::big_icon(&c);
        for (i, name) in ["computer", "bin-full", "folder", "mine"].iter().enumerate() {
            assets::draw_big(&mut c, name, 2, 1 + i as i32 * (ih + 2), Look::Normal);
            c.text(2, 1 + i as i32 * (ih + 2) + ih, name, th.selected());
        }
        // This icon must blink on and off without leaving anything behind.
        if t / 500 % 2 == 0 {
            assets::draw_big(&mut c, "error", w - iw - 2, 1, Look::Normal);
        }
        // This panel slides over the icons, which must be cut exactly at its edge.
        let x = (t / 60) % (w / 2).max(1);
        let panel = Rect::new(x, 2, 14, 2 * (ih + 2));
        c.fill(panel, th.face());
        c.text(x, 2, " moving panel ", th.selected());
        assets::draw_big(&mut c, "paint", x + 4, 4, Look::Normal);

        let info = Rect::new(w / 2, h - 13, w / 2 - 2, 12);
        c.fill(info, th.field());
        c.clipped(info, |c| {
            let caps = &term.caps;
            let lines = [
                format!("terminal  {}", caps.name),
                format!("graphics  {:?}   cell {}x{}px", caps.graphics, cell.0, cell.1),
                format!("pixel mouse {}  sync {}  kitty keys {}", caps.pixel_mouse, caps.sync, caps.kitty_keyboard),
                format!("frame {frames}   press q to quit"),
            ];
            for (i, l) in lines.iter().chain(log.iter()).enumerate() {
                c.text(info.x + 1, info.y + i as i32, l, th.field());
            }
        });
        term.draw(&mut c)?;
        frames += 1;

        for ev in reader.read(Some(Duration::from_millis(33))) {
            if let Input::Key(k) = ev
                && k.code == KeyCode::Char('q')
            {
                return Ok(());
            }
            log.push_back(format!("{ev:?}").replace("false", "-"));
            while log.len() > 7 {
                log.pop_front();
            }
        }
        if reader.closed || limit.is_some_and(|l| start.elapsed() > l) {
            return Ok(());
        }
    }
}
