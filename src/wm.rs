//! The window manager: stacking, focus, moving, resizing and hit-testing. It
//! knows nothing about the terminal, so all of it can be tested.

use crate::app::{App, DESKTOP, WinId};
use crate::assets::{self, Look};
use crate::canvas::Canvas;
use crate::geom::Rect;
use crate::sys::Sys;
use crate::ui;
use ratatui::style::{Modifier, Style};
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitleButton {
    Minimize,
    Maximize,
    Close,
}

const BUTTON_W: i32 = 3;

pub struct Window {
    pub id: WinId,
    pub app: Box<dyn App>,
    pub rect: Rect,
    pub maximized: bool,
    /// Place to return to when it stops being maximized.
    restore: Option<Rect>,
    pub minimized: bool,
    /// Set for dialogs: the window that waits for the answer, and why.
    pub owner: Option<(WinId, &'static str)>,
    pub last_tick: Instant,
}

impl Window {
    pub fn buttons(&self) -> &'static [TitleButton] {
        use TitleButton::*;
        match (self.owner.is_some(), self.app.resizable()) {
            (true, _) => &[Close],
            (false, true) => &[Minimize, Maximize, Close],
            (false, false) => &[Minimize, Close],
        }
    }

    pub fn has_menu(&self) -> bool {
        !self.app.menu().is_empty()
    }

    /// Area for the app's own drawing: inside the borders, below the menu bar
    /// and above the status strip.
    pub fn content(&self) -> Rect {
        let top = 1 + self.has_menu() as i32;
        let r = self.rect;
        Rect::new(r.x + 1, r.y + top, (r.w - 2).max(0), (r.h - top - 1 - self.has_status() as i32).max(0))
    }

    fn has_status(&self) -> bool {
        self.app.status().is_some()
    }

    fn button_rect(&self, i: usize) -> Rect {
        let n = self.buttons().len() as i32;
        Rect::new(self.rect.right() - 1 - (n - i as i32) * BUTTON_W, self.rect.y, BUTTON_W, 1)
    }

    /// Column range of each menu title.
    fn menu_rects(&self) -> Vec<Rect> {
        let mut x = self.rect.x + 1;
        self.app
            .menu()
            .iter()
            .map(|m| {
                let r = Rect::new(x, self.rect.y + 1, ui::label_width(m.label) + 2, 1);
                x = r.right();
                r
            })
            .collect()
    }

    pub fn menu_origin(&self, i: usize) -> (i32, i32) {
        self.menu_rects().get(i).map_or((self.rect.x + 1, self.rect.y + 2), |r| (r.x, r.y + 1))
    }

    fn frame_size(&self) -> (i32, i32) {
        (2, 2 + self.has_menu() as i32 + self.has_status() as i32)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Edges {
    pub left: bool,
    pub right: bool,
    pub top: bool,
    pub bottom: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    None,
    Button(WinId, TitleButton),
    /// The small icon at the left of the title bar.
    Icon(WinId),
    Title(WinId),
    Edge(WinId, Edges),
    Menu(WinId, usize),
    Content(WinId),
    /// Part of the window that does nothing.
    Frame(WinId),
}

#[derive(Clone, Copy, Debug)]
enum Drag {
    Move { id: WinId, dx: i32, dy: i32 },
    Size { id: WinId, edges: Edges, from: Rect, x: i32, y: i32 },
}

#[derive(Default)]
pub struct Wm {
    /// Back to front.
    pub windows: Vec<Window>,
    /// Space for windows: the screen without the taskbar.
    pub work: Rect,
    /// False while the desktop has the keyboard.
    pub focus_windows: bool,
    pub pressed: Option<(WinId, TitleButton)>,
    next_id: WinId,
    drag: Option<Drag>,
}

impl Wm {
    pub fn get(&self, id: WinId) -> Option<&Window> {
        self.windows.iter().find(|w| w.id == id)
    }

    pub fn get_mut(&mut self, id: WinId) -> Option<&mut Window> {
        self.windows.iter_mut().find(|w| w.id == id)
    }

    /// The window that gets the keyboard.
    pub fn active(&self) -> Option<WinId> {
        if !self.focus_windows {
            return None;
        }
        self.windows.iter().rev().find(|w| !w.minimized).map(|w| w.id)
    }

    /// The dialog that blocks `id`, if any.
    pub fn blocker(&self, id: WinId) -> Option<WinId> {
        let child = self.windows.iter().rev().find(|w| w.owner.is_some_and(|(o, _)| o == id && o != DESKTOP))?.id;
        Some(self.blocker(child).unwrap_or(child))
    }

    pub fn open(&mut self, app: Box<dyn App>, owner: Option<(WinId, &'static str)>, sys: &Sys) -> WinId {
        self.next_id += 1;
        let id = self.next_id;
        let want = app.size(sys);
        let mut w = Window {
            id,
            app,
            rect: Rect::default(),
            maximized: false,
            restore: None,
            minimized: false,
            owner,
            last_tick: Instant::now(),
        };
        let (fw, fh) = w.frame_size();
        let (ww, wh) = ((want.0 + fw).min(self.work.w.max(10)), (want.1 + fh).min(self.work.h.max(4)));
        let over = owner.and_then(|(o, _)| self.get(o)).map(|o| o.rect);
        w.rect = match over {
            Some(o) => o.centred(ww, wh),
            None if owner.is_some() => self.work.centred(ww, wh),
            None => {
                // Step each new window down and right, wrapping when it would
                // leave the screen.
                let step = (id as i32 - 1) % 8;
                let (rx, ry) = ((self.work.w - ww).max(0), (self.work.h - wh).max(0));
                let x = if rx > 0 { (rx / 3 + step * 3) % (rx + 1) } else { 0 };
                let y = if ry > 0 { (ry / 4 + step) % (ry + 1) } else { 0 };
                Rect::new(self.work.x + x, self.work.y + y, ww, wh)
            }
        };
        w.rect = self.keep_reachable(w.rect);
        self.windows.push(w);
        self.focus_windows = true;
        id
    }

    /// Keeps enough of the title bar on screen to grab it.
    fn keep_reachable(&self, r: Rect) -> Rect {
        let w = self.work;
        let x = r.x.clamp((w.x - r.w + 12).min(w.x), (w.right() - 6).max(w.x));
        let y = r.y.clamp(w.y, (w.bottom() - 1).max(w.y));
        Rect::new(x, y, r.w, r.h)
    }

    /// Removes a window together with any dialogs it owns.
    pub fn close(&mut self, id: WinId) {
        while let Some(child) = self.windows.iter().find(|w| w.owner.is_some_and(|(o, _)| o == id)).map(|w| w.id) {
            self.close(child);
        }
        self.windows.retain(|w| w.id != id);
        self.pressed = None;
        if self.windows.iter().all(|w| w.minimized) {
            self.focus_windows = false;
        }
    }

    /// Brings a window to the front, with the dialogs it owns above it. For a
    /// dialog, its owner comes along.
    pub fn raise(&mut self, id: WinId) {
        let mut root = id;
        while let Some((o, _)) = self.get(root).and_then(|w| w.owner).filter(|(o, _)| *o != DESKTOP) {
            root = o;
        }
        for n in self.family(root) {
            if let Some(i) = self.windows.iter().position(|w| w.id == n) {
                let mut w = self.windows.remove(i);
                w.minimized = false;
                self.windows.push(w);
            }
        }
        self.focus_windows = true;
    }

    /// A window, the dialogs it owns, the dialogs those own, and so on.
    fn family(&self, id: WinId) -> Vec<WinId> {
        let mut all = vec![id];
        let mut i = 0;
        while let Some(&o) = all.get(i) {
            all.extend(self.windows.iter().filter(|w| w.owner.is_some_and(|(p, _)| p == o)).map(|w| w.id));
            i += 1;
        }
        all
    }

    pub fn minimize(&mut self, id: WinId) {
        // Dialogs go down with their owner.
        let family = self.family(id);
        for w in self.windows.iter_mut().filter(|w| family.contains(&w.id)) {
            w.minimized = true;
        }
        if self.windows.iter().all(|w| w.minimized) {
            self.focus_windows = false;
        }
    }

    /// Gives a window a new content size, for games that change boards.
    pub fn set_content_size(&mut self, id: WinId, w: i32, h: i32) {
        let work = self.work;
        if let Some(win) = self.get_mut(id) {
            let (fw, fh) = win.frame_size();
            let r = win.rect;
            let (w, h) = (w + fw, h + fh);
            win.rect = Rect::new(r.x.min(work.right() - w).max(work.x), r.y.min(work.bottom() - h).max(work.y), w, h);
        }
    }

    pub fn toggle_maximize(&mut self, id: WinId) {
        if let Some(w) = self.get_mut(id)
            && w.app.resizable()
            && w.owner.is_none()
        {
            w.maximized = !w.maximized;
        }
        self.layout();
    }

    /// Fits maximized windows to the work area and puts restored ones back.
    fn layout(&mut self) {
        let work = self.work;
        for w in &mut self.windows {
            if w.maximized {
                w.restore.get_or_insert(w.rect);
                w.rect = work;
            } else if let Some(r) = w.restore.take() {
                w.rect = r;
            }
        }
    }

    /// The screen changed size.
    pub fn resize(&mut self, work: Rect) {
        if work == self.work {
            return;
        }
        self.work = work;
        for i in 0..self.windows.len() {
            let w = &self.windows[i];
            if !w.maximized {
                self.windows[i].rect = self.fit(w.rect, w.app.resizable());
            } else if let Some(r) = w.restore {
                // The place it will return to has to be on this screen too.
                self.windows[i].restore = Some(self.fit(r, w.app.resizable()));
            }
        }
        self.layout();
    }

    /// Moves a window into the work area, and shrinks it if it may.
    fn fit(&self, r: Rect, resizable: bool) -> Rect {
        let work = self.work;
        let r = if resizable { Rect::new(r.x, r.y, r.w.min(work.w.max(10)), r.h.min(work.h.max(4))) } else { r };
        let mut r = self.keep_reachable(r);
        // Bring it fully into view when it fits.
        if r.w <= work.w {
            r.x = r.x.min(work.right() - r.w).max(work.x);
        }
        if r.h <= work.h {
            r.y = r.y.min(work.bottom() - r.h).max(work.y);
        }
        r
    }

    pub fn hit(&self, x: i32, y: i32) -> Hit {
        let Some(w) = self.windows.iter().rev().find(|w| !w.minimized && w.rect.contains(x, y)) else {
            return Hit::None;
        };
        let (id, r) = (w.id, w.rect);
        let can_size = w.app.resizable() && !w.maximized;
        if y == r.y {
            if can_size && (x == r.x || x == r.right() - 1) {
                return Hit::Edge(id, Edges { left: x == r.x, right: x != r.x, top: true, bottom: false });
            }
            for (i, b) in w.buttons().iter().enumerate() {
                if w.button_rect(i).contains(x, y) {
                    return Hit::Button(id, *b);
                }
            }
            return if x > r.x && x < r.x + 4 { Hit::Icon(id) } else { Hit::Title(id) };
        }
        if can_size {
            let bottom = y == r.bottom() - 1;
            let e = Edges {
                left: x == r.x || (bottom && x == r.x + 1),
                right: x == r.right() - 1 || (bottom && x == r.right() - 2),
                top: false,
                bottom,
            };
            if e.left || e.right || e.bottom {
                return Hit::Edge(id, e);
            }
        }
        if w.has_menu() && y == r.y + 1 {
            return match w.menu_rects().iter().position(|m| m.contains(x, y)) {
                Some(i) => Hit::Menu(id, i),
                None => Hit::Frame(id),
            };
        }
        if w.content().contains(x, y) { Hit::Content(id) } else { Hit::Frame(id) }
    }

    pub fn start_move(&mut self, id: WinId, x: i32, y: i32) {
        if let Some(w) = self.get(id).filter(|w| !w.maximized) {
            self.drag = Some(Drag::Move { id, dx: x - w.rect.x, dy: y - w.rect.y });
        }
    }

    pub fn start_size(&mut self, id: WinId, edges: Edges, x: i32, y: i32) {
        if let Some(w) = self.get(id) {
            self.drag = Some(Drag::Size { id, edges, from: w.rect, x, y });
        }
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub fn drag_to(&mut self, x: i32, y: i32) {
        match self.drag {
            Some(Drag::Move { id, dx, dy }) => {
                let Some(r) = self.get(id).map(|w| w.rect) else { return };
                let r = self.keep_reachable(Rect::new(x - dx, y - dy, r.w, r.h));
                if let Some(w) = self.get_mut(id) {
                    w.rect = r;
                }
            }
            Some(Drag::Size { id, edges, from, x: x0, y: y0 }) => {
                let work = self.work;
                let Some(w) = self.get_mut(id) else { return };
                let (fw, fh) = w.frame_size();
                let (mw, mh) = w.app.min_size();
                let (mw, mh) = (mw + fw, mh + fh);
                let (dx, dy) = (x - x0, y - y0);
                let mut r = from;
                if edges.right {
                    r.w = (from.w + dx).max(mw);
                }
                if edges.bottom {
                    r.h = (from.h + dy).min(work.bottom() - from.y).max(mh);
                }
                if edges.left {
                    r.w = (from.w - dx).max(mw);
                    r.x = from.right() - r.w;
                }
                if edges.top {
                    r.h = (from.h - dy).min(from.bottom() - work.y).max(mh);
                    r.y = from.bottom() - r.h;
                }
                w.rect = r;
            }
            None => {}
        }
    }

    pub fn end_drag(&mut self) -> bool {
        self.drag.take().is_some()
    }

    /// Windows that take part in Alt+Tab and the taskbar, in opening order.
    pub fn top_level(&self) -> Vec<WinId> {
        let mut v: Vec<WinId> = self
            .windows
            .iter()
            .filter(|w| w.owner.is_none_or(|(o, _)| o == DESKTOP))
            .map(|w| w.id)
            .collect();
        v.sort();
        v
    }

    /// The same windows, most recently used first.
    pub fn recent(&self) -> Vec<WinId> {
        let mut v = Vec::new();
        for w in self.windows.iter().filter(|w| w.minimized).chain(self.windows.iter().filter(|w| !w.minimized)) {
            if w.owner.is_none_or(|(o, _)| o == DESKTOP) {
                v.insert(0, w.id);
            }
        }
        v
    }

    fn visible(&self) -> Vec<WinId> {
        self.windows.iter().filter(|w| !w.minimized && w.owner.is_none()).map(|w| w.id).collect()
    }

    pub fn cascade(&mut self) {
        let work = self.work;
        for (i, id) in self.visible().into_iter().enumerate() {
            let i = i as i32 % 8;
            let size = (work.w * 2 / 3, work.h * 2 / 3);
            self.set_rect(id, Rect::new(work.x + i * 3, work.y + i, size.0, size.1));
        }
    }

    /// Lays visible windows side by side, or in rows.
    pub fn tile(&mut self, side_by_side: bool) {
        let ids = self.visible();
        let n = ids.len() as i32;
        if n == 0 {
            return;
        }
        let w = self.work;
        let lines = (n as f64).sqrt() as i32;
        let mut k = 0;
        for line in 0..lines {
            let here = n / lines + (line < n % lines) as i32;
            for j in 0..here {
                let r = if side_by_side {
                    let (y0, y1) = (w.h * line / lines, w.h * (line + 1) / lines);
                    let (x0, x1) = (w.w * j / here, w.w * (j + 1) / here);
                    Rect::new(w.x + x0, w.y + y0, x1 - x0, y1 - y0)
                } else {
                    let (x0, x1) = (w.w * line / lines, w.w * (line + 1) / lines);
                    let (y0, y1) = (w.h * j / here, w.h * (j + 1) / here);
                    Rect::new(w.x + x0, w.y + y0, x1 - x0, y1 - y0)
                };
                self.set_rect(ids[k], r);
                k += 1;
            }
        }
    }

    fn set_rect(&mut self, id: WinId, r: Rect) {
        if let Some(w) = self.get_mut(id) {
            w.maximized = false;
            w.restore = None;
            if w.app.resizable() {
                w.rect = r;
            } else {
                (w.rect.x, w.rect.y) = (r.x, r.y);
            }
        }
    }

    pub fn draw(&mut self, c: &mut Canvas, open_menu: Option<(WinId, usize)>) {
        let active = self.active();
        let pressed = self.pressed;
        for w in self.windows.iter_mut().filter(|w| !w.minimized) {
            // A dialog keeps its owner's title bar lit.
            draw_window(w, c, active == Some(w.id), pressed, open_menu);
        }
    }
}

fn draw_window(
    w: &mut Window,
    c: &mut Canvas,
    active: bool,
    pressed: Option<(WinId, TitleButton)>,
    open_menu: Option<(WinId, usize)>,
) {
    let t = c.theme;
    let r = w.rect;
    ui::panel(c, r);
    // The title bar replaces the top border.
    let bar = Rect::new(r.x + 1, r.y, r.w - 2, 1);
    let st = if active {
        Style::new().fg(t.title_text).bg(t.title).add_modifier(Modifier::BOLD)
    } else {
        Style::new().fg(t.idle_title_text).bg(t.idle_title)
    };
    c.fill(bar, st);
    let buttons = w.buttons();
    let room = bar.w - 4 - buttons.len() as i32 * BUTTON_W;
    c.clipped(bar, |c| {
        assets::draw_small(c, w.app.icon(), bar.x, bar.y, Look::Normal);
        c.text_in(bar.x + 3, bar.y, room, &w.app.title(), st);
    });
    for (i, b) in buttons.iter().enumerate() {
        let br = w.button_rect(i);
        let down = pressed == Some((w.id, *b));
        let (l, d) = if down { (t.dark, t.light) } else { (t.light, t.dark) };
        let ch = match b {
            TitleButton::Minimize => '_',
            TitleButton::Maximize if w.maximized => '◱',
            TitleButton::Maximize => '□',
            TitleButton::Close => '×',
        };
        c.put(br.x, br.y, '▏', Style::new().fg(l).bg(t.face));
        c.put(br.x + 1, br.y, ch, t.face().add_modifier(Modifier::BOLD));
        c.put(br.x + 2, br.y, '▕', Style::new().fg(d).bg(t.face));
    }
    if w.has_menu() {
        for (i, (m, mr)) in w.app.menu().iter().zip(w.menu_rects()).enumerate() {
            let on = open_menu == Some((w.id, i));
            let st = if on { t.selected() } else { t.face() };
            c.clipped(Rect::new(r.x + 1, r.y, r.w - 2, r.h), |c| {
                c.fill(mr, st);
                ui::label(c, mr.x + 1, mr.y, m.label, st);
            });
        }
    }
    if let Some(s) = w.app.status() {
        c.text_in(r.x + 1, r.bottom() - 2, r.w - 2, &s, t.face());
    }
    let content = w.content();
    if !content.is_empty() {
        c.clipped(content, |c| w.app.draw(c, content, active));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Cx, Event};
    use crate::menu::{Menu, item, menu};

    struct Dummy {
        size: (i32, i32),
        fixed: bool,
        menu: bool,
    }
    impl App for Dummy {
        fn title(&self) -> String {
            "Dummy".into()
        }
        fn icon(&self) -> &'static str {
            "file"
        }
        fn size(&self, _: &Sys) -> (i32, i32) {
            self.size
        }
        fn resizable(&self) -> bool {
            !self.fixed
        }
        fn menu(&self) -> Vec<Menu> {
            if self.menu { vec![menu("&File", vec![item("x", "x")]), menu("&Edit", vec![])] } else { vec![] }
        }
        fn draw(&mut self, _: &mut Canvas, _: Rect, _: bool) {}
        fn event(&mut self, _: &Event, _: &mut Cx) {}
    }

    fn dummy() -> Box<Dummy> {
        Box::new(Dummy { size: (30, 8), fixed: false, menu: true })
    }

    fn wm() -> (Wm, Sys) {
        let mut wm = Wm::default();
        wm.resize(Rect::new(0, 0, 100, 30));
        (wm, Sys::for_test("wm"))
    }

    fn at(wm: &mut Wm, id: WinId, r: Rect) {
        wm.get_mut(id).unwrap().rect = r;
    }

    #[test]
    fn hit_testing_finds_every_part() {
        let (mut wm, sys) = wm();
        let id = wm.open(dummy(), None, &sys);
        at(&mut wm, id, Rect::new(10, 5, 32, 12));
        assert_eq!(wm.hit(9, 5), Hit::None);
        assert_eq!(wm.hit(12, 5), Hit::Icon(id));
        assert_eq!(wm.hit(20, 5), Hit::Title(id));
        assert_eq!(wm.hit(39, 5), Hit::Button(id, TitleButton::Close));
        assert_eq!(wm.hit(36, 5), Hit::Button(id, TitleButton::Maximize));
        assert_eq!(wm.hit(33, 5), Hit::Button(id, TitleButton::Minimize));
        assert_eq!(wm.hit(12, 6), Hit::Menu(id, 0));
        assert_eq!(wm.hit(18, 6), Hit::Menu(id, 1));
        assert_eq!(wm.hit(30, 6), Hit::Frame(id));
        assert_eq!(wm.hit(11, 7), Hit::Content(id));
        assert_eq!(wm.hit(20, 16), Hit::Edge(id, Edges { bottom: true, ..Edges::default() }));
        assert_eq!(wm.hit(41, 16), Hit::Edge(id, Edges { bottom: true, right: true, ..Edges::default() }));
        assert_eq!(wm.hit(10, 9), Hit::Edge(id, Edges { left: true, ..Edges::default() }));
        assert_eq!(wm.get(id).unwrap().content(), Rect::new(11, 7, 30, 9));
    }

    #[test]
    fn topmost_window_wins_and_raise_reorders() {
        let (mut wm, sys) = wm();
        let a = wm.open(dummy(), None, &sys);
        let b = wm.open(dummy(), None, &sys);
        at(&mut wm, a, Rect::new(10, 5, 32, 12));
        at(&mut wm, b, Rect::new(15, 7, 32, 12));
        assert_eq!((wm.hit(20, 10), wm.active()), (Hit::Content(b), Some(b)));
        wm.raise(a);
        assert_eq!((wm.hit(20, 10), wm.active()), (Hit::Content(a), Some(a)));
        wm.minimize(a);
        assert_eq!((wm.hit(20, 10), wm.active()), (Hit::Content(b), Some(b)));
        assert_eq!(wm.recent(), vec![b, a]);
        wm.minimize(b);
        assert_eq!(wm.active(), None);
        wm.raise(a);
        assert_eq!(wm.active(), Some(a));
    }

    #[test]
    fn dialogs_block_and_follow_their_owner() {
        let (mut wm, sys) = wm();
        let a = wm.open(dummy(), None, &sys);
        let b = wm.open(dummy(), None, &sys);
        let d = wm.open(dummy(), Some((a, "x")), &sys);
        let e = wm.open(dummy(), Some((d, "y")), &sys);
        assert_eq!((wm.blocker(a), wm.blocker(b)), (Some(e), None));
        wm.raise(b);
        assert_eq!(wm.active(), Some(b));
        wm.raise(a);
        assert_eq!(wm.windows.iter().map(|w| w.id).collect::<Vec<_>>(), vec![b, a, d, e]);
        assert_eq!(wm.top_level(), vec![a, b]);
        // Dialogs of dialogs go down and come back too.
        wm.minimize(a);
        assert_eq!(wm.windows.iter().filter(|w| !w.minimized).map(|w| w.id).collect::<Vec<_>>(), vec![b]);
        wm.raise(a);
        assert!(wm.windows.iter().all(|w| !w.minimized) && wm.active() == Some(e));
        wm.close(a);
        assert_eq!(wm.windows.len(), 1);
    }

    #[test]
    fn moving_keeps_the_title_bar_reachable() {
        let (mut wm, sys) = wm();
        let id = wm.open(dummy(), None, &sys);
        at(&mut wm, id, Rect::new(10, 5, 32, 12));
        wm.start_move(id, 20, 5);
        wm.drag_to(25, 8);
        assert_eq!(wm.get(id).unwrap().rect, Rect::new(15, 8, 32, 12));
        wm.drag_to(-500, -500);
        let r = wm.get(id).unwrap().rect;
        assert!(r.y == 0 && r.right() >= 12, "{r:?}");
        wm.drag_to(500, 500);
        let r = wm.get(id).unwrap().rect;
        assert!(r.y == 29 && r.x <= 94, "{r:?}");
        assert!(wm.end_drag() && !wm.end_drag());
    }

    #[test]
    fn resizing_respects_minimum_and_opposite_edge() {
        let (mut wm, sys) = wm();
        let id = wm.open(dummy(), None, &sys);
        at(&mut wm, id, Rect::new(10, 5, 32, 12));
        wm.start_size(id, Edges { left: true, ..Edges::default() }, 10, 8);
        wm.drag_to(5, 8);
        assert_eq!(wm.get(id).unwrap().rect, Rect::new(5, 5, 37, 12));
        wm.drag_to(90, 8);
        let r = wm.get(id).unwrap().rect;
        assert_eq!((r.w, r.right()), (22, 42));
        wm.end_drag();
        wm.start_size(id, Edges { right: true, bottom: true, ..Edges::default() }, r.right() - 1, r.bottom() - 1);
        wm.drag_to(0, 0);
        let r = wm.get(id).unwrap().rect;
        assert_eq!((r.w, r.h), (22, 7));
    }

    #[test]
    fn maximize_and_restore() {
        let (mut wm, sys) = wm();
        let id = wm.open(dummy(), None, &sys);
        at(&mut wm, id, Rect::new(10, 5, 32, 12));
        wm.toggle_maximize(id);
        assert_eq!(wm.get(id).unwrap().rect, wm.work);
        wm.resize(Rect::new(0, 0, 80, 20));
        assert_eq!(wm.get(id).unwrap().rect, wm.work);
        wm.start_move(id, 5, 0);
        assert!(!wm.dragging());
        wm.toggle_maximize(id);
        assert_eq!(wm.get(id).unwrap().rect, Rect::new(10, 5, 32, 12));
        // The screen got smaller meanwhile: it must not come back outside it.
        wm.toggle_maximize(id);
        wm.resize(Rect::new(0, 0, 30, 9));
        wm.toggle_maximize(id);
        assert_eq!(wm.get(id).unwrap().rect, Rect::new(0, 0, 30, 9));
        wm.resize(Rect::new(0, 0, 80, 20));
        let fixed = wm.open(Box::new(Dummy { size: (10, 5), fixed: true, menu: false }), None, &sys);
        wm.toggle_maximize(fixed);
        assert!(!wm.get(fixed).unwrap().maximized);
    }

    #[test]
    fn tiling_covers_the_work_area() {
        let (mut wm, sys) = wm();
        for _ in 0..5 {
            wm.open(dummy(), None, &sys);
        }
        for side in [true, false] {
            wm.tile(side);
            let area: i32 = wm.windows.iter().map(|w| w.rect.w * w.rect.h).sum();
            assert_eq!(area, 100 * 30);
            for (i, a) in wm.windows.iter().enumerate() {
                assert!(wm.windows[i + 1..].iter().all(|b| !a.rect.intersects(&b.rect)));
            }
        }
        wm.cascade();
        assert!(wm.windows.iter().all(|w| w.rect.w == 66));
    }

    #[test]
    fn small_screens_shrink_windows() {
        let (mut wm, sys) = wm();
        let id = wm.open(Box::new(Dummy { size: (300, 100), fixed: false, menu: false }), None, &sys);
        assert_eq!(wm.get(id).unwrap().rect, Rect::new(0, 0, 100, 30));
        wm.resize(Rect::new(0, 0, 40, 10));
        assert_eq!(wm.get(id).unwrap().rect, Rect::new(0, 0, 40, 10));
    }
}
