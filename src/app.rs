//! The contract between a window's contents and the desktop.

use crate::canvas::Canvas;
use crate::geom::Rect;
use crate::menu::{Cmd, Item, Menu};
use crate::sys::Sys;
use crate::term::input::{Key, Mods, MouseKind};
use std::path::PathBuf;
use std::time::Duration;

pub type WinId = u32;
/// Owner id for dialogs that belong to the desktop itself.
pub const DESKTOP: WinId = 0;

/// Mouse event in a window's own coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mouse {
    pub kind: MouseKind,
    /// Cell inside the content area; may be outside it while dragging.
    pub x: i32,
    pub y: i32,
    /// Pixel inside the content area. Exact with a pixel mouse, otherwise the
    /// middle of the cell.
    pub px: i32,
    pub py: i32,
    pub mods: Mods,
    /// 2 for the second press of a double click.
    pub clicks: u8,
}

#[derive(Clone, Debug)]
pub enum Event {
    Key(Key),
    Mouse(Mouse),
    Paste(String),
}

/// What a dialog was closed with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    Ok,
    Yes,
    No,
    Cancel,
    Text(String),
    Path(PathBuf),
}

pub enum Action {
    /// Opens a dialog that blocks its owner until answered.
    Dialog { owner: WinId, tag: &'static str, app: Box<dyn App> },
    /// Closes the dialog that sent it and hands the answer to its owner.
    Answer(WinId, Answer),
    /// Closes without asking.
    Close(WinId),
    /// Context menu at a screen position; picks go to the window.
    Popup { win: WinId, x: i32, y: i32, items: Vec<Item> },
    /// Changes the size of the window's content area.
    Resize(WinId, i32, i32),
    Launch(&'static str),
    OpenPath(PathBuf),
    /// Runs a command line in a new Terminal window.
    RunCommand(String),
    /// Files changed on disk: file views should reload.
    FilesChanged,
    /// Settings changed: save them and redraw.
    ConfigChanged,
    /// Shows a screensaver right away.
    PreviewSaver(String),
    ShutDown { restart: bool },
}

pub struct Cx<'a> {
    pub sys: &'a mut Sys,
    pub win: WinId,
    /// Content area on screen.
    pub area: Rect,
    pub out: &'a mut Vec<Action>,
}

impl Cx<'_> {
    pub fn close(&mut self) {
        self.out.push(Action::Close(self.win));
    }
    pub fn answer(&mut self, a: Answer) {
        self.out.push(Action::Answer(self.win, a));
    }
    pub fn dialog(&mut self, tag: &'static str, app: impl App + 'static) {
        self.out.push(Action::Dialog { owner: self.win, tag, app: Box::new(app) });
    }
    pub fn error(&mut self, title: &str, text: &str) {
        self.dialog("", crate::dialogs::MessageBox::error(title, text));
    }
    /// Opens a context menu at a position inside the content area.
    pub fn popup(&mut self, x: i32, y: i32, items: Vec<Item>) {
        self.out.push(Action::Popup { win: self.win, x: self.area.x + x, y: self.area.y + y, items });
    }
}

pub trait App {
    fn title(&self) -> String;
    fn icon(&self) -> &'static str;
    /// Content size wanted when the window opens.
    fn size(&self, sys: &Sys) -> (i32, i32);
    fn min_size(&self) -> (i32, i32) {
        (20, 4)
    }
    fn resizable(&self) -> bool {
        true
    }
    fn menu(&self) -> Vec<Menu> {
        Vec::new()
    }
    /// Text for the strip along the bottom of the window.
    fn status(&self) -> Option<String> {
        None
    }
    fn draw(&mut self, c: &mut Canvas, r: Rect, focused: bool);
    fn event(&mut self, ev: &Event, cx: &mut Cx);
    fn command(&mut self, _cmd: &Cmd, _cx: &mut Cx) {}
    /// A dialog opened with `Cx::dialog` was answered.
    fn answer(&mut self, _tag: &'static str, _a: Answer, _cx: &mut Cx) {}
    /// How often `tick` should run.
    fn tick_every(&self) -> Option<Duration> {
        None
    }
    fn tick(&mut self, _cx: &mut Cx) {}
    /// Called when the user closes the window. Return false to stay open, for
    /// example after opening a "save changes?" dialog.
    fn can_close(&mut self, _cx: &mut Cx) -> bool {
        true
    }
    /// Why shutting down now would lose something, if it would.
    fn unsaved(&self) -> Option<String> {
        None
    }
    fn files_changed(&mut self, _cx: &mut Cx) {}
    /// True if the window wants every key, including Alt and function keys.
    fn grabs_keys(&self) -> bool {
        false
    }
    /// Background work (such as a shell) has news.
    fn wake(&mut self, _cx: &mut Cx) {}
}
