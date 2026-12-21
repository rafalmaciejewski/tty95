//! Multi-line text editor with selection, undo and scrolling.

use crate::app::Mouse;
use crate::canvas::Canvas;
use crate::geom::Rect;
use crate::sys::Clipboard;
use crate::term::input::{Button, Key, KeyCode, MouseKind};
use crate::ui::{BAR_W, ScrollBar};
use unicode_width::UnicodeWidthChar;

/// Line and character index.
pub type Pos = (usize, usize);

struct Edit {
    at: Pos,
    removed: String,
    inserted: String,
    /// Cursor before the edit.
    before: Pos,
}

pub struct TextArea {
    lines: Vec<Vec<char>>,
    pub cur: Pos,
    anchor: Option<Pos>,
    /// Column the cursor tries to keep when moving up and down.
    goal: Option<usize>,
    bar: ScrollBar,
    left: usize,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    /// Undo depth at the last save; `None` if that state cannot be reached.
    saved: Option<usize>,
    /// The next typed character may join the last undo step.
    typing: bool,
    page: usize,
    width: usize,
}

const TAB: usize = 8;

fn split(s: &str) -> Vec<Vec<char>> {
    s.split('\n').map(|l| l.chars().collect()).collect()
}

fn char_width(ch: char, col: usize) -> usize {
    if ch == '\t' { TAB - col % TAB } else { ch.width().unwrap_or(1).max(1) }
}

impl TextArea {
    pub fn new(text: &str) -> TextArea {
        TextArea {
            lines: split(text),
            cur: (0, 0),
            anchor: None,
            goal: None,
            bar: ScrollBar::default(),
            left: 0,
            undo: Vec::new(),
            redo: Vec::new(),
            saved: Some(0),
            typing: false,
            page: 1,
            width: 1,
        }
    }

    pub fn text(&self) -> String {
        self.range((0, 0), self.end())
    }

    pub fn modified(&self) -> bool {
        self.saved != Some(self.undo.len())
    }

    pub fn mark_saved(&mut self) {
        self.saved = Some(self.undo.len());
        self.typing = false;
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    fn end(&self) -> Pos {
        let l = self.lines.len() - 1;
        (l, self.lines[l].len())
    }

    fn range(&self, a: Pos, b: Pos) -> String {
        if a.0 == b.0 {
            return self.lines[a.0][a.1..b.1].iter().collect();
        }
        let mut s: String = self.lines[a.0][a.1..].iter().collect();
        for l in &self.lines[a.0 + 1..b.0] {
            s.push('\n');
            s.extend(l);
        }
        s.push('\n');
        s.extend(&self.lines[b.0][..b.1]);
        s
    }

    pub fn selection(&self) -> Option<(Pos, Pos)> {
        let a = self.anchor?;
        (a != self.cur).then(|| (a.min(self.cur), a.max(self.cur)))
    }

    pub fn selected_text(&self) -> Option<String> {
        self.selection().map(|(a, b)| self.range(a, b))
    }

    /// Replaces a range without touching the undo history. Returns the end of
    /// the new text.
    fn splice(&mut self, a: Pos, b: Pos, text: &str) -> Pos {
        let tail: Vec<char> = self.lines[b.0][b.1..].to_vec();
        self.lines[a.0].truncate(a.1);
        let mut new = split(text);
        let end = if new.len() == 1 { (a.0, a.1 + new[0].len()) } else { (a.0 + new.len() - 1, new[new.len() - 1].len()) };
        let first = new.remove(0);
        self.lines[a.0].extend(first);
        self.lines.splice(a.0 + 1..b.0 + 1, new);
        self.lines[end.0].extend(tail);
        end
    }

    fn replace(&mut self, a: Pos, b: Pos, text: &str, typed: bool) {
        let removed = self.range(a, b);
        if removed.is_empty() && text.is_empty() {
            return;
        }
        let before = self.cur;
        let end = self.splice(a, b, text);
        if self.saved.is_some_and(|s| s > self.undo.len()) {
            self.saved = None;
        }
        self.redo.clear();
        let joins = typed && self.typing && removed.is_empty() && self.saved != Some(self.undo.len());
        match self.undo.last_mut() {
            Some(e) if joins => e.inserted.push_str(text),
            _ => self.undo.push(Edit { at: a, removed, inserted: text.to_string(), before }),
        }
        self.typing = typed && text != "\n";
        self.cur = end;
        self.anchor = None;
        self.goal = None;
        self.reveal();
    }

    /// Replaces the selection, or inserts at the cursor.
    pub fn insert(&mut self, text: &str) {
        self.insert_as(text, false);
    }

    fn insert_as(&mut self, text: &str, typed: bool) {
        let (a, b) = self.selection().unwrap_or((self.cur, self.cur));
        self.replace(a, b, text, typed);
    }

    pub fn delete_selection(&mut self) -> bool {
        match self.selection() {
            Some((a, b)) => {
                self.replace(a, b, "", false);
                true
            }
            None => false,
        }
    }

    pub fn undo(&mut self) {
        let Some(e) = self.undo.pop() else { return };
        let end = end_of(e.at, &e.inserted);
        self.splice(e.at, end, &e.removed);
        self.cur = e.before;
        self.redo.push(e);
        self.after_history();
    }

    pub fn redo(&mut self) {
        let Some(e) = self.redo.pop() else { return };
        let end = end_of(e.at, &e.removed);
        self.cur = self.splice(e.at, end, &e.inserted);
        self.undo.push(e);
        self.after_history();
    }

    fn after_history(&mut self) {
        self.anchor = None;
        self.typing = false;
        self.goal = None;
        self.reveal();
    }

    pub fn select_all(&mut self) {
        self.anchor = Some((0, 0));
        self.cur = self.end();
    }

    pub fn copy(&self, clip: &mut Clipboard) {
        if let Some(s) = self.selected_text() {
            clip.set_text(s);
        }
    }

    pub fn paste(&mut self, clip: &mut Clipboard) {
        let s = clip.text().replace("\r\n", "\n").replace('\r', "\n");
        self.insert(&s);
    }

    /// Selects the next match after the cursor, wrapping at the end.
    pub fn find(&mut self, needle: &str) -> bool {
        let want: Vec<char> = needle.to_lowercase().chars().collect();
        if want.is_empty() {
            return false;
        }
        let n = self.lines.len();
        let start = self.selection().map_or(self.cur, |(_, b)| b);
        for d in 0..=n {
            let l = (start.0 + d) % n;
            let from = if d == 0 { start.1 } else { 0 };
            let line = &self.lines[l];
            let hit = (from..line.len().saturating_sub(want.len() - 1)).find(|i| {
                want.iter().enumerate().all(|(k, w)| line[i + k].to_lowercase().next() == Some(*w))
            });
            if let Some(i) = hit {
                self.anchor = Some((l, i));
                self.cur = (l, i + want.len());
                self.typing = false;
                self.reveal();
                return true;
            }
        }
        false
    }

    // ---- Moving ------------------------------------------------------------

    fn column(&self, (l, c): Pos) -> usize {
        self.lines[l][..c].iter().fold(0, |col, ch| col + char_width(*ch, col))
    }

    fn at_column(&self, l: usize, want: usize) -> usize {
        let mut col = 0;
        for (i, ch) in self.lines[l].iter().enumerate() {
            let w = char_width(*ch, col);
            if want < col + w.div_ceil(2) {
                return i;
            }
            col += w;
        }
        self.lines[l].len()
    }

    fn go(&mut self, to: Pos, extend: bool) {
        if extend {
            self.anchor.get_or_insert(self.cur);
        } else {
            self.anchor = None;
        }
        self.cur = to;
        self.typing = false;
        self.reveal();
    }

    fn vertical(&mut self, by: i64, extend: bool) {
        let goal = self.goal.unwrap_or_else(|| self.column(self.cur));
        let l = (self.cur.0 as i64 + by).clamp(0, self.lines.len() as i64 - 1) as usize;
        let to = (l, self.at_column(l, goal));
        self.go(to, extend);
        self.goal = Some(goal);
    }

    fn left_of(&self, (l, c): Pos) -> Pos {
        if c > 0 {
            (l, c - 1)
        } else if l > 0 {
            (l - 1, self.lines[l - 1].len())
        } else {
            (0, 0)
        }
    }

    fn right_of(&self, (l, c): Pos) -> Pos {
        if c < self.lines[l].len() {
            (l, c + 1)
        } else if l + 1 < self.lines.len() {
            (l + 1, 0)
        } else {
            (l, c)
        }
    }

    fn word(&self, back: bool) -> Pos {
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        let (l, mut c) = self.cur;
        let line = &self.lines[l];
        if back {
            if c == 0 {
                return self.left_of(self.cur);
            }
            while c > 0 && !is_word(line[c - 1]) {
                c -= 1;
            }
            while c > 0 && is_word(line[c - 1]) {
                c -= 1;
            }
        } else {
            if c == line.len() {
                return self.right_of(self.cur);
            }
            while c < line.len() && is_word(line[c]) {
                c += 1;
            }
            while c < line.len() && !is_word(line[c]) {
                c += 1;
            }
        }
        (l, c)
    }

    fn reveal(&mut self) {
        self.bar.reveal(self.cur.0, self.page);
        let col = self.column(self.cur);
        if col < self.left {
            self.left = col.saturating_sub(self.width / 4);
        } else if col >= self.left + self.width {
            self.left = col + 1 + self.width / 4 - self.width.min(col + 1 + self.width / 4);
        }
    }

    // ---- Events ------------------------------------------------------------

    pub fn key(&mut self, k: &Key, clip: &mut Clipboard) -> bool {
        let sh = k.mods.shift;
        let jump = k.mods.ctrl || k.mods.alt;
        if !matches!(k.code, KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown) {
            self.goal = None;
        }
        match k.code {
            _ if k.is_ctrl('a') => self.select_all(),
            _ if k.is_ctrl('c') => self.copy(clip),
            _ if k.is_ctrl('x') => {
                self.copy(clip);
                self.delete_selection();
            }
            _ if k.is_ctrl('v') => self.paste(clip),
            _ if k.is_ctrl('z') && sh => self.redo(),
            _ if k.is_ctrl('z') => self.undo(),
            _ if k.is_ctrl('y') => self.redo(),
            KeyCode::Char(ch) if k.mods.is_plain() => self.insert_as(ch.encode_utf8(&mut [0; 4]), true),
            KeyCode::Enter => self.insert_as("\n", true),
            KeyCode::Tab if !sh && k.mods.is_plain() => self.insert_as("\t", true),
            KeyCode::Backspace => {
                if !self.delete_selection() {
                    let a = if jump { self.word(true) } else { self.left_of(self.cur) };
                    self.replace(a, self.cur, "", false);
                }
            }
            KeyCode::Delete => {
                if !self.delete_selection() {
                    let b = if jump { self.word(false) } else { self.right_of(self.cur) };
                    self.replace(self.cur, b, "", false);
                }
            }
            KeyCode::Left => {
                let to = match self.selection() {
                    Some((a, _)) if !sh => a,
                    _ if jump => self.word(true),
                    _ => self.left_of(self.cur),
                };
                self.go(to, sh);
            }
            KeyCode::Right => {
                let to = match self.selection() {
                    Some((_, b)) if !sh => b,
                    _ if jump => self.word(false),
                    _ => self.right_of(self.cur),
                };
                self.go(to, sh);
            }
            KeyCode::Up => self.vertical(-1, sh),
            KeyCode::Down => self.vertical(1, sh),
            KeyCode::PageUp => self.vertical(-(self.page as i64), sh),
            KeyCode::PageDown => self.vertical(self.page as i64, sh),
            KeyCode::Home if k.mods.ctrl => self.go((0, 0), sh),
            KeyCode::End if k.mods.ctrl => self.go(self.end(), sh),
            KeyCode::Home => self.go((self.cur.0, 0), sh),
            KeyCode::End => self.go((self.cur.0, self.lines[self.cur.0].len()), sh),
            _ => return false,
        }
        true
    }

    fn pos_at(&self, x: i32, y: i32) -> Pos {
        let l = (self.bar.pos as i64 + y as i64).clamp(0, self.lines.len() as i64 - 1) as usize;
        (l, self.at_column(l, (self.left as i64 + x as i64).max(0) as usize))
    }

    /// Mouse relative to the top-left corner of `r`.
    pub fn mouse(&mut self, m: &Mouse, r: Rect) {
        let page = r.h.max(1) as usize;
        let bar = Rect::new(r.w - BAR_W, 0, BAR_W, r.h);
        if self.bar.mouse(m, bar, self.lines.len(), page) {
            return;
        }
        match m.kind {
            MouseKind::Wheel(d) => self.bar.by(d * 3, self.lines.len(), page),
            MouseKind::Down(Button::Left) if m.clicks == 2 => {
                let (l, c) = self.pos_at(m.x, m.y);
                let is_word = |c: &char| c.is_alphanumeric() || *c == '_';
                let line = &self.lines[l];
                let a = line[..c].iter().rposition(|x| !is_word(x)).map_or(0, |i| i + 1);
                let b = line[c..].iter().position(|x| !is_word(x)).map_or(line.len(), |i| c + i);
                self.anchor = Some((l, a));
                self.cur = (l, b);
            }
            MouseKind::Down(Button::Left) => {
                let to = self.pos_at(m.x, m.y);
                self.goal = None;
                self.go(to, m.mods.shift);
            }
            MouseKind::Drag(Button::Left) => {
                let to = self.pos_at(m.x, m.y);
                self.go(to, true);
            }
            _ => {}
        }
    }

    pub fn draw(&mut self, c: &mut Canvas, r: Rect, focused: bool) {
        let t = c.theme;
        c.fill(r, t.field());
        let body = Rect::new(r.x, r.y, (r.w - BAR_W).max(1), r.h);
        self.page = r.h.max(1) as usize;
        self.width = body.w as usize;
        self.bar.clamp(self.lines.len(), self.page);
        let sel = self.selection();
        c.clipped(body, |c| {
            for row in 0..self.page.min(self.lines.len() - self.bar.pos) {
                let l = self.bar.pos + row;
                let y = r.y + row as i32;
                let mut col = 0;
                let inside = |p: Pos| sel.is_some_and(|(a, b)| p >= a && p < b);
                for (i, ch) in self.lines[l].iter().enumerate() {
                    if col >= self.left + self.width {
                        break;
                    }
                    let st = if inside((l, i)) { t.selected() } else { t.field() };
                    let x = r.x + col as i32 - self.left as i32;
                    let w = char_width(*ch, col);
                    if *ch == '\t' {
                        for k in 0..w as i32 {
                            c.put(x + k, y, ' ', st);
                        }
                    } else {
                        c.put(x, y, if ch.width().unwrap_or(0) == 0 { '·' } else { *ch }, st);
                    }
                    col += w;
                }
                // A selected line break shows as one selected space.
                if inside((l, self.lines[l].len())) {
                    c.put(r.x + col as i32 - self.left as i32, y, ' ', t.selected());
                }
            }
        });
        self.bar.draw(c, Rect::new(r.right() - BAR_W, r.y, BAR_W, r.h), self.lines.len(), self.page);
        let (cx, cy) = (self.column(self.cur) as i32 - self.left as i32, self.cur.0 as i32 - self.bar.pos as i32);
        if focused && (0..body.w).contains(&cx) && (0..r.h).contains(&cy) {
            c.cursor = Some((r.x + cx, r.y + cy));
        }
    }
}

/// Where text placed at `at` ends.
fn end_of(at: Pos, text: &str) -> Pos {
    match text.rsplit_once('\n') {
        Some((head, last)) => (at.0 + head.matches('\n').count() + 1, last.chars().count()),
        None => (at.0, at.1 + text.chars().count()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::input::Mods;

    fn press(t: &mut TextArea, code: KeyCode) {
        t.key(&Key::plain(code), &mut Clipboard::internal());
    }
    fn typed(t: &mut TextArea, s: &str) {
        for ch in s.chars() {
            press(t, if ch == '\n' { KeyCode::Enter } else { KeyCode::Char(ch) });
        }
    }

    #[test]
    fn typing_joins_and_breaks_lines() {
        let mut t = TextArea::new("ab\ncd");
        press(&mut t, KeyCode::End);
        press(&mut t, KeyCode::Delete);
        assert_eq!(t.text(), "abcd");
        typed(&mut t, "X\nY");
        assert_eq!((t.text().as_str(), t.cur), ("abX\nYcd", (1, 1)));
        press(&mut t, KeyCode::Home);
        press(&mut t, KeyCode::Backspace);
        assert_eq!(t.text(), "abXYcd");
    }

    #[test]
    fn undo_and_redo_restore_everything() {
        let mut t = TextArea::new("one\ntwo\nthree");
        let mut states = vec![t.text()];
        t.select_all();
        t.insert("a\nb\nc\nd");
        states.push(t.text());
        press(&mut t, KeyCode::Backspace);
        states.push(t.text());
        typed(&mut t, "xyz");
        states.push(t.text());
        t.cur = (1, 0);
        t.insert("p\nq");
        states.push(t.text());
        for s in states.iter().rev().skip(1) {
            t.undo();
            assert_eq!(&t.text(), s);
        }
        assert!(!t.can_undo());
        for s in &states[1..] {
            t.redo();
            assert_eq!(&t.text(), s);
        }
    }

    #[test]
    fn modified_follows_undo_back_to_the_saved_state() {
        let mut t = TextArea::new("a");
        assert!(!t.modified());
        typed(&mut t, "b");
        assert!(t.modified());
        t.undo();
        assert!(!t.modified());
        typed(&mut t, "c");
        t.mark_saved();
        typed(&mut t, "d");
        assert!(t.modified());
        t.undo();
        assert!(!t.modified(), "typing after a save must be its own step");
        t.undo();
        typed(&mut t, "z");
        assert!(t.modified(), "the saved state is gone for good");
        t.undo();
        assert!(t.modified());
    }

    #[test]
    fn vertical_moves_keep_the_column() {
        let mut t = TextArea::new("abcdef\nx\n\tabc\nabcdef");
        t.cur = (0, 5);
        press(&mut t, KeyCode::Down);
        assert_eq!(t.cur, (1, 1));
        press(&mut t, KeyCode::Down);
        press(&mut t, KeyCode::Down);
        assert_eq!(t.cur, (3, 5));
    }

    #[test]
    fn selection_find_and_clipboard() {
        let mut t = TextArea::new("Foo bar\nfoo BAR");
        let mut clip = Clipboard::internal();
        assert!(t.find("BAR") && t.selection() == Some(((0, 4), (0, 7))));
        assert!(t.find("bar") && t.selection() == Some(((1, 4), (1, 7))));
        assert!(t.find("bar") && t.selection() == Some(((0, 4), (0, 7))), "wraps");
        assert!(!t.find("nothing"));
        t.key(&Key::new(KeyCode::Char('x'), Mods { ctrl: true, ..Mods::NONE }), &mut clip);
        assert_eq!((t.text().as_str(), clip.text().as_str()), ("Foo \nfoo BAR", "bar"));
        t.key(&Key::new(KeyCode::Char('v'), Mods { ctrl: true, ..Mods::NONE }), &mut clip);
        assert_eq!(t.text(), "Foo bar\nfoo BAR");
    }

    #[test]
    fn mouse_selects_words_and_drags() {
        let mut t = TextArea::new("hello big world");
        let r = Rect::new(0, 0, 30, 5);
        t.draw(&mut Canvas::new(30, 5, (8, 16)), r, true);
        let m = |kind, x, clicks| Mouse { kind, x, y: 0, px: 0, py: 0, mods: Mods::NONE, clicks };
        t.mouse(&m(MouseKind::Down(Button::Left), 7, 2), r);
        assert_eq!(t.selected_text().as_deref(), Some("big"));
        t.mouse(&m(MouseKind::Down(Button::Left), 0, 1), r);
        t.mouse(&m(MouseKind::Drag(Button::Left), 5, 1), r);
        assert_eq!(t.selected_text().as_deref(), Some("hello"));
    }
}
