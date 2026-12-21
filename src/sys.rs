//! Things every window may use: settings, clipboard, trash, and a way to wake
//! the main loop from another thread.

use crate::config::{Config, Paths};
use crate::files::Trash;
use crate::term::input::Input;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::time::SystemTime;

pub enum Msg {
    Input(Input),
    /// The terminal went away.
    Closed,
    /// Something changed in the background.
    Wake,
}

/// Text goes through the system clipboard when there is one. Files are only
/// shared between our own windows.
pub struct Clipboard {
    native: Option<arboard::Clipboard>,
    text: String,
    files: Vec<PathBuf>,
    pub cut: bool,
}

impl Clipboard {
    pub fn system() -> Clipboard {
        Clipboard { native: arboard::Clipboard::new().ok(), ..Clipboard::internal() }
    }

    pub fn internal() -> Clipboard {
        Clipboard { native: None, text: String::new(), files: Vec::new(), cut: false }
    }

    pub fn set_text(&mut self, s: String) {
        if let Some(n) = &mut self.native {
            let _ = n.set_text(s.clone());
        }
        self.text = s;
        self.files.clear();
    }

    pub fn text(&mut self) -> String {
        match self.native.as_mut().map(|n| n.get_text()) {
            Some(Ok(s)) => s,
            _ => self.text.clone(),
        }
    }

    pub fn set_files(&mut self, files: Vec<PathBuf>, cut: bool) {
        self.files = files;
        self.cut = cut;
    }

    pub fn files(&self) -> &[PathBuf] {
        &self.files
    }

    pub fn is_cut(&self, p: &std::path::Path) -> bool {
        self.cut && self.files.iter().any(|f| f == p)
    }

    pub fn clear_files(&mut self) {
        self.files.clear();
    }
}

pub struct Sys {
    pub cfg: Config,
    pub paths: Paths,
    pub clip: Clipboard,
    pub trash: Trash,
    pub wake: Sender<Msg>,
    /// Cell size in pixels.
    pub cell: (u32, u32),
    /// Images are half blocks, so games and Paint use bigger cells.
    pub coarse: bool,
    /// Settings file as last read or written by us.
    cfg_time: Option<SystemTime>,
    /// The settings file has a mistake in it, so it must not be overwritten.
    cfg_broken: bool,
}

fn modified(p: &std::path::Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

impl Sys {
    pub fn system(wake: Sender<Msg>) -> Sys {
        let paths = Paths::system();
        let cfg = Config::load(&paths.config);
        if !paths.config.exists() {
            // So that there is something to look at and edit. If this fails,
            // the first real change reports it.
            let _ = cfg.save(&paths.config);
        }
        Sys {
            cfg,
            cfg_time: modified(&paths.config),
            cfg_broken: false,
            trash: Trash::system(paths.trash.clone()),
            clip: Clipboard::system(),
            paths,
            wake,
            cell: (8, 16),
            coarse: false,
        }
    }

    pub fn save_config(&mut self) -> std::io::Result<()> {
        if std::mem::take(&mut self.cfg_broken) {
            Config::set_aside(&self.paths.config);
        }
        self.cfg.save(&self.paths.config)?;
        self.cfg_time = modified(&self.paths.config);
        Ok(())
    }

    /// When something last came to or left the desktop folder or the trash.
    pub fn files_stamp(&self) -> [Option<SystemTime>; 2] {
        [modified(&self.paths.desktop), modified(&self.paths.trash)]
    }

    /// Reads the settings again if somebody else changed the file. An error
    /// describes a mistake in it; the current settings stay in use then.
    pub fn reload_config(&mut self) -> Option<Result<(), String>> {
        let time = modified(&self.paths.config);
        if time.is_none() || time == self.cfg_time {
            return None;
        }
        self.cfg_time = time;
        let text = std::fs::read_to_string(&self.paths.config).map_err(|e| e.to_string());
        let new = text.and_then(|t| toml::from_str::<Config>(&t).map_err(|e| e.to_string()));
        self.cfg_broken = new.is_err();
        match new {
            Ok(cfg) if cfg == self.cfg => None,
            Ok(cfg) => {
                self.cfg = cfg;
                Some(Ok(()))
            }
            Err(e) => Some(Err(e)),
        }
    }

    /// A private environment that touches neither the real settings, clipboard
    /// nor trash.
    #[cfg(test)]
    pub fn for_test(name: &str) -> Sys {
        let root = crate::files::test_dir(name);
        let paths = Paths::under(&root);
        std::fs::create_dir_all(&paths.desktop).unwrap();
        Sys {
            cfg: Config::default(),
            cfg_time: None,
            cfg_broken: false,
            trash: Trash::with_mover(paths.trash.clone(), crate::files::fake_trash),
            clip: Clipboard::internal(),
            paths,
            wake: std::sync::mpsc::channel().0,
            cell: (8, 16),
            coarse: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_to_the_settings_file_are_picked_up_and_mistakes_are_kept() {
        let mut sys = Sys::for_test("sys-reload");
        let file = sys.paths.config.clone();
        sys.save_config().unwrap();
        assert!(sys.reload_config().is_none());
        let later = |s: u64| SystemTime::now() + std::time::Duration::from_secs(s);
        let write = |text: &str, s: u64| {
            std::fs::write(&file, text).unwrap();
            std::fs::File::options().write(true).open(&file).unwrap().set_modified(later(s)).unwrap();
        };
        write("scheme = \"Terracotta\"\n[desktop]\nicons = [\"defrag\"]\n", 10);
        assert_eq!(sys.reload_config(), Some(Ok(())));
        assert_eq!((sys.cfg.scheme.as_str(), sys.cfg.desktop.icons.len()), ("Terracotta", 1));
        assert!(sys.reload_config().is_none());
        write("scheme = oops", 20);
        assert!(sys.reload_config().unwrap().is_err());
        assert_eq!(sys.cfg.scheme, "Terracotta");
        assert!(sys.reload_config().is_none());
        sys.save_config().unwrap();
        assert_eq!(std::fs::read_to_string(file.with_extension("toml.broken")).unwrap(), "scheme = oops");
        assert_eq!(Config::load(&file).scheme, "Terracotta");
    }
}
