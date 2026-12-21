//! The startup screen: our logo in the clouds, with a moving bar below. While
//! it shows, the pictures of the desktop are made, so that everything appears
//! at once afterwards. Any key or click skips it.

use crate::assets;
use crate::background;
use crate::canvas::Canvas;
use crate::config::Fit;
use crate::geom::Rect;
use image::{Rgba, RgbaImage, imageops, imageops::FilterType};
use ratatui::style::{Color, Style};
use std::time::Duration;

pub const LENGTH: Duration = Duration::from_millis(2200);

/// Image slot of the screen, which is freed when it is over.
pub const SLOT: &str = "splash";

/// The letters of "tty95", drawn by hand.
const LETTERS: [[&str; 9]; 5] = [T, T, Y, NINE, FIVE];
const T: [&str; 9] = ["..##.", "..##.", "#####", "..##.", "..##.", "..##.", "...##", ".....", "....."];
const Y: [&str; 9] = [".....", ".....", "##..##", "##..##", "##..##", ".#####", "....##", "....##", "#####."];
const NINE: [&str; 9] = [".####.", "##..##", "##..##", ".#####", "....##", "....##", ".####.", "......", "......"];
const FIVE: [&str; 9] = ["######", "##....", "#####.", "....##", "....##", "##..##", ".####.", "......", "......"];

pub fn draw(c: &mut Canvas, time: Duration) {
    let r = c.bounds();
    let (pw, ph) = (r.w as u32 * c.cell.0, r.h as u32 * c.cell.1);
    let id = if c.coarse {
        // One dot for each half of a character.
        let dots = (r.w as u32, r.h as u32 * 2);
        let make = || imageops::resize(&picture(dots.0, dots.1, false), pw, ph, FilterType::Nearest);
        c.images.cached_slot(SLOT, &format!("{SLOT}:{pw}x{ph}:coarse"), make)
    } else {
        // Big dots, as on a screen of 1995.
        let dot = (c.cell.1 / 8).max(2);
        let make = || {
            let img = picture(pw.div_ceil(dot), ph.div_ceil(dot), true);
            let big = imageops::resize(&img, img.width() * dot, img.height() * dot, FilterType::Nearest);
            imageops::crop_imm(&big, 0, 0, pw, ph).to_image()
        };
        c.images.cached_slot(SLOT, &format!("{SLOT}:{pw}x{ph}:{dot}"), make)
    };
    c.image(id, 0, 0);
    bar(c, Rect::new(0, r.h - 1, r.w, 1), time);
}

fn picture(w: u32, h: u32, few_shades: bool) -> RgbaImage {
    let mut img = background::arrange(assets::splash(), w, h, Fit::Fill, 1);
    // Shades mixed from dots: that is how it looked with 256 colours.
    const ORDER: [[i32; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
    for (x, y, p) in img.enumerate_pixels_mut().filter(|_| few_shades) {
        let add = ORDER[y as usize % 4][x as usize % 4] - 8;
        for v in &mut p.0[..3] {
            *v = (((*v as i32 + add) as f32 / 17.0).round() * 17.0).clamp(0.0, 255.0) as u8;
        }
    }
    let (logo, word) = (assets::art("logo"), word());
    let gap = 6;
    // As large as fits into the calm middle of the picture.
    let height = |k: u32| (logo.height() + gap + word.height()) * k;
    let k = (1..=4).rev().find(|k| logo.width().max(word.width()) * k <= w * 6 / 10 && height(*k) <= h * 6 / 10).unwrap_or(1);
    let mut y = (h as i64 - height(k) as i64) / 2;
    for part in [logo, &word] {
        let big = imageops::resize(part, part.width() * k, part.height() * k, FilterType::Nearest);
        imageops::overlay(&mut img, &big, (w as i64 - big.width() as i64) / 2, y);
        y += (big.height() + gap * k) as i64;
    }
    img
}

/// "tty95" in white with a dark edge.
fn word() -> RgbaImage {
    let width = |l: &[&str; 9]| l.iter().map(|r| r.len()).max().unwrap_or(0) as u32;
    let total: u32 = LETTERS.iter().map(|l| width(l) + 1).sum::<u32>() + 1;
    let mut img = RgbaImage::new(total, 11);
    let mut x0 = 1;
    let mut dots = Vec::new();
    for l in &LETTERS {
        for (y, row) in l.iter().enumerate() {
            dots.extend(row.bytes().enumerate().filter(|(_, b)| *b == b'#').map(|(x, _)| (x0 + x as u32, y as u32 + 1)));
        }
        x0 += width(l) + 1;
    }
    for (x, y) in &dots {
        for (dx, dy) in (0..3).flat_map(|dx| (0..3).map(move |dy| (dx, dy))) {
            img.put_pixel(x + dx - 1, y + dy - 1, Rgba([0, 0, 64, 255]));
        }
    }
    for (x, y) in dots {
        img.put_pixel(x, y, Rgba([255, 255, 255, 255]));
    }
    img
}

/// A wave of light that runs from left to right, two steps per character.
fn bar(c: &mut Canvas, r: Rect, time: Duration) {
    let shade = |half: i32| {
        let wave = (half as f32 / (r.w.max(1) * 2) as f32 * 2.0 - time.as_secs_f32() * 0.9).rem_euclid(1.0);
        let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * wave * wave) as u8;
        Color::Rgb(mix(0, 150), mix(16, 225), mix(110, 255))
    };
    for x in 0..r.w {
        c.put(r.x + x, r.y, '▌', Style::new().fg(shade(x * 2)).bg(shade(x * 2 + 1)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_every_screen() {
        for (w, h, cell, coarse) in [(140, 42, (17, 38), false), (80, 24, (8, 16), true), (20, 6, (8, 16), false), (1, 1, (8, 16), false)] {
            let mut c = Canvas::new(w, h, cell);
            c.coarse = coarse;
            draw(&mut c, Duration::from_millis(500));
            let img = c.images.get(c.layers[0].img).unwrap();
            assert_eq!(img.dimensions(), (w as u32 * cell.0, h as u32 * cell.1));
            assert!(img.pixels().all(|p| p[3] == 255));
        }
    }
}
