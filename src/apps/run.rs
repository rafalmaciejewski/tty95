//! The Run dialog: starts a program, opens a path, or runs a command line.

use crate::app::{Action, App, Cx, Event};
use crate::assets::{self, Look};
use crate::canvas::Canvas;
use crate::files;
use crate::geom::Rect;
use crate::sys::Sys;
use crate::term::input::{KeyCode, MouseKind};
use crate::ui::{Buttons, TextField};
use std::path::{Path, PathBuf};

pub struct Run {
    field: TextField,
    buttons: Buttons,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    App(&'static str),
    Path(PathBuf),
    Command(String),
}

/// Decides what a typed line means. Paths win over commands only when they
/// look like one, so "ls" runs even if a file called "ls" is in the home
/// folder.
pub fn resolve(text: &str, home: &Path) -> Option<Target> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    const NAMES: &[(&str, &str)] = &[
        ("notepad", "notepad"),
        ("paint", "paint"),
        ("terminal", "terminal"),
        ("explorer", "explorer"),
        ("minefield", "minefield"),
        ("solitaire", "solitaire"),
        ("defrag", "defrag"),
        ("taskman", "taskman"),
        ("task manager", "taskman"),
        ("display", "display"),
        ("recycle bin", "bin"),
        ("my computer", "computer"),
        ("internet", "web"),
    ];
    let low = t.to_lowercase();
    if let Some((_, name)) = NAMES.iter().find(|(n, _)| *n == low.strip_suffix(".exe").unwrap_or(&low)) {
        return Some(Target::App(name));
    }
    let path = files::expand(t, home, home);
    if path.exists() && (t.contains('/') || t.starts_with('~') || path.is_dir() || path.extension().is_some()) {
        return Some(Target::Path(path));
    }
    Some(Target::Command(t.to_string()))
}

impl Run {
    pub fn new() -> Run {
        let mut buttons = Buttons::new(&["OK", "Cancel"]);
        buttons.active = false;
        Run { field: TextField::new(""), buttons }
    }

    fn done(&self, i: usize, cx: &mut Cx) {
        if i == 0 {
            match resolve(&self.field.text(), &cx.sys.paths.home) {
                None => return,
                Some(Target::App(a)) => cx.out.push(Action::Launch(a)),
                Some(Target::Path(p)) => cx.out.push(Action::OpenPath(p)),
                Some(Target::Command(c)) => cx.out.push(Action::RunCommand(c)),
            }
        }
        // Close first, so the new window ends up in front.
        cx.out.insert(0, Action::Close(cx.win));
    }
}

const FIELD: Rect = Rect::new(9, 4, 47, 1);

impl App for Run {
    fn title(&self) -> String {
        "Run".into()
    }
    fn icon(&self) -> &'static str {
        "run"
    }
    fn resizable(&self) -> bool {
        false
    }
    fn size(&self, _: &Sys) -> (i32, i32) {
        (58, 9)
    }
    fn draw(&mut self, c: &mut Canvas, r: Rect, focused: bool) {
        let t = c.theme;
        c.fill(r, t.face());
        let (iw, _, _) = assets::big_icon(c);
        assets::draw_big(c, "run", r.x + 2, r.y + 1, Look::Normal);
        c.text(r.x + iw + 4, r.y + 1, "Type the name of a program, folder or file,", t.face());
        c.text(r.x + iw + 4, r.y + 2, "or a command to run in a Terminal.", t.face());
        c.text(r.x + 2, r.y + 4, "Open:", t.face());
        self.field.draw(c, Rect::new(r.x + FIELD.x, r.y + FIELD.y, FIELD.w, 1), focused && !self.buttons.active);
        self.buttons.draw(c, r.right() - 2 - self.buttons.width(), r.bottom() - 2, false, focused);
    }
    fn event(&mut self, ev: &Event, cx: &mut Cx) {
        match ev {
            Event::Paste(s) => self.field.insert(s),
            Event::Key(k) => match k.code {
                KeyCode::Esc => cx.close(),
                KeyCode::Enter if !self.buttons.active => self.done(0, cx),
                KeyCode::Tab if !self.buttons.active => {
                    self.buttons.active = true;
                    self.buttons.focus = 0;
                }
                KeyCode::Tab if self.buttons.focus == 1 => self.buttons.active = false,
                _ if self.buttons.active => {
                    if let Some(i) = self.buttons.key(k) {
                        self.done(i, cx);
                    }
                }
                _ => {
                    self.field.key(k, &mut cx.sys.clip);
                }
            },
            Event::Mouse(m) => {
                if let Some(i) = self.buttons.mouse(m.kind, cx.area.x + m.x, cx.area.y + m.y) {
                    self.done(i, cx);
                } else if FIELD.contains(m.x, m.y) || matches!(m.kind, MouseKind::Drag(_)) {
                    self.buttons.active = false;
                    self.field.mouse(m, m.x - FIELD.x);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_programs_paths_and_commands() {
        let home = files::test_dir("run");
        std::fs::write(home.join("ls"), "").unwrap();
        std::fs::write(home.join("a.txt"), "").unwrap();
        std::fs::create_dir(home.join("docs")).unwrap();
        let r = |s: &str| resolve(s, &home).unwrap();
        assert_eq!(resolve("  ", &home), None);
        assert_eq!(r("Notepad.exe"), Target::App("notepad"));
        assert_eq!(r("docs"), Target::Path(home.join("docs")));
        assert_eq!(r("~/a.txt"), Target::Path(home.join("a.txt")));
        assert_eq!(r("ls"), Target::Command("ls".into()));
        assert_eq!(r("ls -la | less"), Target::Command("ls -la | less".into()));
        assert_eq!(r("/no/such/file"), Target::Command("/no/such/file".into()));
    }
}
