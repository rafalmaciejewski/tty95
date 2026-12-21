//! Notepad: opens and saves UTF-8 text files.

use crate::app::{Answer, App, Cx, Event};
use crate::canvas::Canvas;
use crate::config::write_atomic;
use crate::dialogs::{FileDialog, Filter, InputBox, MessageBox};
use crate::files;
use crate::geom::Rect;
use crate::menu::{Cmd, Item, Menu, item, menu};
use crate::sys::Sys;
use crate::term::input::KeyCode;
use crate::textarea::TextArea;
use std::path::{Path, PathBuf};

const MAX_SIZE: u64 = 20 * 1024 * 1024;

/// What to do once unsaved changes are dealt with.
#[derive(Clone, Copy, PartialEq, Eq)]
enum After {
    Close,
    New,
    Open,
}

pub struct Notepad {
    path: Option<PathBuf>,
    area: TextArea,
    /// The file uses Windows line ends, which are kept.
    crlf: bool,
    find: String,
    after: Option<After>,
}

fn read(path: &Path) -> Result<(TextArea, bool), String> {
    let m = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !m.is_file() {
        // Reading a pipe or a device could go on for ever.
        return Err("This is not an ordinary file.".into());
    }
    if m.len() > MAX_SIZE {
        return Err(format!("This file is too large for Notepad ({}).", files::size_text(m.len())));
    }
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    let text = String::from_utf8(data).map_err(|_| "This file is not UTF-8 text.".to_string())?;
    // Only treat it as a CRLF file if every line ends that way; otherwise
    // saving would change lines nobody edited.
    let crlf = text.contains("\r\n") && text.matches('\n').count() == text.matches("\r\n").count();
    let text = if crlf { text.replace("\r\n", "\n") } else { text };
    Ok((TextArea::new(&text), crlf))
}

impl Notepad {
    pub fn new() -> Notepad {
        Notepad { path: None, area: TextArea::new(""), crlf: false, find: String::new(), after: None }
    }

    pub fn open(path: &Path) -> Result<Notepad, String> {
        let (area, crlf) = read(path)?;
        Ok(Notepad { path: Some(path.to_path_buf()), area, crlf, ..Notepad::new() })
    }

    fn name(&self) -> String {
        self.path.as_deref().map_or("Untitled".into(), files::name_of)
    }

    fn write(&mut self, path: PathBuf, cx: &mut Cx) -> bool {
        let mut text = self.area.text();
        if self.crlf {
            text = text.replace('\n', "\r\n");
        }
        // Keep the permissions and follow links: write through when the file
        // exists, and replace in one step when it is new.
        let r = match std::fs::metadata(&path) {
            Ok(m) if m.is_file() => std::fs::write(&path, text),
            // Writing to a pipe waits until somebody reads from it.
            Ok(_) => Err(std::io::Error::other("this is not an ordinary file")),
            Err(_) => write_atomic(&path, text.as_bytes()),
        };
        match r {
            Ok(()) => {
                self.path = Some(path);
                self.area.mark_saved();
                cx.out.push(crate::app::Action::FilesChanged);
                true
            }
            Err(e) => {
                self.after = None;
                cx.error("Notepad", &format!("{} could not be saved: {e}", files::name_of(&path)));
                false
            }
        }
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
        let dir = self.path.as_deref().and_then(Path::parent).unwrap_or(&cx.sys.paths.home).to_path_buf();
        let name = self.path.as_deref().map_or("Untitled.txt".into(), files::name_of);
        // A file such as "Makefile" keeps its name.
        let ext = if self.path.as_deref().is_some_and(|p| p.extension().is_none()) { "" } else { "txt" };
        cx.dialog("save", FileDialog::save(&dir, &name, Filter::All, ext));
    }

    /// Runs `after`, asking about unsaved changes first.
    fn guard(&mut self, after: After, cx: &mut Cx) {
        self.after = Some(after);
        if self.area.modified() {
            let q = format!("The text in {} has changed.\n\nDo you want to save the changes?", self.name());
            cx.dialog("changes", MessageBox::yes_no_cancel("Notepad", &q));
        } else {
            self.go_on(cx);
        }
    }

    fn go_on(&mut self, cx: &mut Cx) {
        match self.after.take() {
            Some(After::Close) => cx.close(),
            Some(After::New) => *self = Notepad { find: std::mem::take(&mut self.find), ..Notepad::new() },
            Some(After::Open) => {
                let dir = self.path.as_deref().and_then(Path::parent).unwrap_or(&cx.sys.paths.home).to_path_buf();
                cx.dialog("open", FileDialog::open(&dir, Filter::All));
            }
            None => {}
        }
    }

    fn find_next(&mut self, cx: &mut Cx) {
        let what = self.find.clone();
        if what.is_empty() {
            cx.dialog("find", InputBox::new("Find", "text", "Find what:", ""));
        } else if !self.area.find(&what) {
            cx.dialog("", MessageBox::info("Notepad", &format!("Cannot find \"{what}\".")));
        }
    }
}

impl App for Notepad {
    fn title(&self) -> String {
        format!("{}{} - Notepad", if self.area.modified() { "*" } else { "" }, self.name())
    }
    fn icon(&self) -> &'static str {
        "notepad"
    }
    fn size(&self, _: &Sys) -> (i32, i32) {
        (72, 20)
    }
    fn menu(&self) -> Vec<Menu> {
        let sel = self.area.selection().is_some();
        vec![
            menu("&File", vec![
                item("&New", "new").keys("Ctrl+N"),
                item("&Open...", "open").keys("Ctrl+O"),
                item("&Save", "save").keys("Ctrl+S"),
                item("Save &As...", "saveas"),
                Item::Sep,
                item("E&xit", "exit"),
            ]),
            menu("&Edit", vec![
                item("&Undo", "undo").keys("Ctrl+Z").enabled(self.area.can_undo()),
                item("&Redo", "redo").keys("Ctrl+Y").enabled(self.area.can_redo()),
                Item::Sep,
                item("Cu&t", "cut").keys("Ctrl+X").enabled(sel),
                item("&Copy", "copy").keys("Ctrl+C").enabled(sel),
                item("&Paste", "paste").keys("Ctrl+V"),
                item("De&lete", "delete").keys("Del").enabled(sel),
                Item::Sep,
                item("Select &All", "all").keys("Ctrl+A"),
                item("Time/&Date", "date").keys("F5"),
            ]),
            menu("&Search", vec![
                item("&Find...", "find").keys("Ctrl+F"),
                item("Find &Next", "next").keys("F3"),
            ]),
            menu("&Help", vec![item("&About Notepad", "about")]),
        ]
    }
    fn status(&self) -> Option<String> {
        Some(format!(" Ln {}, Col {}", self.area.cur.0 + 1, self.area.cur.1 + 1))
    }
    fn draw(&mut self, c: &mut Canvas, r: Rect, focused: bool) {
        self.area.draw(c, r, focused);
    }
    fn event(&mut self, ev: &Event, cx: &mut Cx) {
        match ev {
            Event::Key(k) => match k.code {
                _ if k.is_ctrl('n') => self.command(&Cmd("new", 0), cx),
                _ if k.is_ctrl('o') => self.command(&Cmd("open", 0), cx),
                _ if k.is_ctrl('s') => self.command(&Cmd("save", 0), cx),
                _ if k.is_ctrl('f') => self.command(&Cmd("find", 0), cx),
                KeyCode::F(3) => self.command(&Cmd("next", 0), cx),
                KeyCode::F(5) => self.command(&Cmd("date", 0), cx),
                _ => {
                    self.area.key(k, &mut cx.sys.clip);
                }
            },
            Event::Paste(s) => self.area.insert(s),
            Event::Mouse(m) => {
                use crate::term::input::{Button, MouseKind};
                if m.kind == MouseKind::Down(Button::Right) {
                    let mut items = self.menu().swap_remove(1).items;
                    items.truncate(9);
                    return cx.popup(m.x, m.y, items);
                }
                self.area.mouse(m, Rect::new(0, 0, cx.area.w, cx.area.h));
            }
        }
    }
    fn command(&mut self, cmd: &Cmd, cx: &mut Cx) {
        match cmd.0 {
            "new" => self.guard(After::New, cx),
            "open" => self.guard(After::Open, cx),
            "save" => self.save(cx),
            "saveas" => self.save_as(cx),
            "exit" => self.guard(After::Close, cx),
            "undo" => self.area.undo(),
            "redo" => self.area.redo(),
            "cut" => {
                self.area.copy(&mut cx.sys.clip);
                self.area.delete_selection();
            }
            "copy" => self.area.copy(&mut cx.sys.clip),
            "paste" => self.area.paste(&mut cx.sys.clip),
            "delete" => {
                self.area.delete_selection();
            }
            "all" => self.area.select_all(),
            "date" => self.area.insert(&chrono::Local::now().format("%H:%M %Y-%m-%d").to_string()),
            "find" => {
                let start = self.area.selected_text().filter(|s| !s.contains('\n')).unwrap_or(self.find.clone());
                cx.dialog("find", InputBox::new("Find", "text", "Find what:", &start));
            }
            "next" => self.find_next(cx),
            "about" => cx.dialog("", MessageBox::info("About Notepad", "Notepad\nA small text editor for tty95.").with_icon("notepad")),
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
            ("open", Answer::Path(p)) => match Notepad::open(&p) {
                Ok(n) => *self = Notepad { find: std::mem::take(&mut self.find), ..n },
                Err(e) => cx.error("Notepad", &format!("{} could not be opened.\n{e}", files::name_of(&p))),
            },
            ("find", Answer::Text(t)) => {
                self.find = t;
                if !self.find.is_empty() {
                    self.find_next(cx);
                }
            }
            _ => {}
        }
    }
    fn can_close(&mut self, cx: &mut Cx) -> bool {
        if self.area.modified() {
            self.guard(After::Close, cx);
            return false;
        }
        true
    }
    fn unsaved(&self) -> Option<String> {
        self.area.modified().then(|| format!("Notepad: changes to {}", self.name()))
    }
}
