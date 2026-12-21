//! Common dialogs: message box, one-line input, Open and Save As.

use crate::app::{Answer, App, Cx, Event};
use crate::assets::{self, Look};
use crate::canvas::{Canvas, text_width};
use crate::files::{self, Entry, Kind};
use crate::geom::Rect;
use crate::sys::Sys;
use crate::term::input::KeyCode;
use crate::ui::{Buttons, List, ListEvent, TextField};
use std::path::{Path, PathBuf};

/// Breaks text into lines of at most `w` columns, at spaces where possible.
pub fn wrap(text: &str, w: i32) -> Vec<String> {
    let mut out = Vec::new();
    for para in text.split('\n') {
        let mut line = String::new();
        for word in para.split(' ') {
            let mut word = word.to_string();
            if !line.is_empty() && text_width(&line) + 1 + text_width(&word) > w {
                out.push(std::mem::take(&mut line));
            } else if !line.is_empty() {
                line.push(' ');
            }
            while text_width(&word) > w {
                let mut cut = 0;
                let mut used = 0;
                for (i, ch) in word.char_indices() {
                    used += text_width(ch.encode_utf8(&mut [0; 4]));
                    if used > w {
                        break;
                    }
                    cut = i + ch.len_utf8();
                }
                let rest = word.split_off(cut.max(1));
                out.push(std::mem::replace(&mut word, rest));
            }
            line.push_str(&word);
        }
        out.push(line);
    }
    out
}

pub struct MessageBox {
    title: String,
    icon: &'static str,
    lines: Vec<String>,
    buttons: Buttons,
    answers: Vec<Answer>,
}

impl MessageBox {
    fn build(icon: &'static str, title: &str, text: &str, choices: &[(&'static str, Answer)]) -> MessageBox {
        let labels: Vec<&'static str> = choices.iter().map(|(l, _)| *l).collect();
        MessageBox {
            title: title.to_string(),
            icon,
            lines: wrap(text, 52),
            buttons: Buttons::new(&labels),
            answers: choices.iter().map(|(_, a)| a.clone()).collect(),
        }
    }
    pub fn info(title: &str, text: &str) -> MessageBox {
        MessageBox::build("info", title, text, &[("OK", Answer::Ok)])
    }
    pub fn error(title: &str, text: &str) -> MessageBox {
        MessageBox::build("error", title, text, &[("OK", Answer::Ok)])
    }
    /// A warning with Yes and No, where No is the safe default.
    pub fn confirm(title: &str, text: &str) -> MessageBox {
        let mut m = MessageBox::build("warning", title, text, &[("&Yes", Answer::Yes), ("&No", Answer::No)]);
        m.buttons.focus = 1;
        m
    }
    pub fn yes_no_cancel(title: &str, text: &str) -> MessageBox {
        let choices = [("&Yes", Answer::Yes), ("&No", Answer::No), ("Cancel", Answer::Cancel)];
        MessageBox::build("question", title, text, &choices)
    }
    pub fn with_icon(mut self, icon: &'static str) -> MessageBox {
        self.icon = icon;
        self
    }
}

impl App for MessageBox {
    fn title(&self) -> String {
        self.title.clone()
    }
    fn icon(&self) -> &'static str {
        self.icon
    }
    fn resizable(&self) -> bool {
        false
    }
    fn size(&self, _: &Sys) -> (i32, i32) {
        let text = self.lines.iter().map(|l| text_width(l)).max().unwrap_or(0) + 13;
        (text.max(self.buttons.width() + 6).max(text_width(&self.title) + 10), self.lines.len().max(3) as i32 + 5)
    }
    fn draw(&mut self, c: &mut Canvas, r: Rect, focused: bool) {
        c.fill(r, c.theme.face());
        assets::draw_big(c, self.icon, r.x + 3, r.y + 1, Look::Normal);
        let st = c.theme.face();
        let top = r.y + 1 + (3 - self.lines.len() as i32).max(0) / 2;
        for (i, l) in self.lines.iter().enumerate() {
            c.text(r.x + 11, top + i as i32, l, st);
        }
        let x = r.x + (r.w - self.buttons.width()) / 2;
        self.buttons.draw(c, x - r.x + r.x, r.bottom() - 2, false, focused);
    }
    fn event(&mut self, ev: &Event, cx: &mut Cx) {
        let hit = match ev {
            Event::Mouse(m) => self.buttons.mouse(m.kind, cx.area.x + m.x, cx.area.y + m.y),
            Event::Key(k) if k.code == KeyCode::Esc => {
                // The owner has to know that the question was not answered.
                cx.answer(Answer::Cancel);
                None
            }
            Event::Key(k) => self.buttons.key(k),
            Event::Paste(_) => None,
        };
        if let Some(i) = hit {
            cx.answer(self.answers[i].clone());
        }
    }
}

/// Asks for one line of text.
pub struct InputBox {
    title: String,
    icon: &'static str,
    prompt: String,
    field: TextField,
    buttons: Buttons,
}

impl InputBox {
    pub fn new(title: &str, icon: &'static str, prompt: &str, value: &str) -> InputBox {
        let mut buttons = Buttons::new(&["OK", "Cancel"]);
        buttons.active = false;
        InputBox {
            title: title.into(),
            icon,
            prompt: prompt.into(),
            field: TextField::with_all_selected(value),
            buttons,
        }
    }

    /// For renaming: selects the name but not its extension.
    pub fn rename(path: &Path) -> InputBox {
        let name = files::name_of(path);
        let mut b = InputBox::new("Rename", "file", "New name:", &name);
        let stem = path.file_stem().map(|s| s.to_string_lossy().chars().count()).unwrap_or(0);
        if !path.is_dir() && stem > 0 {
            b.field.select(0, stem);
        }
        b
    }

    fn done(&self, i: usize, cx: &mut Cx) {
        cx.answer(if i == 0 { Answer::Text(self.field.text()) } else { Answer::Cancel });
    }
}

const INPUT_FIELD: Rect = Rect::new(2, 3, 46, 1);

impl App for InputBox {
    fn title(&self) -> String {
        self.title.clone()
    }
    fn icon(&self) -> &'static str {
        self.icon
    }
    fn resizable(&self) -> bool {
        false
    }
    fn size(&self, _: &Sys) -> (i32, i32) {
        (50, 8)
    }
    fn draw(&mut self, c: &mut Canvas, r: Rect, focused: bool) {
        c.fill(r, c.theme.face());
        c.text_in(r.x + 2, r.y + 1, r.w - 4, &self.prompt, c.theme.face());
        let f = Rect::new(r.x + INPUT_FIELD.x, r.y + INPUT_FIELD.y, INPUT_FIELD.w, 1);
        self.field.draw(c, f, focused && !self.buttons.active);
        self.buttons.draw(c, r.right() - 2 - self.buttons.width(), r.bottom() - 2, false, focused);
    }
    fn event(&mut self, ev: &Event, cx: &mut Cx) {
        match ev {
            Event::Key(k) => match k.code {
                KeyCode::Esc => cx.answer(Answer::Cancel),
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
            Event::Paste(s) => self.field.insert(s),
            Event::Mouse(m) => {
                if let Some(i) = self.buttons.mouse(m.kind, cx.area.x + m.x, cx.area.y + m.y) {
                    self.done(i, cx);
                } else if INPUT_FIELD.contains(m.x, m.y) || matches!(m.kind, crate::term::input::MouseKind::Drag(_)) {
                    self.buttons.active = false;
                    self.field.mouse(m, m.x - INPUT_FIELD.x);
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Filter {
    All,
    Pictures,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    Name,
    List,
    Buttons,
}

/// Open and Save As. Answers with a path.
pub struct FileDialog {
    save: bool,
    dir: PathBuf,
    entries: Vec<Entry>,
    problem: Option<String>,
    filter: Filter,
    list: List,
    name: TextField,
    buttons: Buttons,
    focus: Focus,
    /// Waiting for "replace?" about this file.
    replace: Option<PathBuf>,
    /// Added to a name typed without an extension.
    ext: &'static str,
}

impl FileDialog {
    pub fn open(dir: &Path, filter: Filter) -> FileDialog {
        FileDialog::build(false, dir, "", filter, "")
    }
    pub fn save(dir: &Path, name: &str, filter: Filter, ext: &'static str) -> FileDialog {
        FileDialog::build(true, dir, name, filter, ext)
    }
    fn build(save: bool, dir: &Path, name: &str, filter: Filter, ext: &'static str) -> FileDialog {
        let mut d = FileDialog {
            save,
            dir: PathBuf::new(),
            entries: Vec::new(),
            problem: None,
            filter,
            list: List::default(),
            name: TextField::with_all_selected(name),
            buttons: Buttons::new(&[if save { "&Save" } else { "&Open" }, "Cancel"]),
            focus: if save { Focus::Name } else { Focus::List },
            replace: None,
            ext,
        };
        d.go(dir.to_path_buf());
        d
    }

    fn go(&mut self, dir: PathBuf) {
        let filter = self.filter;
        match files::list(&dir, false) {
            Ok(mut v) => {
                v.retain(|e| e.kind == Kind::Folder || filter == Filter::All || files::is_picture(&e.path));
                if let Some(up) = dir.parent() {
                    v.insert(0, Entry {
                        name: "..".into(),
                        path: up.to_path_buf(),
                        kind: Kind::Folder,
                        size: 0,
                        modified: None,
                        hidden: false,
                    });
                }
                self.entries = v;
                self.problem = None;
                self.dir = dir;
                self.list = List::default();
            }
            Err(e) => self.problem = Some(format!("Cannot open that folder: {e}")),
        }
    }

    fn list_rect(size: Rect) -> Rect {
        Rect::new(2, 3, size.w - 4, size.h - 9)
    }

    fn name_rect(size: Rect) -> Rect {
        Rect::new(13, size.h - 4, size.w - 15, 1)
    }

    /// Enter or double click on the selected row.
    fn activate(&mut self, cx: &mut Cx) {
        let Some(e) = self.entries.get(self.list.sel) else { return };
        let path = e.path.clone();
        if e.kind == Kind::Folder {
            self.go(path);
        } else {
            self.name = TextField::new(&e.name);
            self.accept(cx);
        }
    }

    fn accept(&mut self, cx: &mut Cx) {
        let text = self.name.text();
        if text.trim().is_empty() {
            return;
        }
        let mut path = files::expand(&text, &self.dir, &cx.sys.paths.home);
        if path.is_dir() {
            self.name = TextField::new("");
            return self.go(path);
        }
        if self.save {
            // Names such as ".gitignore" are complete.
            let dotted = path.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'));
            if !self.ext.is_empty() && !dotted && path.extension().is_none() {
                path.set_extension(self.ext);
            }
            if !path.parent().is_some_and(Path::is_dir) {
                return cx.error("Save As", "That folder does not exist.");
            }
            if path.exists() {
                let q = format!("{} already exists.\nDo you want to replace it?", files::name_of(&path));
                self.replace = Some(path);
                return cx.dialog("replace", MessageBox::confirm("Save As", &q));
            }
        } else if !path.exists() {
            return cx.error("Open", &format!("{}\ncannot be found. Check the name and try again.", files::name_of(&path)));
        }
        cx.answer(Answer::Path(path));
    }

    fn pressed(&mut self, i: usize, cx: &mut Cx) {
        if i == 0 { self.accept(cx) } else { cx.answer(Answer::Cancel) }
    }
}

impl App for FileDialog {
    fn title(&self) -> String {
        if self.save { "Save As" } else { "Open" }.into()
    }
    fn icon(&self) -> &'static str {
        "folder-open"
    }
    fn size(&self, _: &Sys) -> (i32, i32) {
        (62, 20)
    }
    fn min_size(&self) -> (i32, i32) {
        (40, 13)
    }
    fn draw(&mut self, c: &mut Canvas, r: Rect, focused: bool) {
        let t = c.theme;
        c.fill(r, t.face());
        c.text(r.x + 2, r.y + 1, "Look in:", t.face());
        assets::draw_small(c, "folder-open", r.x + 11, r.y + 1, Look::Normal);
        let dir = self.dir.display().to_string();
        // Show the end of a long path, which is the part that matters.
        let room = r.w - 16;
        let skip = dir.chars().count().saturating_sub(room.max(1) as usize);
        let shown = if skip > 0 { format!("…{}", dir.chars().skip(skip + 1).collect::<String>()) } else { dir };
        c.text(r.x + 14, r.y + 1, &shown, t.face());

        let at = |q: Rect| Rect::new(r.x + q.x, r.y + q.y, q.w, q.h);
        let entries = &self.entries;
        self.list.draw(c, at(Self::list_rect(r)), entries.len(), focused && self.focus == Focus::List, |c, i, rr, on| {
            let e = &entries[i];
            let st = if on { t.selected() } else { t.field() };
            assets::draw_small(c, files::icon(e.kind), rr.x, rr.y, Look::Normal);
            c.text_in(rr.x + 3, rr.y, rr.w - 3, &e.name, if on && !focused { t.face() } else { st });
        });
        if let Some(p) = &self.problem {
            c.text_in(r.x + 2, r.bottom() - 6, r.w - 4, p, t.face());
        }
        let n = at(Self::name_rect(r));
        c.text(r.x + 2, n.y, "File name:", t.face());
        self.name.draw(c, n, focused && self.focus == Focus::Name);
        self.buttons.active = self.focus == Focus::Buttons;
        self.buttons.draw(c, r.right() - 2 - self.buttons.width(), r.bottom() - 2, false, focused);
    }
    fn event(&mut self, ev: &Event, cx: &mut Cx) {
        let list = Self::list_rect(cx.area);
        match ev {
            Event::Paste(s) => self.name.insert(s),
            Event::Key(k) => match (k.code, self.focus) {
                (KeyCode::Esc, _) => cx.answer(Answer::Cancel),
                (KeyCode::Tab, Focus::Name) => self.focus = Focus::List,
                (KeyCode::Tab, Focus::List) => {
                    self.focus = Focus::Buttons;
                    self.buttons.focus = 0;
                }
                (KeyCode::Tab, Focus::Buttons) if self.buttons.focus == 1 => self.focus = Focus::Name,
                (_, Focus::Buttons) => {
                    if let Some(i) = self.buttons.key(k) {
                        self.pressed(i, cx);
                    }
                }
                (KeyCode::Enter, Focus::Name) => self.accept(cx),
                (_, Focus::Name) => {
                    self.name.key(k, &mut cx.sys.clip);
                }
                (KeyCode::Backspace, Focus::List) => {
                    if let Some(up) = self.dir.parent() {
                        self.go(up.to_path_buf());
                    }
                }
                (KeyCode::Char(ch), Focus::List) if k.mods.is_plain() => {
                    // Jump to the next name starting with this letter.
                    let n = self.entries.len();
                    let hit = (1..=n).map(|d| (self.list.sel + d) % n).find(|i| {
                        self.entries[*i].name.to_lowercase().starts_with(ch.to_ascii_lowercase())
                    });
                    if let Some(i) = hit {
                        self.list.sel = i;
                        self.list.bar.reveal(i, list.h as usize);
                    }
                }
                (_, Focus::List) => match self.list.key(k, self.entries.len(), list.h as usize) {
                    ListEvent::Activated => self.activate(cx),
                    ListEvent::Moved => self.fill_name(),
                    ListEvent::None => {}
                },
            },
            Event::Mouse(m) => {
                if let Some(i) = self.buttons.mouse(m.kind, cx.area.x + m.x, cx.area.y + m.y) {
                    return self.pressed(i, cx);
                }
                let name = Self::name_rect(cx.area);
                if name.contains(m.x, m.y) && !list.contains(m.x, m.y) {
                    self.focus = Focus::Name;
                    self.name.mouse(m, m.x - name.x);
                }
                match self.list.mouse(m, list, self.entries.len()) {
                    ListEvent::Activated => self.activate(cx),
                    ListEvent::Moved => {
                        self.focus = Focus::List;
                        self.fill_name();
                    }
                    ListEvent::None => {}
                }
            }
        }
    }
    fn answer(&mut self, tag: &'static str, a: Answer, cx: &mut Cx) {
        if let (Some(p), "replace") = (self.replace.take(), tag)
            && a == Answer::Yes
        {
            cx.answer(Answer::Path(p));
        }
    }
}

impl FileDialog {
    fn fill_name(&mut self) {
        if let Some(e) = self.entries.get(self.list.sel)
            && e.kind != Kind::Folder
        {
            self.name = TextField::new(&e.name);
        }
    }
}

/// Facts about a file, for the Properties command.
pub fn properties(path: &Path) -> MessageBox {
    let k = files::kind(path);
    let mut lines = vec![files::name_of(path), String::new()];
    lines.push(format!("Location:  {}", path.parent().unwrap_or(path).display()));
    match std::fs::symlink_metadata(path) {
        Ok(m) => {
            if m.is_symlink() {
                lines.push(format!("Link to:   {}", std::fs::read_link(path).unwrap_or_default().display()));
            }
            if k == Kind::Folder {
                match std::fs::read_dir(path) {
                    Ok(d) => lines.push(format!("Contains:  {} items", d.count())),
                    Err(e) => lines.push(format!("Contains:  {e}")),
                }
            } else {
                lines.push(format!("Size:      {}", files::size_text(m.len())));
            }
            if let Ok(t) = m.modified() {
                lines.push(format!("Modified:  {}", files::time_text(t)));
            }
            let mode = std::os::unix::fs::PermissionsExt::mode(&m.permissions());
            lines.push(format!("Mode:      {:o}", mode & 0o7777));
        }
        Err(e) => lines.push(e.to_string()),
    }
    MessageBox::info("Properties", &lines.join("\n")).with_icon(files::icon(k))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapping() {
        assert_eq!(wrap("one two three", 7), vec!["one two", "three"]);
        assert_eq!(wrap("a\n\nb", 7), vec!["a", "", "b"]);
        assert_eq!(wrap("abcdefghij", 4), vec!["abcd", "efgh", "ij"]);
        assert_eq!(wrap("x abcdefghij", 4), vec!["x", "abcd", "efgh", "ij"]);
    }
}
