//! The desktop background: a built-in picture, a colour, a gradient, or the
//! user's own image file.

use crate::assets::PICTURES;
use crate::canvas::{Canvas, ImgId};
use crate::config::{Background, Direction, Fit, parse_colour};
use crate::geom::Rect;
use crate::theme::to_rgb;
use image::{Rgba, RgbaImage, imageops, imageops::FilterType};
use std::path::Path;

/// Fills `r` with the background. If a picture cannot be shown, the desktop
/// colour is.
pub fn draw(c: &mut Canvas, bg: &Background, r: Rect) {
    let t = c.theme;
    let colour = match bg {
        Background::Colour { colour } => parse_colour(colour).unwrap_or(t.desktop),
        _ => t.desktop,
    };
    c.fill(r, t.face().bg(colour));
    // The desktop, and the little monitor in Display Properties, each keep only
    // their latest picture.
    let slot = if r == c.bounds() { "bg" } else { "bg:preview" };
    if let Some(id) = image_for(c, slot, bg, r.w, r.h) {
        c.image(id, r.x, r.y);
    }
}

fn image_for(c: &mut Canvas, slot: &str, bg: &Background, w: i32, h: i32) -> Option<ImgId> {
    let (pw, ph) = (w.max(0) as u32 * c.cell.0, h.max(0) as u32 * c.cell.1);
    if pw == 0 || ph == 0 {
        return None;
    }
    let cw = c.cell.0;
    match bg {
        Background::Colour { .. } => None,
        Background::Picture { name } => {
            let (name, data) = PICTURES.iter().find(|(n, _)| n == name).unwrap_or(&PICTURES[0]);
            Some(c.images.cached_slot(slot, &format!("bg:{name}:{pw}x{ph}"), || match image::load_from_memory(data) {
                Ok(i) => arrange(&i.to_rgba8(), pw, ph, Fit::Fill, 1),
                Err(_) => RgbaImage::new(pw, ph),
            }))
        }
        Background::Gradient { from, to, direction } => {
            let (a, b) = (to_rgb(parse_colour(from)?), to_rgb(parse_colour(to)?));
            Some(c.images.cached_slot(slot, &format!("bg:{a:?}{b:?}{direction:?}:{pw}x{ph}"), || gradient(a, b, *direction, pw, ph)))
        }
        Background::File { path, fit } => {
            let time = std::fs::metadata(path).and_then(|m| m.modified()).ok();
            let key = format!("bg:{}:{time:?}:{fit:?}:{pw}x{ph}", path.display());
            // Small pixels on a dense screen: double tiled and centred art.
            let scale = if cw >= 12 { 2 } else { 1 };
            Some(c.images.cached_slot(slot, &key, || match open(path) {
                Ok(i) => arrange(&i, pw, ph, *fit, scale),
                Err(_) => RgbaImage::new(pw, ph),
            }))
        }
    }
}

/// Reads an image file, judging the format by its content.
pub fn open(path: &Path) -> Result<RgbaImage, String> {
    if std::fs::metadata(path).is_ok_and(|m| !m.is_file()) {
        // Reading a pipe or a device could wait for ever.
        return Err("This is not an ordinary file.".into());
    }
    let r = image::ImageReader::open(path).and_then(|r| r.with_guessed_format()).map_err(|e| e.to_string())?;
    Ok(r.decode().map_err(|e| e.to_string())?.to_rgba8())
}

/// Places a picture on a `w` x `h` pixel screen; uncovered parts stay clear.
pub fn arrange(img: &RgbaImage, w: u32, h: u32, fit: Fit, scale: u32) -> RgbaImage {
    let (iw, ih) = (img.width().max(1), img.height().max(1));
    let ratio = |f: fn(f32, f32) -> f32| f(w as f32 / iw as f32, h as f32 / ih as f32);
    match fit {
        Fit::Stretch => imageops::resize(img, w, h, FilterType::Triangle),
        Fit::Fill => {
            let f = ratio(f32::max);
            let sw = ((w as f32 / f).round() as u32).clamp(1, iw);
            let sh = ((h as f32 / f).round() as u32).clamp(1, ih);
            let part = imageops::crop_imm(img, (iw - sw) / 2, (ih - sh) / 2, sw, sh);
            imageops::resize(&*part, w, h, FilterType::Triangle)
        }
        Fit::Fit => {
            let f = ratio(f32::min);
            let (nw, nh) = ((iw as f32 * f).max(1.0) as u32, (ih as f32 * f).max(1.0) as u32);
            centred(&imageops::resize(img, nw, nh, FilterType::Triangle), w, h)
        }
        Fit::Centre => {
            // Only the middle that fits needs enlarging.
            let (sw, sh) = (iw.min(w / scale + 1), ih.min(h / scale + 1));
            let part = imageops::crop_imm(img, (iw - sw) / 2, (ih - sh) / 2, sw, sh);
            centred(&imageops::resize(&*part, sw * scale, sh * scale, FilterType::Nearest), w, h)
        }
        Fit::Tile => RgbaImage::from_fn(w, h, |x, y| *img.get_pixel(x / scale % iw, y / scale % ih)),
    }
}

fn centred(img: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    let mut out = RgbaImage::new(w, h);
    let at = |a: u32, b: u32| (a as i64 - b as i64) / 2;
    imageops::overlay(&mut out, img, at(w, img.width()), at(h, img.height()));
    out
}

/// Blends two colours, with ordered dithering so no bands show.
pub fn gradient(a: (u8, u8, u8), b: (u8, u8, u8), d: Direction, w: u32, h: u32) -> RgbaImage {
    const BAYER: [[f32; 4]; 4] = [[0., 8., 2., 10.], [12., 4., 14., 6.], [3., 11., 1., 9.], [15., 7., 13., 5.]];
    let span = |v: u32, n: u32| v as f32 / n.saturating_sub(1).max(1) as f32;
    RgbaImage::from_fn(w, h, |x, y| {
        let t = match d {
            Direction::Down => span(y, h),
            Direction::Across => span(x, w),
            Direction::Diagonal => (span(x, w) + span(y, h)) / 2.0,
        };
        let noise = BAYER[y as usize % 4][x as usize % 4] / 16.0;
        let mix = |p: u8, q: u8| (p as f32 + (q as f32 - p as f32) * t + noise).floor().clamp(0.0, 255.0) as u8;
        Rgba([mix(a.0, b.0), mix(a.1, b.1), mix(a.2, b.2), 255])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stripes(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, _| if x < w / 2 { Rgba([255, 0, 0, 255]) } else { Rgba([0, 0, 255, 255]) })
    }

    #[test]
    fn every_fit_gives_the_requested_size() {
        for (iw, ih) in [(1, 1), (10, 200), (900, 7), (64, 64)] {
            for fit in [Fit::Fill, Fit::Fit, Fit::Stretch, Fit::Tile, Fit::Centre] {
                for scale in [1, 2] {
                    let out = arrange(&stripes(iw, ih), 120, 80, fit, scale);
                    assert_eq!(out.dimensions(), (120, 80), "{iw}x{ih} {fit:?}");
                }
            }
        }
    }

    #[test]
    fn fits_behave_differently() {
        let img = stripes(20, 10);
        let clear = |i: &RgbaImage| i.pixels().filter(|p| p[3] == 0).count();
        assert_eq!(clear(&arrange(&img, 100, 100, Fit::Fill, 1)), 0);
        assert_eq!(clear(&arrange(&img, 100, 100, Fit::Fit, 1)), 5000);
        assert_eq!(clear(&arrange(&img, 100, 100, Fit::Centre, 1)), 10000 - 200);
        let t = arrange(&img, 100, 100, Fit::Tile, 1);
        assert_eq!((t.get_pixel(25, 0), t.get_pixel(35, 50)), (img.get_pixel(5, 0), img.get_pixel(15, 0)));
    }

    #[test]
    fn gradients_run_between_their_colours() {
        let g = gradient((0, 0, 0), (200, 100, 50), Direction::Across, 64, 8);
        assert_eq!(g.get_pixel(0, 0).0, [0, 0, 0, 255]);
        assert_eq!(g.get_pixel(63, 0).0, [200, 100, 50, 255]);
        assert_eq!(g.get_pixel(30, 0), g.get_pixel(30, 4));
    }

    #[test]
    fn resizing_does_not_pile_up_pictures() {
        let bg = Background::Gradient { from: "#000000".into(), to: "#ffffff".into(), direction: Direction::Down };
        let mut c = Canvas::new(10, 5, (8, 16));
        for w in 10..30 {
            c.begin(w, 5, (8, 16));
            let r = c.bounds();
            draw(&mut c, &bg, r);
            draw(&mut c, &bg, Rect::new(1, 1, 4, 2));
            assert_eq!(c.layers.len(), 2);
        }
        assert_eq!(c.images.freed.len(), 19);
    }

    #[test]
    fn unreadable_files_leave_the_desktop_colour() {
        let mut c = Canvas::new(10, 5, (8, 16));
        draw(&mut c, &Background::File { path: "/does/not/exist.png".into(), fit: Fit::Fill }, Rect::new(0, 0, 10, 5));
        assert_eq!(c.buf.content[0].bg, c.theme.desktop);
        let bad = Background::Gradient { from: "x".into(), to: "#ffffff".into(), direction: Direction::Down };
        draw(&mut c, &bad, Rect::new(0, 0, 10, 5));
    }
}
