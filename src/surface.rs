//! Pixel drawing for the games: a picture that is sent to the terminal again
//! only after it changes, plus shapes and a tiny font.

use crate::canvas::{Canvas, ImgId};
use image::{Rgba, RgbaImage};

pub type Rgb = [u8; 3];

/// A picture shown at a fixed place in a window.
#[derive(Default)]
pub struct Surface {
    id: Option<ImgId>,
    /// What the picture was made from.
    key: u64,
}

impl Surface {
    /// Shows the picture, calling `make` only if `key` changed.
    pub fn show(&mut self, c: &mut Canvas, x: i32, y: i32, key: u64, make: impl FnOnce() -> RgbaImage) {
        self.refresh(c, key, make);
        if let Some(id) = self.id {
            c.opaque_image(id, x, y);
        }
    }

    /// Like `show`, for pictures with see-through parts.
    pub fn show_over(&mut self, c: &mut Canvas, x: i32, y: i32, key: u64, make: impl FnOnce() -> RgbaImage) {
        self.refresh(c, key, make);
        if let Some(id) = self.id {
            c.image(id, x, y);
        }
    }

    fn refresh(&mut self, c: &mut Canvas, key: u64, make: impl FnOnce() -> RgbaImage) {
        if self.id.is_none_or(|id| c.images.get(id).is_none()) || self.key != key {
            let id = c.images.add(make());
            if let Some(old) = self.id.replace(id) {
                c.images.free(old);
            }
            self.key = key;
        }
    }
}

pub fn hash(v: &impl std::hash::Hash) -> u64 {
    use std::hash::{DefaultHasher, Hasher};
    let mut h = DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}

pub fn fill(img: &mut RgbaImage, x: i32, y: i32, w: i32, h: i32, c: Rgb) {
    let (iw, ih) = (img.width() as i32, img.height() as i32);
    for py in y.max(0)..(y + h).min(ih) {
        for px in x.max(0)..(x + w).min(iw) {
            img.put_pixel(px as u32, py as u32, Rgba([c[0], c[1], c[2], 255]));
        }
    }
}

/// Raised box with edges `t` pixels thick.
pub fn bevel(img: &mut RgbaImage, x: i32, y: i32, w: i32, h: i32, t: i32, face: Rgb) {
    let mix = |to: i32| face.map(|v| (v as i32 + (to - v as i32) * 55 / 100) as u8);
    fill(img, x, y, w, h, face);
    for i in 0..t {
        fill(img, x, y + i, w - i, 1, mix(255));
        fill(img, x + i, y, 1, h - i, mix(255));
        fill(img, x + i, y + h - 1 - i, w - i, 1, mix(0));
        fill(img, x + w - 1 - i, y + i, 1, h - i, mix(0));
    }
}

pub fn disc(img: &mut RgbaImage, cx: i32, cy: i32, r: i32, c: Rgb) {
    for dy in -r..=r {
        let half = (((r * r - dy * dy) as f32).sqrt()) as i32;
        fill(img, cx - half, cy + dy, 2 * half + 1, 1, c);
    }
}

/// Draws rows of a bitmap ('#' is ink), each dot `s` pixels wide.
pub fn bitmap(img: &mut RgbaImage, rows: &[&str], x: i32, y: i32, s: i32, c: Rgb) {
    for (j, row) in rows.iter().enumerate() {
        for (i, ch) in row.chars().enumerate() {
            if ch == '#' {
                fill(img, x + i as i32 * s, y + j as i32 * s, s, s, c);
            }
        }
    }
}

/// Upside-down copy of a bitmap.
pub fn flipped<'a>(rows: &[&'a str]) -> Vec<&'a str> {
    rows.iter().rev().copied().collect()
}

pub const GLYPH_H: i32 = 7;

/// 7-row capital letters and digits, 5 dots wide unless noted.
pub fn glyph(c: char) -> [&'static str; 7] {
    match c {
        '0' => [".###.", "#...#", "#..##", "#.#.#", "##..#", "#...#", ".###."],
        '1' => ["..#..", ".##..", "..#..", "..#..", "..#..", "..#..", ".###."],
        '2' => [".###.", "#...#", "....#", "..##.", ".#...", "#....", "#####"],
        '3' => [".###.", "#...#", "....#", "..##.", "....#", "#...#", ".###."],
        '4' => ["...#.", "..##.", ".#.#.", "#..#.", "#####", "...#.", "...#."],
        '5' => ["#####", "#....", "####.", "....#", "....#", "#...#", ".###."],
        '6' => [".###.", "#....", "#....", "####.", "#...#", "#...#", ".###."],
        '7' => ["#####", "....#", "...#.", "..#..", "..#..", ".#...", ".#..."],
        '8' => [".###.", "#...#", "#...#", ".###.", "#...#", "#...#", ".###."],
        '9' => [".###.", "#...#", "#...#", ".####", "....#", "....#", ".###."],
        'A' => ["..#..", ".#.#.", "#...#", "#...#", "#####", "#...#", "#...#"],
        'J' => ["..###", "...#.", "...#.", "...#.", "...#.", "#..#.", ".##.."],
        'Q' => [".###.", "#...#", "#...#", "#...#", "#.#.#", "#..#.", ".##.#"],
        'K' => ["#...#", "#..#.", "#.#..", "##...", "#.#..", "#..#.", "#...#"],
        'B' => ["####.", "#...#", "#...#", "####.", "#...#", "#...#", "####."],
        'C' => [".###.", "#...#", "#....", "#....", "#....", "#...#", ".###."],
        'D' => ["####.", "#...#", "#...#", "#...#", "#...#", "#...#", "####."],
        'E' => ["#####", "#....", "#....", "####.", "#....", "#....", "#####"],
        'F' => ["#####", "#....", "#....", "####.", "#....", "#....", "#...."],
        // A narrow ten.
        'T' => ["#..##.", "#.#..#", "#.#..#", "#.#..#", "#.#..#", "#.#..#", "#..##."],
        _ => ["#####"; 7],
    }
}
