//! Screensavers.

use crate::assets;
use crate::canvas::{Canvas, ImgId};
use crate::geom::Rect;
use crate::rng::Rng;
use crate::theme::BLACK;
use image::{RgbaImage, imageops};
use ratatui::style::{Color, Style};
use std::time::Instant;

pub trait Saver {
    /// Draws one frame inside `r`: the whole screen, or a small preview.
    fn draw(&mut self, c: &mut Canvas, r: Rect);
}

pub const NAMES: &[&str] = &["(None)", "Starfield", "Pipes", "Bouncing Logo"];

pub fn create(name: &str) -> Option<Box<dyn Saver>> {
    match name {
        "Starfield" => Some(Box::new(Stars::new())),
        "Pipes" => Some(Box::new(Pipes::new())),
        "Bouncing Logo" => Some(Box::new(Logo::new())),
        _ => None,
    }
}

fn dark() -> Style {
    Style::new().fg(BLACK).bg(BLACK)
}

/// Flying through stars. Each cell shows 2x4 braille dots.
struct Stars {
    stars: Vec<(f32, f32, f32)>,
    rng: Rng,
    last: Instant,
}

impl Stars {
    fn new() -> Stars {
        let mut rng = Rng::from_time();
        let stars = (0..260).map(|_| (rng.unit() - 0.5, rng.unit() - 0.5, rng.unit().max(0.05))).collect();
        Stars { stars, rng, last: Instant::now() }
    }
}

impl Saver for Stars {
    fn draw(&mut self, c: &mut Canvas, r: Rect) {
        c.fill(r, dark());
        let dt = self.last.elapsed().as_secs_f32().min(0.2);
        self.last = Instant::now();
        let (w, h) = (r.w * 2, r.h * 4);
        let mut cells: std::collections::HashMap<(i32, i32), (u32, u8)> = Default::default();
        for s in &mut self.stars {
            s.2 -= dt * 0.28;
            let (x, y) = (w as f32 * (0.5 + s.0 / s.2), h as f32 * (0.5 + s.1 / s.2));
            if s.2 <= 0.02 || x < 0.0 || y < 0.0 || x >= w as f32 || y >= h as f32 {
                *s = (self.rng.unit() - 0.5, self.rng.unit() - 0.5, 1.0);
                continue;
            }
            let light = (60.0 + 195.0 * (1.0 - s.2)) as u8;
            // Near stars are bigger.
            let size = if s.2 < 0.25 { 2 } else { 1 };
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)].into_iter().take(size * size) {
                let (px, py) = (x as i32 + dx, y as i32 + dy);
                const DOTS: [[u32; 2]; 4] = [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]];
                let e = cells.entry((px / 2, py / 4)).or_default();
                e.0 |= DOTS[(py % 4) as usize][(px % 2) as usize];
                e.1 = e.1.max(light);
            }
        }
        for ((x, y), (dots, v)) in cells {
            if let Some(ch) = char::from_u32(0x2800 + dots) {
                c.put(r.x + x, r.y + y, ch, Style::new().fg(Color::Rgb(v, v, v)).bg(BLACK));
            }
        }
    }
}

/// Coloured pipes that grow, turn, and start again when the screen fills up.
struct Pipes {
    cells: std::collections::HashMap<(i32, i32), (char, Color)>,
    heads: Vec<Head>,
    rng: Rng,
    grown: usize,
}

struct Head {
    x: i32,
    y: i32,
    dir: usize,
    colour: Color,
}

/// Right, down, left, up.
const STEP: [(i32, i32); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];

impl Pipes {
    fn new() -> Pipes {
        Pipes { cells: Default::default(), heads: Vec::new(), rng: Rng::from_time(), grown: 0 }
    }

    fn joint(from: usize, to: usize) -> char {
        match (from, to) {
            (0, 0) | (2, 2) => '━',
            (1, 1) | (3, 3) => '┃',
            (0, 1) | (3, 2) => '┓',
            (0, 3) | (1, 2) => '┛',
            (2, 1) | (3, 0) => '┏',
            _ => '┗',
        }
    }
}

impl Saver for Pipes {
    fn draw(&mut self, c: &mut Canvas, r: Rect) {
        const COLOURS: [Color; 7] = [
            Color::Rgb(230, 60, 60),
            Color::Rgb(70, 200, 80),
            Color::Rgb(80, 120, 255),
            Color::Rgb(240, 200, 60),
            Color::Rgb(200, 90, 220),
            Color::Rgb(70, 210, 220),
            Color::Rgb(220, 220, 220),
        ];
        c.fill(r, dark());
        if self.grown > (r.w * r.h * 3 / 5) as usize {
            self.cells.clear();
            self.heads.clear();
            self.grown = 0;
        }
        while self.heads.len() < 4 {
            let colour = COLOURS[self.rng.below(COLOURS.len())];
            let (x, y) = (self.rng.below(r.w as usize) as i32, self.rng.below(r.h as usize) as i32);
            self.heads.push(Head { x, y, dir: self.rng.below(4), colour });
        }
        for i in 0..self.heads.len() {
            let h = &mut self.heads[i];
            let mut dir = h.dir;
            if self.rng.below(7) == 0 {
                dir = (dir + if self.rng.below(2) == 0 { 1 } else { 3 }) % 4;
            }
            self.cells.insert((h.x, h.y), (Self::joint(h.dir, dir), h.colour));
            self.grown += 1;
            h.dir = dir;
            h.x += STEP[dir].0;
            h.y += STEP[dir].1;
            if !(0..r.w).contains(&h.x) || !(0..r.h).contains(&h.y) {
                (h.x, h.y) = (h.x.rem_euclid(r.w), h.y.rem_euclid(r.h));
                h.colour = COLOURS[self.rng.below(COLOURS.len())];
            }
        }
        for ((x, y), (ch, col)) in &self.cells {
            c.put(r.x + x, r.y + y, *ch, Style::new().fg(*col).bg(BLACK));
        }
    }
}

/// The logo drifts about and bounces off the edges, pixel by pixel.
struct Logo {
    pos: (f32, f32),
    dir: (f32, f32),
    last: Instant,
    shown: Option<ImgId>,
}

impl Logo {
    fn new() -> Logo {
        let mut rng = Rng::from_time();
        Logo { pos: (rng.unit() * 300.0, rng.unit() * 200.0), dir: (1.0, 0.8), last: Instant::now(), shown: None }
    }
}

impl Saver for Logo {
    fn draw(&mut self, c: &mut Canvas, r: Rect) {
        c.fill(r, dark());
        let (cw, ch) = (c.cell.0 as f32, c.cell.1 as f32);
        let art = assets::art("logo");
        let scale = ((r.h as f32 * ch / 5.0) / art.height() as f32).max(1.0) as u32;
        let (lw, lh) = (art.width() * scale, art.height() * scale);
        let (maxx, maxy) = ((r.w as f32 * cw - lw as f32).max(1.0), (r.h as f32 * ch - lh as f32).max(1.0));
        let dt = self.last.elapsed().as_secs_f32().min(0.2);
        self.last = Instant::now();
        let speed = r.w as f32 * cw / 9.0;
        self.pos.0 += self.dir.0 * speed * dt;
        self.pos.1 += self.dir.1 * speed * dt;
        for (p, d, max) in [(&mut self.pos.0, &mut self.dir.0, maxx), (&mut self.pos.1, &mut self.dir.1, maxy)] {
            if *p < 0.0 || *p > max {
                *p = p.clamp(0.0, max);
                *d = if *p == 0.0 { d.abs() } else { -d.abs() };
            }
        }
        // Images sit on whole cells, so shift the logo inside a padded one.
        let (x, y) = (self.pos.0 as u32, self.pos.1 as u32);
        let (icw, ich) = c.cell;
        let (ox, oy) = (x % icw, y % ich);
        let (w, h) = ((ox + lw).div_ceil(icw) * icw, (oy + lh).div_ceil(ich) * ich);
        let mut img = RgbaImage::new(w, h);
        let big = imageops::resize(art, lw, lh, imageops::Nearest);
        imageops::overlay(&mut img, &big, ox as i64, oy as i64);
        // Black outlines vanish on black, so give them a grey edge.
        for p in img.pixels_mut().filter(|p| p[3] > 0 && p[0] < 40 && p[1] < 40 && p[2] < 40) {
            p.0 = [96, 96, 96, 255];
        }
        let id = c.images.add(img);
        if let Some(old) = self.shown.replace(id) {
            c.images.free(old);
        }
        c.image(id, r.x + (x / icw) as i32, r.y + (y / ich) as i32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn savers_draw_and_do_not_leak_images() {
        for name in &NAMES[1..] {
            let mut s = create(name).expect(name);
            let mut c = Canvas::new(60, 20, (8, 16));
            for _ in 0..400 {
                c.begin(60, 20, (8, 16));
                s.draw(&mut c, Rect::new(0, 0, 60, 20));
            }
            let ink = c.buf.content.iter().any(|x| x.symbol() != " ") || !c.layers.is_empty();
            assert!(ink, "{name} draws nothing");
        }
        assert!(create("(None)").is_none());
    }
}
