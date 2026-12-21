//! Cuts the raw artwork in `assets/source` into the files the program embeds.
//! Run with `cargo run --example build_assets` after changing the artwork.

use image::{Rgba, RgbaImage, codecs::jpeg::JpegEncoder, imageops};
use std::{collections::HashMap, fs::File};

const SHEET_1: [&str; 12] = [
    "computer", "folder", "folder-open", "drive", "file", "text", "picture", "program", "notepad",
    "paint", "terminal", "mine",
];
const SHEET_2: [&str; 12] = [
    "cards", "defrag", "bin-empty", "bin-full", "run", "monitor", "display", "shutdown", "warning",
    "error", "info", "question",
];

/// The sheets are pixel art enlarged on this grid.
const GRID: (u32, u32) = (120, 90);

/// Colours the art is snapped to: the 16 classic ones plus the few browns and
/// skin tones the artwork uses.
const PALETTE: [[u8; 3]; 26] = [
    [0, 0, 0], [255, 255, 255], [192, 192, 192], [128, 128, 128], [64, 64, 64], [223, 223, 223],
    [160, 160, 160], [0, 0, 128], [0, 0, 255], [0, 128, 128], [0, 255, 255], [255, 0, 0],
    [128, 0, 0], [255, 255, 0], [128, 128, 0], [0, 255, 0], [0, 128, 0], [0, 64, 0],
    [184, 110, 20], [120, 70, 10], [160, 60, 60], [255, 220, 170], [240, 208, 112], [32, 32, 32],
    [96, 96, 96], [200, 160, 0],
];

fn snap(p: Rgba<u8>) -> [u8; 3] {
    *PALETTE
        .iter()
        .min_by_key(|c| (0..3).map(|i| (c[i] as i32 - p[i] as i32).pow(2)).sum::<i32>())
        .unwrap()
}

/// Most common snapped colour in the middle of a source block; `None` if the
/// block is mostly transparent.
fn vote(img: &RgbaImage, x0: f32, y0: f32, x1: f32, y1: f32) -> Option<[u8; 3]> {
    let (mx, my) = ((x1 - x0) * 0.2, (y1 - y0) * 0.2);
    let mut votes: HashMap<Option<[u8; 3]>, u32> = HashMap::new();
    for y in (y0 + my) as u32..=((y1 - my) as u32).min(img.height() - 1) {
        for x in (x0 + mx) as u32..=((x1 - mx) as u32).min(img.width() - 1) {
            let p = *img.get_pixel(x, y);
            *votes.entry((p[3] >= 128).then(|| snap(p))).or_default() += 1;
        }
    }
    votes.into_iter().max_by_key(|(c, n)| (*n, *c)).and_then(|(c, _)| c)
}

fn sample(img: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    let (sx, sy) = (img.width() as f32 / w as f32, img.height() as f32 / h as f32);
    RgbaImage::from_fn(w, h, |x, y| {
        let (x0, y0) = (x as f32 * sx, y as f32 * sy);
        match vote(img, x0, y0, x0 + sx, y0 + sy) {
            Some([r, g, b]) => Rgba([r, g, b, 255]),
            None => Rgba([0, 0, 0, 0]),
        }
    })
}

/// Smallest box holding every opaque pixel.
fn trim(img: &RgbaImage) -> RgbaImage {
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    for (x, y, p) in img.enumerate_pixels() {
        if p[3] > 0 {
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
        }
    }
    imageops::crop_imm(img, x0, y0, x1 - x0 + 1, y1 - y0 + 1).to_image()
}

fn centre(img: &RgbaImage, size: u32) -> RgbaImage {
    let mut out = RgbaImage::new(size, size);
    let (x, y) = ((size as i64 - img.width() as i64) / 2, (size as i64 - img.height() as i64) / 2);
    imageops::overlay(&mut out, img, x, y);
    out
}

fn open(name: &str) -> RgbaImage {
    image::open(format!("assets/source/{name}.png")).expect(name).to_rgba8()
}

fn main() {
    let mut preview = RgbaImage::from_pixel(12 * 34, 2 * 34, Rgba([0, 128, 128, 255]));
    for (row, (sheet, names)) in [("icons-1", SHEET_1), ("icons-2", SHEET_2)].iter().enumerate() {
        let small = sample(&open(sheet), GRID.0, GRID.1);
        for (i, name) in names.iter().enumerate() {
            let (cx, cy) = (i as u32 % 4 * 30, i as u32 / 4 * 30);
            let icon = centre(&trim(&imageops::crop_imm(&small, cx, cy, 30, 30).to_image()), 32);
            icon.save(format!("assets/icons/{name}.png")).unwrap();
            imageops::overlay(&mut preview, &icon, i as i64 * 34 + 1, row as i64 * 34 + 1);
        }
    }

    // The logo's pixels are about 27 source pixels wide.
    let logo = open("logo");
    let logo = trim(&sample(&logo, 46, 46));
    logo.save("assets/icons/logo.png").unwrap();

    // Card panels: find each run of columns that is not the magenta background.
    let cards = open("cards");
    let key = |p: &Rgba<u8>| p[0] > 200 && p[1] < 90 && p[2] > 200;
    let mid = cards.height() / 2;
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for x in 0..cards.width() {
        if key(cards.get_pixel(x, mid)) {
            continue;
        }
        match runs.last_mut() {
            Some((_, end)) if *end + 1 == x => *end = x,
            _ => runs.push((x, x)),
        }
    }
    runs.retain(|(a, b)| b - a > 100);
    assert_eq!(runs.len(), 4, "expected four card panels, got {runs:?}");
    for ((x0, x1), name) in runs.into_iter().zip(["back", "jack", "queen", "king"]) {
        let x = (x0 + x1) / 2;
        let rows: Vec<u32> = (0..cards.height()).filter(|y| !key(cards.get_pixel(x, *y))).collect();
        let (y0, y1) = (rows[0], *rows.last().unwrap());
        let panel = imageops::crop_imm(&cards, x0 + 3, y0 + 3, x1 - x0 - 5, y1 - y0 - 5).to_image();
        let (w, h) = ((panel.width() as f32 / 5.05).round() as u32, (panel.height() as f32 / 5.05).round() as u32);
        sample(&panel, w, h).save(format!("assets/cards/{name}.png")).unwrap();
    }

    for (source, name) in [("wallpaper", "field"), ("wall-harbour", "harbour")] {
        let wall = image::open(format!("assets/source/{source}.png")).unwrap().to_rgb8();
        JpegEncoder::new_with_quality(File::create(format!("assets/wall-{name}.jpg")).unwrap(), 88)
            .encode_image(&wall)
            .unwrap();
    }

    // The startup screen shows it with big pixels, so it can be small.
    let sky = image::open("assets/source/splash.png").unwrap().to_rgb8();
    let sky = imageops::resize(&sky, 640, 640 * sky.height() / sky.width(), imageops::Lanczos3);
    JpegEncoder::new_with_quality(File::create("assets/splash.jpg").unwrap(), 90).encode_image(&sky).unwrap();

    if let Ok(web) = image::open("assets/source/icon-web.png") {
        let web = trim(&sample(&trim(&web.to_rgba8()), 30, 30));
        centre(&web, 32).save("assets/icons/web.png").unwrap();
    }

    if let Some(path) = std::env::args().nth(1) {
        let mut all = RgbaImage::from_pixel(preview.width() * 4, preview.height() * 4 + 420, Rgba([0, 128, 128, 255]));
        let (w, h) = (preview.width() * 4, preview.height() * 4);
        imageops::overlay(&mut all, &imageops::resize(&preview, w, h, imageops::Nearest), 0, 0);
        let mut x = 10;
        for f in ["cards/back", "cards/jack", "cards/queen", "cards/king", "icons/logo", "icons/web"] {
            let i = image::open(format!("assets/{f}.png")).unwrap().to_rgba8();
            let big = imageops::resize(&i, i.width() * 4, i.height() * 4, imageops::Nearest);
            imageops::overlay(&mut all, &big, x, h as i64 + 10);
            x += big.width() as i64 + 20;
        }
        all.save(path).unwrap();
    }
}
