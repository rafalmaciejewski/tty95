//! Drop-down, cascading and context menus.

use crate::app::WinId;
use crate::assets;
use crate::canvas::{Canvas, text_width};
use crate::geom::Rect;
use crate::term::input::{Button, Key, KeyCode, MouseKind};
use crate::ui;
use ratatui::style::Style;

/// A menu choice: a name, plus a number for choices made from a list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cmd(pub &'static str, pub usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Mark {
    #[default]
    None,
    Check,
    Radio,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub label: String,
    pub keys: &'static str,
    pub cmd: Cmd,
    pub enabled: bool,
    pub mark: Mark,
    pub icon: Option<&'static str>,
    pub sub: Vec<Item>,
}

#[derive(Clone, Debug)]
pub enum Item {
    Entry(Entry),
    Sep,
}

pub fn item(label: impl Into<String>, cmd: &'static str) -> Item {
    Item::Entry(Entry {
        label: label.into(),
        keys: "",
        cmd: Cmd(cmd, 0),
        enabled: true,
        mark: Mark::None,
        icon: None,
        sub: Vec::new(),
    })
}

pub fn sub(label: impl Into<String>, items: Vec<Item>) -> Item {
    item(label, "").edit(|e| e.sub = items)
}

impl Item {
    fn edit(mut self, f: impl FnOnce(&mut Entry)) -> Item {
        if let Item::Entry(e) = &mut self {
            f(e);
        }
        self
    }
    pub fn keys(self, k: &'static str) -> Item {
        self.edit(|e| e.keys = k)
    }
    pub fn enabled(self, on: bool) -> Item {
        self.edit(|e| e.enabled = on)
    }
    pub fn check(self, on: bool) -> Item {
        self.edit(|e| e.mark = if on { Mark::Check } else { Mark::None })
    }
    pub fn radio(self, on: bool) -> Item {
        self.edit(|e| e.mark = if on { Mark::Radio } else { Mark::None })
    }
    pub fn icon(self, i: &'static str) -> Item {
        self.edit(|e| e.icon = Some(i))
    }
    pub fn arg(self, n: usize) -> Item {
        self.edit(|e| e.cmd.1 = n)
    }
    fn entry(&self) -> Option<&Entry> {
        match self {
            Item::Entry(e) => Some(e),
            Item::Sep => None,
        }
    }
}

/// One title in a window's menu bar.
pub struct Menu {
    pub label: &'static str,
    pub items: Vec<Item>,
}

pub fn menu(label: &'static str, items: Vec<Item>) -> Menu {
    Menu { label, items }
}

/// Who gets the choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    /// Menu bar of a window: which window, which title.
    Bar(WinId, usize),
    Window(WinId),
    Shell,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Keep,
    Close,
    /// Closed by a click elsewhere, which should still count.
    Dismiss,
    Pick(Cmd),
    /// Arrow key past the edge: move along the menu bar.
    Side(i32),
}

struct Level {
    items: Vec<Item>,
    rect: Rect,
    sel: Option<usize>,
}

pub struct Open {
    levels: Vec<Level>,
    pub owner: Owner,
    /// Start menu: coloured strip with the product name down the left side.
    banner: bool,
    screen: Rect,
    armed: bool,
}

const BANNER_W: i32 = 3;

fn size(items: &[Item]) -> (i32, i32) {
    let w = items
        .iter()
        .filter_map(Item::entry)
        .map(|e| ui::label_width(&e.label) + if e.keys.is_empty() { 0 } else { text_width(e.keys) + 3 })
        .max()
        .unwrap_or(4);
    // Border, icon, space, label, space, arrow, border.
    (w + 8, items.len() as i32 + 2)
}

impl Open {
    /// Opens with its top-left corner at `x`, `y`, moved to stay on screen.
    /// `up` makes it grow upwards from `y` instead.
    pub fn new(items: Vec<Item>, x: i32, y: i32, up: bool, owner: Owner, screen: Rect) -> Open {
        let (w, h) = size(&items);
        let banner = owner == Owner::Shell && up;
        let w = if banner { w + BANNER_W } else { w };
        let y = if up { y - h } else { y };
        let rect = place(x, y, w, h, screen);
        Open { levels: vec![Level { items, rect, sel: None }], owner, banner, screen, armed: false }
    }

    pub fn with_first_selected(mut self) -> Open {
        self.step(1);
        self
    }

    fn row_rect(&self, level: usize, i: usize) -> Rect {
        let r = self.levels[level].rect;
        let left = if self.banner && level == 0 { BANNER_W } else { 0 };
        Rect::new(r.x + 1 + left, r.y + 1 + i as i32, r.w - 2 - left, 1)
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        self.levels.iter().any(|l| l.rect.contains(x, y))
    }

    fn item_at(&self, x: i32, y: i32) -> Option<(usize, Option<usize>)> {
        let level = self.levels.iter().rposition(|l| l.rect.contains(x, y))?;
        let n = self.levels[level].items.len();
        Some((level, (0..n).find(|i| self.row_rect(level, *i).contains(x, y))))
    }

    fn open_sub(&mut self, level: usize, i: usize) -> bool {
        self.levels.truncate(level + 1);
        let Some(e) = self.levels[level].items[i].entry() else { return false };
        if e.sub.is_empty() || !e.enabled {
            return false;
        }
        let items = e.sub.clone();
        let parent = self.levels[level].rect;
        let (w, h) = size(&items);
        let y = self.row_rect(level, i).y - 1;
        let x = if parent.right() - 1 + w <= self.screen.right() { parent.right() - 1 } else { parent.x - w + 1 };
        self.levels.push(Level { items, rect: place(x, y, w, h, self.screen), sel: None });
        true
    }

    pub fn mouse(&mut self, kind: MouseKind, x: i32, y: i32) -> Outcome {
        let at = self.item_at(x, y);
        match kind {
            MouseKind::Move | MouseKind::Drag(_) => {
                if let Some((level, i)) = at {
                    if self.levels[level].sel != i || self.levels.len() > level + 1 && i.is_none() {
                        self.levels[level].sel = i;
                        match i {
                            Some(i) => {
                                self.open_sub(level, i);
                            }
                            None => self.levels.truncate(level + 1),
                        }
                    }
                    self.armed = true;
                }
                Outcome::Keep
            }
            MouseKind::Down(_) => match at {
                None => Outcome::Dismiss,
                Some((level, i)) => {
                    self.armed = true;
                    self.levels[level].sel = i;
                    if let Some(i) = i {
                        self.open_sub(level, i);
                    }
                    Outcome::Keep
                }
            },
            MouseKind::Up(b) if b != Button::Middle => match at {
                // The release that belongs to the click that opened the menu.
                Some(_) if !self.armed => Outcome::Keep,
                Some((level, Some(i))) => self.pick(level, i),
                _ => Outcome::Keep,
            },
            _ => Outcome::Keep,
        }
    }

    fn pick(&mut self, level: usize, i: usize) -> Outcome {
        match self.levels[level].items[i].entry() {
            Some(e) if !e.enabled => Outcome::Keep,
            Some(e) if e.sub.is_empty() => Outcome::Pick(e.cmd),
            Some(_) => {
                self.open_sub(level, i);
                Outcome::Keep
            }
            None => Outcome::Keep,
        }
    }

    /// Moves the selection, skipping separators.
    fn step(&mut self, d: i32) {
        let Some(l) = self.levels.last_mut() else { return };
        let n = l.items.len() as i32;
        let mut i = l.sel.map_or(if d > 0 { -1 } else { n }, |s| s as i32);
        for _ in 0..n {
            i = (i + d).rem_euclid(n);
            if l.items[i as usize].entry().is_some() {
                l.sel = Some(i as usize);
                return;
            }
        }
    }

    pub fn key(&mut self, k: &Key) -> Outcome {
        let level = self.levels.len() - 1;
        let sel = self.levels[level].sel;
        match k.code {
            KeyCode::Esc => {
                if level == 0 {
                    return Outcome::Close;
                }
                self.levels.pop();
            }
            KeyCode::Up => self.step(-1),
            KeyCode::Down => self.step(1),
            KeyCode::Left if level > 0 => {
                self.levels.pop();
            }
            KeyCode::Left => return Outcome::Side(-1),
            KeyCode::Right => {
                if sel.is_some_and(|i| self.open_sub(level, i)) {
                    self.step(1);
                } else {
                    return Outcome::Side(1);
                }
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                if let Some(i) = sel {
                    return self.choose(level, i);
                }
            }
            KeyCode::Char(ch) => {
                let ch = ch.to_ascii_lowercase();
                let hit = self.levels[level]
                    .items
                    .iter()
                    .position(|i| i.entry().is_some_and(|e| e.enabled && ui::hotkey(&e.label) == Some(ch)));
                if let Some(i) = hit {
                    self.levels[level].sel = Some(i);
                    return self.choose(level, i);
                }
            }
            _ => {}
        }
        Outcome::Keep
    }

    fn choose(&mut self, level: usize, i: usize) -> Outcome {
        let out = self.pick(level, i);
        if self.levels.len() > level + 1 {
            self.step(1);
        }
        out
    }

    pub fn draw(&self, c: &mut Canvas) {
        let t = c.theme;
        for (li, l) in self.levels.iter().enumerate() {
            ui::panel(c, l.rect);
            if self.banner && li == 0 {
                let strip = Rect::new(l.rect.x + 1, l.rect.y + 1, BANNER_W - 1, l.rect.h - 2);
                let st = Style::new().fg(t.title_text).bg(t.title);
                c.fill(strip, st);
                for (i, ch) in "tty95".chars().enumerate() {
                    c.put(strip.x, strip.bottom() - 5 + i as i32, ch, st);
                }
            }
            for (i, it) in l.items.iter().enumerate() {
                let r = self.row_rect(li, i);
                let Some(e) = it.entry() else {
                    c.fill_char(r, '─', Style::new().fg(t.shadow).bg(t.face));
                    continue;
                };
                let on = l.sel == Some(i);
                let mut st = if on { t.selected() } else { t.face() };
                if !e.enabled {
                    st = st.fg(t.disabled);
                }
                c.fill(r, st);
                match (e.icon, e.mark) {
                    (Some(icon), _) => assets::draw_small(c, icon, r.x, r.y, assets::Look::Normal),
                    (None, Mark::Check) => c.put(r.x + 1, r.y, '✓', st),
                    (None, Mark::Radio) => c.put(r.x + 1, r.y, '•', st),
                    _ => {}
                }
                ui::label(c, r.x + 3, r.y, &e.label, st);
                if !e.keys.is_empty() {
                    c.text(r.right() - 2 - text_width(e.keys), r.y, e.keys, st);
                }
                if !e.sub.is_empty() {
                    c.put(r.right() - 1, r.y, '▸', st);
                }
            }
        }
    }
}

fn place(x: i32, y: i32, w: i32, h: i32, screen: Rect) -> Rect {
    let x = x.min(screen.right() - w).max(screen.x);
    let y = y.min(screen.bottom() - h).max(screen.y);
    Rect::new(x, y, w, h)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = Rect::new(0, 0, 80, 24);

    fn sample() -> Vec<Item> {
        vec![
            item("&New", "new"),
            Item::Sep,
            item("&Off", "off").enabled(false),
            sub("&More", vec![item("&Deep", "deep").arg(7)]),
        ]
    }

    #[test]
    fn keyboard_walks_and_picks() {
        let mut m = Open::new(sample(), 5, 5, false, Owner::Shell, SCREEN);
        let press = |m: &mut Open, c| m.key(&Key::plain(c));
        press(&mut m, KeyCode::Down);
        press(&mut m, KeyCode::Down);
        assert_eq!(press(&mut m, KeyCode::Enter), Outcome::Keep, "disabled items do nothing");
        press(&mut m, KeyCode::Down);
        press(&mut m, KeyCode::Right);
        assert_eq!(press(&mut m, KeyCode::Enter), Outcome::Pick(Cmd("deep", 7)));
        assert_eq!(press(&mut m, KeyCode::Esc), Outcome::Keep);
        assert_eq!(press(&mut m, KeyCode::Char('n')), Outcome::Pick(Cmd("new", 0)));
        assert_eq!(press(&mut m, KeyCode::Esc), Outcome::Close);
    }

    #[test]
    fn mouse_opens_submenus_and_picks_on_release() {
        let mut m = Open::new(sample(), 5, 5, false, Owner::Shell, SCREEN);
        let more = m.row_rect(0, 3);
        m.mouse(MouseKind::Move, more.x + 2, more.y);
        assert_eq!(m.levels.len(), 2);
        let deep = m.row_rect(1, 0);
        assert_eq!(m.mouse(MouseKind::Up(Button::Left), deep.x, deep.y), Outcome::Pick(Cmd("deep", 7)));
        assert_eq!(m.mouse(MouseKind::Down(Button::Left), 70, 20), Outcome::Dismiss);
    }

    #[test]
    fn stays_on_screen() {
        let m = Open::new(sample(), 78, 23, false, Owner::Shell, SCREEN);
        let r = m.levels[0].rect;
        assert!(r.right() <= 80 && r.bottom() <= 24);
        let up = Open::new(sample(), 0, 22, true, Owner::Shell, SCREEN);
        assert_eq!(up.levels[0].rect.bottom(), 22);
    }
}
