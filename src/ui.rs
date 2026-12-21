//! Widgets shared by every window: bevels, buttons, text fields, lists and
//! scroll bars. Bevel lines are thin block glyphs in the cells around a
//! control, so a one-row button still looks raised.

use crate::app::Mouse;
use crate::canvas::{Canvas, text_width};
use crate::geom::Rect;
use crate::sys::Clipboard;
use crate::term::input::{Button, Key, KeyCode, MouseKind};
use ratatui::style::{Color, Modifier, Style};

/// Draws a label where "&F" marks the shortcut letter, which is underlined.
pub fn label(c: &mut Canvas, x: i32, y: i32, s: &str, style: Style) -> i32 {
    let mut x = x;
    let mut hot = false;
    for ch in s.chars() {
        if ch == '&' && !hot {
            hot = true;
            continue;
        }
        let st = if hot { style.add_modifier(Modifier::UNDERLINED) } else { style };
        x = c.text(x, y, ch.encode_utf8(&mut [0; 4]), st);
        hot = false;
    }
    x
}

pub fn label_width(s: &str) -> i32 {
    text_width(&plain(s))
}

/// The label without its shortcut marker.
pub fn plain(s: &str) -> String {
    s.replacen('&', "", 1)
}

pub fn hotkey(s: &str) -> Option<char> {
    let i = s.find('&')?;
    s[i + 1..].chars().next().map(|c| c.to_ascii_lowercase())
}

/// Border drawn in the outermost cells of `r`.
pub fn frame(c: &mut Canvas, r: Rect, light: Color, dark: Color, bg: Color) {
    let (l, d) = (Style::new().fg(light).bg(bg), Style::new().fg(dark).bg(bg));
    for x in r.x + 1..r.right() - 1 {
        c.put(x, r.y, '▔', l);
        c.put(x, r.bottom() - 1, '▁', d);
    }
    for y in r.y + 1..r.bottom() - 1 {
        c.put(r.x, y, '▏', l);
        c.put(r.right() - 1, y, '▕', d);
    }
    c.put(r.x, r.y, '🭽', l);
    // A cell has one ink colour. Where a light and a dark edge meet, draw only
    // the side, or one of them would show the wrong colour.
    let (tr, bl) = if light == dark { ('🭾', '🭼') } else { ('▕', '▏') };
    c.put(r.right() - 1, r.y, tr, d);
    c.put(r.x, r.bottom() - 1, bl, l);
    c.put(r.right() - 1, r.bottom() - 1, '🭿', d);
}

/// Raised panel: filled face with a border inside its edge.
pub fn panel(c: &mut Canvas, r: Rect) {
    let t = c.theme;
    c.fill(r, t.face());
    frame(c, r, t.light, t.dark, t.face);
}

/// Lines in the cells just outside `r`: upper-left in one colour, lower-right
/// in the other.
fn outline(c: &mut Canvas, r: Rect, upper: Color, lower: Color) {
    let bg = c.theme.face;
    let (u, l) = (Style::new().fg(upper).bg(bg), Style::new().fg(lower).bg(bg));
    for x in r.x..r.right() {
        c.put(x, r.y - 1, '▁', u);
        c.put(x, r.bottom(), '▔', l);
    }
    for y in r.y..r.bottom() {
        c.put(r.x - 1, y, '▕', u);
        c.put(r.right(), y, '▏', l);
    }
}

/// Makes `r` look sunken into the surrounding face.
pub fn well(c: &mut Canvas, r: Rect) {
    let t = c.theme;
    outline(c, r, t.shadow, t.light);
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Look {
    pub pressed: bool,
    pub focused: bool,
    pub disabled: bool,
}

/// A one-row button. It uses the rows above and below `r` for its edges.
pub fn button(c: &mut Canvas, r: Rect, text: &str, look: Look) {
    let t = c.theme;
    c.fill(r, t.face());
    let (u, l) = if look.pressed { (t.dark, t.light) } else { (t.light, t.dark) };
    let (us, ls) = (Style::new().fg(u).bg(t.face), Style::new().fg(l).bg(t.face));
    for x in r.x..r.right() {
        c.put(x, r.y - 1, '▁', us);
        c.put(x, r.bottom(), '▔', ls);
    }
    for y in r.y..r.bottom() {
        c.put(r.x, y, '▏', us);
        c.put(r.right() - 1, y, '▕', ls);
    }
    let st = if look.disabled { t.greyed() } else { t.face() };
    let w = label_width(text);
    let x = r.x + (r.w - w) / 2;
    label(c, x, r.y + r.h / 2, text, st);
    if look.focused && r.w >= w + 4 {
        let dots = Style::new().fg(t.shadow).bg(t.face);
        c.put(x - 1, r.y, '┊', dots);
        c.put(x + w, r.y, '┊', dots);
    }
}

/// A row of push buttons with keyboard focus and press-then-release clicks.
pub struct Buttons {
    pub labels: Vec<&'static str>,
    pub focus: usize,
    pub active: bool,
    pressed: Option<usize>,
    rects: Vec<Rect>,
}

impl Buttons {
    pub fn new(labels: &[&'static str]) -> Buttons {
        Buttons { labels: labels.to_vec(), focus: 0, active: true, pressed: None, rects: Vec::new() }
    }

    pub fn width(&self) -> i32 {
        self.labels.iter().map(|l| (label_width(l) + 6).max(11) + 2).sum::<i32>() - 2
    }

    /// Lays the buttons out from `x`, `y` to the right, or downwards.
    pub fn draw(&mut self, c: &mut Canvas, x: i32, y: i32, column: bool, focused: bool) {
        self.rects.clear();
        let widest = self.labels.iter().map(|l| (label_width(l) + 6).max(11)).max().unwrap_or(0);
        let (mut x, mut y) = (x, y);
        for (i, l) in self.labels.iter().enumerate() {
            let w = if column { widest } else { (label_width(l) + 6).max(11) };
            let r = Rect::new(x, y, w, 1);
            button(c, r, l, Look {
                pressed: self.pressed == Some(i),
                focused: focused && self.active && self.focus == i,
                disabled: false,
            });
            self.rects.push(r);
            if column { y += 2 } else { x += w + 2 }
        }
    }

    /// Returns the index of a button that was clicked. Coordinates must be in
    /// the same space as `draw`.
    pub fn mouse(&mut self, kind: MouseKind, x: i32, y: i32) -> Option<usize> {
        let over = self.rects.iter().position(|r| r.contains(x, y));
        match kind {
            MouseKind::Down(Button::Left) => {
                self.pressed = over;
                if let Some(i) = over {
                    self.focus = i;
                    self.active = true;
                }
                None
            }
            MouseKind::Up(Button::Left) => {
                let was = self.pressed.take();
                over.filter(|_| was == over)
            }
            _ => None,
        }
    }

    /// Enter and Space press the focused button, arrows and Tab move, and a
    /// shortcut letter presses its button.
    pub fn key(&mut self, k: &Key) -> Option<usize> {
        let n = self.labels.len();
        match k.code {
            KeyCode::Enter | KeyCode::Char(' ') => return Some(self.focus),
            KeyCode::Tab if k.mods.shift => self.focus = (self.focus + n - 1) % n,
            KeyCode::Left | KeyCode::Up => self.focus = (self.focus + n - 1) % n,
            KeyCode::Tab | KeyCode::Right | KeyCode::Down => self.focus = (self.focus + 1) % n,
            KeyCode::Char(ch) => {
                return self.labels.iter().position(|l| hotkey(l) == Some(ch.to_ascii_lowercase()));
            }
            _ => {}
        }
        None
    }
}

pub fn radio(c: &mut Canvas, x: i32, y: i32, on: bool, text: &str, focused: bool) {
    let t = c.theme;
    c.text(x, y, if on { "(•)" } else { "( )" }, t.field());
    let st = if focused { t.face().add_modifier(Modifier::BOLD) } else { t.face() };
    label(c, x + 4, y, text, st);
}

/// Vertical scroll bar, two columns wide.
#[derive(Default)]
pub struct ScrollBar {
    pub pos: usize,
    grab: Option<i32>,
}

pub const BAR_W: i32 = 2;

impl ScrollBar {
    pub fn max(total: usize, page: usize) -> usize {
        total.saturating_sub(page)
    }

    pub fn clamp(&mut self, total: usize, page: usize) {
        self.pos = self.pos.min(Self::max(total, page));
    }

    pub fn by(&mut self, delta: i32, total: usize, page: usize) {
        self.pos = (self.pos as i64 + delta as i64).clamp(0, Self::max(total, page) as i64) as usize;
    }

    /// Scrolls the least amount that makes `line` visible.
    pub fn reveal(&mut self, line: usize, page: usize) {
        if line < self.pos {
            self.pos = line;
        } else if line >= self.pos + page.max(1) {
            self.pos = line + 1 - page.max(1);
        }
    }

    /// Row offset and height of the thumb inside the track.
    fn thumb(&self, track: i32, total: usize, page: usize) -> Option<(i32, i32)> {
        let max = Self::max(total, page);
        if max == 0 || track < 1 {
            return None;
        }
        let h = ((track as i64 * page as i64 / total as i64) as i32).clamp(1, track);
        let y = ((track - h) as i64 * self.pos.min(max) as i64 / max as i64) as i32;
        Some((y, h))
    }

    pub fn draw(&self, c: &mut Canvas, r: Rect, total: usize, page: usize) {
        let t = c.theme;
        let on = Self::max(total, page) > 0;
        let track = Style::new().fg(t.light).bg(t.face);
        c.fill_char(r, '▒', track);
        let edge = |c: &mut Canvas, y: i32, ch: char| {
            c.put(r.x, y, ch, if on { t.face() } else { t.greyed() });
            c.put(r.x + 1, y, '▕', Style::new().fg(t.dark).bg(t.face));
        };
        edge(c, r.y, '▴');
        edge(c, r.bottom() - 1, '▾');
        if let Some((y, h)) = self.thumb(r.h - 2, total, page) {
            for i in 0..h {
                let row = r.y + 1 + y + i;
                c.put(r.x, row, '▏', Style::new().fg(t.light).bg(t.face));
                let last = if i == h - 1 { '🭿' } else { '▕' };
                c.put(r.x + 1, row, last, Style::new().fg(t.dark).bg(t.face));
            }
        }
    }

    /// Handles a mouse event; true if it belonged to the scroll bar.
    pub fn mouse(&mut self, m: &Mouse, r: Rect, total: usize, page: usize) -> bool {
        let track = r.h - 2;
        match m.kind {
            MouseKind::Down(Button::Left) if r.contains(m.x, m.y) => {
                let row = m.y - r.y;
                if row == 0 {
                    self.by(-1, total, page);
                } else if row == r.h - 1 {
                    self.by(1, total, page);
                } else if let Some((y, h)) = self.thumb(track, total, page) {
                    let at = row - 1;
                    if at < y {
                        self.by(-(page as i32).max(1), total, page);
                    } else if at >= y + h {
                        self.by((page as i32).max(1), total, page);
                    } else {
                        self.grab = Some(at - y);
                    }
                }
                true
            }
            MouseKind::Drag(Button::Left) if self.grab.is_some() => {
                if let (Some(g), Some((_, h))) = (self.grab, self.thumb(track, total, page)) {
                    let room = (track - h).max(1);
                    let y = (m.y - r.y - 1 - g).clamp(0, room);
                    self.pos = (y as i64 * Self::max(total, page) as i64 / room as i64) as usize;
                }
                true
            }
            MouseKind::Up(Button::Left) => self.grab.take().is_some(),
            _ => false,
        }
    }
}

/// Single-line text entry.
pub struct TextField {
    chars: Vec<char>,
    pub cur: usize,
    anchor: Option<usize>,
    scroll: usize,
}

impl TextField {
    pub fn new(text: &str) -> TextField {
        let chars: Vec<char> = text.chars().filter(|c| !c.is_control()).collect();
        TextField { cur: chars.len(), chars, anchor: None, scroll: 0 }
    }

    pub fn with_all_selected(text: &str) -> TextField {
        let mut f = TextField::new(text);
        f.select(0, f.chars.len());
        f
    }

    pub fn text(&self) -> String {
        self.chars.iter().collect()
    }

    pub fn select(&mut self, from: usize, to: usize) {
        self.anchor = Some(from.min(self.chars.len()));
        self.cur = to.min(self.chars.len());
    }

    fn selection(&self) -> Option<(usize, usize)> {
        let a = self.anchor?;
        (a != self.cur).then(|| (a.min(self.cur), a.max(self.cur)))
    }

    fn delete_selection(&mut self) -> bool {
        let sel = self.selection();
        self.anchor = None;
        match sel {
            Some((a, b)) => {
                self.chars.drain(a..b);
                self.cur = a;
                true
            }
            None => false,
        }
    }

    pub fn insert(&mut self, s: &str) {
        self.delete_selection();
        for ch in s.chars().filter(|c| !c.is_control()) {
            self.chars.insert(self.cur, ch);
            self.cur += 1;
        }
    }

    fn go(&mut self, to: usize, extend: bool) {
        if extend {
            self.anchor.get_or_insert(self.cur);
        } else {
            self.anchor = None;
        }
        self.cur = to.min(self.chars.len());
    }

    fn word(&self, back: bool) -> usize {
        let mut i = self.cur;
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        if back {
            while i > 0 && !is_word(self.chars[i - 1]) {
                i -= 1;
            }
            while i > 0 && is_word(self.chars[i - 1]) {
                i -= 1;
            }
        } else {
            while i < self.chars.len() && is_word(self.chars[i]) {
                i += 1;
            }
            while i < self.chars.len() && !is_word(self.chars[i]) {
                i += 1;
            }
        }
        i
    }

    /// Returns false for keys the field does not use.
    pub fn key(&mut self, k: &Key, clip: &mut Clipboard) -> bool {
        let sh = k.mods.shift;
        let jump = k.mods.ctrl || k.mods.alt;
        match k.code {
            KeyCode::Char('a') if k.is_ctrl('a') => self.select(0, self.chars.len()),
            KeyCode::Char(_) if k.is_ctrl('c') || k.is_ctrl('x') => {
                if let Some((a, b)) = self.selection() {
                    clip.set_text(self.chars[a..b].iter().collect());
                    if k.is_ctrl('x') {
                        self.delete_selection();
                    }
                }
            }
            KeyCode::Char(_) if k.is_ctrl('v') => {
                let t = clip.text();
                self.insert(&t);
            }
            KeyCode::Char(ch) if k.mods.is_plain() => self.insert(ch.encode_utf8(&mut [0; 4])),
            KeyCode::Backspace => {
                if !self.delete_selection() && self.cur > 0 {
                    let to = if jump { self.word(true) } else { self.cur - 1 };
                    self.chars.drain(to..self.cur);
                    self.cur = to;
                }
            }
            KeyCode::Delete => {
                if !self.delete_selection() && self.cur < self.chars.len() {
                    let to = if jump { self.word(false) } else { self.cur + 1 };
                    self.chars.drain(self.cur..to);
                }
            }
            KeyCode::Left => {
                let to = match self.selection() {
                    Some((a, _)) if !sh => a,
                    _ if jump => self.word(true),
                    _ => self.cur.saturating_sub(1),
                };
                self.go(to, sh);
            }
            KeyCode::Right => {
                let to = match self.selection() {
                    Some((_, b)) if !sh => b,
                    _ if jump => self.word(false),
                    _ => self.cur + 1,
                };
                self.go(to, sh);
            }
            KeyCode::Home => self.go(0, sh),
            KeyCode::End => self.go(self.chars.len(), sh),
            _ => return false,
        }
        true
    }

    fn at_column(&self, col: i32) -> usize {
        let mut x = 0;
        for (i, ch) in self.chars.iter().enumerate().skip(self.scroll) {
            let w = text_width(ch.encode_utf8(&mut [0; 4]));
            if col < x + w {
                return i;
            }
            x += w;
        }
        self.chars.len()
    }

    /// `x` is relative to the left edge of the field.
    pub fn mouse(&mut self, m: &Mouse, x: i32) {
        match m.kind {
            MouseKind::Down(Button::Left) if m.clicks >= 2 => self.select(0, self.chars.len()),
            MouseKind::Down(Button::Left) => {
                let to = self.at_column(x);
                self.go(to, m.mods.shift);
            }
            MouseKind::Drag(Button::Left) => {
                let to = self.at_column(x.max(0));
                self.go(to, true);
            }
            _ => {}
        }
    }

    pub fn draw(&mut self, c: &mut Canvas, r: Rect, focused: bool) {
        let t = c.theme;
        well(c, r);
        c.fill(r, t.field());
        if self.cur < self.scroll {
            self.scroll = self.cur;
        }
        let width = |s: &[char]| text_width(&s.iter().collect::<String>());
        while self.scroll < self.cur && width(&self.chars[self.scroll..self.cur]) >= r.w {
            self.scroll += 1;
        }
        let sel = if focused { self.selection() } else { None };
        c.clipped(r, |c| {
            let mut x = r.x;
            for (i, ch) in self.chars.iter().enumerate().skip(self.scroll) {
                if x >= r.right() {
                    break;
                }
                let on = sel.is_some_and(|(a, b)| i >= a && i < b);
                x = c.text(x, r.y, ch.encode_utf8(&mut [0; 4]), if on { t.selected() } else { t.field() });
            }
        });
        if focused {
            c.cursor = Some((r.x + width(&self.chars[self.scroll..self.cur]), r.y));
        }
    }
}

/// Scrolling list with one selected row.
#[derive(Default)]
pub struct List {
    pub sel: usize,
    pub bar: ScrollBar,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ListEvent {
    None,
    Moved,
    Activated,
}

impl List {
    /// Draws rows with `row(canvas, index, rect, selected)`.
    pub fn draw(&mut self, c: &mut Canvas, r: Rect, total: usize, focused: bool, mut row: impl FnMut(&mut Canvas, usize, Rect, bool)) {
        well(c, r);
        let t = c.theme;
        c.fill(r, t.field());
        let page = r.h.max(0) as usize;
        self.sel = self.sel.min(total.saturating_sub(1));
        self.bar.clamp(total, page);
        let body = Rect::new(r.x, r.y, r.w - BAR_W, r.h);
        for i in 0..page.min(total.saturating_sub(self.bar.pos)) {
            let n = self.bar.pos + i;
            let rr = body.row(i as i32);
            let on = n == self.sel;
            if on {
                c.fill(rr, if focused { t.selected() } else { Style::new().fg(t.text).bg(t.face) });
            }
            c.clipped(rr, |c| row(c, n, rr, on));
        }
        self.bar.draw(c, Rect::new(r.right() - BAR_W, r.y, BAR_W, r.h), total, page);
    }

    pub fn key(&mut self, k: &Key, total: usize, page: usize) -> ListEvent {
        if total == 0 {
            return ListEvent::None;
        }
        let last = total - 1;
        self.sel = match k.code {
            KeyCode::Up => self.sel.saturating_sub(1),
            KeyCode::Down => (self.sel + 1).min(last),
            KeyCode::PageUp => self.sel.saturating_sub(page),
            KeyCode::PageDown => (self.sel + page).min(last),
            KeyCode::Home => 0,
            KeyCode::End => last,
            KeyCode::Enter => return ListEvent::Activated,
            _ => return ListEvent::None,
        };
        self.bar.reveal(self.sel, page);
        ListEvent::Moved
    }

    /// Mouse in the same space as `r`.
    pub fn mouse(&mut self, m: &Mouse, r: Rect, total: usize) -> ListEvent {
        let page = r.h.max(0) as usize;
        let bar = Rect::new(r.right() - BAR_W, r.y, BAR_W, r.h);
        if self.bar.mouse(m, bar, total, page) {
            return ListEvent::None;
        }
        match m.kind {
            MouseKind::Wheel(d) if r.contains(m.x, m.y) => self.bar.by(d * 3, total, page),
            MouseKind::Down(_) if r.contains(m.x, m.y) => {
                let i = self.bar.pos + (m.y - r.y) as usize;
                if i < total {
                    self.sel = i;
                    return if m.clicks == 2 { ListEvent::Activated } else { ListEvent::Moved };
                }
            }
            _ => {}
        }
        ListEvent::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::input::Mods;

    fn key(code: KeyCode) -> Key {
        Key::plain(code)
    }
    fn mouse(kind: MouseKind, x: i32, y: i32) -> Mouse {
        Mouse { kind, x, y, px: 0, py: 0, mods: Mods::NONE, clicks: 1 }
    }

    #[test]
    fn labels() {
        assert_eq!((plain("&File").as_str(), hotkey("&File"), label_width("&File")), ("File", Some('f'), 4));
        assert_eq!(hotkey("Save"), None);
    }

    #[test]
    fn field_edits_and_uses_clipboard() {
        let mut clip = Clipboard::internal();
        let mut f = TextField::new("hello world");
        f.key(&Key::new(KeyCode::Backspace, Mods { ctrl: true, ..Mods::NONE }), &mut clip);
        assert_eq!(f.text(), "hello ");
        f.key(&Key::new(KeyCode::Char('a'), Mods { ctrl: true, ..Mods::NONE }), &mut clip);
        f.key(&Key::new(KeyCode::Char('x'), Mods { ctrl: true, ..Mods::NONE }), &mut clip);
        assert_eq!(f.text(), "");
        f.key(&key(KeyCode::Char('é')), &mut clip);
        f.key(&Key::new(KeyCode::Char('v'), Mods { ctrl: true, ..Mods::NONE }), &mut clip);
        assert_eq!(f.text(), "éhello ");
        f.key(&Key::new(KeyCode::Home, Mods { shift: true, ..Mods::NONE }), &mut clip);
        f.key(&key(KeyCode::Char('z')), &mut clip);
        assert_eq!(f.text(), "z");
    }

    #[test]
    fn scroll_bar_reaches_both_ends_by_dragging() {
        let mut b = ScrollBar::default();
        let r = Rect::new(0, 0, 2, 12);
        assert!(b.mouse(&mouse(MouseKind::Down(Button::Left), 0, 1), r, 100, 10));
        b.mouse(&mouse(MouseKind::Drag(Button::Left), 0, 50), r, 100, 10);
        assert_eq!(b.pos, 90);
        b.mouse(&mouse(MouseKind::Drag(Button::Left), 0, -5), r, 100, 10);
        assert_eq!(b.pos, 0);
        b.mouse(&mouse(MouseKind::Up(Button::Left), 0, 0), r, 100, 10);
        b.mouse(&mouse(MouseKind::Down(Button::Left), 0, 11), r, 100, 10);
        assert_eq!(b.pos, 1);
        b.mouse(&mouse(MouseKind::Down(Button::Left), 0, 8), r, 100, 10);
        assert_eq!(b.pos, 11);
    }

    #[test]
    fn button_needs_press_and_release_on_it() {
        let mut c = Canvas::new(60, 5, (8, 16));
        let mut b = Buttons::new(&["OK", "Cancel"]);
        b.draw(&mut c, 0, 1, false, true);
        assert_eq!(b.mouse(MouseKind::Down(Button::Left), 2, 1), None);
        assert_eq!(b.mouse(MouseKind::Up(Button::Left), 20, 1), None);
        b.mouse(MouseKind::Down(Button::Left), 14, 1);
        assert_eq!(b.mouse(MouseKind::Up(Button::Left), 15, 1), Some(1));
        assert_eq!(b.key(&key(KeyCode::Enter)), Some(1));
    }
}
