//! Paint: a small pixel editor.

use crate::app::{Action, Answer, App, Cx, Event, Mouse};
use crate::background;
use crate::canvas::Canvas;
use crate::config::{Background, Fit, write_atomic};
use crate::dialogs::{FileDialog, Filter, InputBox, MessageBox};
use crate::files;
use crate::geom::{Rect, div_up};
use crate::menu::{Cmd, Item, Menu, item, menu};
use crate::surface::{self, Surface, bevel, bitmap, fill};
use crate::sys::Sys;
use crate::term::input::{Button, KeyCode, MouseKind};
use crate::ui::{self, BAR_W, ScrollBar};
use image::{Rgba, RgbaImage, imageops};
use ratatui::style::{Color, Style};
use std::collections::HashMap;
use std::hash::Hasher;
use std::path::{Path, PathBuf};

type Px = Rgba<u8>;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
enum Tool {
    Pencil,
    Brush,
    Eraser,
    Fill,
    Pick,
    Line,
    Box,
    Ellipse,
}

const TOOLS: [(Tool, &str, [&str; 12]); 8] = [
    (Tool::Pencil, "Pencil", [
        ".........##.", "........#..#", ".......#...#", "......#...#.", ".....#...#..", "....#...#...",
        "...#...#....", "..#...#.....", ".#...#......", ".##.#.......", ".###........", ".#..........",
    ]),
    (Tool::Brush, "Brush", [
        "..........##", ".........###", "........###.", ".......###..", "......###...", ".....###....",
        "...####.....", "..#####.....", ".######.....", ".#####......", "####........", "#...........",
    ]),
    (Tool::Eraser, "Eraser", [
        "............", ".......####.", "......#...##", ".....#...#.#", "....#...#..#", "...#...#..#.",
        "..#####..#..", "..#...#.#...", "..#...##....", "..#####.....", "............", "############",
    ]),
    (Tool::Fill, "Fill", [
        ".....#......", "....#.#.....", "....#.##....", "....##..#...", "...##....#..", "..#.#.....#.",
        ".#..#....###", "#######.#.##", ".#####.#..##", "..###.#...##", "...###....##", "....#.....#.",
    ]),
    (Tool::Pick, "Pick a colour", [
        ".........##.", "........####", ".......#####", ".....#.####.", "......####..", ".....#.##...",
        "....#...##..", "...#...#....", "..#...#.....", ".#...#......", ".#.##.......", "#.#.........",
    ]),
    (Tool::Line, "Line", [
        "............", ".#..........", ".##.........", "..##........", "...##.......", "....##......",
        ".....##.....", "......##....", ".......##...", "........##..", ".........##.", "..........#.",
    ]),
    (Tool::Box, "Rectangle", [
        "............", "............", "############", "#..........#", "#..........#", "#..........#",
        "#..........#", "#..........#", "#..........#", "############", "............", "............",
    ]),
    (Tool::Ellipse, "Ellipse", [
        "............", "............", "...######...", ".##......##.", "#..........#", "#..........#",
        "#..........#", "#..........#", ".##......##.", "...######...", "............", "............",
    ]),
];

const SIZES: [i32; 4] = [1, 3, 6, 12];

const COLOURS: [u32; 28] = [
    0x000000, 0x808080, 0x800000, 0x808000, 0x008000, 0x008080, 0x000080, 0x800080, 0x806830, 0x204040, 0x2060c0, 0x304890,
    0x6020c0, 0x804020, //
    0xffffff, 0xc0c0c0, 0xff2020, 0xffff20, 0x20e020, 0x20ffff, 0x2020ff, 0xff20ff, 0xffe080, 0x20ff90, 0x80c8ff, 0x9090ff,
    0xff2080, 0xff9040,
];

/// Undo steps are whole pictures; keep at most this many bytes of them.
const UNDO_BYTES: usize = 160 << 20;
const MAX_SIDE: u32 = 4096;

fn px(v: u32) -> Px {
    Rgba([(v >> 16) as u8, (v >> 8) as u8, v as u8, 255])
}

/// What to do once unsaved changes are dealt with.
#[derive(Clone, Copy, PartialEq, Eq)]
enum After {
    Close,
    New,
    Open,
}

struct Stroke {
    tool: Tool,
    from: (i32, i32),
    to: (i32, i32),
    colour: Px,
    /// Button that started it, and is to end it.
    button: Button,
}

pub struct Paint {
    path: Option<PathBuf>,
    pic: RgbaImage,
    undo: Vec<RgbaImage>,
    redo: Vec<RgbaImage>,
    changed: bool,
    tool: Tool,
    size: usize,
    fore: Px,
    back: Px,
    zoom: i32,
    stroke: Option<Stroke>,
    /// Top left picture pixel on show, across. Down is `bar`, in rows.
    left: i32,
    bar: ScrollBar,
    pan: Option<(i32, i32)>,
    at: Option<(i32, i32)>,
    cell: (u32, u32),
    tiles: HashMap<(i32, i32), Surface>,
    toolbox: Surface,
    after: Option<After>,
}

const SIDE: i32 = 11;
const TOP: i32 = 1;
const BUTTON: (i32, i32) = (4, 2);
/// Cells per tile of the picture. Only tiles that changed are sent again.
const TILE: (i32, i32) = (10, 5);
const PALETTE_H: i32 = 2;

/// Calls `f` for every pixel on a line, ends included.
fn line(a: (i32, i32), b: (i32, i32), mut f: impl FnMut(i32, i32)) {
    let (dx, dy) = ((b.0 - a.0).abs(), -(b.1 - a.1).abs());
    let (sx, sy) = ((b.0 - a.0).signum(), (b.1 - a.1).signum());
    let (mut x, mut y, mut err) = (a.0, a.1, dx + dy);
    loop {
        f(x, y);
        if (x, y) == b {
            return;
        }
        let e = 2 * err;
        if e >= dy {
            err += dy;
            x += sx;
        }
        if e <= dx {
            err += dx;
            y += sy;
        }
    }
}

/// A round dot, or a single pixel.
fn dot(img: &mut RgbaImage, x: i32, y: i32, size: i32, c: Px) {
    let rgb = [c[0], c[1], c[2]];
    match size {
        ..=1 => fill(img, x, y, 1, 1, rgb),
        _ => {
            let r = size as f32 / 2.0;
            for j in 0..size {
                let dy = j as f32 + 0.5 - r;
                let half = (r * r - dy * dy).max(0.0).sqrt();
                let (x0, x1) = ((r - half).round() as i32, (r + half).round() as i32);
                fill(img, x - size / 2 + x0, y - size / 2 + j, x1 - x0, 1, rgb);
            }
        }
    }
}

fn thick_line(img: &mut RgbaImage, a: (i32, i32), b: (i32, i32), size: i32, c: Px) {
    line(a, b, |x, y| dot(img, x, y, size, c));
}

fn ellipse(img: &mut RgbaImage, a: (i32, i32), b: (i32, i32), size: i32, c: Px) {
    let (cx, cy) = ((a.0 + b.0) as f32 / 2.0, (a.1 + b.1) as f32 / 2.0);
    let (rx, ry) = ((a.0 - b.0).abs() as f32 / 2.0, (a.1 - b.1).abs() as f32 / 2.0);
    let steps = ((rx + ry) * 2.0).clamp(12.0, 2000.0) as i32;
    let at = |i: i32| {
        let t = i as f32 / steps as f32 * std::f32::consts::TAU;
        ((cx + rx * t.cos()).round() as i32, (cy + ry * t.sin()).round() as i32)
    };
    for i in 0..steps {
        thick_line(img, at(i), at(i + 1), size, c);
    }
}

/// Replaces the connected area of one colour.
fn flood(img: &mut RgbaImage, x: i32, y: i32, c: Px) -> bool {
    let (w, h) = (img.width() as i32, img.height() as i32);
    if !(0..w).contains(&x) || !(0..h).contains(&y) {
        return false;
    }
    let old = *img.get_pixel(x as u32, y as u32);
    if old == c {
        return false;
    }
    let mut todo = vec![(x, y)];
    while let Some((x, y)) = todo.pop() {
        let is = |img: &RgbaImage, x: i32, y: i32| *img.get_pixel(x as u32, y as u32) == old;
        if !is(img, x, y) {
            continue;
        }
        let mut l = x;
        while l > 0 && is(img, l - 1, y) {
            l -= 1;
        }
        let mut r = x;
        while r + 1 < w && is(img, r + 1, y) {
            r += 1;
        }
        for i in l..=r {
            img.put_pixel(i as u32, y as u32, c);
        }
        for ny in [y - 1, y + 1] {
            if (0..h).contains(&ny) {
                // One start per run is enough.
                for i in l..=r {
                    if is(img, i, ny) && (i == l || !is(img, i - 1, ny)) {
                        todo.push((i, ny));
                    }
                }
            }
        }
    }
    true
}

fn blank(w: u32, h: u32) -> RgbaImage {
    RgbaImage::from_pixel(w, h, px(0xffffff))
}

/// "400x300" and the like.
fn parse_size(s: &str) -> Option<(u32, u32)> {
    let mut n = s.split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty()).map(|p| p.parse::<u32>().ok());
    let size = (n.next()??, n.next()??);
    (n.next().is_none() && (1..=MAX_SIDE).contains(&size.0) && (1..=MAX_SIDE).contains(&size.1)).then_some(size)
}

impl Paint {
    pub fn new(sys: &Sys) -> Paint {
        // About as much as fits the first window, in pixels that are easy to
        // hit on a dense screen.
        let zoom = if sys.cell.0 >= 12 { 2 } else { 1 };
        let (w, h) = (64 * sys.cell.0 / zoom, 17 * sys.cell.1 / zoom);
        Paint {
            path: None,
            pic: blank(w, h),
            undo: Vec::new(),
            redo: Vec::new(),
            changed: false,
            tool: Tool::Pencil,
            size: 0,
            fore: px(COLOURS[0]),
            back: px(COLOURS[14]),
            zoom: zoom as i32,
            stroke: None,
            left: 0,
            bar: ScrollBar::default(),
            pan: None,
            at: None,
            cell: sys.cell,
            tiles: HashMap::new(),
            toolbox: Surface::default(),
            after: None,
        }
    }

    pub fn open(path: &Path, sys: &Sys) -> Result<Paint, String> {
        let mut pic = background::open(path)?;
        if pic.width() > MAX_SIDE || pic.height() > MAX_SIDE {
            return Err(format!("This picture is too large for Paint ({} x {} pixels).", pic.width(), pic.height()));
        }
        // Paint has no see-through colour: show such parts as white.
        if pic.pixels().any(|p| p[3] < 255) {
            let mut on_white = blank(pic.width(), pic.height());
            imageops::overlay(&mut on_white, &pic, 0, 0);
            pic = on_white;
        }
        let mut p = Paint { path: Some(path.to_path_buf()), pic, ..Paint::new(sys) };
        // Small art is easier to edit enlarged.
        while p.zoom < 8 && p.pic.width() * (p.zoom as u32) * 2 <= 60 * sys.cell.0 && p.pic.height() * (p.zoom as u32) * 2 <= 16 * sys.cell.1 {
            p.zoom *= 2;
        }
        Ok(p)
    }

    fn name(&self) -> String {
        self.path.as_deref().map_or("Untitled".into(), files::name_of)
    }

    fn remember(&mut self) {
        self.undo.push(self.pic.clone());
        self.redo.clear();
        self.changed = true;
        let mut bytes = 0;
        let keep = self.undo.iter().rev().take_while(|p| {
            bytes += p.as_raw().len();
            bytes <= UNDO_BYTES
        });
        let drop = self.undo.len() - keep.count().max(1);
        self.undo.drain(..drop);
    }

    fn step_back(&mut self, back: bool) {
        self.stroke = None;
        let (from, to) = if back { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        if let Some(p) = from.pop() {
            to.push(std::mem::replace(&mut self.pic, p));
            self.changed = true;
        }
    }

    /// Where the picture is shown, inside the content area.
    fn view(w: i32, h: i32) -> Rect {
        Rect::new(SIDE, TOP, (w - SIDE - BAR_W - 1).max(1), (h - TOP - PALETTE_H - 2).max(1))
    }

    /// Rows of cells the enlarged picture takes.
    fn rows(&self) -> usize {
        div_up(self.pic.height() as i32 * self.zoom, self.cell.1 as i32) as usize
    }

    /// Picture pixel shown at the top left of the view.
    fn origin(&self) -> (i32, i32) {
        (self.left, self.bar.pos as i32 * self.cell.1 as i32 / self.zoom)
    }

    fn scroll_to(&mut self, left: i32, view: Rect) {
        let shown = view.w * self.cell.0 as i32 / self.zoom;
        self.left = left.clamp(0, (self.pic.width() as i32 - shown).max(0));
        self.bar.clamp(self.rows(), view.h as usize);
    }

    fn to_picture(&self, m: &Mouse) -> (i32, i32) {
        let (ox, oy) = self.origin();
        let x = (m.px - SIDE * self.cell.0 as i32).div_euclid(self.zoom) + ox;
        let y = (m.py - TOP * self.cell.1 as i32).div_euclid(self.zoom) + oy;
        (x, y)
    }

    fn draw_shape(&self, img: &mut RgbaImage, s: &Stroke) {
        let size = SIZES[self.size];
        match s.tool {
            Tool::Line => thick_line(img, s.from, s.to, size, s.colour),
            Tool::Ellipse => ellipse(img, s.from, s.to, size, s.colour),
            Tool::Box => {
                let (a, b) = (s.from, s.to);
                for (p, q) in [(a, (b.0, a.1)), ((b.0, a.1), b), (b, (a.0, b.1)), ((a.0, b.1), a)] {
                    thick_line(img, p, q, size, s.colour);
                }
            }
            _ => {}
        }
    }

    fn begin(&mut self, m: &Mouse, b: Button) {
        let at = self.to_picture(m);
        let colour = if b == Button::Right { self.back } else { self.fore };
        let inside = at.0 >= 0 && at.1 >= 0 && at.0 < self.pic.width() as i32 && at.1 < self.pic.height() as i32;
        match self.tool {
            Tool::Pick => {
                if inside {
                    let p = *self.pic.get_pixel(at.0 as u32, at.1 as u32);
                    if b == Button::Right { self.back = p } else { self.fore = p }
                }
            }
            Tool::Fill => {
                if inside && *self.pic.get_pixel(at.0 as u32, at.1 as u32) != colour {
                    self.remember();
                    flood(&mut self.pic, at.0, at.1, colour);
                }
            }
            tool => {
                let colour = if tool == Tool::Eraser { self.back } else { colour };
                self.remember();
                self.stroke = Some(Stroke { tool, from: at, to: at, colour, button: b });
                self.follow(at);
            }
        }
    }

    /// Continues a freehand stroke, or stretches a shape.
    fn follow(&mut self, to: (i32, i32)) {
        let Some(s) = &mut self.stroke else { return };
        let from = std::mem::replace(&mut s.to, to);
        let size = match s.tool {
            Tool::Pencil => 1,
            Tool::Brush => SIZES[self.size].max(3),
            Tool::Eraser => SIZES[self.size].max(3) * 2,
            _ => return,
        };
        let c = s.colour;
        thick_line(&mut self.pic, from, to, size, c);
    }

    fn finish(&mut self) {
        if let Some(s) = self.stroke.take() {
            let mut pic = std::mem::take(&mut self.pic);
            self.draw_shape(&mut pic, &s);
            self.pic = pic;
        }
    }

    fn set_zoom(&mut self, z: i32, view: Rect) {
        let (_, top) = self.origin();
        self.zoom = z;
        self.bar.pos = (top * z / self.cell.1 as i32).max(0) as usize;
        self.scroll_to(self.left, view);
    }

    // ---- Files -------------------------------------------------------------

    fn write(&mut self, path: PathBuf, cx: &mut Cx) -> bool {
        let format = image::ImageFormat::from_path(&path).unwrap_or(image::ImageFormat::Png);
        let mut data = std::io::Cursor::new(Vec::new());
        // JPEG and others have no room for transparency, which we never have.
        let rgb = image::DynamicImage::ImageRgba8(self.pic.clone()).to_rgb8();
        let r = rgb.write_to(&mut data, format).map_err(|e| e.to_string()).and_then(|_| {
            write_atomic(&path, data.get_ref()).map_err(|e| e.to_string())
        });
        match r {
            Ok(()) => {
                self.path = Some(path);
                self.changed = false;
                cx.out.push(Action::FilesChanged);
                true
            }
            Err(e) => {
                self.after = None;
                cx.error("Paint", &format!("{} could not be saved: {e}", files::name_of(&path)));
                false
            }
        }
    }

    fn dir(&self, cx: &Cx) -> PathBuf {
        self.path.as_deref().and_then(Path::parent).unwrap_or(&cx.sys.paths.home).to_path_buf()
    }

    fn save(&mut self, cx: &mut Cx) {
        match self.path.clone() {
            Some(p) => {
                if self.write(p, cx) {
                    self.go_on(cx);
                }
            }
            None => self.save_as(cx),
        }
    }

    fn save_as(&mut self, cx: &mut Cx) {
        let name = self.path.as_deref().map_or("Untitled.png".into(), files::name_of);
        let dir = self.dir(cx);
        cx.dialog("save", FileDialog::save(&dir, &name, Filter::Pictures, "png"));
    }

    /// Runs `after`, asking about unsaved changes first.
    fn guard(&mut self, after: After, cx: &mut Cx) {
        self.after = Some(after);
        if self.changed {
            let q = format!("The picture {} has changed.\n\nDo you want to save the changes?", self.name());
            cx.dialog("changes", MessageBox::yes_no_cancel("Paint", &q));
        } else {
            self.go_on(cx);
        }
    }

    fn go_on(&mut self, cx: &mut Cx) {
        match self.after.take() {
            Some(After::Close) => cx.close(),
            Some(After::New) => *self = Paint { fore: self.fore, back: self.back, tool: self.tool, size: self.size, ..Paint::new(cx.sys) },
            Some(After::Open) => {
                let dir = self.dir(cx);
                cx.dialog("open", FileDialog::open(&dir, Filter::Pictures));
            }
            None => {}
        }
    }

    // ---- Drawing -----------------------------------------------------------

    fn draw_picture(&mut self, c: &mut Canvas, view: Rect) {
        let backdrop = Style::new().bg(c.theme.shadow);
        ui::well(c, view);
        c.fill(view, backdrop);
        // A shape in progress is drawn on a copy.
        let shape = self.stroke.as_ref().filter(|s| matches!(s.tool, Tool::Line | Tool::Box | Tool::Ellipse));
        let preview = shape.map(|s| {
            let mut p = self.pic.clone();
            self.draw_shape(&mut p, s);
            p
        });
        let pic = preview.as_ref().unwrap_or(&self.pic);
        let (ox, oy) = self.origin();
        let z = self.zoom;
        let (cw, ch) = (c.cell.0 as i32, c.cell.1 as i32);
        let shade = crate::theme::to_rgb(c.theme.shadow);
        let (pw, ph) = (pic.width() as i32, pic.height() as i32);
        let mut live = Vec::new();
        for ty in 0..div_up(view.h, TILE.1) {
            for tx in 0..div_up(view.w, TILE.0) {
                let (cols, rows) = (TILE.0.min(view.w - tx * TILE.0), TILE.1.min(view.h - ty * TILE.1));
                let (w, h) = (cols * cw, rows * ch);
                let (sx, sy) = (tx * TILE.0 * cw, ty * TILE.1 * ch);
                // Picture pixels under this tile.
                let (x0, y0) = (ox + sx / z, oy + sy / z);
                let (x1, y1) = ((ox + div_up(sx + w, z)).min(pw), (oy + div_up(sy + h, z)).min(ph));
                if x0 >= x1 || y0 >= y1 {
                    continue;
                }
                let mut hash = std::hash::DefaultHasher::new();
                for v in [w, h, z, x0, y0, sx % z, sy % z, x1, y1] {
                    hash.write_i32(v);
                }
                for y in y0..y1 {
                    let row = (y * pw) as usize * 4;
                    hash.write(&pic.as_raw()[row + x0 as usize * 4..row + x1 as usize * 4]);
                }
                live.push((tx, ty));
                self.tiles.entry((tx, ty)).or_default().show(c, view.x + tx * TILE.0, view.y + ty * TILE.1, hash.finish(), || {
                    RgbaImage::from_fn(w as u32, h as u32, |x, y| {
                        let (px, py) = (ox + (sx + x as i32) / z, oy + (sy + y as i32) / z);
                        if px < pw && py < ph { *pic.get_pixel(px as u32, py as u32) } else { Rgba([shade.0, shade.1, shade.2, 255]) }
                    })
                });
            }
        }
        self.tiles.retain(|k, _| live.contains(k));
    }

    fn draw_toolbox(&mut self, c: &mut Canvas, x: i32, y: i32) {
        let (bw, bh) = (BUTTON.0 * c.cell.0 as i32, BUTTON.1 * c.cell.1 as i32);
        let face = crate::theme::to_rgb(c.theme.face);
        let (tool, size) = (self.tool, self.size);
        let key = surface::hash(&(tool, size, face, bw, bh));
        self.toolbox.show(c, x, y, key, || {
            let face = [face.0, face.1, face.2];
            // Four rows of tools and two of brush sizes.
            let mut img = RgbaImage::new(bw as u32 * 2, bh as u32 * 6);
            let t = (bh / 36).max(1);
            let mut button = |i: i32, on: bool, art: &mut dyn FnMut(&mut RgbaImage, i32, i32)| {
                let (x, y) = (i % 2 * bw, i / 2 * bh);
                bevel(&mut img, x, y, bw, bh, t + 1, face);
                if on {
                    fill(&mut img, x, y, bw, bh, face.map(|v| (v as u32 * 5 / 8) as u8));
                    fill(&mut img, x + t + 1, y + t + 1, bw - t - 1, bh - t - 1, face.map(|v| v.saturating_add(32)));
                }
                art(&mut img, x + on as i32 * t, y + on as i32 * t);
            };
            let s = ((bw.min(bh) - 6) / 12).max(1);
            for (i, (k, _, art)) in TOOLS.iter().enumerate() {
                button(i as i32, *k == tool, &mut |img, x, y| {
                    bitmap(img, art, x + (bw - 12 * s) / 2, y + (bh - 12 * s) / 2, s, [0, 0, 0]);
                });
            }
            for (i, n) in SIZES.iter().enumerate() {
                button(8 + i as i32, i == size, &mut |img, x, y| {
                    dot(img, x + bw / 2, y + bh / 2, (n * 2).min(bh - 8).max(2), px(0));
                });
            }
            img
        });
    }

    /// Text version for terminals without images.
    fn draw_text_toolbox(&self, c: &mut Canvas, x: i32, y: i32) {
        for (i, (k, name, _)) in TOOLS.iter().enumerate() {
            let st = if *k == self.tool { c.theme.selected() } else { c.theme.face() };
            c.fill(Rect::new(x, y + i as i32, 8, 1), st);
            c.text_in(x, y + i as i32, 8, name, st);
        }
        for (i, n) in SIZES.iter().enumerate() {
            let st = if i == self.size { c.theme.selected() } else { c.theme.face() };
            c.text(x, y + 8 + i as i32, &format!("{n:>2} wide "), st);
        }
    }

    fn click_toolbox(&mut self, x: i32, y: i32, coarse: bool) {
        let i = if coarse {
            y
        } else if (0..BUTTON.0 * 2).contains(&x) {
            y / BUTTON.1 * 2 + x / BUTTON.0
        } else {
            return;
        };
        match i {
            0..=7 => self.tool = TOOLS[i as usize].0,
            8..=11 => self.size = i as usize - 8,
            _ => {}
        }
    }

    /// Palette colour at a cell, given the palette's top row.
    fn colour_at(x: i32, y: i32) -> Option<Px> {
        let col = (x - SIDE).div_euclid(3);
        ((0..14).contains(&col) && (0..PALETTE_H).contains(&y)).then(|| px(COLOURS[(y * 14 + col) as usize]))
    }
}

impl App for Paint {
    fn title(&self) -> String {
        format!("{}{} - Paint", if self.changed { "*" } else { "" }, self.name())
    }
    fn icon(&self) -> &'static str {
        "paint"
    }
    fn size(&self, _: &Sys) -> (i32, i32) {
        (SIDE + 64 + BAR_W + 1, TOP + 17 + PALETTE_H + 2)
    }
    fn min_size(&self) -> (i32, i32) {
        (SIDE + 42 + BAR_W, 17)
    }
    fn menu(&self) -> Vec<Menu> {
        vec![
            menu("&File", vec![
                item("&New", "new").keys("Ctrl+N"),
                item("&Open...", "open").keys("Ctrl+O"),
                item("&Save", "save").keys("Ctrl+S"),
                item("Save &As...", "saveas"),
                Item::Sep,
                item("Set as Desktop &Background", "background"),
                Item::Sep,
                item("E&xit", "exit"),
            ]),
            menu("&Edit", vec![
                item("&Undo", "undo").keys("Ctrl+Z").enabled(!self.undo.is_empty()),
                item("&Redo", "redo").keys("Ctrl+Y").enabled(!self.redo.is_empty()),
            ]),
            menu("&View", [1, 2, 4, 8].iter().map(|z| item(format!("&{z}00%"), "zoom").arg(*z).radio(self.zoom == *z as i32)).collect()),
            menu("&Image", vec![
                item("&Size...", "size"),
                item("Flip &Horizontally", "fliph"),
                item("Flip &Vertically", "flipv"),
                item("&Invert Colours", "invert").keys("Ctrl+I"),
                Item::Sep,
                item("&Clear", "clear"),
            ]),
            menu("&Help", vec![item("&How to Use Paint", "help")]),
        ]
    }
    fn status(&self) -> Option<String> {
        let tool = TOOLS.iter().find(|t| t.0 == self.tool).map_or("", |t| t.1);
        let at = self.at.map_or(String::new(), |(x, y)| format!("   {x}, {y}"));
        Some(format!(" {tool}   {} x {}   {}%{at}", self.pic.width(), self.pic.height(), self.zoom * 100))
    }
    fn draw(&mut self, c: &mut Canvas, r: Rect, _: bool) {
        let t = c.theme;
        self.cell = c.cell;
        c.fill(r, t.face());
        let v = Self::view(r.w, r.h);
        self.scroll_to(self.left, v);
        self.draw_picture(c, Rect::new(r.x + v.x, r.y + v.y, v.w, v.h));
        self.bar.draw(c, Rect::new(r.x + v.right(), r.y + v.y, BAR_W, v.h), self.rows(), v.h as usize);
        if c.coarse {
            self.draw_text_toolbox(c, r.x + 1, r.y + TOP);
        } else {
            self.draw_toolbox(c, r.x + 1, r.y + TOP);
        }
        let solid = |p: Px| Style::new().bg(Color::Rgb(p[0], p[1], p[2]));
        let y = r.bottom() - PALETTE_H - 1;
        let pal = Rect::new(r.x + SIDE, y, 14 * 3, PALETTE_H);
        ui::well(c, pal);
        for (i, v) in COLOURS.iter().enumerate() {
            let i = i as i32;
            c.fill(Rect::new(pal.x + i % 14 * 3, pal.y + i / 14, 3, 1), solid(px(*v)));
        }
        // The two current colours, one behind the other.
        let now = Rect::new(r.x + 1, y, 8, PALETTE_H);
        ui::well(c, now);
        c.fill(now, solid(self.back));
        c.fill(Rect::new(now.x, now.y, 5, 1), solid(self.fore));
    }
    fn event(&mut self, ev: &Event, cx: &mut Cx) {
        let v = Self::view(cx.area.w, cx.area.h);
        let m = match ev {
            Event::Mouse(m) => m,
            Event::Key(k) => {
                let step = |z: i32| (32 / z).max(1);
                match k.code {
                    _ if k.is_ctrl('n') => self.command(&Cmd("new", 0), cx),
                    _ if k.is_ctrl('o') => self.command(&Cmd("open", 0), cx),
                    _ if k.is_ctrl('s') => self.command(&Cmd("save", 0), cx),
                    _ if k.is_ctrl('i') => self.command(&Cmd("invert", 0), cx),
                    _ if k.is_ctrl('z') => self.step_back(!k.mods.shift),
                    _ if k.is_ctrl('y') => self.step_back(false),
                    KeyCode::Esc => {
                        // Gives up the stroke in progress.
                        if self.stroke.take().is_some()
                            && let Some(p) = self.undo.pop()
                        {
                            self.pic = p;
                        }
                    }
                    KeyCode::Left => self.scroll_to(self.left - step(self.zoom), v),
                    KeyCode::Right => self.scroll_to(self.left + step(self.zoom), v),
                    KeyCode::Up => self.bar.by(-1, self.rows(), v.h as usize),
                    KeyCode::Down => self.bar.by(1, self.rows(), v.h as usize),
                    KeyCode::Char('+' | '=') if self.zoom < 8 => self.set_zoom(self.zoom * 2, v),
                    KeyCode::Char('-') if self.zoom > 1 => self.set_zoom(self.zoom / 2, v),
                    _ => {}
                }
                return;
            }
            Event::Paste(_) => return,
        };
        let (total, page) = (self.rows(), v.h as usize);
        if self.stroke.is_none() && self.bar.mouse(m, Rect::new(v.right(), v.y, BAR_W, v.h), total, page) {
            return;
        }
        let inside = v.contains(m.x, m.y);
        self.at = inside.then(|| self.to_picture(m)).filter(|(x, y)| *x < self.pic.width() as i32 && *y < self.pic.height() as i32);
        match m.kind {
            MouseKind::Down(Button::Middle) if inside => self.pan = Some((m.px, m.py)),
            MouseKind::Drag(Button::Middle) => {
                if let Some((x, y)) = self.pan {
                    let rows = (y - m.py) / self.cell.1 as i32;
                    self.scroll_to(self.left + (x - m.px) / self.zoom, v);
                    self.bar.by(rows, total, page);
                    self.pan = Some((m.px, y - rows * self.cell.1 as i32));
                }
            }
            MouseKind::Up(Button::Middle) => self.pan = None,
            MouseKind::Down(b) if inside && self.stroke.is_none() => self.begin(m, b),
            MouseKind::Down(b) => {
                let y = m.y - (cx.area.h - PALETTE_H - 1);
                if let Some(p) = Self::colour_at(m.x, y) {
                    if b == Button::Right { self.back = p } else { self.fore = p }
                } else if m.x >= 1 && m.x < SIDE - 1 && m.y >= TOP && y < -1 {
                    self.click_toolbox(m.x - 1, m.y - TOP, cx.sys.coarse);
                }
            }
            MouseKind::Drag(b) if self.stroke.as_ref().is_some_and(|s| s.button == b) => {
                let mut to = self.to_picture(m);
                // Shift keeps shapes regular.
                if let Some(s) = self.stroke.as_ref().filter(|_| m.mods.shift) {
                    let (dx, dy) = (to.0 - s.from.0, to.1 - s.from.1);
                    let n = dx.abs().max(dy.abs());
                    match s.tool {
                        Tool::Box | Tool::Ellipse => to = (s.from.0 + n * dx.signum(), s.from.1 + n * dy.signum()),
                        Tool::Line if dx.abs() > 2 * dy.abs() => to.1 = s.from.1,
                        Tool::Line if dy.abs() > 2 * dx.abs() => to.0 = s.from.0,
                        Tool::Line => to = (s.from.0 + n * dx.signum(), s.from.1 + n * dy.signum()),
                        _ => {}
                    }
                }
                self.follow(to);
            }
            MouseKind::Up(b) if self.stroke.as_ref().is_some_and(|s| s.button == b) => self.finish(),
            MouseKind::Wheel(d) if m.mods.shift => self.scroll_to(self.left + d * 48 / self.zoom, v),
            MouseKind::Wheel(d) => self.bar.by(d * 2, total, page),
            _ => {}
        }
    }
    fn command(&mut self, cmd: &Cmd, cx: &mut Cx) {
        let v = Self::view(cx.area.w, cx.area.h);
        match cmd.0 {
            "new" => self.guard(After::New, cx),
            "open" => self.guard(After::Open, cx),
            "save" => self.save(cx),
            "saveas" => self.save_as(cx),
            "exit" => self.guard(After::Close, cx),
            "undo" => self.step_back(true),
            "redo" => self.step_back(false),
            "zoom" => self.set_zoom(cmd.1 as i32, v),
            "size" => {
                let now = format!("{} x {}", self.pic.width(), self.pic.height());
                cx.dialog("size", InputBox::new("Picture Size", "paint", "Width x height in pixels:", &now));
            }
            "fliph" | "flipv" => {
                self.remember();
                if cmd.0 == "fliph" {
                    imageops::flip_horizontal_in_place(&mut self.pic);
                } else {
                    imageops::flip_vertical_in_place(&mut self.pic);
                }
            }
            "invert" => {
                self.remember();
                self.pic.pixels_mut().for_each(|p| (0..3).for_each(|i| p[i] = 255 - p[i]));
            }
            "clear" => {
                self.remember();
                let back = self.back;
                self.pic.pixels_mut().for_each(|p| *p = back);
            }
            "background" => match self.path.clone().filter(|_| !self.changed) {
                Some(path) => {
                    cx.sys.cfg.background = Background::File { path, fit: Fit::Fill };
                    cx.out.push(Action::ConfigChanged);
                }
                None => cx.dialog("", MessageBox::info("Paint", "Save the picture first. Then it can be used as the desktop background.").with_icon("paint")),
            },
            "help" => cx.dialog(
                "",
                MessageBox::info(
                    "How to Use Paint",
                    "The left button paints with the front colour, the right button with the back colour. Pick both from the palette the same way.\n\n\
                     Shift keeps lines straight, and rectangles and ellipses even.\n\
                     Wheel and arrows scroll, Shift+wheel scrolls sideways.\n\
                     + and - zoom. Esc gives up a stroke.",
                )
                .with_icon("paint"),
            ),
            _ => {}
        }
    }
    fn answer(&mut self, tag: &'static str, a: Answer, cx: &mut Cx) {
        match (tag, a) {
            ("changes", Answer::Yes) => self.save(cx),
            ("changes", Answer::No) => self.go_on(cx),
            ("changes", _) => self.after = None,
            ("save", Answer::Path(p)) => {
                if self.write(p, cx) {
                    self.go_on(cx);
                }
            }
            ("save", _) => self.after = None,
            ("open", Answer::Path(p)) => match Paint::open(&p, cx.sys) {
                Ok(n) => *self = Paint { tool: self.tool, size: self.size, fore: self.fore, back: self.back, ..n },
                Err(e) => cx.error("Paint", &format!("{} could not be opened.\n{e}", files::name_of(&p))),
            },
            ("size", Answer::Text(t)) => match parse_size(&t) {
                Some((w, h)) if (w, h) != self.pic.dimensions() => {
                    self.remember();
                    let mut p = RgbaImage::from_pixel(w, h, self.back);
                    imageops::replace(&mut p, &self.pic, 0, 0);
                    self.pic = p;
                }
                Some(_) => {}
                None => cx.error("Paint", &format!("Type a size such as 320 x 200. Each side can be up to {MAX_SIDE} pixels.")),
            },
            _ => {}
        }
    }
    fn can_close(&mut self, cx: &mut Cx) -> bool {
        if self.changed {
            self.guard(After::Close, cx);
            return false;
        }
        true
    }
    fn unsaved(&self) -> Option<String> {
        self.changed.then(|| format!("Paint: changes to {}", self.name()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::input::{Key, Mods};

    const AREA: Rect = Rect::new(0, 0, 78, 22);

    fn send(p: &mut Paint, sys: &mut Sys, ev: Event) -> Vec<Action> {
        let mut out = Vec::new();
        p.event(&ev, &mut Cx { sys, win: 1, area: AREA, out: &mut out });
        out
    }

    /// Mouse event at a picture pixel, at 100% and unscrolled.
    fn at(kind: MouseKind, x: i32, y: i32) -> Event {
        let (px, py) = (SIDE * 8 + x, TOP * 16 + y);
        Event::Mouse(Mouse { kind, x: px.div_euclid(8), y: py.div_euclid(16), px, py, mods: Mods::NONE, clicks: 1 })
    }

    fn drag(p: &mut Paint, sys: &mut Sys, a: (i32, i32), b: (i32, i32)) {
        for (k, q) in [(MouseKind::Down(Button::Left), a), (MouseKind::Drag(Button::Left), b), (MouseKind::Up(Button::Left), b)] {
            send(p, sys, at(k, q.0, q.1));
        }
    }

    fn ink(p: &Paint) -> usize {
        p.pic.pixels().filter(|q| **q != px(0xffffff)).count()
    }

    #[test]
    fn pencil_fill_undo_and_redo() {
        let mut sys = Sys::for_test("paint-basic");
        let mut p = Paint::new(&sys);
        drag(&mut p, &mut sys, (10, 10), (30, 10));
        assert_eq!(ink(&p), 21);
        // A closed box, filled inside only.
        p.tool = Tool::Box;
        drag(&mut p, &mut sys, (50, 50), (60, 60));
        let outline = ink(&p) - 21;
        assert_eq!(outline, 40);
        p.tool = Tool::Fill;
        p.fore = px(0xff0000);
        send(&mut p, &mut sys, at(MouseKind::Down(Button::Left), 55, 55));
        assert_eq!(p.pic.pixels().filter(|q| **q == px(0xff0000)).count(), 81);
        for left in [61, 21, 0] {
            p.step_back(true);
            assert_eq!(ink(&p), left);
        }
        p.step_back(true);
        (0..3).for_each(|_| p.step_back(false));
        assert_eq!(ink(&p), 61 + 81);
    }

    #[test]
    fn shapes_stay_inside_the_picture_and_escape_cancels() {
        let mut sys = Sys::for_test("paint-edge");
        let mut p = Paint::new(&sys);
        for tool in [Tool::Pencil, Tool::Brush, Tool::Eraser, Tool::Line, Tool::Box, Tool::Ellipse] {
            p.tool = tool;
            p.size = 3;
            drag(&mut p, &mut sys, (5, 5), (-300, 900));
        }
        let before = p.pic.clone();
        p.tool = Tool::Brush;
        send(&mut p, &mut sys, at(MouseKind::Down(Button::Left), 40, 40));
        send(&mut p, &mut sys, at(MouseKind::Drag(Button::Left), 80, 40));
        assert!(p.pic != before);
        send(&mut p, &mut sys, Event::Key(Key::plain(KeyCode::Esc)));
        assert!(p.pic == before && p.stroke.is_none());
    }

    #[test]
    fn saves_and_opens_files() {
        let mut sys = Sys::for_test("paint-files");
        let dir = sys.paths.home.clone();
        let mut p = Paint::new(&sys);
        drag(&mut p, &mut sys, (3, 4), (90, 40));
        assert!(p.unsaved().is_some());
        for name in ["a.png", "b.bmp", "c.jpg"] {
            let path = dir.join(name);
            let mut out = Vec::new();
            assert!(p.write(path.clone(), &mut Cx { sys: &mut sys, win: 1, area: AREA, out: &mut out }), "{name}");
            let q = Paint::open(&path, &sys).unwrap();
            assert_eq!(q.pic.dimensions(), p.pic.dimensions());
            assert!(name == "c.jpg" || q.pic == p.pic, "{name}");
        }
        assert!(p.unsaved().is_none());
        std::fs::write(dir.join("bad.png"), "nope").unwrap();
        assert!(Paint::open(&dir.join("bad.png"), &sys).is_err());
    }

    #[test]
    fn sizes_are_checked() {
        assert_eq!(parse_size("320 x 200"), Some((320, 200)));
        assert_eq!(parse_size("320x200px"), Some((320, 200)));
        for bad in ["", "320", "0x5", "9999x10", "1x2x3", "99999999999x1"] {
            assert_eq!(parse_size(bad), None, "{bad}");
        }
    }

    #[test]
    fn only_changed_tiles_are_sent_again() {
        let mut sys = Sys::for_test("paint-tiles");
        let mut p = Paint::new(&sys);
        let mut c = Canvas::new(AREA.w, AREA.h, (8, 16));
        p.draw(&mut c, AREA, true);
        c.begin(AREA.w, AREA.h, (8, 16));
        c.images.freed.clear();
        drag(&mut p, &mut sys, (3, 3), (9, 3));
        p.draw(&mut c, AREA, true);
        assert_eq!(c.images.freed.len(), 1);
    }
}
