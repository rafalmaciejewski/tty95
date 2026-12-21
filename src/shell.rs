//! The desktop as a whole: icons, taskbar, Start menu, and routing every event
//! to whoever should get it. Draws on a canvas and never touches the terminal.

use crate::app::{Action, Answer, App, Cx, DESKTOP, Event, Mouse, WinId};
use crate::apps;
use crate::assets::{self, Look};
use crate::background;
use crate::config::StartItem;
use crate::canvas::{Canvas, text_width};
use crate::desktop::Desktop;
use crate::dialogs::MessageBox;
use crate::files::{self, Kind};
use crate::geom::Rect;
use crate::menu::{self, Cmd, Item, Outcome, Owner, item, sub};
use crate::savers::Saver;
use crate::splash;
use crate::surface;
use crate::sys::Sys;
use crate::term::input::{Button, Input, Key, KeyCode, MouseKind, RawMouse};
use crate::ui;
use crate::wm::{Hit, TitleButton, Wm};
use ratatui::style::{Modifier, Style};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

pub const TASKBAR_H: i32 = 2;
const START: Rect = Rect::new(1, 1, 10, 1);
const DOUBLE_CLICK: Duration = Duration::from_millis(450);
/// The window switcher commits this long after the last Alt+Tab.
const SWITCH_AFTER: Duration = Duration::from_millis(900);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    Quit,
    Restart,
}

struct Switcher {
    ids: Vec<WinId>,
    at: usize,
    since: Instant,
}

/// Who receives the mouse until the button is released.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Capture {
    None,
    Content(WinId),
    Desktop,
    Start,
    Task(WinId),
}

pub struct Shell {
    pub sys: Sys,
    pub wm: Wm,
    pub desktop: Desktop,
    menu: Option<menu::Open>,
    switcher: Option<Switcher>,
    saver: Option<Box<dyn Saver>>,
    /// Startup screen: since when, and how often it was drawn.
    splash: Option<(Instant, u32)>,
    /// Shut-down screen, since when, and what to do after it.
    farewell: Option<(Instant, Exit)>,
    pub exit: Option<Exit>,
    screen: Rect,
    pixel_mouse: bool,
    capture: Capture,
    last_click: Option<(Instant, i32, i32, Button)>,
    last_input: Instant,
    last_mouse: (i32, i32),
    clock: String,
    /// The open menu, if any, is the Start menu.
    start_open: bool,
    /// Shell commands in the open Start menu.
    commands: Vec<String>,
    config_checked: Instant,
    files_stamp: [Option<SystemTime>; 2],
    pub dirty: bool,
}

impl Shell {
    pub fn new(sys: Sys, pixel_mouse: bool, now: Instant) -> Shell {
        let _ = std::fs::create_dir_all(&sys.paths.desktop);
        let mut s = Shell {
            desktop: Desktop::new(&sys),
            sys,
            wm: Wm::default(),
            menu: None,
            switcher: None,
            saver: None,
            splash: None,
            farewell: None,
            exit: None,
            screen: Rect::default(),
            pixel_mouse,
            capture: Capture::None,
            last_click: None,
            last_input: now,
            last_mouse: (0, 0),
            clock: String::new(),
            start_open: false,
            commands: Vec::new(),
            config_checked: now,
            files_stamp: Default::default(),
            dirty: true,
        };
        s.files_stamp = s.sys.files_stamp();
        s.clock = clock_text();
        s
    }

    pub fn start_splash(&mut self, now: Instant) {
        self.splash = self.sys.cfg.splash.then_some((now, 0));
    }

    fn taskbar(&self) -> Rect {
        Rect::new(0, self.screen.bottom() - TASKBAR_H, self.screen.w, TASKBAR_H)
    }

    pub fn resize(&mut self, w: i32, h: i32, cell: (u32, u32)) {
        let screen = Rect::new(0, 0, w, h);
        if screen != self.screen || cell != self.sys.cell {
            self.screen = screen;
            self.sys.cell = cell;
            self.wm.resize(Rect::new(0, 0, w, (h - TASKBAR_H).max(1)));
            self.menu = None;
            self.dirty = true;
        }
    }

    // ---- Windows -----------------------------------------------------------

    pub fn open(&mut self, app: Box<dyn App>) -> WinId {
        self.dirty = true;
        self.wm.open(app, None, &self.sys)
    }

    fn dialog(&mut self, tag: &'static str, app: impl App + 'static) {
        self.dirty = true;
        self.wm.open(Box::new(app), Some((DESKTOP, tag)), &self.sys);
    }

    /// Runs `f` on a window's app and then carries out what it asked for.
    fn with_app(&mut self, id: WinId, f: impl FnOnce(&mut dyn App, &mut Cx)) {
        self.dirty = true;
        let out = self.ask_app(id, f);
        self.perform(out);
    }

    fn ask_app(&mut self, id: WinId, f: impl FnOnce(&mut dyn App, &mut Cx)) -> Vec<Action> {
        let mut out = Vec::new();
        if let Some(w) = self.wm.get_mut(id) {
            let area = w.content();
            f(w.app.as_mut(), &mut Cx { sys: &mut self.sys, win: id, area, out: &mut out });
        }
        out
    }

    fn request_close(&mut self, id: WinId) {
        if let Some(b) = self.wm.blocker(id) {
            return self.wm.raise(b);
        }
        let owner = self.wm.get(id).and_then(|w| w.owner);
        let mut ok = false;
        self.with_app(id, |a, cx| ok = a.can_close(cx));
        if ok {
            if owner.is_some() {
                self.perform(vec![Action::Answer(id, Answer::Cancel)]);
            } else {
                self.wm.close(id);
            }
        }
    }

    pub fn perform(&mut self, actions: Vec<Action>) {
        for a in actions {
            self.dirty = true;
            match a {
                Action::Dialog { owner, tag, app } => {
                    self.wm.open(app, Some((owner, tag)), &self.sys);
                }
                Action::Answer(id, answer) => {
                    let owner = self.wm.get(id).and_then(|w| w.owner);
                    self.wm.close(id);
                    match owner {
                        Some((DESKTOP, tag)) => {
                            if from_desktop(tag) {
                                // The desktop asked, so it gets the keyboard back.
                                self.wm.focus_windows = false;
                            }
                            self.answered(tag, answer);
                        }
                        Some((o, tag)) => {
                            self.wm.raise(o);
                            self.with_app(o, |a, cx| a.answer(tag, answer, cx));
                        }
                        None => {}
                    }
                }
                Action::Close(id) => {
                    let owner = self.wm.get(id).and_then(|w| w.owner);
                    self.wm.close(id);
                    if let Some((o, _)) = owner.filter(|(o, _)| *o != DESKTOP) {
                        self.wm.raise(o);
                    }
                }
                Action::Popup { win, x, y, items } => {
                    self.menu = Some(menu::Open::new(items, x, y, false, Owner::Window(win), self.screen));
                    self.start_open = false;
                }
                Action::Resize(id, w, h) => self.wm.set_content_size(id, w, h),
                Action::Launch(name) => self.launch(name),
                Action::OpenPath(p) => self.open_path(&p),
                Action::RunCommand(line) => {
                    let app = apps::terminal::Terminal::command(&line, &self.sys);
                    self.open(Box::new(app));
                }
                Action::FilesChanged => self.files_changed(),
                Action::ConfigChanged => {
                    if let Err(e) = self.sys.save_config() {
                        self.dialog("", MessageBox::error("Settings", &format!("Your settings could not be saved: {e}")));
                    }
                }
                Action::PreviewSaver(name) => self.start_saver(&name),
                Action::ShutDown { restart } => {
                    self.farewell = Some((Instant::now(), if restart { Exit::Restart } else { Exit::Quit }));
                }
            }
        }
    }

    pub fn files_changed(&mut self) {
        self.files_stamp = self.sys.files_stamp();
        self.sys.trash.refresh();
        self.desktop.reload(&self.sys);
        let ids: Vec<WinId> = self.wm.windows.iter().map(|w| w.id).collect();
        for id in ids {
            self.with_app(id, |a, cx| a.files_changed(cx));
        }
    }

    pub fn launch(&mut self, name: &'static str) {
        // One window is enough for these.
        const SINGLE: &[&str] = &["taskman", "display", "bin", "run"];
        if SINGLE.contains(&name)
            && let Some(w) = self.wm.windows.iter().find(|w| w.app.icon() == apps::icon_of(name) && w.owner.is_none())
        {
            return self.wm.raise(w.id);
        }
        match name {
            "shutdown" => return self.ask_shut_down(),
            "help" => return self.dialog("", help()),
            "config" => {
                let p = self.sys.paths.config.clone();
                if !p.exists() {
                    self.perform(vec![Action::ConfigChanged]);
                }
                return self.open_path(&p);
            }
            "web" => {
                let text = "The Internet is coming soon to tty95.\n\nPlease keep your modem plugged in.";
                return self.dialog("", MessageBox::info("Internet", text).with_icon("web"));
            }
            _ => {}
        }
        if let Some(app) = apps::create(name, &self.sys) {
            self.open(app);
        }
    }

    pub fn open_path(&mut self, p: &Path) {
        let name = files::name_of(p);
        if !p.exists() {
            return self.dialog("", MessageBox::error(&name, &format!("{} cannot be found.", p.display())));
        }
        let app: Result<Box<dyn App>, String> = match files::kind(p) {
            Kind::Folder => Ok(Box::new(apps::explorer::Explorer::new(p, &self.sys))),
            Kind::Picture => apps::paint::Paint::open(p, &self.sys).map(|a| Box::new(a) as Box<dyn App>),
            _ if files::looks_like_text(p) => apps::notepad::Notepad::open(p).map(|a| Box::new(a) as Box<dyn App>),
            Kind::Program => Ok(Box::new(apps::terminal::Terminal::program(p, &self.sys))),
            _ => Err("tty95 has no program that can show this kind of file.".to_string()),
        };
        match app {
            Ok(a) => {
                self.open(a);
            }
            Err(e) => self.dialog("", MessageBox::error(&name, &e)),
        }
    }

    // ---- Shutting down -----------------------------------------------------

    fn ask_shut_down(&mut self) {
        let open = self.wm.windows.iter().find(|w| matches!(w.owner, Some((DESKTOP, "shutdown" | "lose-quit" | "lose-restart"))));
        if let Some(id) = open.map(|w| w.id) {
            self.dirty = true;
            return self.wm.raise(id);
        }
        self.dialog("shutdown", apps::shutdown::ShutDown::new());
    }

    fn shut_down(&mut self, restart: bool) {
        let lost: Vec<String> = self.wm.windows.iter().filter_map(|w| w.app.unsaved()).collect();
        if lost.is_empty() {
            return self.perform(vec![Action::ShutDown { restart }]);
        }
        let text = format!("If you shut down now you will lose:\n\n{}\n\nShut down anyway?", lost.join("\n"));
        self.dialog(if restart { "lose-restart" } else { "lose-quit" }, MessageBox::confirm("Shut Down", &text));
    }

    /// Answers to dialogs that belong to the desktop.
    fn answered(&mut self, tag: &'static str, a: Answer) {
        match (tag, a) {
            ("shutdown", Answer::Text(t)) => self.shut_down(t == "restart"),
            ("lose-quit", Answer::Yes) => self.perform(vec![Action::ShutDown { restart: false }]),
            ("lose-restart", Answer::Yes) => self.perform(vec![Action::ShutDown { restart: true }]),
            (tag, a) => {
                let out = self.desktop.answered(tag, a, &mut self.sys);
                self.perform(out);
            }
        }
    }

    // ---- Menus -------------------------------------------------------------

    fn start_menu(&mut self, by_key: bool) {
        self.commands.clear();
        let tree = self.sys.cfg.taskbar.start_menu.clone();
        let mut items = start_items(&tree, &mut self.commands);
        // There must always be a way out.
        if !tree.iter().any(|i| i.has("shutdown")) {
            let last = StartItem { app: Some("shutdown".into()), ..StartItem::default() };
            items.extend(start_items(&[last], &mut self.commands));
        }
        let y = self.taskbar().y;
        let m = menu::Open::new(items, 0, y, true, Owner::Shell, self.screen);
        self.menu = Some(if by_key { m.with_first_selected() } else { m });
        self.start_open = true;
        self.dirty = true;
    }

    fn system_menu(&mut self, id: WinId, x: i32, y: i32, up: bool) {
        let Some(w) = self.wm.get(id) else { return };
        let size = w.app.resizable() && w.owner.is_none();
        let n = id as usize;
        let items = vec![
            item("&Restore", "w.restore").arg(n).enabled(w.maximized || w.minimized),
            item("Mi&nimize", "w.min").arg(n).enabled(!w.minimized && w.owner.is_none()),
            item("Ma&ximize", "w.max").arg(n).enabled(size && !w.maximized),
            Item::Sep,
            item("&Close", "w.close").arg(n).keys("Alt+F4"),
        ];
        // A context menu, not the Start menu, even though both open upwards.
        let y = if up { y - items.len() as i32 - 2 } else { y };
        self.menu = Some(menu::Open::new(items, x, y, false, Owner::Shell, self.screen));
        self.start_open = false;
    }

    fn taskbar_menu(&mut self, x: i32) {
        let items = vec![
            item("&Cascade Windows", "t.cascade"),
            item("Tile &Horizontally", "t.rows"),
            item("Tile &Vertically", "t.columns"),
            item("&Minimize All Windows", "t.min"),
            Item::Sep,
            item("&Task Manager", "taskman"),
            item("P&roperties", "display"),
        ];
        let y = self.taskbar().y - items.len() as i32 - 2;
        self.menu = Some(menu::Open::new(items, x, y, false, Owner::Shell, self.screen));
        self.start_open = false;
    }

    fn open_bar_menu(&mut self, id: WinId, i: usize, by_key: bool) {
        let Some(w) = self.wm.get(id) else { return };
        let mut menus = w.app.menu();
        if i >= menus.len() {
            return;
        }
        let (x, y) = w.menu_origin(i);
        let m = menu::Open::new(menus.swap_remove(i).items, x, y, false, Owner::Bar(id, i), self.screen);
        self.menu = Some(if by_key { m.with_first_selected() } else { m });
        self.start_open = false;
        self.dirty = true;
    }

    fn menu_outcome(&mut self, o: Outcome) {
        self.dirty = true;
        let Some(owner) = self.menu.as_ref().map(|m| m.owner) else { return };
        match o {
            Outcome::Keep => {}
            Outcome::Close | Outcome::Dismiss => self.menu = None,
            Outcome::Side(d) => {
                if let Owner::Bar(id, i) = owner {
                    let n = self.wm.get(id).map_or(0, |w| w.app.menu().len()) as i32;
                    if n > 0 {
                        self.open_bar_menu(id, (i as i32 + d).rem_euclid(n) as usize, true);
                    }
                }
            }
            Outcome::Pick(cmd) => {
                self.menu = None;
                match owner {
                    Owner::Bar(id, _) | Owner::Window(id) if id != DESKTOP => {
                        self.with_app(id, |a, cx| a.command(&cmd, cx));
                    }
                    Owner::Shell => self.command(cmd),
                    _ => {
                        let out = self.desktop.command(&cmd, &mut self.sys);
                        self.perform(out);
                    }
                }
            }
        }
    }

    fn command(&mut self, cmd: Cmd) {
        let id = cmd.1 as WinId;
        match cmd.0 {
            "w.restore" => {
                let was_max = self.wm.get(id).is_some_and(|w| w.maximized && !w.minimized);
                self.wm.raise(id);
                if was_max {
                    self.wm.toggle_maximize(id);
                }
            }
            "w.min" => self.wm.minimize(id),
            "w.max" => {
                self.wm.raise(id);
                if self.wm.get(id).is_some_and(|w| !w.maximized) {
                    self.wm.toggle_maximize(id);
                }
            }
            "w.close" => self.request_close(id),
            "t.cascade" => self.wm.cascade(),
            "t.rows" => self.wm.tile(false),
            "t.columns" => self.wm.tile(true),
            "t.min" => self.wm.top_level().into_iter().for_each(|id| self.wm.minimize(id)),
            "start.command" => {
                if let Some(line) = self.commands.get(cmd.1).cloned() {
                    self.perform(vec![Action::RunCommand(line)]);
                }
            }
            name => self.launch(name),
        }
    }

    // ---- Input -------------------------------------------------------------

    pub fn input(&mut self, ev: Input, now: Instant) {
        let moved = matches!(ev, Input::Mouse(RawMouse { kind: MouseKind::Move, .. }));
        if matches!(ev, Input::Reply(_)) {
            return;
        }
        self.last_input = now;
        if self.splash.is_some() {
            if matches!(ev, Input::Key(_) | Input::Mouse(RawMouse { kind: MouseKind::Down(_), .. })) {
                self.splash = None;
                self.dirty = true;
            }
            return;
        }
        if self.farewell.is_some() {
            if !moved && !matches!(ev, Input::Focus(_)) {
                self.exit = self.farewell.map(|f| f.1);
            }
            return;
        }
        if self.saver.is_some() {
            // The release of the click that started a preview does not count.
            if !matches!(ev, Input::Focus(_) | Input::Mouse(RawMouse { kind: MouseKind::Up(_), .. })) {
                self.saver = None;
                self.dirty = true;
            }
            return;
        }
        match ev {
            Input::Key(k) => self.key(k, now),
            Input::Mouse(m) => self.mouse(m, now),
            Input::Paste(s) => {
                if let Some(id) = self.wm.active() {
                    self.with_app(id, |a, cx| a.event(&Event::Paste(s), cx));
                }
            }
            Input::Focus(true) => self.files_changed(),
            _ => {}
        }
    }

    fn key(&mut self, k: Key, now: Instant) {
        self.dirty = true;
        let alt = k.mods.alt && !k.mods.ctrl;
        // F6 is the second binding for terminals and desktops that keep
        // Alt+Tab to themselves.
        if (k.code == KeyCode::Tab && alt) || (k.code == KeyCode::F(6) && !k.mods.ctrl) {
            self.menu = None;
            return self.switch(if k.mods.shift { -1 } else { 1 }, now);
        }
        if self.switcher.is_some() {
            if k.code == KeyCode::Esc {
                self.switcher = None;
                return;
            }
            self.commit_switch();
            if k.code == KeyCode::Enter {
                return;
            }
        }
        if (k.code == KeyCode::Esc && k.mods.ctrl) || k.code == KeyCode::F(12) {
            if self.menu.take().is_none() {
                self.start_menu(true);
            }
            return;
        }
        if let Some(m) = &mut self.menu {
            let o = m.key(&k);
            return self.menu_outcome(o);
        }
        if k.code == KeyCode::F(4) && alt {
            return match self.wm.active() {
                Some(id) => self.request_close(id),
                None => self.launch("shutdown"),
            };
        }
        let Some(id) = self.wm.active() else {
            if let Some(d) = self.desktop_dialog() {
                return self.wm.raise(d);
            }
            let out = self.desktop.key(&k, &mut self.sys);
            return self.perform(out);
        };
        let id = self.wm.blocker(id).unwrap_or(id);
        let w = self.wm.get(id);
        if !w.is_some_and(|w| w.app.grabs_keys()) {
            if k.code == KeyCode::F(10) && w.is_some_and(|w| w.has_menu()) {
                return self.open_bar_menu(id, 0, true);
            }
            if let (true, KeyCode::Char(ch)) = (alt, k.code) {
                let ch = ch.to_ascii_lowercase();
                if ch == ' ' {
                    if let Some(r) = w.map(|w| w.rect) {
                        self.system_menu(id, r.x, r.y + 1, false);
                    }
                    return;
                }
                let hit = w.and_then(|w| w.app.menu().iter().position(|m| ui::hotkey(m.label) == Some(ch)));
                if let Some(i) = hit {
                    return self.open_bar_menu(id, i, true);
                }
            }
        }
        self.with_app(id, |a, cx| a.event(&Event::Key(k), cx));
    }

    fn switch(&mut self, d: i32, now: Instant) {
        match &mut self.switcher {
            Some(s) => {
                s.at = (s.at as i32 + d).rem_euclid(s.ids.len() as i32) as usize;
                s.since = now;
            }
            None => {
                let ids = self.wm.recent();
                if ids.is_empty() {
                    return;
                }
                // Start on the window behind the current one.
                let first = if self.wm.active().is_some() { d.rem_euclid(ids.len() as i32) as usize } else { 0 };
                self.switcher = Some(Switcher { ids, at: first, since: now });
            }
        }
    }

    fn commit_switch(&mut self) {
        if let Some(s) = self.switcher.take()
            && let Some(id) = s.ids.get(s.at)
        {
            self.wm.raise(*id);
        }
        self.dirty = true;
    }

    fn mouse(&mut self, raw: RawMouse, now: Instant) {
        let (cw, ch) = (self.sys.cell.0 as i32, self.sys.cell.1 as i32);
        // Work out both the cell and the pixel, whichever we were given.
        let (px, py) = if self.pixel_mouse {
            (raw.x.max(0), raw.y.max(0))
        } else {
            (raw.x * cw + cw / 2, raw.y * ch + ch / 2)
        };
        let x = (px / cw).clamp(0, self.screen.w - 1);
        let y = (py / ch).clamp(0, self.screen.h - 1);
        let mut clicks = 1;
        if let MouseKind::Down(b) = raw.kind {
            if self.last_click.is_some_and(|(t, lx, ly, lb)| {
                lb == b && now.duration_since(t) <= DOUBLE_CLICK && (lx - x).abs() <= 1 && ly == y
            }) {
                clicks = 2;
                self.last_click = None;
            } else {
                self.last_click = Some((now, x, y, b));
            }
            self.dirty = true;
        }
        if raw.kind == MouseKind::Move && self.last_mouse == (x, y) && !self.pixel_mouse {
            return;
        }
        self.last_mouse = (x, y);
        if self.switcher.is_some() && matches!(raw.kind, MouseKind::Down(_)) {
            self.commit_switch();
        }

        if let Some(m) = &mut self.menu {
            let owner = m.owner;
            // Moving along the menu bar switches menus.
            if let (Owner::Bar(id, i), Hit::Menu(hid, hi)) = (owner, self.wm.hit(x, y))
                && !m.contains(x, y)
                && id == hid
            {
                match raw.kind {
                    MouseKind::Move | MouseKind::Drag(_) if hi != i => return self.open_bar_menu(id, hi, false),
                    MouseKind::Down(_) if hi == i => {
                        self.menu = None;
                        return;
                    }
                    MouseKind::Down(_) => return self.open_bar_menu(id, hi, false),
                    _ => return,
                }
            }
            let o = m.mouse(raw.kind, x, y);
            let through = o == Outcome::Dismiss;
            self.menu_outcome(o);
            if !through {
                return;
            }
            // The click that closes the Start menu must not reopen it.
            if START.contains(x, y - self.taskbar().y) && owner == Owner::Shell {
                return;
            }
        }

        let make = |area: Rect| Mouse {
            kind: raw.kind,
            x: x - area.x,
            y: y - area.y,
            px: px - area.x * cw,
            py: py - area.y * ch,
            mods: raw.mods,
            clicks,
        };

        match raw.kind {
            MouseKind::Down(b) => self.press(b, x, y, clicks, make),
            MouseKind::Drag(_) => {
                if self.wm.dragging() {
                    self.wm.drag_to(x, y);
                    self.dirty = true;
                } else {
                    self.captured(make);
                }
            }
            MouseKind::Up(_) => self.release(x, y, make),
            MouseKind::Move | MouseKind::Wheel(_) => {
                if let Hit::Content(id) = self.wm.hit(x, y)
                    && self.wm.blocker(id).is_none()
                {
                    let ev = make(self.wm.get(id).map(|w| w.content()).unwrap_or_default());
                    let status = |s: &Shell| s.wm.get(id).and_then(|w| w.app.status());
                    let before = status(self);
                    let out = self.ask_app(id, |a, cx| a.event(&Event::Mouse(ev), cx));
                    // Hovering rarely changes anything on screen, so it only
                    // redraws when the status text did.
                    self.dirty |= raw.kind != MouseKind::Move || status(self) != before;
                    self.perform(out);
                }
            }
        }
    }

    fn captured(&mut self, make: impl Fn(Rect) -> Mouse) {
        match self.capture {
            Capture::Content(id) => {
                let ev = make(self.wm.get(id).map(|w| w.content()).unwrap_or_default());
                self.with_app(id, |a, cx| a.event(&Event::Mouse(ev), cx));
            }
            Capture::Desktop => {
                let out = self.desktop.mouse(&make(self.wm.work), self.wm.work, &mut self.sys);
                self.perform(out);
                self.dirty = true;
            }
            _ => {}
        }
    }

    fn press(&mut self, b: Button, x: i32, y: i32, clicks: u8, make: impl Fn(Rect) -> Mouse) {
        // A menu may have swallowed the release of the last press.
        self.capture = Capture::None;
        let bar = self.taskbar();
        if bar.contains(x, y) {
            if START.contains(x, y - bar.y) || (x <= START.x && b == Button::Left) {
                if b == Button::Left {
                    self.start_menu(false);
                    self.capture = Capture::Start;
                }
            } else if let Some(id) = self.task_at(x) {
                if b == Button::Right {
                    self.system_menu(id, x, bar.y, true);
                } else {
                    self.capture = Capture::Task(id);
                }
            } else if b == Button::Right {
                self.taskbar_menu(x);
            }
            return;
        }
        let hit = self.wm.hit(x, y);
        let id = match hit {
            Hit::None => {
                if let Some(d) = self.desktop_dialog() {
                    return self.wm.raise(d);
                }
                self.wm.focus_windows = false;
                self.capture = Capture::Desktop;
                return self.captured(make);
            }
            Hit::Button(id, _) | Hit::Icon(id) | Hit::Title(id) | Hit::Content(id) | Hit::Frame(id) => id,
            Hit::Edge(id, _) | Hit::Menu(id, _) => id,
        };
        self.wm.raise(id);
        if self.wm.blocker(id).is_some() {
            return;
        }
        match hit {
            Hit::Content(id) => {
                self.capture = Capture::Content(id);
                self.captured(make);
            }
            _ if b == Button::Right => {
                if matches!(hit, Hit::Title(_) | Hit::Icon(_)) {
                    self.system_menu(id, x, y + 1, false);
                }
            }
            Hit::Button(id, tb) => self.wm.pressed = Some((id, tb)),
            Hit::Icon(id) if clicks == 2 => self.request_close(id),
            Hit::Icon(id) => {
                if let Some(r) = self.wm.get(id).map(|w| w.rect) {
                    self.system_menu(id, r.x, r.y + 1, false);
                }
            }
            Hit::Title(id) if clicks == 2 => self.wm.toggle_maximize(id),
            Hit::Title(id) => self.wm.start_move(id, x, y),
            Hit::Edge(id, e) => self.wm.start_size(id, e, x, y),
            Hit::Menu(id, i) => self.open_bar_menu(id, i, false),
            _ => {}
        }
    }

    fn release(&mut self, x: i32, y: i32, make: impl Fn(Rect) -> Mouse) {
        self.dirty = true;
        self.wm.end_drag();
        if let Some((id, tb)) = self.wm.pressed.take() {
            if self.wm.hit(x, y) == Hit::Button(id, tb) {
                match tb {
                    TitleButton::Minimize => self.wm.minimize(id),
                    TitleButton::Maximize => self.wm.toggle_maximize(id),
                    TitleButton::Close => self.request_close(id),
                }
            }
            return;
        }
        if let Capture::Task(id) = self.capture
            && self.taskbar().contains(x, y)
            && self.task_at(x) == Some(id)
        {
            let top = self.wm.active().map(|a| self.root(a));
            if top == Some(id) { self.wm.minimize(id) } else { self.wm.raise(id) }
        }
        self.captured(make);
        self.capture = Capture::None;
    }

    /// An open question about something on the desktop. It blocks the desktop,
    /// as the dialogs of a window block that window.
    fn desktop_dialog(&self) -> Option<WinId> {
        self.wm.windows.iter().find(|w| matches!(w.owner, Some((DESKTOP, tag)) if from_desktop(tag))).map(|w| w.id)
    }

    /// The window a dialog ultimately belongs to.
    fn root(&self, mut id: WinId) -> WinId {
        while let Some((o, _)) = self.wm.get(id).and_then(|w| w.owner).filter(|(o, _)| *o != DESKTOP) {
            id = o;
        }
        id
    }

    // ---- Time --------------------------------------------------------------

    fn start_saver(&mut self, name: &str) {
        self.saver = crate::savers::create(name);
        self.dirty |= self.saver.is_some();
    }

    /// Takes over changes made to the settings file by an editor.
    fn check_config(&mut self) {
        match self.sys.reload_config() {
            None => {}
            Some(Ok(())) => {
                self.desktop.reload(&self.sys);
                self.dirty = true;
            }
            Some(Err(e)) => {
                let text = format!("The settings file has a mistake in it, so it was not used.\n\n{}", e.trim());
                self.dialog("", MessageBox::error("Settings", &text));
            }
        }
    }

    /// Runs whatever is due and says how long to wait for the next thing.
    pub fn tick(&mut self, now: Instant) -> Duration {
        let mut next = Duration::from_millis(1000);
        if let Some((since, _)) = self.splash {
            self.dirty = true;
            if now.duration_since(since) < splash::LENGTH {
                return Duration::from_millis(40);
            }
            self.splash = None;
        }
        if let Some((since, exit)) = self.farewell {
            let left = Duration::from_millis(3500).saturating_sub(now.duration_since(since));
            if left.is_zero() {
                self.exit = Some(exit);
            }
            return left;
        }
        if self.saver.is_some() {
            self.dirty = true;
            return Duration::from_millis(40);
        }
        let idle = Duration::from_secs(self.sys.cfg.screensaver_minutes as u64 * 60);
        if !idle.is_zero() && now.duration_since(self.last_input) >= idle {
            let name = self.sys.cfg.screensaver.clone();
            self.start_saver(&name);
        }
        if let Some(s) = &self.switcher {
            let left = SWITCH_AFTER.saturating_sub(now.duration_since(s.since));
            if left.is_zero() {
                self.commit_switch();
            } else {
                next = next.min(left);
            }
        }
        if now.duration_since(self.config_checked) >= Duration::from_secs(1) {
            self.config_checked = now;
            self.check_config();
            // Other programs, or another tty95, may have changed files.
            if self.sys.files_stamp() != self.files_stamp {
                self.files_changed();
                self.dirty = true;
            }
        }
        let clock = clock_text();
        if clock != self.clock {
            self.clock = clock;
            self.dirty = true;
        }
        let due: Vec<(WinId, Duration)> = self
            .wm
            .windows
            .iter()
            .filter_map(|w| Some((w.id, w.app.tick_every()?.saturating_sub(now.duration_since(w.last_tick)))))
            .collect();
        for (id, left) in due {
            if left.is_zero() {
                if let Some(w) = self.wm.get_mut(id) {
                    w.last_tick = now;
                }
                self.with_app(id, |a, cx| a.tick(cx));
                if let Some(d) = self.wm.get(id).and_then(|w| w.app.tick_every()) {
                    next = next.min(d);
                }
            } else {
                next = next.min(left);
            }
        }
        next
    }

    /// News from a background thread.
    pub fn wake(&mut self) {
        let ids: Vec<WinId> = self.wm.windows.iter().map(|w| w.id).collect();
        for id in ids {
            self.with_app(id, |a, cx| a.wake(cx));
        }
    }

    // ---- Drawing -----------------------------------------------------------

    /// Left edge and width of each window's taskbar button.
    fn tasks(&self) -> Vec<(WinId, Rect)> {
        let ids = self.wm.top_level();
        let bar = self.taskbar();
        let x0 = START.right() + 2;
        let room = bar.w - x0 - self.clock_width() - 3;
        if ids.is_empty() || room < 4 {
            return Vec::new();
        }
        let w = (room / ids.len() as i32 - 1).clamp(3, 24);
        ids.into_iter()
            .enumerate()
            .map(|(i, id)| (id, Rect::new(x0 + i as i32 * (w + 1), bar.y + 1, w, 1)))
            .take_while(|(_, r)| r.right() <= x0 + room)
            .collect()
    }

    fn task_at(&self, x: i32) -> Option<WinId> {
        self.tasks().into_iter().find(|(_, r)| x >= r.x && x < r.right()).map(|(id, _)| id)
    }

    fn clock_width(&self) -> i32 {
        text_width(&self.clock) + 2
    }

    fn draw_taskbar(&self, c: &mut Canvas) {
        let t = c.theme;
        let bar = self.taskbar();
        c.fill(bar, t.face());
        let start_open = self.menu.is_some() && self.start_open;
        let start = Rect::new(START.x, bar.y + 1, START.w, 1);
        bar_button(c, start, start_open);
        let mut buttons = vec![(start, start_open)];
        assets::draw_small(c, "logo", start.x + 1, start.y, Look::Normal);
        c.text(start.x + 4, start.y, "Start", t.face().add_modifier(Modifier::BOLD));
        let active = self.wm.active().map(|a| self.root(a));
        for (id, r) in self.tasks() {
            let Some(w) = self.wm.get(id) else { continue };
            let on = active == Some(id);
            bar_button(c, r, on);
            buttons.push((r, on));
            if r.w >= 5 {
                assets::draw_small(c, w.app.icon(), r.x + 1, r.y, Look::Normal);
            }
            let st = if on { t.face().add_modifier(Modifier::BOLD) } else { t.face() };
            c.text_in(r.x + 4, r.y, r.w - 5, &w.app.title(), st);
        }
        draw_bar_edge(c, bar, &buttons);
        let cw = self.clock_width();
        let r = Rect::new(bar.w - cw - 1, bar.y + 1, cw, 1);
        c.put(r.x - 1, r.y, '▕', Style::new().fg(t.shadow).bg(t.face));
        c.put(r.right(), r.y, '▏', Style::new().fg(t.light).bg(t.face));
        c.text(r.x + 1, r.y, &self.clock, t.face());
    }

    fn draw_switcher(&self, c: &mut Canvas, s: &Switcher) {
        let t = c.theme;
        let (iw, ih, _) = assets::big_icon(c);
        let slot = iw + 4;
        let per_row = ((self.screen.w - 8) / slot).clamp(1, 8);
        let n = s.ids.len() as i32;
        let cols = n.min(per_row).max(1);
        let rows = (n + per_row - 1) / per_row;
        let r = self.screen.centred((cols * slot + 4).max(36), rows * (ih + 2) + 4);
        ui::panel(c, r);
        for (i, id) in s.ids.iter().enumerate() {
            let Some(w) = self.wm.get(*id) else { continue };
            let (cx, cy) = (i as i32 % per_row, i as i32 / per_row);
            let x = r.x + (r.w - cols * slot) / 2 + cx * slot;
            let cell = Rect::new(x, r.y + 1 + cy * (ih + 2), slot, ih + 2);
            if i == s.at {
                ui::frame(c, cell, t.select, t.select, t.face);
            }
            assets::draw_big(c, w.app.icon(), x + 2, cell.y + 1, Look::Normal);
        }
        if let Some(w) = s.ids.get(s.at).and_then(|id| self.wm.get(*id)) {
            let line = Rect::new(r.x + 2, r.bottom() - 2, r.w - 4, 1);
            ui::well(c, line);
            c.text_centred(line, &w.app.title(), t.face());
        }
    }

    pub fn draw(&mut self, c: &mut Canvas) {
        c.theme = self.sys.cfg.theme();
        c.coarse = self.sys.coarse;
        if let Some((since, frames)) = &mut self.splash {
            let time = since.elapsed();
            *frames += 1;
            if *frames == 2 {
                // Make the pictures of the desktop behind the startup screen.
                self.draw_desktop(c);
                c.begin(c.bounds().w, c.bounds().h, c.cell);
            }
            return splash::draw(c, time);
        }
        c.images.free_slot(splash::SLOT);
        if self.farewell.is_some() {
            return draw_farewell(c);
        }
        if let Some(s) = &mut self.saver {
            return s.draw(c, c.bounds());
        }
        self.draw_desktop(c);
    }

    fn draw_desktop(&mut self, c: &mut Canvas) {
        background::draw(c, &self.sys.cfg.background, c.bounds());
        let work = self.wm.work;
        c.clipped(work, |c| self.desktop.draw(c, work, !self.wm.focus_windows, &self.sys));
        let bar_menu = match self.menu.as_ref().map(|m| m.owner) {
            Some(Owner::Bar(id, i)) => Some((id, i)),
            _ => None,
        };
        c.clipped(work, |c| self.wm.draw(c, bar_menu));
        self.draw_taskbar(c);
        if let Some(m) = &self.menu {
            c.cursor = None;
            m.draw(c);
        }
        if let Some(s) = &self.switcher {
            c.cursor = None;
            self.draw_switcher(c, s);
        }
    }
}

/// Dialogs opened by the desktop itself, not by the Start menu and the like.
fn from_desktop(tag: &str) -> bool {
    matches!(tag, "delete" | "rename" | "empty")
}

/// Sides of a taskbar button. `draw_bar_edge` adds its top.
fn bar_button(c: &mut Canvas, r: Rect, down: bool) {
    let t = c.theme;
    let (u, l) = if down { (t.dark, t.light) } else { (t.light, t.dark) };
    c.put(r.x, r.y, '▏', Style::new().fg(u).bg(t.face));
    c.put(r.right() - 1, r.y, '▕', Style::new().fg(l).bg(t.face));
}

/// The row above the taskbar buttons. It holds the lit top edge of the bar and
/// the top edges of the buttons, two lines in one cell. Not every terminal has
/// a character for that, so it is an image.
fn draw_bar_edge(c: &mut Canvas, bar: Rect, buttons: &[(Rect, bool)]) {
    let t = c.theme;
    if c.coarse {
        for (r, down) in buttons {
            c.fill_char(Rect::new(r.x, bar.y, r.w, 1), '▁', Style::new().fg(if *down { t.dark } else { t.light }).bg(t.face));
        }
        return;
    }
    let (cw, ch) = (c.cell.0 as i32, c.cell.1 as i32);
    let line = (cw / 8).max(1);
    let rgb = |c| <[u8; 3]>::from(crate::theme::to_rgb(c));
    let (face, light, dark) = (rgb(t.face), rgb(t.light), rgb(t.dark));
    let key = format!("bar:{}:{buttons:?}:{face:?}{light:?}{dark:?}", bar.w);
    let id = c.images.cached_slot("bar", &key, || {
        let (w, h) = (bar.w * cw, ch);
        let mut img = image::RgbaImage::new(w as u32, h as u32);
        surface::fill(&mut img, 0, 0, w, h, face);
        surface::fill(&mut img, 0, 0, w, line, light);
        for (r, down) in buttons {
            surface::fill(&mut img, r.x * cw, h - line, r.w * cw, line, if *down { dark } else { light });
        }
        img
    });
    c.opaque_image(id, bar.x, bar.y);
}

/// Menu items for a part of the Start menu. Shell commands are collected in
/// `commands`, and their items refer to them by number.
fn start_items(tree: &[StartItem], commands: &mut Vec<String>) -> Vec<menu::Item> {
    tree.iter()
        .map(|i| {
            if i.separator {
                return Item::Sep;
            }
            let icon = i.icon.as_deref().and_then(assets::find);
            let program = i.app.as_deref().and_then(apps::find);
            if !i.items.is_empty() {
                let label = i.label.clone().unwrap_or_else(|| "Folder".into());
                sub(label, start_items(&i.items, commands)).icon(icon.unwrap_or("folder"))
            } else if let Some(p) = program {
                item(i.label.as_deref().unwrap_or(p.label), p.name).icon(icon.unwrap_or(p.icon))
            } else if let Some(line) = &i.command {
                commands.push(line.clone());
                let label = i.label.clone().unwrap_or_else(|| line.replace('&', ""));
                item(label, "start.command").arg(commands.len() - 1).icon(icon.unwrap_or("terminal"))
            } else {
                // A misspelt name shows up instead of silently vanishing.
                let label = i.label.clone().or(i.app.clone()).unwrap_or_else(|| "(empty)".into());
                item(label, "").enabled(false).icon(icon.unwrap_or("program"))
            }
        })
        .collect()
}

fn clock_text() -> String {
    chrono::Local::now().format("%H:%M").to_string()
}

fn help() -> MessageBox {
    MessageBox::info(
        "tty95 Help",
        "Alt+Tab or F6  switch windows\n\
         Ctrl+Esc or F12  Start menu\n\
         F10 or Alt+letter  menu bar\n\
         Alt+Space  window menu\n\
         Alt+F4  close the window\n\n\
         Double-click a title bar to maximize it. Drag any edge to resize. \
         Right-click almost anything for more.\n\n\
         If Alt does nothing on a Mac, set your terminal's Option key to act as Alt.",
    )
}

fn draw_farewell(c: &mut Canvas) {
    let black = Style::new().fg(crate::theme::WHITE).bg(crate::theme::BLACK);
    let r = c.bounds();
    c.fill(r, black);
    let glow = Style::new().fg(ratatui::style::Color::Rgb(255, 160, 40)).bg(crate::theme::BLACK).add_modifier(Modifier::BOLD);
    let (_, ih, _) = assets::big_icon(c);
    let y = (r.h - ih - 5) / 2;
    assets::draw_fit(c, "shutdown", r.w / 2 - 8, y - 3, 16, ih + 3);
    c.text_centred(Rect::new(0, y + ih + 2, r.w, 1), "It is now safe to close", glow);
    c.text_centred(Rect::new(0, y + ih + 3, r.w, 1), "your terminal.", glow);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::input::Mods;

    struct Bench {
        s: Shell,
        now: Instant,
        c: Canvas,
    }

    impl Bench {
        fn new(name: &str) -> Bench {
            let now = Instant::now();
            let mut s = Shell::new(Sys::for_test(name), false, now);
            s.resize(100, 34, (8, 16));
            let mut b = Bench { s, now, c: Canvas::new(100, 34, (8, 16)) };
            b.text();
            b
        }
        /// Draws, and returns what is on screen.
        fn text(&mut self) -> String {
            self.c.begin(100, 34, (8, 16));
            self.s.draw(&mut self.c);
            let rows = self.c.buf.content.chunks(100);
            rows.map(|r| r.iter().map(|c| c.symbol()).collect::<String>()).collect::<Vec<_>>().join("\n")
        }
        fn key(&mut self, code: KeyCode, mods: Mods) {
            self.s.input(Input::Key(Key::new(code, mods)), self.now);
        }
        fn keys(&mut self, text: &str) {
            text.chars().for_each(|c| self.key(KeyCode::Char(c), Mods::NONE));
        }
        fn mouse(&mut self, kind: MouseKind, x: i32, y: i32) {
            self.s.input(Input::Mouse(RawMouse { kind, x, y, mods: Mods::NONE }), self.now);
        }
        fn click(&mut self, x: i32, y: i32) {
            // Far enough apart not to be a double click.
            self.now += Duration::from_secs(1);
            self.mouse(MouseKind::Down(Button::Left), x, y);
            self.mouse(MouseKind::Up(Button::Left), x, y);
        }
        fn double_click(&mut self, x: i32, y: i32) {
            self.click(x, y);
            self.mouse(MouseKind::Down(Button::Left), x, y);
            self.mouse(MouseKind::Up(Button::Left), x, y);
        }
        fn drag(&mut self, a: (i32, i32), b: (i32, i32)) {
            self.now += Duration::from_secs(1);
            self.mouse(MouseKind::Down(Button::Left), a.0, a.1);
            self.mouse(MouseKind::Drag(Button::Left), b.0, b.1);
            self.mouse(MouseKind::Up(Button::Left), b.0, b.1);
        }
        /// Cell where some text starts.
        fn find(&mut self, what: &str) -> (i32, i32) {
            let t = self.text();
            let (y, row) = t.lines().enumerate().find(|(_, l)| l.contains(what)).unwrap_or_else(|| panic!("no {what:?} in\n{t}"));
            (row[..row.find(what).unwrap()].chars().count() as i32, y as i32)
        }
        fn titles(&self) -> Vec<String> {
            self.s.wm.windows.iter().map(|w| w.app.title()).collect()
        }
    }

    const ALT: Mods = Mods { alt: true, ..Mods::NONE };

    #[test]
    fn start_menu_follows_the_settings() {
        let mut b = Bench::new("shell-start");
        b.key(KeyCode::F(12), Mods::NONE);
        b.keys("pgd");
        assert_eq!(b.titles(), ["Defrag - Disk 1"]);
        let start = |s: &str| toml::from_str::<crate::config::Config>(s).unwrap().taskbar;
        b.s.sys.cfg.taskbar = start(
            "[[taskbar.start_menu]]\nlabel = \"&Mine\"\n[[taskbar.start_menu.items]]\napp = \"notepad\"\n\
             [[taskbar.start_menu]]\nlabel = \"&List\"\ncommand = \"echo hi\"\n[[taskbar.start_menu]]\napp = \"typo\"\n",
        );
        b.key(KeyCode::F(12), Mods::NONE);
        let t = b.text();
        // The way out is always there, and mistakes can be seen.
        assert!(t.contains("Mine") && t.contains("typo") && t.contains("Shut Down"), "{t}");
        b.keys("mn");
        b.key(KeyCode::F(12), Mods::NONE);
        b.keys("l");
        assert_eq!(b.titles()[1..], ["Untitled - Notepad", "echo hi - Terminal"]);
    }

    #[test]
    fn desktop_icons_follow_the_settings_and_can_be_moved_and_removed() {
        let mut b = Bench::new("shell-icons");
        assert!(!b.text().contains("Defrag"));
        let (x, y) = b.find("Notepad");
        b.double_click(x + 1, y);
        assert_eq!(b.titles(), ["Untitled - Notepad"]);
        b.key(KeyCode::F(4), ALT);
        assert!(b.titles().is_empty());

        b.drag((x + 1, y), (x + 60, y));
        let moved = b.find("Notepad");
        assert!(moved.0 > x + 40);
        // Written to disk, and read back the same.
        let saved = crate::config::Config::load(&b.s.sys.paths.config);
        assert_eq!(saved, b.s.sys.cfg);
        assert!(saved.desktop.places.contains_key("app:notepad"));

        b.mouse(MouseKind::Down(Button::Right), moved.0 + 1, moved.1);
        b.keys("v");
        assert!(!b.text().contains("Notepad"));
        assert!(!crate::config::Config::load(&b.s.sys.paths.config).desktop.icons.contains(&"notepad".to_string()));
    }

    #[test]
    fn an_edited_settings_file_is_used_at_once() {
        let mut b = Bench::new("shell-reload");
        std::fs::write(&b.s.sys.paths.config, "[desktop]\nicons = [\"defrag\"]\n").unwrap();
        b.s.tick(b.now + Duration::from_secs(2));
        let t = b.text();
        assert!(t.contains("Defrag") && !t.contains("Notepad"), "{t}");
        std::fs::write(&b.s.sys.paths.config, "[desktop\nicons = 1").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&b.s.sys.paths.config)
            .unwrap()
            .set_modified(SystemTime::now() + Duration::from_secs(9))
            .unwrap();
        b.s.tick(b.now + Duration::from_secs(4));
        assert_eq!(b.titles(), ["Settings"]);
        assert!(b.text().contains("Defrag"));
    }

    #[test]
    fn keys_go_to_the_window_in_front_and_dialogs_block_it() {
        let mut b = Bench::new("shell-keys");
        b.s.launch("notepad");
        b.keys("hello");
        assert_eq!(b.titles(), ["*Untitled - Notepad"]);
        b.key(KeyCode::F(4), ALT);
        assert_eq!(b.titles().len(), 2, "asks about the changes");
        b.keys("x");
        // A click on the blocked window does not reach it.
        let (x, y) = b.find("Edit");
        b.click(x, y);
        assert!(b.s.menu.is_none());
        assert_eq!(b.titles().len(), 2);
        b.keys("n");
        assert!(b.titles().is_empty());
    }

    #[test]
    fn windows_can_be_dragged_raised_and_minimized() {
        let mut b = Bench::new("shell-windows");
        b.s.launch("notepad");
        b.s.launch("minefield");
        let first = b.s.wm.windows[0].id;
        assert_ne!(b.s.wm.active(), Some(first));
        let bar = b.s.taskbar().y + 1;
        let task = b.s.tasks()[0].1;
        b.click(task.x + 5, bar);
        assert_eq!(b.s.wm.active(), Some(first));
        let r = b.s.wm.get(first).unwrap().rect;
        b.drag((r.x + 10, r.y), (r.x + 15, r.y + 3));
        let now = b.s.wm.get(first).unwrap().rect;
        assert_eq!((now.x, now.y), (r.x + 5, r.y + 3));
        b.click(task.x + 5, bar);
        assert!(b.s.wm.get(first).unwrap().minimized);
        b.key(KeyCode::Tab, ALT);
        b.key(KeyCode::Enter, Mods::NONE);
        assert_eq!(b.s.wm.active(), Some(first));
    }

    #[test]
    fn the_screensaver_starts_when_idle_and_swallows_the_waking_key() {
        let mut b = Bench::new("shell-saver");
        b.s.launch("notepad");
        let idle = b.now + Duration::from_secs(5 * 60);
        b.s.tick(idle - Duration::from_secs(1));
        assert!(b.s.saver.is_none());
        b.s.tick(idle);
        assert!(b.s.saver.is_some());
        b.now = idle + Duration::from_secs(5);
        b.keys("q");
        assert!(b.s.saver.is_none());
        assert_eq!(b.titles(), ["Untitled - Notepad"]);
    }

    #[test]
    fn the_startup_screen_ends_by_itself_or_with_a_key() {
        let mut b = Bench::new("shell-splash");
        let normal = b.text();
        b.s.start_splash(b.now);
        assert!(!b.text().contains("Start") && !b.text().contains("Start"));
        // The second frame made the pictures of the desktop.
        let made = b.c.images.cached("bg:Field:800x544", || unreachable!());
        assert!(b.c.images.get(made).is_some());
        // Moving the mouse changes nothing, and neither does the desktop.
        b.mouse(MouseKind::Move, 3, 3);
        b.s.tick(b.now + splash::LENGTH / 2);
        assert!(b.s.splash.is_some());
        b.s.tick(b.now + splash::LENGTH);
        assert_eq!(b.text(), normal);
        // A click only skips it.
        b.s.start_splash(b.now);
        b.text();
        b.mouse(MouseKind::Down(Button::Left), 2, 33);
        b.mouse(MouseKind::Up(Button::Left), 2, 33);
        assert_eq!(b.text(), normal);
        b.s.sys.cfg.splash = false;
        b.s.start_splash(b.now);
        assert!(b.s.splash.is_none());
    }

    #[test]
    fn files_from_other_programs_appear_on_the_desktop() {
        let mut b = Bench::new("shell-outside");
        b.s.tick(b.now + Duration::from_secs(1));
        b.s.dirty = false;
        b.s.tick(b.now + Duration::from_secs(2));
        assert!(!b.s.dirty && !b.text().contains("new.txt"));
        std::fs::write(b.s.sys.paths.desktop.join("new.txt"), "").unwrap();
        b.s.tick(b.now + Duration::from_secs(3));
        assert!(b.s.dirty && b.text().contains("new.txt"));
    }

    #[test]
    fn no_screensaver_means_no_redrawing() {
        let mut b = Bench::new("shell-no-saver");
        b.s.sys.cfg.screensaver = "(None)".into();
        let idle = b.now + Duration::from_secs(5 * 60);
        b.s.tick(idle);
        b.s.dirty = false;
        b.s.tick(idle + Duration::from_millis(100));
        assert!(b.s.saver.is_none() && !b.s.dirty);
    }

    #[test]
    fn escape_in_a_question_cancels_what_was_asked() {
        let mut b = Bench::new("shell-escape");
        b.s.launch("notepad");
        b.keys("a");
        b.key(KeyCode::F(4), ALT);
        b.key(KeyCode::Esc, Mods::NONE);
        assert_eq!(b.titles(), ["*Untitled - Notepad"]);
        // Saving later must not go on to close the window.
        let ctrl = Mods { ctrl: true, ..Mods::NONE };
        let file = b.s.sys.paths.home.join("Makefile");
        b.key(KeyCode::Char('s'), ctrl);
        b.key(KeyCode::Char('a'), ctrl);
        b.keys(&format!("{}.txt", file.display()));
        b.key(KeyCode::Enter, Mods::NONE);
        assert_eq!(b.titles(), ["Makefile.txt - Notepad"]);
        // A file without an extension keeps its name in Save As.
        std::fs::write(&file, "all:\n").unwrap();
        b.s.open_path(&file);
        b.key(KeyCode::Char('f'), ALT);
        b.keys("a");
        b.key(KeyCode::Enter, Mods::NONE);
        assert!(b.text().contains("Makefile already exists."), "{}", b.text());
    }

    #[test]
    fn questions_about_desktop_files_block_the_desktop() {
        let mut b = Bench::new("shell-desktop-files");
        let desktop = b.s.sys.paths.desktop.clone();
        for f in ["one.txt", "two.txt"] {
            std::fs::write(desktop.join(f), "").unwrap();
        }
        b.s.launch("notepad");
        b.s.files_changed();
        let id = b.s.wm.windows[0].id;
        b.s.wm.get_mut(id).unwrap().rect = Rect::new(60, 10, 38, 12);
        let (one, two) = (b.find("one.txt"), b.find("two.txt"));
        b.click(one.0 + 1, one.1);
        b.key(KeyCode::Delete, Mods::NONE);
        // Meanwhile nothing else can be selected and deleted.
        b.click(two.0 + 1, two.1);
        b.key(KeyCode::Delete, Mods::NONE);
        assert_eq!(b.s.wm.windows.len(), 2);
        b.keys("y");
        assert!(!desktop.join("one.txt").exists() && desktop.join("two.txt").exists());
        // The next key goes to the desktop again, not to Notepad.
        assert_eq!(b.s.wm.active(), None);
        let two = b.find("two.txt");
        b.click(two.0 + 1, two.1);
        b.key(KeyCode::Delete, Mods::NONE);
        b.keys("n");
        b.key(KeyCode::Delete, Mods::NONE);
        b.keys("y");
        assert!(!desktop.join("two.txt").exists());
        assert_eq!(b.titles(), ["Untitled - Notepad"]);
    }

    #[test]
    fn a_right_click_does_not_leave_the_mouse_with_the_window() {
        let mut b = Bench::new("shell-capture");
        b.s.launch("notepad");
        b.text();
        b.keys("some text");
        let r = b.s.wm.windows[0].rect;
        // Once the Start menu was open, no other menu may look like it.
        b.key(KeyCode::F(12), Mods::NONE);
        assert!(b.s.start_open);
        b.key(KeyCode::Esc, Mods::NONE);
        b.mouse(MouseKind::Down(Button::Right), r.x + 20, r.y + 2);
        assert!(b.s.menu.is_some() && !b.s.start_open);
        b.mouse(MouseKind::Up(Button::Right), r.x + 20, r.y + 2);
        b.key(KeyCode::Esc, Mods::NONE);
        // The free part of the menu bar does nothing, so a drag that starts
        // there must not select text.
        let before = b.s.wm.windows[0].app.status();
        assert_eq!(before.as_deref(), Some(" Ln 1, Col 10"));
        b.drag((r.right() - 4, r.y + 1), (r.x + 2, r.y + 2));
        assert_eq!(b.s.wm.windows[0].app.status(), before);
    }

    #[test]
    fn shutting_down_warns_about_unsaved_work() {
        let mut b = Bench::new("shell-down");
        b.s.launch("notepad");
        b.keys("a");
        b.s.shut_down(false);
        assert!(b.text().contains("changes to Untitled"));
        b.keys("n");
        assert!(b.s.farewell.is_none());
        b.s.shut_down(false);
        b.keys("y");
        assert!(b.s.farewell.is_some());
        b.s.tick(Instant::now() + Duration::from_secs(4));
        assert_eq!(b.s.exit, Some(Exit::Quit));
    }

    #[test]
    fn shut_down_is_asked_only_once() {
        let mut b = Bench::new("shell-shutdown-once");
        b.s.launch("shutdown");
        b.s.launch("notepad");
        let first = b.s.wm.windows[0].id;
        b.s.launch("shutdown");
        assert_eq!((b.s.wm.windows.len(), b.s.wm.active()), (2, Some(first)));
        // The same goes for the warning about unsaved work that comes next.
        let mut b = Bench::new("shell-shutdown-warning");
        b.s.launch("notepad");
        b.keys("x");
        b.s.shut_down(false);
        b.s.launch("shutdown");
        assert_eq!(b.s.wm.windows.len(), 2);
    }

    /// Drawing only: clicking about at random could reach real files.
    #[test]
    fn every_program_draws_on_every_screen_size() {
        let mut b = Bench::new("shell-sizes");
        for p in apps::PROGRAMS.iter().filter(|p| p.name != "terminal") {
            b.s.launch(p.name);
            for (w, h) in [(200, 60), (100, 34), (80, 24), (24, 8), (3, 3), (1, 1)] {
                b.s.resize(w, h, (8, 16));
                b.c.begin(w, h, (8, 16));
                b.s.draw(&mut b.c);
            }
        }
        assert!(b.s.wm.windows.len() >= apps::PROGRAMS.len() - 2);
    }
}
