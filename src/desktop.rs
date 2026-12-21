//! Icons on the desktop: built-in programs, plus the files in tty95's own
//! Desktop folder.

use crate::app::{Action, Answer, App, DESKTOP, Mouse};
use crate::apps;
use crate::assets::{self, Look};
use crate::canvas::{Canvas, ellipsis, text_width};
use crate::dialogs::{self, InputBox, MessageBox};
use crate::fileops;
use crate::files;
use crate::geom::Rect;
use crate::menu::{Cmd, Item, item, sub};
use crate::sys::Sys;
use crate::term::input::{Button, Key, KeyCode, MouseKind};
use crate::ui;
use image::{Rgba, RgbaImage};
use ratatui::style::Style;
use std::collections::HashSet;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    App(&'static str),
    File(PathBuf),
}

#[derive(Clone, Debug)]
struct Icon {
    /// Name under which the position is saved.
    key: String,
    label: String,
    art: &'static str,
    target: Target,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Grid {
    slot: (i32, i32),
    icon: (i32, i32),
    cols: i32,
    rows: i32,
}

impl Grid {
    fn new(sys: &Sys, work: Rect) -> Grid {
        let (iw, ih, _) = assets::big_icon_for(sys.cell, sys.coarse);
        let slot = ((iw + 8).max(13), ih + 2);
        Grid { slot, icon: (iw, ih), cols: ((work.w - 1) / slot.0).max(1), rows: ((work.h - 1) / slot.1).max(1) }
    }

    fn origin(&self, (col, row): (i32, i32)) -> (i32, i32) {
        (1 + col * self.slot.0, 1 + row * self.slot.1)
    }

    fn valid(&self, (col, row): (i32, i32)) -> bool {
        (0..self.cols).contains(&col) && (0..self.rows).contains(&row)
    }

    /// Slots in reading order for a desktop: down each column, left to right.
    fn slots(&self) -> impl Iterator<Item = (i32, i32)> + use<> {
        let rows = self.rows;
        // Extra columns run off the screen rather than hiding icons on top of
        // each other.
        (0..self.cols + 50).flat_map(move |c| (0..rows).map(move |r| (c, r)))
    }
}

enum Gesture {
    /// Pressed on an icon; becomes a drag once the pointer moves.
    Icons { from: (i32, i32), to: (i32, i32), moved: bool },
    Band { from: (i32, i32), to: (i32, i32), keep: HashSet<usize> },
}

pub struct Desktop {
    icons: Vec<Icon>,
    selected: HashSet<usize>,
    /// Icon the keyboard is on.
    lead: usize,
    gesture: Option<Gesture>,
    pending: Vec<PathBuf>,
    grid: Option<Grid>,
}

impl Desktop {
    pub fn new(sys: &Sys) -> Desktop {
        let mut d =
            Desktop { icons: Vec::new(), selected: HashSet::new(), lead: 0, gesture: None, pending: Vec::new(), grid: None };
        d.reload(sys);
        d
    }

    /// Reads the Desktop folder again, keeping the selection.
    pub fn reload(&mut self, sys: &Sys) {
        let lead = self.icons.get(self.lead).map(|i| i.key.clone());
        let keep: HashSet<String> = self.selected.iter().map(|i| self.icons[*i].key.clone()).collect();
        let mut seen = HashSet::new();
        self.icons = sys
            .cfg
            .desktop
            .icons
            .iter()
            .filter_map(|name| apps::find(name))
            .filter(|p| seen.insert(p.name))
            .map(|p| Icon {
                key: format!("app:{}", p.name),
                label: ui::plain(p.label),
                art: if p.name == "bin" && !sys.trash.items.is_empty() { "bin-full" } else { p.icon },
                target: Target::App(p.name),
            })
            .collect();
        for e in files::list(&sys.paths.desktop, false).unwrap_or_default() {
            self.icons.push(Icon {
                key: format!("file:{}", e.name),
                label: e.name,
                art: files::icon(e.kind),
                target: Target::File(e.path),
            });
        }
        self.selected = (0..self.icons.len()).filter(|i| keep.contains(&self.icons[*i].key)).collect();
        let lead = self.icons.iter().position(|i| Some(&i.key) == lead.as_ref());
        self.lead = lead.unwrap_or(self.lead.min(self.icons.len().saturating_sub(1)));
        // Icon numbers may have changed under a drag.
        self.gesture = None;
    }

    /// Slot of every icon: its saved one if that is free and on screen,
    /// otherwise the first free slot.
    fn places(&self, sys: &Sys, g: Grid) -> Vec<(i32, i32)> {
        let mut used = HashSet::new();
        let mut out: Vec<Option<(i32, i32)>> = self
            .icons
            .iter()
            .map(|i| sys.cfg.desktop.places.get(&i.key).copied().filter(|p| g.valid(*p) && used.insert(*p)))
            .collect();
        let mut free = g.slots().filter(|s| !used.contains(s)).collect::<Vec<_>>().into_iter();
        for p in out.iter_mut().filter(|p| p.is_none()) {
            *p = free.next();
        }
        out.into_iter().map(|p| p.unwrap_or((0, 0))).collect()
    }

    /// Cells an icon reacts to: the picture and its label.
    fn bounds(&self, i: usize, place: (i32, i32), g: Grid) -> Rect {
        let (x, y) = g.origin(place);
        let w = text_width(&ellipsis(&self.icons[i].label, g.slot.0 - 1)).max(g.icon.0);
        Rect::new(x + (g.slot.0 - w) / 2, y, w, g.icon.1 + 1)
    }

    pub fn draw(&mut self, c: &mut Canvas, work: Rect, focused: bool, sys: &Sys) {
        let g = Grid::new(sys, work);
        self.grid = Some(g);
        let places = self.places(sys, g);
        for (i, icon) in self.icons.iter().enumerate() {
            let on = self.selected.contains(&i);
            let faded = matches!(&icon.target, Target::File(p) if sys.clip.is_cut(p));
            let look = if on && focused {
                Look::Selected
            } else if faded {
                Look::Faded
            } else {
                Look::Normal
            };
            self.draw_icon(c, icon, g.origin(places[i]), g, look);
        }
        match &self.gesture {
            Some(Gesture::Icons { from, to, moved: true }) => {
                for i in &self.selected {
                    let (x, y) = g.origin(places[*i]);
                    let at = (x + to.0 - from.0, y + to.1 - from.1);
                    assets::draw_big(c, self.icons[*i].art, at.0 + (g.slot.0 - g.icon.0) / 2, at.1, Look::Faded);
                }
            }
            Some(Gesture::Band { from, to, .. }) => draw_band(c, Rect::spanning(*from, *to)),
            _ => {}
        }
    }

    fn draw_icon(&self, c: &mut Canvas, icon: &Icon, (x, y): (i32, i32), g: Grid, look: Look) {
        assets::draw_big(c, icon.art, x + (g.slot.0 - g.icon.0) / 2, y, look);
        let t = c.theme;
        let label = ellipsis(&icon.label, g.slot.0 - 1);
        let st = if look == Look::Selected {
            t.selected()
        } else {
            Style::new().fg(crate::theme::WHITE).bg(t.desktop)
        };
        c.text(x + (g.slot.0 - text_width(&label)) / 2, y + g.icon.1, &label, st);
    }

    fn icon_at(&self, x: i32, y: i32, places: &[(i32, i32)], g: Grid) -> Option<usize> {
        (0..self.icons.len()).find(|i| self.bounds(*i, places[*i], g).contains(x, y))
    }

    fn selected_files(&self) -> Vec<PathBuf> {
        let mut v: Vec<usize> = self.selected.iter().copied().collect();
        v.sort();
        v.into_iter()
            .filter_map(|i| match &self.icons[i].target {
                Target::File(p) => Some(p.clone()),
                Target::App(_) => None,
            })
            .collect()
    }

    fn open(&self, i: usize) -> Action {
        match &self.icons[i].target {
            Target::App(a) => Action::Launch(a),
            Target::File(p) => Action::OpenPath(p.clone()),
        }
    }

    pub fn mouse(&mut self, m: &Mouse, work: Rect, sys: &mut Sys) -> Vec<Action> {
        let g = Grid::new(sys, work);
        let places = self.places(sys, g);
        let add = m.mods.ctrl || m.mods.shift;
        match m.kind {
            MouseKind::Down(b) => {
                let hit = self.icon_at(m.x, m.y, &places, g);
                if let Some(i) = hit {
                    self.lead = i;
                    if add && b == Button::Left {
                        if !self.selected.remove(&i) {
                            self.selected.insert(i);
                        }
                    } else if !self.selected.contains(&i) {
                        self.selected = HashSet::from([i]);
                    }
                } else if !add {
                    self.selected.clear();
                }
                match (b, hit) {
                    (Button::Left, Some(i)) if m.clicks == 2 => {
                        self.gesture = None;
                        return vec![self.open(i)];
                    }
                    (Button::Left, Some(_)) => {
                        self.gesture = Some(Gesture::Icons { from: (m.x, m.y), to: (m.x, m.y), moved: false });
                    }
                    (Button::Left, None) => {
                        let keep = self.selected.clone();
                        self.gesture = Some(Gesture::Band { from: (m.x, m.y), to: (m.x, m.y), keep });
                    }
                    (Button::Right, hit) => {
                        let items = match hit {
                            Some(i) => self.icon_menu(i, sys),
                            None => desktop_menu(sys),
                        };
                        return vec![Action::Popup { win: DESKTOP, x: m.x, y: m.y, items }];
                    }
                    _ => {}
                }
            }
            MouseKind::Drag(Button::Left) => match &mut self.gesture {
                Some(Gesture::Icons { from, to, moved }) => {
                    *to = (m.x, m.y);
                    *moved |= from != to;
                }
                Some(Gesture::Band { from, to, keep }) => {
                    *to = (m.x, m.y);
                    let band = Rect::spanning(*from, *to);
                    let mut on = keep.clone();
                    on.extend((0..self.icons.len()).filter(|i| self.bounds(*i, places[*i], g).intersects(&band)));
                    self.selected = on;
                }
                None => {}
            },
            MouseKind::Up(Button::Left) => {
                if let Some(Gesture::Icons { from, to, moved: true }) = self.gesture.take() {
                    return self.drop_icons((to.0 - from.0, to.1 - from.1), to, places, g, sys);
                }
            }
            _ => {}
        }
        Vec::new()
    }

    fn drop_icons(&mut self, by: (i32, i32), at: (i32, i32), mut places: Vec<(i32, i32)>, g: Grid, sys: &mut Sys) -> Vec<Action> {
        // Dropping files on the Recycle Bin deletes them.
        if let Some(i) = self.icon_at(at.0, at.1, &places, g)
            && self.icons[i].target == Target::App("bin")
            && !self.selected.contains(&i)
        {
            let files = self.selected_files();
            if !files.is_empty() {
                return finish(fileops::delete(sys, &files), "Delete");
            }
        }
        let mut moving: Vec<usize> = self.selected.iter().copied().collect();
        moving.sort();
        let mut used: HashSet<(i32, i32)> =
            (0..self.icons.len()).filter(|i| !self.selected.contains(i)).map(|i| places[i]).collect();
        let moved = moving.clone();
        for i in moving {
            let (x, y) = g.origin(places[i]);
            let near = |v: i32, slot: i32| (v as f32 / slot as f32).round() as i32;
            let want = (near(x + by.0 - 1, g.slot.0), near(y + by.1 - 1, g.slot.1));
            let best = g
                .slots()
                .filter(|s| g.valid(*s) && !used.contains(s))
                .min_by_key(|s| (s.0 - want.0).pow(2) + (s.1 - want.1).pow(2));
            if let Some(s) = best {
                places[i] = s;
            }
            used.insert(places[i]);
        }
        // Icons nobody touched must stay put too. Those that already have a
        // place keep it, even if it is off this screen for now.
        let saved = &mut sys.cfg.desktop.places;
        for (i, p) in places.iter().enumerate() {
            if moved.contains(&i) || !saved.contains_key(&self.icons[i].key) {
                saved.insert(self.icons[i].key.clone(), *p);
            }
        }
        // Forget files that are gone.
        saved.retain(|k, _| !k.starts_with("file:") || self.icons.iter().any(|i| i.key == *k));
        vec![Action::ConfigChanged]
    }

    fn icon_menu(&self, i: usize, sys: &Sys) -> Vec<Item> {
        match &self.icons[i].target {
            Target::File(_) => fileops::file_menu(self.selected.len() == 1),
            Target::App("bin") => vec![
                item("&Open", "open"),
                Item::Sep,
                item("Empty Recycle &Bin", "empty").enabled(!sys.trash.items.is_empty()),
                Item::Sep,
                item("Remo&ve from Desktop", "hide"),
            ],
            Target::App(_) => vec![item("&Open", "open"), Item::Sep, item("Remo&ve from Desktop", "hide")],
        }
    }

    /// Adds or removes a program's icon.
    fn toggle_program(&mut self, name: &str, sys: &mut Sys) -> Vec<Action> {
        let d = &mut sys.cfg.desktop;
        if d.icons.iter().any(|n| n == name) {
            d.icons.retain(|n| n != name);
            d.places.remove(&format!("app:{name}"));
        } else {
            d.icons.push(name.to_string());
        }
        self.reload(sys);
        vec![Action::ConfigChanged]
    }

    pub fn key(&mut self, k: &Key, sys: &mut Sys) -> Vec<Action> {
        if self.icons.is_empty() && matches!(k.code, KeyCode::Up | KeyCode::Down | KeyCode::Left | KeyCode::Right) {
            return Vec::new();
        }
        let step = |d: Desktop2d| self.neighbour(d, sys);
        let to = match k.code {
            KeyCode::Up => step(Desktop2d::Up),
            KeyCode::Down => step(Desktop2d::Down),
            KeyCode::Left => step(Desktop2d::Left),
            KeyCode::Right => step(Desktop2d::Right),
            KeyCode::Enter => return self.selected.iter().map(|i| self.open(*i)).collect(),
            KeyCode::Delete | KeyCode::Backspace => return self.command(&Cmd("delete", 0), sys),
            KeyCode::F(2) => return self.command(&Cmd("rename", 0), sys),
            KeyCode::Esc => {
                self.gesture = None;
                self.selected.clear();
                return Vec::new();
            }
            _ if k.is_ctrl('a') => {
                self.selected = (0..self.icons.len()).collect();
                return Vec::new();
            }
            _ if k.is_ctrl('c') => return self.command(&Cmd("copy", 0), sys),
            _ if k.is_ctrl('x') => return self.command(&Cmd("cut", 0), sys),
            _ if k.is_ctrl('v') => return self.command(&Cmd("paste", 0), sys),
            _ => return Vec::new(),
        };
        self.lead = to;
        self.selected = HashSet::from([to]);
        Vec::new()
    }

    fn neighbour(&self, d: Desktop2d, sys: &Sys) -> usize {
        let Some(g) = self.grid else { return self.lead };
        if self.selected.is_empty() {
            return self.lead;
        }
        let places = self.places(sys, g);
        let (c, r) = places[self.lead];
        (0..places.len())
            .filter(|i| {
                let (pc, pr) = places[*i];
                match d {
                    Desktop2d::Up => pc == c && pr < r,
                    Desktop2d::Down => pc == c && pr > r,
                    Desktop2d::Left => pc < c,
                    Desktop2d::Right => pc > c,
                }
            })
            .min_by_key(|i| {
                let (dc, dr) = ((places[*i].0 - c).abs(), (places[*i].1 - r).abs());
                match d {
                    Desktop2d::Up | Desktop2d::Down => dr,
                    _ => dc * 100 + dr,
                }
            })
            .unwrap_or(self.lead)
    }

    pub fn command(&mut self, cmd: &Cmd, sys: &mut Sys) -> Vec<Action> {
        let files = self.selected_files();
        let dialog = |tag, app: Box<dyn App>| vec![Action::Dialog { owner: DESKTOP, tag, app }];
        match cmd.0 {
            "open" => return self.selected.iter().map(|i| self.open(*i)).collect(),
            "arrange" => {
                sys.cfg.desktop.places.clear();
                return vec![Action::ConfigChanged];
            }
            "icon" => return apps::PROGRAMS.get(cmd.1).map_or(Vec::new(), |p| self.toggle_program(p.name, sys)),
            "hide" => {
                let names: Vec<&str> = self
                    .selected
                    .iter()
                    .filter_map(|i| match self.icons[*i].target {
                        Target::App(a) => Some(a),
                        Target::File(_) => None,
                    })
                    .collect();
                names.into_iter().for_each(|n| {
                    self.toggle_program(n, sys);
                });
                return vec![Action::ConfigChanged];
            }
            "refresh" => return vec![Action::FilesChanged],
            "display" => return vec![Action::Launch("display")],
            "empty" => return dialog("empty", Box::new(crate::apps::bin::ask_empty(sys))),
            "new.folder" => return finish(files::new_folder(&sys.paths.desktop).map_err(|e| e.to_string()), "New Folder"),
            "new.text" => {
                return finish(files::new_text_file(&sys.paths.desktop).map_err(|e| e.to_string()), "New Text File");
            }
            "paste" => {
                let dir = sys.paths.desktop.clone();
                return finish(fileops::paste(sys, &dir), "Paste");
            }
            _ => {}
        }
        if files.is_empty() {
            return Vec::new();
        }
        match cmd.0 {
            "cut" | "copy" => sys.clip.set_files(files, cmd.0 == "cut"),
            "delete" => {
                let ask = fileops::ask_delete(&files);
                self.pending = files;
                return dialog("delete", Box::new(ask));
            }
            "rename" if files.len() == 1 => {
                let ask = InputBox::rename(&files[0]);
                self.pending = files;
                return dialog("rename", Box::new(ask));
            }
            "properties" if files.len() == 1 => return dialog("", Box::new(dialogs::properties(&files[0]))),
            _ => {}
        }
        Vec::new()
    }

    /// Answers to dialogs opened by `command`.
    pub fn answered(&mut self, tag: &'static str, a: Answer, sys: &mut Sys) -> Vec<Action> {
        // Other dialogs of the desktop, such as Help, have nothing pending.
        let pending = if matches!(tag, "delete" | "rename") { std::mem::take(&mut self.pending) } else { Vec::new() };
        match (tag, a) {
            ("delete", Answer::Yes) => finish(fileops::delete(sys, &pending), "Delete"),
            ("empty", Answer::Yes) => finish(crate::apps::bin::empty(sys), "Recycle Bin"),
            ("rename", Answer::Text(name)) => {
                let Some(p) = pending.first() else { return Vec::new() };
                let r = files::rename(p, &name).map_err(|e| e.to_string());
                if let Ok(new) = &r
                    && let Some(place) = sys.cfg.desktop.places.remove(&format!("file:{}", files::name_of(p)))
                {
                    // The icon keeps its place under its new name.
                    sys.cfg.desktop.places.insert(format!("file:{}", files::name_of(new)), place);
                }
                finish(r, "Rename")
            }
            _ => Vec::new(),
        }
    }
}

#[derive(Clone, Copy)]
enum Desktop2d {
    Up,
    Down,
    Left,
    Right,
}

/// Reload after a file operation, and show what went wrong if anything did.
fn finish<T>(r: Result<T, String>, title: &str) -> Vec<Action> {
    let mut out = vec![Action::FilesChanged];
    if let Err(e) = r {
        out.push(Action::Dialog { owner: DESKTOP, tag: "", app: Box::new(MessageBox::error(title, &e)) });
    }
    out
}

fn desktop_menu(sys: &Sys) -> Vec<Item> {
    let on = |p: &apps::Program| sys.cfg.desktop.icons.iter().any(|n| n == p.name);
    let icons = apps::PROGRAMS.iter().enumerate().map(|(i, p)| item(p.label, "icon").arg(i).check(on(p))).collect();
    vec![
        sub("&Icons", icons),
        item("&Arrange Icons", "arrange"),
        item("R&efresh", "refresh"),
        Item::Sep,
        item("&Paste", "paste").keys("Ctrl+V").enabled(!sys.clip.files().is_empty()),
        Item::Sep,
        fileops::new_menu(),
        Item::Sep,
        item("P&roperties", "display").icon("display"),
    ]
}

/// Dotted selection rectangle. Drawn as images so the wallpaper stays visible.
fn draw_band(c: &mut Canvas, r: Rect) {
    let (cw, ch) = c.cell;
    let dot = |i: u32| if (i / 2).is_multiple_of(2) { Rgba([255, 255, 255, 255]) } else { Rgba([0, 0, 0, 255]) };
    let line = 2.min(cw).max(1);
    let tile = |c: &mut Canvas, x: i32, y: i32, sides: (bool, bool, bool, bool)| {
        let id = c.images.cached(&format!("band:{sides:?}"), || {
            let (l, t, r, b) = sides;
            RgbaImage::from_fn(cw, ch, |x, y| {
                if (l && x < line) || (r && x >= cw - line) {
                    dot(y)
                } else if (t && y < line) || (b && y >= ch - line) {
                    dot(x)
                } else {
                    Rgba([0; 4])
                }
            })
        });
        c.image(id, x, y);
    };
    for x in r.x..r.right() {
        for y in [r.y, r.bottom() - 1] {
            tile(c, x, y, (x == r.x, y == r.y, x == r.right() - 1, y == r.bottom() - 1));
        }
    }
    for y in r.y + 1..r.bottom() - 1 {
        for x in [r.x, r.right() - 1] {
            tile(c, x, y, (x == r.x, false, x == r.right() - 1, false));
        }
    }
}
