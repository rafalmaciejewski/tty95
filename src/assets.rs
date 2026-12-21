//! Embedded artwork, scaled to fit whole terminal cells.

use crate::canvas::Canvas;
use crate::theme::to_rgb;
use image::{Rgba, RgbaImage, imageops, imageops::FilterType};
use std::collections::HashMap;
use std::sync::OnceLock;

macro_rules! art {
    ($($name:literal => $path:literal),* $(,)?) => {
        const ART: &[(&str, &[u8])] = &[$(($name, include_bytes!(concat!("../assets/", $path)))),*];
    };
}

art! {
    "computer" => "icons/computer.png",
    "folder" => "icons/folder.png",
    "folder-open" => "icons/folder-open.png",
    "drive" => "icons/drive.png",
    "file" => "icons/file.png",
    "text" => "icons/text.png",
    "picture" => "icons/picture.png",
    "program" => "icons/program.png",
    "notepad" => "icons/notepad.png",
    "paint" => "icons/paint.png",
    "terminal" => "icons/terminal.png",
    "mine" => "icons/mine.png",
    "cards" => "icons/cards.png",
    "defrag" => "icons/defrag.png",
    "bin-empty" => "icons/bin-empty.png",
    "bin-full" => "icons/bin-full.png",
    "run" => "icons/run.png",
    "monitor" => "icons/monitor.png",
    "display" => "icons/display.png",
    "shutdown" => "icons/shutdown.png",
    "warning" => "icons/warning.png",
    "error" => "icons/error.png",
    "info" => "icons/info.png",
    "question" => "icons/question.png",
    "web" => "icons/web.png",
    "logo" => "icons/logo.png",
    "card-back" => "cards/back.png",
    "card-jack" => "cards/jack.png",
    "card-queen" => "cards/queen.png",
    "card-king" => "cards/king.png",
}

/// Built-in desktop pictures. The first one is the default.
pub const PICTURES: &[(&str, &[u8])] = &[
    ("Field", include_bytes!("../assets/wall-field.jpg")),
    ("Harbour", include_bytes!("../assets/wall-harbour.jpg")),
];

/// The sky behind the startup screen.
pub fn splash() -> &'static RgbaImage {
    static SKY: OnceLock<RgbaImage> = OnceLock::new();
    SKY.get_or_init(|| image::load_from_memory(include_bytes!("../assets/splash.jpg")).map_or_else(|_| RgbaImage::new(1, 1), |i| i.to_rgba8()))
}

/// The original pixel art, or a blank picture for an unknown name.
pub fn art(name: &str) -> &'static RgbaImage {
    static ALL: OnceLock<HashMap<&'static str, RgbaImage>> = OnceLock::new();
    static BLANK: OnceLock<RgbaImage> = OnceLock::new();
    ALL.get_or_init(|| {
        ART.iter()
            .filter_map(|(n, data)| Some((*n, image::load_from_memory(data).ok()?.to_rgba8())))
            .collect()
    })
    .get(name)
    .unwrap_or_else(|| BLANK.get_or_init(|| RgbaImage::new(32, 32)))
}

/// The built-in name equal to `name`, if there is one.
pub fn find(name: &str) -> Option<&'static str> {
    ART.iter().map(|(n, _)| *n).find(|n| *n == name)
}

/// Columns and rows a desktop-size icon takes, and its pixel scale.
pub fn big_icon(c: &Canvas) -> (i32, i32, u32) {
    big_icon_for(c.cell, c.coarse)
}

pub fn big_icon_for((cw, ch): (u32, u32), coarse: bool) -> (i32, i32, u32) {
    let mut scale = ((ch * 2) as f32 / 32.0).round().max(1.0) as u32;
    if coarse {
        scale *= 2;
    }
    let px = 32 * scale;
    (px.div_ceil(cw) as i32, px.div_ceil(ch) as i32, scale)
}

fn pad(img: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    let mut out = RgbaImage::new(w, h);
    let (x, y) = ((w as i64 - img.width() as i64) / 2, (h as i64 - img.height() as i64) / 2);
    imageops::overlay(&mut out, img, x, y);
    out
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Look {
    Normal,
    /// Tinted with the selection colour.
    Selected,
    /// Half transparent: hidden files and files waiting to be moved.
    Faded,
}

fn apply_look(img: &mut RgbaImage, look: Look, tint: (u8, u8, u8), scale: u32) {
    for (x, y, p) in img.enumerate_pixels_mut() {
        if p[3] == 0 {
            continue;
        }
        let odd = (x / scale + y / scale) % 2 == 0;
        match look {
            Look::Selected if odd => *p = Rgba([tint.0, tint.1, tint.2, p[3]]),
            Look::Faded => p[3] /= 2,
            _ => {}
        }
    }
}

pub fn draw_big(c: &mut Canvas, name: &str, x: i32, y: i32, look: Look) {
    let (w, h, scale) = big_icon(c);
    let (cw, ch) = c.cell;
    let tint = to_rgb(c.theme.select);
    let key = format!("big:{name}:{look:?}:{tint:?}");
    let id = c.images.cached(&key, || {
        let a = art(name);
        let mut img = imageops::resize(a, a.width() * scale, a.height() * scale, FilterType::Nearest);
        apply_look(&mut img, look, tint, scale);
        pad(&img, w as u32 * cw, h as u32 * ch)
    });
    c.image(id, x, y);
}

/// Small icons take two columns and one row.
pub fn draw_small(c: &mut Canvas, name: &str, x: i32, y: i32, look: Look) {
    let (cw, ch) = c.cell;
    let tint = to_rgb(c.theme.select);
    let id = c.images.cached(&format!("small:{name}:{look:?}:{tint:?}"), || {
        let a = art(name);
        let img = fit(a, cw * 2, ch);
        let mut img = img;
        apply_look(&mut img, look, tint, 1);
        pad(&img, cw * 2, ch)
    });
    c.image(id, x, y);
}

/// Scales art to fit a box: whole multiples stay sharp, anything else is
/// filtered.
fn fit(a: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    let f = (w as f32 / a.width() as f32).min(h as f32 / a.height() as f32);
    if f >= 1.0 {
        let s = f as u32;
        return imageops::resize(a, a.width() * s, a.height() * s, FilterType::Nearest);
    }
    let (nw, nh) = ((a.width() as f32 * f) as u32, (a.height() as f32 * f) as u32);
    imageops::resize(a, nw.max(1), nh.max(1), FilterType::Triangle)
}

/// Draws art scaled to fill a box of cells, keeping its proportions.
pub fn draw_fit(c: &mut Canvas, name: &str, x: i32, y: i32, w: i32, h: i32) {
    if w <= 0 || h <= 0 {
        return;
    }
    let (pw, ph) = (w as u32 * c.cell.0, h as u32 * c.cell.1);
    let id = c.images.cached(&format!("fit:{name}:{w}x{h}"), || pad(&fit(art(name), pw, ph), pw, ph));
    c.image(id, x, y);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_decodes() {
        for (name, _) in ART {
            let a = art(name);
            assert!(a.pixels().any(|p| p[3] > 0), "{name} is blank");
        }
        assert!(splash().width() > 1);
        for (name, data) in PICTURES {
            assert!(image::load_from_memory(data).is_ok(), "{name}");
        }
    }

    #[test]
    fn big_icons_suit_the_cell_size() {
        for (cell, want) in [((17, 37), (4, 2, 2)), ((14, 25), (5, 3, 2)), ((14, 32), (5, 2, 2)), ((8, 16), (4, 2, 1))] {
            assert_eq!(big_icon(&Canvas::new(80, 24, cell)), want);
        }
    }
}
