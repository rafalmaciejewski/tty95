//! My Computer and Explorer: browses the real file system.

use crate::app::{Action, Answer, App, Cx, Event};
use crate::assets::{self, Look};
use crate::canvas::{Canvas, ellipsis, text_width};
use crate::dialogs::{self, InputBox};
use crate::fileops;
use crate::files::{self, Entry, Kind};
use crate::geom::Rect;
use crate::menu::{Cmd, Item, Menu, item, menu};
use crate::sys::Sys;
use crate::term::input::{Button, Key, KeyCode, MouseKind};
use crate::ui::{BAR_W, ScrollBar};
use ratatui::style::Style;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

#[derive(Clone, Debug, PartialEq, Eq)]
enum Place {
    Computer,
    Folder(PathBuf),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Icons,
    Details,
}

pub struct Explorer {
    place: Place,
    back: Vec<Place>,
    entries: Vec<Entry>,
    problem: Option<String>,
    selected: BTreeSet<usize>,
    lead: usize,
    /// Fixed end of a Shift selection.
    anchor: usize,
    view: View,
    hidden: bool,
    bar: ScrollBar,
    pending: Vec<PathBuf>,
    home: PathBuf,
    stamp: Option<SystemTime>,
    cut: Vec<PathBuf>,
    /// Slot size and icons per row, as last drawn.
    grid: (i32, i32, i32),
}

/// Rows above the file area: the address line.
const TOP: i32 = 1;

impl Explorer {
    pub fn new(dir: &Path, sys: &Sys) -> Explorer {
        Explorer::at(Place::Folder(dir.to_path_buf()), sys)
    }

    pub fn computer(sys: &Sys) -> Explorer {
        Explorer::at(Place::Computer, sys)
    }

    fn at(place: Place, sys: &Sys) -> Explorer {
        let mut e = Explorer {
            place: Place::Computer,
            back: Vec::new(),
            entries: Vec::new(),
            problem: None,
            selected: BTreeSet::new(),
            lead: 0,
            anchor: 0,
            view: View::Icons,
            hidden: false,
            bar: ScrollBar::default(),
            pending: Vec::new(),
            home: sys.paths.home.clone(),
            stamp: None,
            cut: Vec::new(),
            grid: (1, 1, 1),
        };
        e.go(place, false);
        e
    }

    fn go(&mut self, place: Place, remember: bool) {
        if remember && place != self.place {
            self.back.push(self.place.clone());
        }
        self.place = place;
        self.selected.clear();
        self.lead = 0;
        self.anchor = 0;
        self.bar = ScrollBar::default();
        self.load();
    }

    fn load(&mut self) {
        let keep: BTreeSet<PathBuf> = self.selected.iter().filter_map(|i| self.entries.get(*i)).map(|e| e.path.clone()).collect();
        let lead = self.entries.get(self.lead).map(|e| e.path.clone());
        self.problem = None;
        self.stamp = self.dir().and_then(|d| std::fs::metadata(d).ok()).and_then(|m| m.modified().ok());
        self.entries = match &self.place {
            Place::Computer => drives(&self.home),
            Place::Folder(d) => files::list(d, self.hidden).unwrap_or_else(|e| {
                self.problem = Some(format!("This folder cannot be opened: {e}"));
                Vec::new()
            }),
        };
        self.selected = (0..self.entries.len()).filter(|i| keep.contains(&self.entries[*i].path)).collect();
        let lead = self.entries.iter().position(|e| Some(&e.path) == lead.as_ref());
        self.lead = lead.unwrap_or(self.lead.min(self.entries.len().saturating_sub(1)));
        self.anchor = self.lead;
    }

    fn dir(&self) -> Option<&Path> {
        match &self.place {
            Place::Folder(d) => Some(d),
            Place::Computer => None,
        }
    }

    fn up(&mut self) {
        let to = match self.dir() {
            None => return,
            Some(d) => d.parent().map_or(Place::Computer, |p| Place::Folder(p.to_path_buf())),
        };
        self.go(to, true);
    }

    fn body(area: Rect) -> Rect {
        Rect::new(area.x, area.y + TOP, area.w - BAR_W, area.h - TOP)
    }

    /// Scrolling counts rows: of icons, or of single lines.
    fn total(&self) -> usize {
        match self.view {
            View::Icons => self.entries.len().div_ceil(self.grid.2.max(1) as usize),
            View::Details => self.entries.len(),
        }
    }

    fn page(&self, h: i32) -> usize {
        match self.view {
            View::Icons => (h / self.grid.1.max(1)).max(1) as usize,
            View::Details => (h - 1).max(1) as usize,
        }
    }

    /// Entry at a cell of the file area.
    fn entry_at(&self, x: i32, y: i32) -> Option<usize> {
        if x < 0 || y < 0 {
            return None;
        }
        let i = match self.view {
            View::Details if y == 0 => return None,
            View::Details => self.bar.pos + (y - 1) as usize,
            View::Icons => {
                let (sw, sh, cols) = self.grid;
                let (col, row) = (x / sw, y / sh);
                if col >= cols {
                    return None;
                }
                let i = (self.bar.pos as i32 + row) as usize * cols as usize + col as usize;
                let e = self.entries.get(i)?;
                // Only the picture and its label count, not the gap around.
                let w = text_width(&ellipsis(&e.name, sw - 1)).max(8);
                let left = (sw - w) / 2;
                if !(left..left + w).contains(&(x % sw)) || y % sh == sh - 1 && sh > 4 {
                    return None;
                }
                i
            }
        };
        (i < self.entries.len()).then_some(i)
    }

    fn select(&mut self, i: usize, extend: bool, toggle: bool) {
        if extend {
            self.selected = (self.anchor.min(i)..=self.anchor.max(i)).collect();
        } else if toggle {
            if !self.selected.remove(&i) {
                self.selected.insert(i);
            }
            self.anchor = i;
        } else {
            self.selected = BTreeSet::from([i]);
            self.anchor = i;
        }
        self.lead = i;
    }

    fn paths(&self) -> Vec<PathBuf> {
        self.selected.iter().filter_map(|i| self.entries.get(*i)).map(|e| e.path.clone()).collect()
    }

    fn open_entry(&mut self, i: usize, cx: &mut Cx) {
        let Some(e) = self.entries.get(i) else { return };
        let path = e.path.clone();
        if e.kind == Kind::Folder {
            self.go(Place::Folder(path), true);
        } else {
            cx.out.push(Action::OpenPath(path));
        }
    }

    fn step(&mut self, k: &Key, h: i32) {
        let n = self.entries.len();
        if n == 0 {
            return;
        }
        let row = if self.view == View::Icons { self.grid.2.max(1) as i64 } else { 1 };
        let page = self.page(h) as i64;
        let by = match k.code {
            KeyCode::Left if self.view == View::Icons => -1,
            KeyCode::Right if self.view == View::Icons => 1,
            KeyCode::Up => -row,
            KeyCode::Down => row,
            KeyCode::PageUp => -row * page,
            KeyCode::PageDown => row * page,
            KeyCode::Home => -(n as i64),
            KeyCode::End => n as i64,
            _ => return,
        };
        // The first arrow key only shows where the keyboard is.
        let to = if self.selected.is_empty() { self.lead as i64 } else { self.lead as i64 + by };
        self.select(to.clamp(0, n as i64 - 1) as usize, k.mods.shift, false);
        self.reveal(h);
    }

    fn reveal(&mut self, h: i32) {
        let page = self.page(h);
        let row = if self.view == View::Icons { self.lead / self.grid.2.max(1) as usize } else { self.lead };
        self.bar.reveal(row, page);
    }

    fn finish<T>(&mut self, r: Result<T, String>, title: &str, cx: &mut Cx) {
        cx.out.push(Action::FilesChanged);
        if let Err(e) = r {
            cx.error(title, &e);
        }
    }

    fn select_path(&mut self, p: &Path, h: i32) {
        self.load();
        if let Some(i) = self.entries.iter().position(|e| e.path == p) {
            self.select(i, false, false);
            self.reveal(h);
        }
    }

    fn draw_icons(&mut self, c: &mut Canvas, r: Rect, focused: bool) {
        let t = c.theme;
        let (iw, ih, _) = assets::big_icon(c);
        let slot = ((iw + 8).max(15), ih + 2);
        self.grid = (slot.0, slot.1, (r.w / slot.0).max(1));
        self.bar.clamp(self.total(), self.page(r.h));
        let cols = self.grid.2 as usize;
        for (i, e) in self.entries.iter().enumerate().skip(self.bar.pos * cols) {
            let n = i - self.bar.pos * cols;
            let (x, y) = (r.x + (n % cols) as i32 * slot.0, r.y + (n / cols) as i32 * slot.1);
            if y >= r.bottom() {
                break;
            }
            let on = self.selected.contains(&i);
            let look = if on && focused {
                Look::Selected
            } else if e.hidden || self.cut.contains(&e.path) {
                Look::Faded
            } else {
                Look::Normal
            };
            assets::draw_big(c, self.icon_of(e), x + (slot.0 - iw) / 2, y, look);
            let label = ellipsis(&e.name, slot.0 - 1);
            let st = self.row_style(on, focused, t.field(), t.selected(), t.face());
            c.text(x + (slot.0 - text_width(&label)) / 2, y + ih, &label, st);
        }
    }

    fn row_style(&self, on: bool, focused: bool, plain: Style, selected: Style, dim: Style) -> Style {
        match (on, focused) {
            (true, true) => selected,
            (true, false) => dim,
            _ => plain,
        }
    }

    fn icon_of(&self, e: &Entry) -> &'static str {
        if self.place == Place::Computer && e.path != self.home { "drive" } else { files::icon(e.kind) }
    }

    fn draw_details(&mut self, c: &mut Canvas, r: Rect, focused: bool) {
        let t = c.theme;
        self.bar.clamp(self.total(), self.page(r.h));
        let date = r.w - 17;
        let kind = (date - 9).max(20);
        let size = (kind - 11).max(12);
        c.fill(r.row(0), t.face());
        for (x, s) in [(3, "Name"), (size + 6, "Size"), (kind, "Type"), (date, "Modified")] {
            c.text(r.x + x, r.y, s, t.face());
        }
        for (n, i) in (self.bar.pos..self.entries.len()).enumerate().take(self.page(r.h)) {
            let e = &self.entries[i];
            let y = r.y + 1 + n as i32;
            let on = self.selected.contains(&i);
            let st = self.row_style(on, focused, t.field(), t.selected(), t.face());
            c.fill(Rect::new(r.x, y, r.w, 1), st);
            let look = if e.hidden || self.cut.contains(&e.path) { Look::Faded } else { Look::Normal };
            assets::draw_small(c, self.icon_of(e), r.x, y, look);
            c.text_in(r.x + 3, y, size - 4, &e.name, st);
            if e.kind != Kind::Folder {
                let s = files::size_text(e.size);
                c.text(r.x + size + 10 - text_width(&s), y, &s, st);
            }
            let k = match e.kind {
                Kind::Folder => "Folder",
                Kind::Text => "Text",
                Kind::Picture => "Picture",
                Kind::Program => "Program",
                Kind::Other => "File",
            };
            c.text_in(r.x + kind, y, 8, k, st);
            if let Some(m) = e.modified {
                c.text(r.x + date, y, &files::time_text(m), st);
            }
        }
    }
}

/// What My Computer shows: the main disk, the home folder and other disks.
fn drives(home: &Path) -> Vec<Entry> {
    let entry = |name: String, path: PathBuf| Entry { name, path, kind: Kind::Folder, size: 0, modified: None, hidden: false };
    let mut out = vec![entry("Disk (/)".into(), "/".into()), entry("Home".into(), home.to_path_buf())];
    let mounts: &[&str] = if cfg!(target_os = "macos") { &["/Volumes"] } else { &["/media", "/mnt", "/run/media"] };
    for m in mounts {
        for e in std::fs::read_dir(m).into_iter().flatten().flatten() {
            // macOS lists the main disk here too, as a link to "/".
            let p = e.path();
            if p.is_dir() && std::fs::canonicalize(&p).is_ok_and(|c| c != Path::new("/")) {
                out.push(entry(files::name_of(&p), p));
            }
        }
    }
    out
}

impl App for Explorer {
    fn title(&self) -> String {
        match &self.place {
            Place::Computer => "My Computer".into(),
            Place::Folder(d) if *d == self.home => format!("{} (Home)", files::name_of(d)),
            Place::Folder(d) => files::name_of(d),
        }
    }
    fn icon(&self) -> &'static str {
        if self.place == Place::Computer { "computer" } else { "folder-open" }
    }
    fn size(&self, _: &Sys) -> (i32, i32) {
        (70, 18)
    }
    fn min_size(&self) -> (i32, i32) {
        (32, 6)
    }
    fn menu(&self) -> Vec<Menu> {
        let one = self.selected.len() == 1;
        let any = !self.selected.is_empty() && self.place != Place::Computer;
        let here = self.dir().is_some();
        vec![
            menu("&File", vec![
                item("&Open", "open").keys("Enter").enabled(one),
                fileops::new_menu().enabled(here),
                Item::Sep,
                item("&Delete", "delete").keys("Del").enabled(any),
                item("Rena&me", "rename").keys("F2").enabled(any && one),
                item("P&roperties", "properties").enabled(one),
                Item::Sep,
                item("&Close", "close"),
            ]),
            menu("&Edit", vec![
                item("Cu&t", "cut").keys("Ctrl+X").enabled(any),
                item("&Copy", "copy").keys("Ctrl+C").enabled(any),
                item("&Paste", "paste").keys("Ctrl+V").enabled(here),
                Item::Sep,
                item("Select &All", "all").keys("Ctrl+A"),
            ]),
            menu("&View", vec![
                item("Lar&ge Icons", "icons").radio(self.view == View::Icons),
                item("&Details", "details").radio(self.view == View::Details),
                Item::Sep,
                item("Show &Hidden Files", "hidden").check(self.hidden),
                Item::Sep,
                item("&Refresh", "refresh").keys("F5"),
            ]),
            menu("&Go", vec![
                item("&Back", "back").keys("Alt+Left").enabled(!self.back.is_empty()),
                item("&Up One Level", "up").keys("Backspace").enabled(here),
                Item::Sep,
                item("&Home Folder", "home"),
                item("My &Computer", "computer"),
                item("&Go to Folder...", "goto").keys("Ctrl+L"),
            ]),
        ]
    }
    fn status(&self) -> Option<String> {
        if let Some(p) = &self.problem {
            return Some(format!(" {p}"));
        }
        let n = self.entries.len();
        let mut s = format!(" {n} item{}", if n == 1 { "" } else { "s" });
        if !self.selected.is_empty() {
            let bytes: u64 = self.selected.iter().map(|i| &self.entries[*i]).filter(|e| e.kind != Kind::Folder).map(|e| e.size).sum();
            s += &format!(", {} selected", self.selected.len());
            if bytes > 0 {
                s += &format!(" ({})", files::size_text(bytes));
            }
        }
        Some(s)
    }
    fn draw(&mut self, c: &mut Canvas, r: Rect, focused: bool) {
        let t = c.theme;
        c.fill(r, t.field());
        c.fill(r.row(0), t.face());
        c.text(r.x + 1, r.y, "Address", t.face());
        let field = Rect::new(r.x + 9, r.y, r.w - 10, 1);
        c.fill(field, t.field());
        c.clipped(field, |c| {
            assets::draw_small(c, self.icon(), field.x, field.y, Look::Normal);
            let s = self.dir().map_or("My Computer".into(), |d| d.display().to_string());
            c.text_in(field.x + 3, field.y, field.w - 3, &s, t.field());
        });
        let body = Self::body(r);
        c.clipped(body, |c| match self.view {
            View::Icons => self.draw_icons(c, body, focused),
            View::Details => self.draw_details(c, body, focused),
        });
        if let Some(p) = &self.problem {
            for (i, l) in dialogs::wrap(p, body.w - 4).iter().enumerate() {
                c.text(body.x + 2, body.y + 1 + i as i32, l, t.field());
            }
        }
        self.bar.draw(c, Rect::new(body.right(), body.y, BAR_W, body.h), self.total(), self.page(body.h));
    }
    fn event(&mut self, ev: &Event, cx: &mut Cx) {
        let area = Rect::new(0, 0, cx.area.w, cx.area.h);
        let body = Self::body(area);
        match ev {
            Event::Paste(_) => {}
            Event::Key(k) => {
                let cmd = match k.code {
                    KeyCode::Enter => "open",
                    KeyCode::Backspace => "up",
                    KeyCode::Left if k.mods.alt => "back",
                    KeyCode::Delete => "delete",
                    KeyCode::F(2) => "rename",
                    KeyCode::F(5) => "refresh",
                    _ if k.is_ctrl('a') => "all",
                    _ if k.is_ctrl('c') => "copy",
                    _ if k.is_ctrl('x') => "cut",
                    _ if k.is_ctrl('v') => "paste",
                    _ if k.is_ctrl('l') => "goto",
                    KeyCode::Char(ch) if k.mods.is_plain() => {
                        let n = self.entries.len();
                        let hit = (1..=n).map(|d| (self.lead + d) % n).find(|i| {
                            self.entries[*i].name.to_lowercase().starts_with(&ch.to_lowercase().to_string())
                        });
                        if let Some(i) = hit {
                            self.select(i, false, false);
                            self.reveal(body.h);
                        }
                        return;
                    }
                    _ => return self.step(k, body.h),
                };
                self.command(&Cmd(cmd, 0), cx);
            }
            Event::Mouse(m) => {
                let bar = Rect::new(body.right(), body.y, BAR_W, body.h);
                let (total, page) = (self.total(), self.page(body.h));
                if self.bar.mouse(m, bar, total, page) {
                    return;
                }
                match m.kind {
                    MouseKind::Wheel(d) => self.bar.by(if self.view == View::Icons { d } else { d * 3 }, total, page),
                    MouseKind::Down(Button::Left) if m.y < TOP => self.command(&Cmd("goto", 0), cx),
                    MouseKind::Down(b) => {
                        let hit = self.entry_at(m.x, m.y - body.y);
                        match hit {
                            Some(i) if b == Button::Right && self.selected.contains(&i) => self.lead = i,
                            Some(i) => self.select(i, m.mods.shift, m.mods.ctrl),
                            None if !m.mods.ctrl && !m.mods.shift => self.selected.clear(),
                            None => {}
                        }
                        if b == Button::Right {
                            let here = self.dir().is_some();
                            let items = match hit {
                                Some(_) if here => fileops::file_menu(self.selected.len() == 1),
                                Some(_) => vec![item("&Open", "open"), Item::Sep, item("P&roperties", "properties")],
                                None => vec![
                                    item("&Paste", "paste").enabled(here && !cx.sys.clip.files().is_empty()),
                                    item("R&efresh", "refresh"),
                                    Item::Sep,
                                    fileops::new_menu().enabled(here),
                                ],
                            };
                            cx.popup(m.x, m.y, items);
                        } else if let (Some(i), 2, Button::Left) = (hit, m.clicks, b) {
                            self.open_entry(i, cx);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    fn command(&mut self, cmd: &Cmd, cx: &mut Cx) {
        let h = cx.area.h - TOP;
        let real = self.dir().map(Path::to_path_buf);
        let paths = self.paths();
        match cmd.0 {
            "open" => {
                // Not `lead`: Ctrl+click moves that without selecting.
                if let (Some(i), 1) = (self.selected.first().copied(), self.selected.len()) {
                    self.open_entry(i, cx);
                }
            }
            "up" => self.up(),
            "back" => {
                if let Some(p) = self.back.pop() {
                    self.go(p, false);
                }
            }
            "home" => self.go(Place::Folder(self.home.clone()), true),
            "computer" => self.go(Place::Computer, true),
            "goto" => {
                let now = real.map(|d| d.display().to_string()).unwrap_or_default();
                cx.dialog("goto", InputBox::new("Go to Folder", "folder-open", "Folder:", &now));
            }
            "refresh" => self.load(),
            "all" => self.selected = (0..self.entries.len()).collect(),
            "icons" => {
                self.view = View::Icons;
                self.bar.pos = 0;
                self.reveal(h);
            }
            "details" => {
                self.view = View::Details;
                self.bar.pos = 0;
                self.reveal(h);
            }
            "hidden" => {
                self.hidden = !self.hidden;
                self.load();
            }
            "close" => cx.close(),
            "properties" if paths.len() == 1 => cx.dialog("", dialogs::properties(&paths[0])),
            _ => {}
        }
        // The rest changes files, which only makes sense inside a folder.
        let Some(dir) = self.dir().map(Path::to_path_buf) else { return };
        match cmd.0 {
            "new.folder" | "new.text" => {
                let r = if cmd.0 == "new.folder" { files::new_folder(&dir) } else { files::new_text_file(&dir) };
                if let Ok(p) = &r {
                    self.select_path(p, h);
                    self.pending = vec![p.clone()];
                    cx.dialog("rename", InputBox::rename(p));
                }
                self.finish(r.map_err(|e| e.to_string()), "New", cx);
            }
            "paste" => {
                let r = fileops::paste(cx.sys, &dir);
                self.finish(r, "Paste", cx);
            }
            "cut" | "copy" if !paths.is_empty() => {
                cx.sys.clip.set_files(paths, cmd.0 == "cut");
                cx.out.push(Action::FilesChanged);
            }
            "delete" if !paths.is_empty() => {
                let ask = fileops::ask_delete(&paths);
                self.pending = paths;
                cx.dialog("delete", ask);
            }
            "rename" if paths.len() == 1 => {
                let ask = InputBox::rename(&paths[0]);
                self.pending = paths;
                cx.dialog("rename", ask);
            }
            _ => {}
        }
    }
    fn answer(&mut self, tag: &'static str, a: Answer, cx: &mut Cx) {
        let h = cx.area.h - TOP;
        match (tag, a) {
            ("delete", Answer::Yes) => {
                let p = std::mem::take(&mut self.pending);
                let r = fileops::delete(cx.sys, &p);
                self.finish(r, "Delete", cx);
            }
            ("rename", Answer::Text(name)) => {
                let Some(p) = self.pending.pop() else { return };
                let r = files::rename(&p, &name).map_err(|e| e.to_string());
                if let Ok(new) = &r {
                    self.select_path(new, h);
                }
                self.finish(r, "Rename", cx);
            }
            ("goto", Answer::Text(t)) if !t.trim().is_empty() => {
                let base = self.dir().unwrap_or(Path::new("/")).to_path_buf();
                let p = files::expand(&t, &base, &self.home);
                if p.is_dir() {
                    self.go(Place::Folder(p), true);
                } else {
                    cx.error("Go to Folder", &format!("{} is not a folder.", p.display()));
                }
            }
            _ => {}
        }
    }
    fn files_changed(&mut self, cx: &mut Cx) {
        self.cut = if cx.sys.clip.cut { cx.sys.clip.files().to_vec() } else { Vec::new() };
        self.load();
    }
    fn tick_every(&self) -> Option<Duration> {
        Some(Duration::from_secs(2))
    }
    fn tick(&mut self, _: &mut Cx) {
        // Notice files added or removed by other programs.
        let now = self.dir().and_then(|d| std::fs::metadata(d).ok()).and_then(|m| m.modified().ok());
        if now != self.stamp {
            self.load();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enter_opens_the_selected_file() {
        let mut sys = Sys::for_test("explorer-open");
        let dir = sys.paths.home.join("files");
        std::fs::create_dir(&dir).unwrap();
        for f in ["b.txt", "c.txt"] {
            std::fs::write(dir.join(f), "").unwrap();
        }
        let mut e = Explorer::new(&dir, &sys);
        let mut open = |e: &mut Explorer| {
            let mut out = Vec::new();
            let area = Rect::new(0, 0, 70, 18);
            e.event(&Event::Key(Key::plain(KeyCode::Enter)), &mut Cx { sys: &mut sys, win: 1, area, out: &mut out });
            match &out[..] {
                [Action::OpenPath(p)] => files::name_of(p),
                _ => panic!("nothing opened"),
            }
        };
        e.select(0, false, false);
        // Another program adds a file that sorts before the selected one.
        std::fs::write(dir.join("a.txt"), "").unwrap();
        e.load();
        assert_eq!((open(&mut e).as_str(), e.lead), ("b.txt", 1));
        // Ctrl+click on another file, and once more to leave it out again.
        e.select(2, false, true);
        e.select(2, false, true);
        assert_eq!(open(&mut e), "b.txt");
    }
}
