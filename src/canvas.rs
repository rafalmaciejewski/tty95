//! What every part of the desktop draws on: a grid of text cells, plus a stack
//! of images per cell. Drawing text into a cell hides the images under it, so
//! painting back to front gives correct overlap without help from the terminal.

use crate::geom::Rect;
use crate::theme::{STANDARD, Theme};
use image::RgbaImage;
use ratatui::{buffer::Buffer, layout::Rect as BufRect, style::Style};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use unicode_width::UnicodeWidthChar;

pub type ImgId = u32;

/// Images known to the renderer. An id's pixels never change: new content gets
/// a new id, so the terminal can cache by id.
#[derive(Default)]
pub struct Images {
    next: ImgId,
    map: HashMap<ImgId, Rc<RgbaImage>>,
    cache: HashMap<String, ImgId>,
    slots: HashMap<String, String>,
    /// Ids the terminal may forget.
    pub freed: Vec<ImgId>,
}

impl Images {
    pub fn add(&mut self, img: RgbaImage) -> ImgId {
        self.next += 1;
        self.map.insert(self.next, Rc::new(img));
        self.next
    }

    pub fn cached(&mut self, key: &str, make: impl FnOnce() -> RgbaImage) -> ImgId {
        if let Some(id) = self.cache.get(key) {
            return *id;
        }
        let id = self.add(make());
        self.cache.insert(key.to_string(), id);
        id
    }

    pub fn get(&self, id: ImgId) -> Option<Rc<RgbaImage>> {
        self.map.get(&id).cloned()
    }

    pub fn free(&mut self, id: ImgId) {
        if self.map.remove(&id).is_some() {
            self.freed.push(id);
        }
    }

    /// Like `cached`, but a new key replaces the slot's previous image. For
    /// large pictures of which only one at a time is of use.
    pub fn cached_slot(&mut self, slot: &str, key: &str, make: impl FnOnce() -> RgbaImage) -> ImgId {
        if let Some(old) = self.slots.insert(slot.to_string(), key.to_string())
            && old != key
            && let Some(id) = self.cache.remove(&old)
        {
            self.free(id);
        }
        self.cached(key, make)
    }

    /// Frees the picture of a slot that is no longer needed.
    pub fn free_slot(&mut self, slot: &str) {
        if let Some(id) = self.slots.remove(slot).and_then(|key| self.cache.remove(&key)) {
            self.free(id);
        }
    }

    /// Frees images that belong to nobody: not cached, and not drawn in the
    /// last frame. Windows that closed or are minimized leave these behind.
    fn sweep(&mut self, drawn: &[Layer]) {
        let used: HashSet<ImgId> = self.cache.values().copied().chain(drawn.iter().map(|l| l.img)).collect();
        let idle: Vec<ImgId> = self.map.keys().filter(|id| !used.contains(id)).copied().collect();
        idle.into_iter().for_each(|id| self.free(id));
    }

    /// Drops everything made by `cached`, e.g. when the cell size changes.
    pub fn clear_cache(&mut self) {
        let ids: Vec<ImgId> = self.cache.drain().map(|(_, id)| id).collect();
        ids.into_iter().for_each(|id| self.free(id));
    }
}

/// One image drawn this frame. Its pixels are exactly `w` x `h` cells large.
#[derive(Clone, Copy, Debug)]
pub struct Layer {
    pub img: ImgId,
    pub x: i32,
    pub y: i32,
}

/// Deepest stack of overlapping images kept per cell.
pub const MAX_DEPTH: usize = 6;

#[derive(Clone, Copy, Default)]
pub struct Stack {
    len: u8,
    items: [u16; MAX_DEPTH],
}

impl Stack {
    pub fn of(layer: u16) -> Stack {
        let mut s = Stack::default();
        s.push(layer);
        s
    }
    fn push(&mut self, layer: u16) {
        if self.len as usize == MAX_DEPTH {
            self.items.copy_within(1.., 0);
            self.len -= 1;
        }
        self.items[self.len as usize] = layer;
        self.len += 1;
    }
    pub fn layers(&self) -> &[u16] {
        &self.items[..self.len as usize]
    }
}

pub struct Canvas {
    pub buf: Buffer,
    pub stacks: Vec<Stack>,
    pub layers: Vec<Layer>,
    pub images: Images,
    pub theme: Theme,
    /// Size of a cell in pixels.
    pub cell: (u32, u32),
    /// Images are drawn as half blocks, so they need more cells to be readable.
    pub coarse: bool,
    /// Text cursor, if one should be shown.
    pub cursor: Option<(i32, i32)>,
    clip: Rect,
}

impl Canvas {
    pub fn new(w: i32, h: i32, cell: (u32, u32)) -> Canvas {
        let mut c = Canvas {
            buf: Buffer::empty(BufRect::ZERO),
            stacks: Vec::new(),
            layers: Vec::new(),
            images: Images::default(),
            theme: STANDARD,
            cell,
            coarse: false,
            cursor: None,
            clip: Rect::default(),
        };
        c.begin(w, h, cell);
        c
    }

    /// Clears the canvas for a new frame.
    pub fn begin(&mut self, w: i32, h: i32, cell: (u32, u32)) {
        let area = BufRect::new(0, 0, w.max(1) as u16, h.max(1) as u16);
        if self.buf.area != area {
            self.buf = Buffer::empty(area);
        } else {
            self.buf.reset();
        }
        self.images.sweep(&self.layers);
        if cell != self.cell {
            self.cell = cell;
            self.images.clear_cache();
        }
        self.stacks.clear();
        self.stacks.resize(area.area() as usize, Stack::default());
        self.layers.clear();
        self.cursor = None;
        self.clip = self.bounds();
    }

    pub fn bounds(&self) -> Rect {
        Rect::new(0, 0, self.buf.area.width as i32, self.buf.area.height as i32)
    }

    /// Runs `f` with drawing limited to `r` (and to any outer clip).
    pub fn clipped<T>(&mut self, r: Rect, f: impl FnOnce(&mut Canvas) -> T) -> T {
        let old = self.clip;
        self.clip = old.intersect(&r);
        let out = f(self);
        self.clip = old;
        out
    }

    pub fn index(&self, x: i32, y: i32) -> usize {
        y as usize * self.buf.area.width as usize + x as usize
    }

    /// Draws one character. A wide character also takes the next cell.
    pub fn put(&mut self, x: i32, y: i32, ch: char, style: Style) {
        if !self.clip.contains(x, y) {
            return;
        }
        let wide = ch.width() == Some(2);
        let ch = if ch.width().unwrap_or(0) == 0 || (wide && !self.clip.contains(x + 1, y)) {
            ' '
        } else {
            ch
        };
        self.split_wide(x, y);
        self.set(x, y, ch, style);
        if wide && ch != ' ' {
            self.set(x + 1, y, ' ', style);
        }
    }

    fn set(&mut self, x: i32, y: i32, ch: char, style: Style) {
        let i = self.index(x, y);
        self.stacks[i] = Stack::default();
        let cell = &mut self.buf.content[i];
        cell.reset();
        cell.set_char(ch).set_style(style);
    }

    /// Blanks the other half of a wide character about to be overwritten.
    fn split_wide(&mut self, x: i32, y: i32) {
        let is_wide = |s: &str| s.chars().next().and_then(|c| c.width()) == Some(2);
        let i = self.index(x, y);
        if x > 0 && is_wide(self.buf.content[i - 1].symbol()) {
            self.buf.content[i - 1].set_char(' ');
        }
    }

    /// Draws text and returns the column after it.
    pub fn text(&mut self, x: i32, y: i32, s: &str, style: Style) -> i32 {
        let mut x = x;
        let mut last = None;
        for ch in s.chars() {
            let w = ch.width().unwrap_or(0) as i32;
            if w > 0 {
                self.put(x, y, ch, style);
                last = Some(x);
                x += w;
            } else if let Some(at) = last {
                self.join(at, y, ch);
            }
        }
        x
    }

    /// Adds an accent or another mark without a width of its own to the
    /// character already in a cell. File names on a Mac are full of these.
    pub fn join(&mut self, x: i32, y: i32, mark: char) {
        // Characters that only steer the layout stay out: they could reorder
        // or widen the rest of the line.
        let steers = matches!(mark, '\u{ad}' | '\u{61c}' | '\u{180b}'..='\u{180e}' | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{e0000}'..='\u{e0fff}');
        if steers || mark.is_control() || !self.clip.contains(x, y) {
            return;
        }
        let i = self.index(x, y);
        let cell = &mut self.buf.content[i];
        let joined = format!("{}{mark}", cell.symbol());
        cell.set_symbol(&joined);
    }

    /// Draws text cut to `w` columns, ending in "…" when it does not fit.
    pub fn text_in(&mut self, x: i32, y: i32, w: i32, s: &str, style: Style) -> i32 {
        let s = ellipsis(s, w);
        self.text(x, y, &s, style)
    }

    pub fn text_centred(&mut self, r: Rect, s: &str, style: Style) {
        let s = ellipsis(s, r.w);
        self.text(r.x + (r.w - text_width(&s)) / 2, r.y + r.h / 2, &s, style);
    }

    pub fn fill(&mut self, r: Rect, style: Style) {
        self.fill_char(r, ' ', style);
    }

    pub fn fill_char(&mut self, r: Rect, ch: char, style: Style) {
        let r = r.intersect(&self.clip);
        for y in r.y..r.bottom() {
            for x in r.x..r.right() {
                self.put(x, y, ch, style);
            }
        }
    }

    /// Recolours cells without touching their text or images.
    pub fn restyle(&mut self, r: Rect, style: Style) {
        let r = r.intersect(&self.clip);
        for y in r.y..r.bottom() {
            for x in r.x..r.right() {
                let i = self.index(x, y);
                self.buf.content[i].set_style(style);
            }
        }
    }

    /// Like `image`, for pictures without any see-through part. Whatever is
    /// below is dropped, so the terminal does not have to draw it.
    pub fn opaque_image(&mut self, id: ImgId, x: i32, y: i32) {
        let Some(img) = self.images.get(id) else { return };
        let r = Rect::new(x, y, (img.width() / self.cell.0.max(1)) as i32, (img.height() / self.cell.1.max(1)) as i32);
        self.fill(r, Style::new());
        self.image(id, x, y);
    }

    /// Draws an image whose pixels fill whole cells. Text already in those
    /// cells stays, but callers should leave them blank.
    pub fn image(&mut self, id: ImgId, x: i32, y: i32) {
        let Some(img) = self.images.get(id) else { return };
        let w = (img.width() / self.cell.0.max(1)) as i32;
        let h = (img.height() / self.cell.1.max(1)) as i32;
        let r = Rect::new(x, y, w, h).intersect(&self.clip);
        if r.is_empty() || self.layers.len() >= u16::MAX as usize {
            return;
        }
        let n = self.layers.len() as u16;
        self.layers.push(Layer { img: id, x, y });
        for cy in r.y..r.bottom() {
            for cx in r.x..r.right() {
                let i = self.index(cx, cy);
                self.stacks[i].push(n);
            }
        }
    }
}

pub fn text_width(s: &str) -> i32 {
    s.chars().map(|c| c.width().unwrap_or(0) as i32).sum()
}

pub fn ellipsis(s: &str, w: i32) -> String {
    if text_width(s) <= w {
        return s.to_string();
    }
    let mut out = String::new();
    let mut used = 1;
    for ch in s.chars() {
        let cw = ch.width().unwrap_or(0) as i32;
        if used + cw > w {
            break;
        }
        used += cw;
        out.push(ch);
    }
    if w > 0 {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canvas() -> Canvas {
        Canvas::new(20, 6, (2, 4))
    }

    #[test]
    fn text_hides_images_below_it() {
        let mut c = canvas();
        let id = c.images.add(RgbaImage::new(2 * 4, 4 * 2));
        c.image(id, 1, 1);
        let at = |c: &Canvas, x, y| c.stacks[c.index(x, y)].layers().len();
        assert_eq!((at(&c, 1, 1), at(&c, 4, 2), at(&c, 5, 2)), (1, 1, 0));
        c.fill(Rect::new(3, 0, 5, 6), Style::new());
        assert_eq!((at(&c, 2, 1), at(&c, 3, 1)), (1, 0));
        c.image(id, 2, 1);
        assert_eq!((at(&c, 2, 1), at(&c, 3, 1)), (2, 1));
    }

    #[test]
    fn drawing_off_screen_is_clipped() {
        let mut c = canvas();
        c.text(-2, 0, "hello", Style::new());
        c.fill(Rect::new(18, 4, 10, 10), Style::new());
        assert_eq!(c.buf.content[0].symbol(), "l");
        let id = c.images.add(RgbaImage::new(2 * 40, 4 * 40));
        c.image(id, -5, -5);
        assert_eq!(c.stacks[c.index(19, 5)].layers().len(), 1);
    }

    #[test]
    fn covering_half_a_wide_char_blanks_the_other_half() {
        let mut c = canvas();
        c.text(0, 0, "漢字", Style::new());
        c.put(1, 0, 'x', Style::new());
        assert_eq!(c.buf.content[0].symbol(), " ");
        assert_eq!(c.buf.content[1].symbol(), "x");
        assert_eq!(c.buf.content[2].symbol(), "字");
    }

    #[test]
    fn accents_join_the_letter_before_them() {
        let mut c = canvas();
        // "é" and "が" as a Mac writes them in file names, and a character
        // that would turn the text around.
        assert_eq!(c.text(0, 0, "e\u{301}x\u{202e}か\u{3099}", Style::new()), 4);
        let cells: Vec<&str> = c.buf.content[..4].iter().map(|c| c.symbol()).collect();
        assert_eq!(cells, ["e\u{301}", "x", "か\u{3099}", " "]);
    }

    #[test]
    fn ellipsis_fits_width() {
        assert_eq!(ellipsis("hello", 5), "hello");
        assert_eq!(ellipsis("hello!", 5), "hell…");
        assert_eq!(ellipsis("漢字漢字", 5), "漢字…");
        assert_eq!(ellipsis("abc", 0), "");
    }
}
