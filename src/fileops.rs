//! Delete, paste and friends, as offered by both the desktop and Explorer.

use crate::dialogs::MessageBox;
use crate::files;
use crate::menu::{Item, item, sub};
use crate::sys::Sys;
use std::path::{Path, PathBuf};

pub fn ask_delete(paths: &[PathBuf]) -> MessageBox {
    let what = match paths {
        [one] => format!("\"{}\"", files::name_of(one)),
        many => format!("these {} items", many.len()),
    };
    MessageBox::confirm("Confirm Delete", &format!("Send {what} to the Recycle Bin?")).with_icon("bin-full")
}

/// Turns failures into one message.
fn report(errors: Vec<String>) -> Result<(), String> {
    if errors.is_empty() { Ok(()) } else { Err(errors.join("\n")) }
}

pub fn delete(sys: &mut Sys, paths: &[PathBuf]) -> Result<(), String> {
    report(
        paths
            .iter()
            .filter_map(|p| sys.trash.delete(p).err().map(|e| format!("{}: {e}", files::name_of(p))))
            .collect(),
    )
}

/// Pastes the files on the clipboard into `dir`.
pub fn paste(sys: &mut Sys, dir: &Path) -> Result<(), String> {
    let cut = sys.clip.cut;
    let mut errors = Vec::new();
    for p in sys.clip.files().to_vec() {
        let r = if cut { files::move_into(&p, dir) } else { files::copy_into(&p, dir) };
        if let Err(e) = r {
            errors.push(format!("{}: {e}", files::name_of(&p)));
        }
    }
    if cut {
        sys.clip.clear_files();
    }
    report(errors)
}

pub fn new_menu() -> Item {
    sub("&New", vec![item("&Folder", "new.folder").icon("folder"), item("&Text File", "new.text").icon("text")])
}

/// Items of the right-click menu for files.
pub fn file_menu(one: bool) -> Vec<Item> {
    vec![
        item("&Open", "open").enabled(one),
        Item::Sep,
        item("Cu&t", "cut").keys("Ctrl+X"),
        item("&Copy", "copy").keys("Ctrl+C"),
        Item::Sep,
        item("&Delete", "delete").keys("Del"),
        item("Rena&me", "rename").keys("F2").enabled(one),
        Item::Sep,
        item("P&roperties", "properties").enabled(one),
    ]
}
