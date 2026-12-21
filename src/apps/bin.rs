//! The Recycle Bin window.

use crate::app::{Action, Answer, App, Cx, Event};
use crate::assets::{self, Look};
use crate::canvas::Canvas;
use crate::dialogs::MessageBox;
use crate::files::{self, Trashed};
use crate::geom::Rect;
use crate::menu::{Cmd, Item, Menu, item, menu};
use crate::sys::Sys;
use crate::term::input::{Button, KeyCode, MouseKind};
use crate::ui::{List, ListEvent};
use std::time::{Duration, UNIX_EPOCH};

pub fn ask_empty(sys: &Sys) -> MessageBox {
    let n = sys.trash.items.len();
    let what = if n == 1 { "this 1 item".to_string() } else { format!("these {n} items") };
    MessageBox::confirm("Empty Recycle Bin", &format!("Delete {what} for good?\nThis cannot be undone.")).with_icon("bin-full")
}

/// Removes everything tty95 has put in the trash. Files that other programs
/// put there are not ours to delete.
pub fn empty(sys: &mut Sys) -> Result<(), String> {
    let errors: Vec<String> = sys
        .trash
        .items
        .clone()
        .iter()
        .filter_map(|t| sys.trash.purge(t).err().map(|e| format!("{}: {e}", files::name_of(&t.original))))
        .collect();
    if errors.is_empty() { Ok(()) } else { Err(errors.join("\n")) }
}

pub struct Bin {
    /// Newest first.
    items: Vec<Trashed>,
    list: List,
    loaded: bool,
    /// The file that "delete for good?" is about. The list can change under
    /// the question.
    pending: Option<Trashed>,
}

impl Bin {
    pub fn new() -> Bin {
        Bin { items: Vec::new(), list: List::default(), loaded: false, pending: None }
    }

    fn load(&mut self, sys: &Sys) {
        self.items = sys.trash.items.iter().rev().cloned().collect();
        self.loaded = true;
    }

    fn rows(area: Rect) -> Rect {
        Rect::new(0, 1, area.w, area.h - 1)
    }

    fn report<T>(&mut self, r: Result<T, String>, cx: &mut Cx) {
        cx.out.push(Action::FilesChanged);
        if let Err(e) = r {
            cx.error("Recycle Bin", &e);
        }
    }
}

impl App for Bin {
    fn title(&self) -> String {
        "Recycle Bin".into()
    }
    fn icon(&self) -> &'static str {
        "bin-empty"
    }
    fn size(&self, _: &Sys) -> (i32, i32) {
        (76, 16)
    }
    fn min_size(&self) -> (i32, i32) {
        (40, 5)
    }
    fn menu(&self) -> Vec<Menu> {
        let any = !self.items.is_empty();
        vec![menu("&File", vec![
            item("&Restore", "restore").enabled(any),
            item("&Delete for Good", "purge").keys("Del").enabled(any),
            Item::Sep,
            item("Empty Recycle &Bin", "empty").enabled(any),
            Item::Sep,
            item("&Close", "close"),
        ])]
    }
    fn status(&self) -> Option<String> {
        Some(match self.items.len() {
            1 => " 1 item deleted with tty95".into(),
            n => format!(" {n} items deleted with tty95"),
        })
    }
    fn draw(&mut self, c: &mut Canvas, r: Rect, focused: bool) {
        let t = c.theme;
        let cols = [(3, "Name"), (r.w * 2 / 5, "Original Location"), (r.w - 19, "Deleted")];
        c.fill(r, t.face());
        for (x, s) in cols {
            c.text(r.x + x, r.y, s, t.face());
        }
        let items = &self.items;
        let q = Self::rows(r);
        let body = Rect::new(r.x + q.x, r.y + q.y, q.w, q.h);
        c.clipped(body, |c| {
            self.list.draw(c, body, items.len(), focused, |c, i, rr, on| {
                let it = &items[i];
                let st = match (on, focused) {
                    (true, true) => t.selected(),
                    (true, false) => t.face(),
                    _ => t.field(),
                };
                let kind = if it.stored.is_dir() { files::Kind::Folder } else { files::kind(&it.original.with_file_name("")) };
                let icon = if kind == files::Kind::Folder && it.stored.is_dir() { "folder" } else { files::icon(files::kind(&it.stored)) };
                assets::draw_small(c, icon, rr.x, rr.y, Look::Normal);
                c.text_in(rr.x + 3, rr.y, cols[1].0 - 4, &files::name_of(&it.original), st);
                let dir = it.original.parent().map(|p| p.display().to_string()).unwrap_or_default();
                c.text_in(rr.x + cols[1].0, rr.y, cols[2].0 - cols[1].0 - 1, &dir, st);
                c.text(rr.x + cols[2].0, rr.y, &files::time_text(UNIX_EPOCH + Duration::from_secs(it.deleted)), st);
            });
        });
    }
    fn event(&mut self, ev: &Event, cx: &mut Cx) {
        let rows = Self::rows(cx.area);
        let hit = match ev {
            Event::Key(k) if matches!(k.code, KeyCode::Delete | KeyCode::Backspace) => {
                return self.command(&Cmd("purge", 0), cx);
            }
            Event::Key(k) => self.list.key(k, self.items.len(), rows.h.max(1) as usize),
            Event::Mouse(m) => {
                let hit = self.list.mouse(m, rows, self.items.len());
                if m.kind == MouseKind::Down(Button::Right) && hit == ListEvent::Moved {
                    let mut items = self.menu().remove(0).items;
                    items.truncate(2);
                    return cx.popup(m.x, m.y, items);
                }
                hit
            }
            Event::Paste(_) => ListEvent::None,
        };
        if hit == ListEvent::Activated {
            self.command(&Cmd("restore", 0), cx);
        }
    }
    fn command(&mut self, cmd: &Cmd, cx: &mut Cx) {
        let sel = self.items.get(self.list.sel).cloned();
        match (cmd.0, sel) {
            ("restore", Some(t)) => {
                let r = cx.sys.trash.restore(&t).map_err(|e| format!("{} could not be restored: {e}", files::name_of(&t.original)));
                self.report(r, cx);
            }
            ("purge", Some(t)) => {
                let q = format!("Delete \"{}\" for good?\nThis cannot be undone.", files::name_of(&t.original));
                self.pending = Some(t);
                cx.dialog("purge", MessageBox::confirm("Confirm Delete", &q));
            }
            ("empty", Some(_)) => {
                let ask = ask_empty(cx.sys);
                cx.dialog("empty", ask);
            }
            ("close", _) => cx.close(),
            _ => {}
        }
    }
    fn answer(&mut self, tag: &'static str, a: Answer, cx: &mut Cx) {
        let pending = self.pending.take();
        if a != Answer::Yes {
            return;
        }
        let r = match tag {
            "purge" => match pending {
                Some(t) => cx.sys.trash.purge(&t).map_err(|e| e.to_string()),
                None => return,
            },
            "empty" => empty(cx.sys),
            _ => return,
        };
        self.report(r, cx);
    }
    fn files_changed(&mut self, cx: &mut Cx) {
        self.load(cx.sys);
    }
    fn tick_every(&self) -> Option<Duration> {
        // Loads the list right after opening; files_changed does the rest.
        (!self.loaded).then_some(Duration::ZERO)
    }
    fn tick(&mut self, cx: &mut Cx) {
        self.load(cx.sys);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::input::Key;

    #[test]
    fn deletes_the_file_it_asked_about() {
        let mut sys = Sys::for_test("bin-purge");
        let file = |sys: &Sys, name: &str| {
            let p = sys.paths.home.join(name);
            std::fs::write(&p, name).unwrap();
            p
        };
        let p = file(&sys, "old.txt");
        sys.trash.delete(&p).unwrap();
        let mut b = Bin::new();
        b.load(&sys);
        let mut out = Vec::new();
        let area = Rect::new(0, 0, 76, 16);
        b.event(&Event::Key(Key::plain(KeyCode::Delete)), &mut Cx { sys: &mut sys, win: 1, area, out: &mut out });
        assert!(matches!(out[..], [Action::Dialog { tag: "purge", .. }]));
        // Another window deletes a file, which goes to the top of the list.
        let p = file(&sys, "new.txt");
        sys.trash.delete(&p).unwrap();
        b.load(&sys);
        b.answer("purge", Answer::Yes, &mut Cx { sys: &mut sys, win: 1, area, out: &mut out });
        let left: Vec<String> = sys.trash.items.iter().map(|t| files::name_of(&t.original)).collect();
        assert_eq!(left, ["new.txt"]);
    }
}
