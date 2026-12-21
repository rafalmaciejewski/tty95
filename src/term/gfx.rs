//! Puts the canvas's images on screen with whichever protocol the terminal has.
//!
//! Kitty: images are uploaded once, then placed, moved and deleted by id.
//! iTerm2 and Sixel: pictures are painted into cells, so changed areas are
//! flattened and painted again. Blocks: images become coloured half blocks.

use crate::canvas::{Canvas, ImgId, Layer, MAX_DEPTH, Stack};
use crate::geom::Rect;
use crate::theme::to_rgb;
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use image::{Rgba, RgbaImage};
use ratatui::style::Color;
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Write;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    Kitty,
    Iterm,
    Sixel,
    Blocks,
}

/// A visible piece of an image: which part, and where it goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Piece {
    pub img: ImgId,
    /// Offset inside the image, in cells.
    pub sx: i32,
    pub sy: i32,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    /// Position in the stack of overlapping images, 0 at the bottom.
    pub depth: u8,
}

/// Splits the visible cells of every image into as few rectangles as a simple
/// top-to-bottom scan finds.
pub fn pieces(c: &Canvas) -> Vec<Piece> {
    let b = c.bounds();
    let mut done = Vec::new();
    // Rectangles still growing downwards: (layer, depth, x0, x1) -> first row.
    let mut open: HashMap<(u16, u8, i32, i32), i32> = HashMap::new();
    let mut close = |(layer, depth, x0, x1): (u16, u8, i32, i32), y0: i32, y1: i32| {
        let l = c.layers[layer as usize];
        done.push(Piece {
            img: l.img,
            sx: x0 - l.x,
            sy: y0 - l.y,
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
            depth,
        });
    };
    for y in 0..b.h {
        let mut row = HashMap::new();
        for depth in 0..MAX_DEPTH {
            let at = |x: i32| c.stacks[c.index(x, y)].layers().get(depth).copied();
            let mut x = 0;
            while x < b.w {
                let Some(layer) = at(x) else {
                    x += 1;
                    continue;
                };
                let x0 = x;
                while x < b.w && at(x) == Some(layer) {
                    x += 1;
                }
                let key = (layer, depth as u8, x0, x);
                row.insert(key, open.remove(&key).unwrap_or(y));
            }
        }
        for (key, y0) in open.drain() {
            close(key, y0, y);
        }
        open = row;
    }
    for (key, y0) in open.drain() {
        close(key, y0, b.h);
    }
    done.sort();
    done
}

pub struct Gfx {
    pub proto: Protocol,
    /// WezTerm stores images in the cells they cover. Writing text there may
    /// erase them, so they are placed again. Placing an image on a cell also
    /// copies the images the cell already has, which doubles them every time
    /// until the terminal hangs, so no cell may ever hold more than one.
    pub cells_own_images: bool,
    uploaded: HashSet<ImgId>,
    placed: HashMap<Piece, u32>,
    next_placement: u32,
    /// Hash of each cell's image stack, for the painted protocols.
    painted: Vec<u64>,
    blocks: HashMap<(u64, Color), (Color, Color)>,
    /// Overlapping images blended into one, by image and offset.
    blended: HashMap<Vec<(ImgId, i32, i32)>, ImgId>,
}

impl Gfx {
    pub fn new(proto: Protocol, cells_own_images: bool) -> Gfx {
        Gfx {
            proto,
            cells_own_images,
            uploaded: HashSet::new(),
            placed: HashMap::new(),
            next_placement: 0,
            painted: Vec::new(),
            blocks: HashMap::new(),
            blended: HashMap::new(),
        }
    }

    /// Starts over, after a resize or a clear. Clearing the screen makes some
    /// terminals drop the images themselves too, so all are uploaded again.
    pub fn reset(&mut self, out: &mut Vec<u8>) {
        for id in self.uploaded.drain() {
            let _ = write!(out, "\x1b_Ga=d,d=I,i={id},q=2\x1b\\");
        }
        self.placed.clear();
        self.painted.clear();
    }

    /// Runs before the text diff. Returns cells whose text must be written
    /// again because a painted image used to be there.
    pub fn before_text(&mut self, c: &mut Canvas) -> Vec<usize> {
        match self.proto {
            Protocol::Kitty => Vec::new(),
            Protocol::Blocks => {
                self.draw_blocks(c);
                Vec::new()
            }
            Protocol::Iterm | Protocol::Sixel => {
                let n = c.stacks.len();
                self.painted.resize(n, 0);
                (0..n).filter(|i| self.painted[*i] != 0 && self.painted[*i] != signature(c, *i)).collect()
            }
        }
    }

    /// Runs after the text diff; `written` lists the cells it wrote.
    pub fn after_text(&mut self, c: &mut Canvas, written: &[usize], out: &mut Vec<u8>) {
        match self.proto {
            Protocol::Kitty => self.place(c, written, out),
            Protocol::Iterm | Protocol::Sixel => self.paint(c, written, out),
            Protocol::Blocks => c.images.freed.clear(),
        }
    }

    /// Leaves at most one image on every cell. Images that overlap are blended
    /// over the whole area they share, so covering a part of it with a window
    /// does not need a new picture.
    fn blend_stacks(&mut self, c: &mut Canvas) {
        self.blended.retain(|_, id| c.images.get(*id).is_some());
        let mut made: HashMap<Vec<u16>, u16> = HashMap::new();
        for i in 0..c.stacks.len() {
            let stack = c.stacks[i].layers();
            if stack.len() < 2 {
                continue;
            }
            let layer = match made.get(stack) {
                Some(n) => *n,
                None => {
                    let stack = stack.to_vec();
                    let Some(l) = self.blend(c, &stack) else { continue };
                    let n = c.layers.len() as u16;
                    c.layers.push(l);
                    made.insert(stack, n);
                    n
                }
            };
            c.stacks[i] = Stack::of(layer);
        }
    }

    fn blend(&mut self, c: &mut Canvas, stack: &[u16]) -> Option<Layer> {
        if c.layers.len() >= u16::MAX as usize {
            return None;
        }
        let (cw, ch) = (c.cell.0.max(1), c.cell.1.max(1));
        let mut parts = Vec::new();
        for n in stack {
            let l = c.layers[*n as usize];
            parts.push((l, c.images.get(l.img)?));
        }
        let area = parts
            .iter()
            .map(|(l, im)| Rect::new(l.x, l.y, (im.width() / cw) as i32, (im.height() / ch) as i32))
            .reduce(|a, b| a.intersect(&b))?;
        let key: Vec<_> = parts.iter().map(|(l, _)| (l.img, area.x - l.x, area.y - l.y)).collect();
        let img = match self.blended.get(&key) {
            Some(id) => *id,
            None => {
                let mut out = RgbaImage::new(area.w as u32 * cw, area.h as u32 * ch);
                for ((_, im), (_, ox, oy)) in parts.iter().zip(&key) {
                    let (ox, oy) = (*ox as u32 * cw, *oy as u32 * ch);
                    for (x, y, p) in out.enumerate_pixels_mut() {
                        *p = over(*im.get_pixel(ox + x, oy + y), *p);
                    }
                }
                let id = c.images.add(out);
                self.blended.insert(key, id);
                id
            }
        };
        Some(Layer { img, x: area.x, y: area.y })
    }

    fn place(&mut self, c: &mut Canvas, written: &[usize], out: &mut Vec<u8>) {
        if self.cells_own_images {
            self.blend_stacks(c);
        }
        let want = pieces(c);
        let keep: HashSet<Piece> = want.iter().copied().collect();
        let width = c.bounds().w;
        let overwritten = |p: &Piece| {
            let r = Rect::new(p.x, p.y, p.w, p.h);
            written.iter().any(|i| r.contains(*i as i32 % width, *i as i32 / width))
        };
        self.placed.retain(|p, id| {
            let ok = keep.contains(p) && !(self.cells_own_images && overwritten(p));
            if !ok {
                let _ = write!(out, "\x1b_Ga=d,d=i,i={},p={id},q=2\x1b\\", p.img);
            }
            ok
        });
        let (cw, ch) = (c.cell.0 as i32, c.cell.1 as i32);
        for p in want {
            if self.placed.contains_key(&p) {
                continue;
            }
            if self.uploaded.insert(p.img) {
                match c.images.get(p.img) {
                    Some(img) => upload(p.img, &img, out),
                    None => continue,
                }
            }
            self.next_placement = self.next_placement % 0xffffff + 1;
            let id = self.next_placement;
            let _ = write!(
                out,
                "\x1b[{};{}H\x1b_Ga=p,i={},p={id},x={},y={},w={},h={},c={},r={},z={},C=1,q=2\x1b\\",
                p.y + 1, p.x + 1, p.img, p.sx * cw, p.sy * ch, p.w * cw, p.h * ch, p.w, p.h,
                p.depth as i32 - 100,
            );
            self.placed.insert(p, id);
        }
        for id in c.images.freed.drain(..) {
            if self.uploaded.remove(&id) {
                let _ = write!(out, "\x1b_Ga=d,d=I,i={id},q=2\x1b\\");
            }
        }
    }

    fn paint(&mut self, c: &mut Canvas, written: &[usize], out: &mut Vec<u8>) {
        let n = c.stacks.len();
        self.painted.resize(n, 0);
        let mut dirty = vec![false; n];
        for i in 0..n {
            let sig = signature(c, i);
            dirty[i] = sig != 0 && sig != self.painted[i];
            self.painted[i] = sig;
        }
        for &i in written {
            dirty[i] = self.painted[i] != 0;
        }
        for r in dirty_rects(&mut dirty, c.bounds().w) {
            let img = flatten(c, r);
            let _ = write!(out, "\x1b[{};{}H", r.y + 1, r.x + 1);
            if self.proto == Protocol::Iterm {
                iterm(&img, r, out);
            } else {
                sixel(&img, out);
            }
        }
        c.images.freed.clear();
    }

    fn draw_blocks(&mut self, c: &mut Canvas) {
        let w = c.bounds().w;
        for i in 0..c.stacks.len() {
            let sig = signature(c, i);
            if sig == 0 {
                continue;
            }
            let bg = c.buf.content[i].bg;
            let (top, bottom) = match self.blocks.get(&(sig, bg)) {
                Some(v) => *v,
                None => {
                    let img = flatten(c, Rect::new(i as i32 % w, i as i32 / w, 1, 1));
                    let half = (img.height() / 2).max(1);
                    let v = (average(&img, 0, half), average(&img, half.min(img.height() - 1), img.height()));
                    if self.blocks.len() > 200_000 {
                        self.blocks.clear();
                    }
                    self.blocks.insert((sig, bg), v);
                    v
                }
            };
            c.buf.content[i].set_char('▀').set_fg(top).set_bg(bottom);
        }
    }
}

/// `top` painted over `bottom`.
fn over(top: Rgba<u8>, bottom: Rgba<u8>) -> Rgba<u8> {
    let (ta, ba) = (top[3] as u32 * 255, bottom[3] as u32 * (255 - top[3] as u32));
    let a = ta + ba;
    if a == 0 {
        return Rgba([0; 4]);
    }
    let mix = |k: usize| ((top[k] as u32 * ta + bottom[k] as u32 * ba + a / 2) / a) as u8;
    Rgba([mix(0), mix(1), mix(2), ((a + 127) / 255) as u8])
}

/// Identifies the picture content of a cell; 0 when it has none.
fn signature(c: &Canvas, i: usize) -> u64 {
    let layers = c.stacks[i].layers();
    if layers.is_empty() {
        return 0;
    }
    let w = c.bounds().w;
    let (x, y) = (i as i32 % w, i as i32 / w);
    let mut h = DefaultHasher::new();
    for l in layers {
        let l = c.layers[*l as usize];
        (l.img, x - l.x, y - l.y).hash(&mut h);
    }
    h.finish().max(1)
}

fn dirty_rects(dirty: &mut [bool], w: i32) -> Vec<Rect> {
    let h = dirty.len() as i32 / w.max(1);
    let mut out = Vec::new();
    for y in 0..h {
        for x in 0..w {
            if !dirty[(y * w + x) as usize] {
                continue;
            }
            let mut x1 = x;
            while x1 < w && dirty[(y * w + x1) as usize] {
                x1 += 1;
            }
            let mut y1 = y + 1;
            while y1 < h && (x..x1).all(|cx| dirty[(y1 * w + cx) as usize]) {
                y1 += 1;
            }
            for cy in y..y1 {
                dirty[(cy * w + x) as usize..(cy * w + x1) as usize].fill(false);
            }
            out.push(Rect::new(x, y, x1 - x, y1 - y));
        }
    }
    out
}

/// Blends every image over the cell backgrounds inside `r`.
pub fn flatten(c: &Canvas, r: Rect) -> RgbaImage {
    let (cw, ch) = c.cell;
    let mut out = RgbaImage::new(r.w as u32 * cw, r.h as u32 * ch);
    for y in r.y..r.bottom() {
        for x in r.x..r.right() {
            let i = c.index(x, y);
            let (br, bg, bb) = to_rgb(c.buf.content[i].bg);
            let imgs: Vec<_> = c.stacks[i]
                .layers()
                .iter()
                .filter_map(|l| {
                    let l = c.layers[*l as usize];
                    c.images.get(l.img).map(|im| (im, (x - l.x) as u32 * cw, (y - l.y) as u32 * ch))
                })
                .collect();
            for py in 0..ch {
                for px in 0..cw {
                    let mut p = [br as u32, bg as u32, bb as u32];
                    for (im, ox, oy) in &imgs {
                        let s = im.get_pixel(ox + px, oy + py);
                        let a = s[3] as u32;
                        for k in 0..3 {
                            p[k] = (s[k] as u32 * a + p[k] * (255 - a)) / 255;
                        }
                    }
                    let (dx, dy) = ((x - r.x) as u32 * cw + px, (y - r.y) as u32 * ch + py);
                    out.put_pixel(dx, dy, Rgba([p[0] as u8, p[1] as u8, p[2] as u8, 255]));
                }
            }
        }
    }
    out
}

fn average(img: &RgbaImage, y0: u32, y1: u32) -> Color {
    let mut sum = [0u32; 3];
    let mut n = 0;
    for y in y0..y1 {
        for x in 0..img.width() {
            let p = img.get_pixel(x, y);
            (0..3).for_each(|k| sum[k] += p[k] as u32);
            n += 1;
        }
    }
    let n = n.max(1);
    Color::Rgb((sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8)
}

fn upload(id: ImgId, img: &RgbaImage, out: &mut Vec<u8>) {
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    let _ = z.write_all(img.as_raw());
    let data = B64.encode(z.finish().unwrap_or_default());
    let chunks: Vec<&[u8]> = data.as_bytes().chunks(4096).collect();
    for (n, chunk) in chunks.iter().enumerate() {
        let more = (n + 1 < chunks.len()) as u8;
        let _ = if n == 0 {
            write!(out, "\x1b_Ga=t,f=32,o=z,s={},v={},i={id},q=2,m={more};", img.width(), img.height())
        } else {
            write!(out, "\x1b_Gm={more},q=2;")
        };
        out.extend_from_slice(chunk);
        out.extend_from_slice(b"\x1b\\");
    }
}

fn iterm(img: &RgbaImage, r: Rect, out: &mut Vec<u8>) {
    let mut png = Vec::new();
    if img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).is_err() {
        return;
    }
    let _ = write!(
        out,
        "\x1b]1337;File=inline=1;size={};width={};height={};preserveAspectRatio=0;doNotMoveCursor=1:{}\x07",
        png.len(), r.w, r.h, B64.encode(&png)
    );
}

/// Sixel with a fixed palette: a 6x6x6 colour cube and 36 greys.
fn sixel(img: &RgbaImage, out: &mut Vec<u8>) {
    let idx = |p: &Rgba<u8>| -> usize {
        let q = |v: u8, n: usize| (v as usize * (n - 1) + 127) / 255;
        let (hi, lo) = (p[0].max(p[1]).max(p[2]), p[0].min(p[1]).min(p[2]));
        if hi - lo < 12 {
            return 216 + q(p[1], 36);
        }
        q(p[0], 6) * 36 + q(p[1], 6) * 6 + q(p[2], 6)
    };
    let (w, h) = img.dimensions();
    let _ = write!(out, "\x1bP0;1;0q\"1;1;{w};{h}");
    let mut defined = [false; 252];
    for band in (0..h).step_by(6) {
        // Only between bands: one more at the end would scroll the screen when
        // the image touches its bottom.
        if band > 0 {
            out.push(b'-');
        }
        let mut rows: HashMap<usize, Vec<u8>> = HashMap::new();
        for dy in 0..6.min(h - band) {
            for x in 0..w {
                let c = idx(img.get_pixel(x, band + dy));
                rows.entry(c).or_insert_with(|| vec![0; w as usize])[x as usize] |= 1 << dy;
            }
        }
        for (c, bits) in rows {
            if !defined[c] {
                defined[c] = true;
                let grey = c.saturating_sub(216) * 100 / 35;
                let (r, g, b) = if c < 216 { (c / 36 * 20, c / 6 % 6 * 20, c % 6 * 20) } else { (grey, grey, grey) };
                let _ = write!(out, "#{c};2;{r};{g};{b}");
            }
            // Defining a colour does not select it in every terminal.
            let _ = write!(out, "#{c}");
            let mut i = 0;
            while i < bits.len() {
                let mut n = 1;
                while i + n < bits.len() && bits[i + n] == bits[i] {
                    n += 1;
                }
                let ch = (63 + bits[i]) as char;
                let _ = if n > 3 {
                    write!(out, "!{n}{ch}")
                } else {
                    write!(out, "{}", ch.to_string().repeat(n))
                };
                i += n;
            }
            out.push(b'$');
        }
    }
    out.extend_from_slice(b"\x1b\\");
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::Style;

    fn scene(window_x: i32) -> Canvas {
        let mut c = Canvas::new(20, 10, (2, 2));
        let wall = c.images.cached("wall", || RgbaImage::new(40, 20));
        c.image(wall, 0, 0);
        let icon = c.images.cached("icon", || RgbaImage::new(8, 4));
        c.image(icon, 2, 2);
        c.fill(Rect::new(window_x, 1, 6, 5), Style::new());
        c
    }

    fn area(ps: &[Piece]) -> i32 {
        ps.iter().map(|p| p.w * p.h).sum()
    }

    #[test]
    fn pieces_cover_exactly_the_visible_cells() {
        let c = scene(4);
        let ps = pieces(&c);
        let wall: Vec<Piece> = ps.iter().copied().filter(|p| p.img == 1).collect();
        let icon: Vec<Piece> = ps.iter().copied().filter(|p| p.img == 2).collect();
        assert_eq!(area(&wall), 200 - 30);
        assert_eq!(wall.len(), 4);
        // The window hides the icon's right half.
        assert_eq!(icon.len(), 1);
        assert_eq!((icon[0].x, icon[0].w, icon[0].h, icon[0].sx, icon[0].depth), (2, 2, 2, 0, 1));
    }

    #[test]
    fn kitty_only_sends_what_changed() {
        let mut g = Gfx::new(Protocol::Kitty, false);
        let mut out = Vec::new();
        let mut c = scene(4);
        g.after_text(&mut c, &[], &mut out);
        assert!(String::from_utf8_lossy(&out).contains("a=t"));
        out.clear();
        g.after_text(&mut c, &[], &mut out);
        assert!(out.is_empty(), "an unchanged frame must send nothing");
        // Uncover the icon: no new upload, but new placements.
        c.begin(20, 10, (2, 2));
        let wall = c.images.cached("wall", || unreachable!());
        c.image(wall, 0, 0);
        g.after_text(&mut c, &[], &mut out);
        let s = String::from_utf8_lossy(&out);
        assert!(!s.contains("a=t") && s.contains("a=d") && s.contains("a=p"), "{s}");
        assert_eq!(g.placed.len(), 1);
    }

    #[test]
    fn images_are_uploaded_again_after_a_reset() {
        for quirk in [false, true] {
            let mut g = Gfx::new(Protocol::Kitty, quirk);
            let mut c = scene(4);
            let mut first = Vec::new();
            g.after_text(&mut c, &[], &mut first);
            let mut out = Vec::new();
            g.reset(&mut out);
            let count = |out: &[u8], what: &str| String::from_utf8_lossy(out).matches(what).count();
            assert_eq!(count(&out, "d=I"), count(&first, "a=t"));
            out.clear();
            g.after_text(&mut c, &[], &mut out);
            assert!(count(&out, "a=t") > 0);
            assert_eq!((count(&out, "a=t"), count(&out, "a=p")), (count(&first, "a=t"), count(&first, "a=p")));
        }
    }

    #[test]
    fn overwritten_cells_are_placed_again_when_cells_own_images() {
        for (quirk, expect) in [(false, 0), (true, 1)] {
            let mut g = Gfx::new(Protocol::Kitty, quirk);
            let mut c = Canvas::new(20, 10, (2, 2));
            let id = c.images.add(RgbaImage::new(8, 4));
            c.image(id, 2, 2);
            g.after_text(&mut c, &[], &mut Vec::new());
            let mut out = Vec::new();
            g.after_text(&mut c, &[2 * 20 + 3], &mut out);
            assert_eq!(String::from_utf8_lossy(&out).matches("a=p").count(), expect);
        }
    }

    #[test]
    fn sixel_images_do_not_move_past_their_last_row() {
        for (h, breaks) in [(5, 0), (6, 0), (12, 1), (32, 5)] {
            let mut out = Vec::new();
            sixel(&RgbaImage::new(4, h), &mut out);
            let s = String::from_utf8(out).unwrap();
            assert_eq!(s.matches('-').count(), breaks, "{h}");
            assert!(s.ends_with("$\x1b\\"), "{s:?}");
        }
    }

    /// Follows WezTerm's rules: placing an image on a cell that has some adds
    /// the new one and another copy of each old one.
    #[test]
    fn dragging_a_window_never_piles_up_images_in_wezterm() {
        type Cells = HashMap<(i32, i32), Vec<(i32, i32)>>;
        fn apply(out: &[u8], cells: &mut Cells) {
            let s = String::from_utf8_lossy(out);
            let mut at = (0, 0);
            for seq in s.split('\x1b').filter(|s| !s.is_empty()) {
                if let Some(pos) = seq.strip_prefix('[').and_then(|s| s.strip_suffix('H')) {
                    let (y, x) = pos.split_once(';').unwrap();
                    at = (x.parse::<i32>().unwrap() - 1, y.parse::<i32>().unwrap() - 1);
                } else if let Some(cmd) = seq.strip_prefix("_G") {
                    let get = |k: &str| {
                        cmd.split([',', ';']).find_map(|kv| kv.strip_prefix(k)?.strip_prefix('=')).unwrap_or("").to_string()
                    };
                    let num = |k: &str| get(k).parse::<i32>().unwrap_or(0);
                    let id = (num("i"), num("p"));
                    match (get("a").as_str(), get("d").as_str()) {
                        ("d", "i") => cells.values_mut().for_each(|v| v.retain(|i| *i != id)),
                        ("p", _) => {
                            for y in at.1..at.1 + num("r") {
                                for x in at.0..at.0 + num("c") {
                                    let v = cells.entry((x, y)).or_default();
                                    v.extend(v.clone());
                                    v.push(id);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        let mut g = Gfx::new(Protocol::Kitty, true);
        let mut c = Canvas::new(20, 10, (2, 2));
        let mut cells = Cells::new();
        let half = |p: [u8; 4]| move || RgbaImage::from_pixel(8, 4, Rgba(p));
        for step in 0..40 {
            c.begin(20, 10, (2, 2));
            let wall = c.images.cached("wall", || RgbaImage::from_pixel(40, 20, Rgba([0, 0, 200, 255])));
            c.image(wall, 0, 0);
            let (a, b) = (c.images.cached("a", half([200, 0, 0, 128])), c.images.cached("b", half([0, 200, 0, 128])));
            c.image(a, 2, 2);
            c.image(b, 4, 3);
            c.fill(Rect::new(step % 14, step % 5, 6, 5), Style::new());
            let hidden = Rect::new(step % 14, step % 5, 6, 5);
            let mut out = Vec::new();
            g.after_text(&mut c, &[], &mut out);
            apply(&out, &mut cells);
            for y in 0..10 {
                for x in 0..20 {
                    let n = cells.get(&(x, y)).map_or(0, |v| v.len());
                    assert_eq!(n, !hidden.contains(x, y) as usize, "step {step}, cell {x},{y}");
                }
            }
        }
        // Three blends exist (a, b, both), each made once and kept while seen.
        assert!(g.blended.len() <= 3);
    }

    #[test]
    fn blending_keeps_what_is_seen_through() {
        let (red, blue) = (Rgba([255, 0, 0, 128]), Rgba([0, 0, 255, 255]));
        assert_eq!(over(red, blue), Rgba([128, 0, 127, 255]));
        assert_eq!(over(Rgba([9, 9, 9, 0]), red), red);
        assert_eq!(over(blue, red), blue);
        assert_eq!(over(Rgba([0; 4]), Rgba([0; 4])), Rgba([0; 4]));
    }

    #[test]
    fn freed_images_are_deleted_from_the_terminal() {
        let mut g = Gfx::new(Protocol::Kitty, false);
        let mut c = Canvas::new(20, 10, (2, 2));
        let id = c.images.add(RgbaImage::new(8, 4));
        c.image(id, 2, 2);
        g.after_text(&mut c, &[], &mut Vec::new());
        c.begin(20, 10, (2, 2));
        c.images.free(id);
        let mut out = Vec::new();
        g.after_text(&mut c, &[], &mut out);
        assert!(String::from_utf8_lossy(&out).contains(&format!("d=I,i={id}")));
    }

    #[test]
    fn blocks_turn_images_into_half_blocks() {
        let mut g = Gfx::new(Protocol::Blocks, false);
        let mut c = Canvas::new(4, 2, (2, 2));
        let img = RgbaImage::from_fn(2, 2, |_, y| Rgba(if y == 0 { [255, 0, 0, 255] } else { [0, 0, 255, 255] }));
        let id = c.images.add(img);
        c.image(id, 1, 0);
        g.before_text(&mut c);
        let cell = &c.buf.content[1];
        assert_eq!((cell.symbol(), cell.fg, cell.bg), ("▀", Color::Rgb(255, 0, 0), Color::Rgb(0, 0, 255)));
        assert_eq!(c.buf.content[0].symbol(), " ");
    }

    #[test]
    fn painted_protocols_repaint_only_dirty_areas() {
        let mut g = Gfx::new(Protocol::Sixel, false);
        let mut c = scene(10);
        let mut out = Vec::new();
        g.after_text(&mut c, &[], &mut out);
        assert!(!out.is_empty());
        out.clear();
        g.after_text(&mut c, &[], &mut out);
        assert!(out.is_empty());
        // Covering image cells asks for their text to be written again.
        c.fill(Rect::new(0, 0, 3, 1), Style::new());
        assert_eq!(g.before_text(&mut c), vec![0, 1, 2]);
    }
}
