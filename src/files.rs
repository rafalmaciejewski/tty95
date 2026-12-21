//! File operations shared by the desktop, Explorer and the dialogs. Nothing
//! here overwrites an existing file, and deleting goes to the system trash.

use crate::config::write_atomic;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Folder,
    Text,
    Picture,
    Program,
    Other,
}

const PICTURES: &[&str] = &["png", "jpg", "jpeg", "gif", "bmp", "webp"];
const TEXTS: &[&str] = &[
    "txt", "md", "log", "toml", "json", "yaml", "yml", "ini", "cfg", "conf", "csv", "xml", "html", "css", "js", "ts",
    "rs", "py", "c", "h", "cpp", "go", "rb", "java", "sh", "zsh", "bash", "sql", "tex", "lock", "gitignore",
];

pub fn extension(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

pub fn is_picture(p: &Path) -> bool {
    PICTURES.contains(&extension(p).as_str())
}

/// Judges by name and permissions only, so listing a folder stays fast.
pub fn kind(p: &Path) -> Kind {
    let Ok(m) = fs::metadata(p) else { return Kind::Other };
    if m.is_dir() {
        return Kind::Folder;
    }
    if !m.is_file() {
        return Kind::Other;
    }
    let ext = extension(p);
    if PICTURES.contains(&ext.as_str()) {
        Kind::Picture
    } else if TEXTS.contains(&ext.as_str()) {
        Kind::Text
    } else if std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o111 != 0 {
        Kind::Program
    } else {
        Kind::Other
    }
}

pub fn icon(k: Kind) -> &'static str {
    match k {
        Kind::Folder => "folder",
        Kind::Text => "text",
        Kind::Picture => "picture",
        Kind::Program => "program",
        Kind::Other => "file",
    }
}

/// True if the start of the file looks like text.
pub fn looks_like_text(p: &Path) -> bool {
    // Opening a named pipe waits until somebody writes to it.
    if !fs::metadata(p).is_ok_and(|m| m.is_file()) {
        return false;
    }
    let mut buf = Vec::new();
    let Ok(f) = fs::File::open(p) else { return false };
    if f.take(8192).read_to_end(&mut buf).is_err() || buf.contains(&0) {
        return false;
    }
    match std::str::from_utf8(&buf) {
        Ok(_) => true,
        // A character cut in half by the 8 KB limit is fine.
        Err(e) => e.error_len().is_none(),
    }
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub kind: Kind,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub hidden: bool,
}

pub fn name_of(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
}

/// Folders first, then by name without regard to case.
pub fn list(dir: &Path, hidden: bool) -> io::Result<Vec<Entry>> {
    let mut out: Vec<Entry> = fs::read_dir(dir)?
        .flatten()
        .map(|e| {
            let path = e.path();
            let m = fs::metadata(&path).ok();
            let name = name_of(&path);
            Entry {
                hidden: name.starts_with('.'),
                kind: kind(&path),
                size: m.as_ref().map_or(0, |m| m.len()),
                modified: m.and_then(|m| m.modified().ok()),
                name,
                path,
            }
        })
        .filter(|e| hidden || !e.hidden)
        .collect();
    out.sort_by_key(|e| (e.kind != Kind::Folder, e.name.to_lowercase()));
    Ok(out)
}

/// `dir/name`, or `dir/name (2)` and so on if that exists.
pub fn unique(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if fs::symlink_metadata(&first).is_err() {
        return first;
    }
    let p = Path::new(name);
    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    (2..).map(|n| dir.join(format!("{stem} ({n}){ext}"))).find(|p| fs::symlink_metadata(p).is_err()).unwrap_or(first)
}

fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    let m = fs::symlink_metadata(from)?;
    if m.is_symlink() {
        std::os::unix::fs::symlink(fs::read_link(from)?, to)
    } else if m.is_dir() {
        fs::create_dir(to)?;
        for e in fs::read_dir(from)? {
            let e = e?;
            copy_tree(&e.path(), &to.join(e.file_name()))?;
        }
        Ok(())
    } else if m.is_file() {
        fs::copy(from, to).map(|_| ())
    } else {
        // Reading a named pipe or a device could go on for ever.
        Err(io::Error::other(format!("\"{}\" is not an ordinary file.", name_of(from))))
    }
}

/// Refuses to put a folder inside itself, which would never end.
fn check_nesting(from: &Path, dir: &Path) -> io::Result<()> {
    let (f, d) = (fs::canonicalize(from)?, fs::canonicalize(dir)?);
    if f.is_dir() && d.starts_with(&f) {
        return Err(io::Error::other("A folder cannot be put inside itself."));
    }
    Ok(())
}

pub fn copy_into(from: &Path, dir: &Path) -> io::Result<PathBuf> {
    check_nesting(from, dir)?;
    let to = unique(dir, &name_of(from));
    copy_tree(from, &to)?;
    Ok(to)
}

pub fn move_into(from: &Path, dir: &Path) -> io::Result<PathBuf> {
    check_nesting(from, dir)?;
    if from.parent().and_then(|p| fs::canonicalize(p).ok()) == fs::canonicalize(dir).ok() {
        return Ok(from.to_path_buf());
    }
    let to = unique(dir, &name_of(from));
    move_to(from, &to)?;
    Ok(to)
}

/// Renames, or copies and removes when the target is on another disk.
fn move_to(from: &Path, to: &Path) -> io::Result<()> {
    match fs::rename(from, to) {
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
            copy_tree(from, to)?;
            remove(from)
        }
        r => r,
    }
}

fn remove(p: &Path) -> io::Result<()> {
    if fs::symlink_metadata(p)?.is_dir() { fs::remove_dir_all(p) } else { fs::remove_file(p) }
}

pub fn rename(p: &Path, name: &str) -> io::Result<PathBuf> {
    let name = name.trim();
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\0') {
        return Err(io::Error::other("That name cannot be used."));
    }
    let to = p.with_file_name(name);
    if to == p {
        return Ok(to);
    }
    use std::os::unix::fs::MetadataExt;
    if let Ok(m) = fs::symlink_metadata(&to) {
        // On a case-insensitive disk "a" and "A" are the same file.
        let me = fs::symlink_metadata(p)?;
        if (m.dev(), m.ino()) != (me.dev(), me.ino()) {
            return Err(io::Error::other(format!("\"{name}\" already exists.")));
        }
    }
    fs::rename(p, &to)?;
    Ok(to)
}

pub fn new_folder(dir: &Path) -> io::Result<PathBuf> {
    let p = unique(dir, "New Folder");
    fs::create_dir(&p)?;
    Ok(p)
}

pub fn new_text_file(dir: &Path) -> io::Result<PathBuf> {
    let p = unique(dir, "New Text File.txt");
    fs::OpenOptions::new().write(true).create_new(true).open(&p)?;
    Ok(p)
}

/// "~/x" becomes a path in the home folder; other paths are taken relative to
/// `base`.
pub fn expand(text: &str, base: &Path, home: &Path) -> PathBuf {
    let t = text.trim();
    if t == "~" {
        home.to_path_buf()
    } else if let Some(rest) = t.strip_prefix("~/") {
        home.join(rest)
    } else {
        base.join(t)
    }
}

pub fn size_text(n: u64) -> String {
    match n {
        0..=1023 => format!("{n} bytes"),
        1024..=1048575 => format!("{:.1} KB", n as f64 / 1024.0),
        1048576..=1073741823 => format!("{:.1} MB", n as f64 / 1048576.0),
        _ => format!("{:.1} GB", n as f64 / 1073741824.0),
    }
}

pub fn time_text(t: SystemTime) -> String {
    chrono::DateTime::<chrono::Local>::from(t).format("%Y-%m-%d %H:%M").to_string()
}

// ---- Recycle Bin -----------------------------------------------------------

/// A file we moved to the system trash. macOS does not let programs list the
/// trash, so we keep our own record of what went where.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Trashed {
    pub original: PathBuf,
    /// Where it is inside the trash.
    pub stored: PathBuf,
    /// Seconds since 1970.
    pub deleted: u64,
}

#[derive(Serialize, Deserialize, Default)]
struct TrashFile {
    #[serde(default)]
    item: Vec<Trashed>,
}

pub struct Trash {
    file: PathBuf,
    pub items: Vec<Trashed>,
    /// Moves a file into the trash and says where it ended up.
    mover: fn(&Path) -> io::Result<PathBuf>,
}

impl Trash {
    pub fn system(file: PathBuf) -> Trash {
        Trash::with_mover(file, system_trash)
    }

    pub fn with_mover(file: PathBuf, mover: fn(&Path) -> io::Result<PathBuf>) -> Trash {
        let mut t = Trash { file, items: Vec::new(), mover };
        t.refresh();
        t
    }

    /// Adds what another running tty95 has recorded, and drops records of
    /// files that have since left the trash.
    pub fn refresh(&mut self) {
        let text = fs::read_to_string(&self.file).unwrap_or_default();
        for t in toml::from_str::<TrashFile>(&text).unwrap_or_default().item {
            if !self.items.contains(&t) {
                self.items.push(t);
            }
        }
        self.items.sort_by_key(|t| t.deleted);
        self.items.retain(|t| fs::symlink_metadata(&t.stored).is_ok());
    }

    fn save(&self) -> io::Result<()> {
        let f = TrashFile { item: self.items.clone() };
        write_atomic(&self.file, toml::to_string(&f).map_err(io::Error::other)?.as_bytes())
    }

    pub fn delete(&mut self, p: &Path) -> io::Result<()> {
        let original = std::path::absolute(p)?;
        let stored = (self.mover)(&original)?;
        let deleted = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        self.refresh();
        self.items.push(Trashed { original, stored, deleted });
        self.save()
    }

    /// Puts a file back. If its place is taken it gets a numbered name.
    pub fn restore(&mut self, t: &Trashed) -> io::Result<PathBuf> {
        let dir = t.original.parent().unwrap_or(Path::new("/"));
        fs::create_dir_all(dir)?;
        let to = unique(dir, &name_of(&t.original));
        move_to(&t.stored, &to)?;
        forget_info(&t.stored);
        self.refresh();
        self.items.retain(|i| i != t);
        self.save()?;
        Ok(to)
    }

    /// Deletes for good.
    pub fn purge(&mut self, t: &Trashed) -> io::Result<()> {
        // Only ever remove something this program put in the trash.
        if self.items.contains(t) {
            remove(&t.stored)?;
            forget_info(&t.stored);
            self.refresh();
            self.items.retain(|i| i != t);
            self.save()?;
        }
        Ok(())
    }
}

/// Linux keeps a small description next to each trashed file.
fn forget_info(stored: &Path) {
    if cfg!(target_os = "macos") {
        return;
    }
    if let (Some(root), Some(name)) = (stored.parent().and_then(Path::parent), stored.file_name()) {
        let mut info = name.to_owned();
        info.push(".trashinfo");
        let _ = fs::remove_file(root.join("info").join(info));
    }
}

#[cfg(target_os = "macos")]
fn system_trash(p: &Path) -> io::Result<PathBuf> {
    use objc2_foundation::{NSFileManager, NSString, NSURL};
    let path = p.to_str().ok_or_else(|| io::Error::other("The file name is not valid text."))?;
    let url = NSURL::fileURLWithPath(&NSString::from_str(path));
    let mut stored = None;
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, Some(&mut stored))
        .map_err(|e| io::Error::other(e.localizedDescription().to_string()))?;
    stored
        .and_then(|u| u.path())
        .map(|s| PathBuf::from(s.to_string()))
        .ok_or_else(|| io::Error::other("The trash did not say where the file went."))
}

/// The name under which the Linux trash records a file: links among its folders
/// are followed, but not the file itself if that is a link.
#[cfg(any(test, not(target_os = "macos")))]
fn recorded_path(p: &Path) -> PathBuf {
    match (p.parent().and_then(|d| fs::canonicalize(d).ok()), p.file_name()) {
        (Some(dir), Some(name)) => dir.join(name),
        _ => p.to_path_buf(),
    }
}

#[cfg(not(target_os = "macos"))]
fn system_trash(p: &Path) -> io::Result<PathBuf> {
    let recorded = recorded_path(p);
    trash::delete(p).map_err(|e| io::Error::other(e.to_string()))?;
    let found = trash::os_limited::list()
        .map_err(|e| io::Error::other(e.to_string()))?
        .into_iter()
        .filter(|i| i.original_path() == recorded)
        .max_by_key(|i| i.time_deleted)
        .ok_or_else(|| io::Error::other("The deleted file is not in the trash."))?;
    // The id is ".../info/NAME.trashinfo"; the file itself is ".../files/NAME".
    let info = PathBuf::from(&found.id);
    match (info.parent().and_then(Path::parent), info.file_stem()) {
        (Some(root), Some(stem)) => Ok(root.join("files").join(stem)),
        _ => Err(io::Error::other("The trash did not say where the file went.")),
    }
}

/// Fresh folder for a test, inside the build folder.
#[cfg(test)]
pub fn test_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("tty95-test-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// Stand-in for the system trash, so tests never touch the real one.
#[cfg(test)]
pub fn fake_trash(p: &Path) -> io::Result<PathBuf> {
    let bin = std::env::temp_dir().join(format!("tty95-test-{}-bin", std::process::id()));
    fs::create_dir_all(&bin)?;
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let to = bin.join(format!("{n}-{}", name_of(p)));
    fs::rename(p, &to)?;
    Ok(to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_and_moves_never_overwrite() {
        let d = test_dir("copy");
        fs::write(d.join("a.txt"), "one").unwrap();
        fs::create_dir(d.join("sub")).unwrap();
        fs::write(d.join("sub/a.txt"), "two").unwrap();
        let c = copy_into(&d.join("a.txt"), &d.join("sub")).unwrap();
        assert_eq!(name_of(&c), "a (2).txt");
        assert_eq!(fs::read_to_string(d.join("sub/a.txt")).unwrap(), "two");
        let m = move_into(&d.join("a.txt"), &d.join("sub")).unwrap();
        assert_eq!((name_of(&m).as_str(), d.join("a.txt").exists()), ("a (3).txt", false));
        assert!(copy_into(&d.join("sub"), &d.join("sub")).is_err());
        copy_into(&d.join("sub"), &d).unwrap();
        assert!(d.join("sub (2)/a (2).txt").exists());
    }

    #[test]
    fn rename_checks_names() {
        let d = test_dir("rename");
        fs::write(d.join("a"), "").unwrap();
        fs::write(d.join("b"), "").unwrap();
        for bad in ["", "  ", "..", "x/y", "b"] {
            assert!(rename(&d.join("a"), bad).is_err(), "{bad:?}");
        }
        assert_eq!(rename(&d.join("a"), "A").unwrap(), d.join("A"));
        assert_eq!(rename(&d.join("A"), "c").unwrap(), d.join("c"));
    }

    #[test]
    fn trash_restores_to_the_original_place() {
        let d = test_dir("trash");
        let f = d.join("note.txt");
        fs::write(&f, "hi").unwrap();
        let mut t = Trash::with_mover(d.join("trash.toml"), fake_trash);
        t.delete(&f).unwrap();
        assert!(!f.exists());
        // The record survives a restart.
        let mut t = Trash::with_mover(d.join("trash.toml"), fake_trash);
        assert_eq!(t.items.len(), 1);
        fs::write(&f, "new file in its place").unwrap();
        let item = t.items[0].clone();
        assert_eq!(name_of(&t.restore(&item).unwrap()), "note (2).txt");
        assert!(t.items.is_empty());
        t.delete(&f).unwrap();
        let item = t.items[0].clone();
        t.purge(&item).unwrap();
        assert!(!item.stored.exists() && t.items.is_empty());
        // Purging something we have no record of must do nothing.
        fs::write(&f, "keep").unwrap();
        t.purge(&Trashed { original: f.clone(), stored: f.clone(), deleted: 0 }).unwrap();
        assert!(f.exists());
    }

    #[test]
    fn two_copies_share_the_record_of_the_trash() {
        let d = test_dir("trash-two");
        let open = || Trash::with_mover(d.join("trash.toml"), fake_trash);
        let (mut a, mut b) = (open(), open());
        let delete = |t: &mut Trash, name: &str| {
            fs::write(d.join(name), name).unwrap();
            t.delete(&d.join(name)).unwrap();
        };
        delete(&mut a, "a.txt");
        delete(&mut b, "b.txt");
        delete(&mut a, "c.txt");
        assert_eq!((open().items.len(), a.items.len()), (3, 3));
        // What one restores does not come back from the other's memory.
        let first = a.items[0].clone();
        a.restore(&first).unwrap();
        b.refresh();
        assert_eq!((b.items.len(), open().items.len()), (2, 2));
        assert!(!b.items.contains(&first));
    }

    #[test]
    fn the_trash_records_folders_without_links() {
        let d = fs::canonicalize(test_dir("recorded")).unwrap();
        fs::create_dir(d.join("real")).unwrap();
        fs::write(d.join("real/a"), "").unwrap();
        std::os::unix::fs::symlink(d.join("real"), d.join("link")).unwrap();
        std::os::unix::fs::symlink(d.join("real/a"), d.join("real/b")).unwrap();
        assert_eq!(recorded_path(&d.join("link/b")), d.join("real/b"));
    }

    #[test]
    fn named_pipes_are_left_alone() {
        let d = test_dir("pipe");
        let pipe = d.join("p.png");
        let name = std::ffi::CString::new(pipe.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        // Any of these would wait for ever if it opened the pipe.
        assert!(kind(&pipe) == Kind::Other && !looks_like_text(&pipe));
        fs::create_dir(d.join("to")).unwrap();
        assert!(copy_into(&pipe, &d.join("to")).is_err());
        assert!(crate::background::open(&pipe).is_err() && crate::apps::notepad::Notepad::open(&pipe).is_err());
        // So would saving to it.
        let mut sys = crate::sys::Sys::for_test("pipe-save");
        let (mut n, mut out) = (crate::apps::notepad::Notepad::new(), Vec::new());
        let area = crate::geom::Rect::new(0, 0, 60, 20);
        let mut cx = crate::app::Cx { sys: &mut sys, win: 1, area, out: &mut out };
        crate::app::App::answer(&mut n, "save", crate::app::Answer::Path(pipe.clone()), &mut cx);
        assert!(matches!(out[..], [crate::app::Action::Dialog { .. }]));
    }

    #[test]
    #[ignore = "uses the real trash of this computer"]
    fn system_trash_round_trip() {
        let dir = test_dir("system-trash");
        let p = dir.join("tty95 trash test.txt");
        std::fs::write(&p, "keep me").unwrap();
        let mut t = Trash::system(dir.join("trash.toml"));
        t.delete(&p).unwrap();
        assert!(!p.exists());
        let item = t.items[0].clone();
        assert_eq!(t.restore(&item).unwrap(), p);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "keep me");
        assert!(t.items.is_empty());
        // The trash writes down the real folder, not the link used to get there.
        std::os::unix::fs::symlink(&dir, dir.join("link")).unwrap();
        t.delete(&dir.join("link/tty95 trash test.txt")).unwrap();
        assert!(!p.exists());
        let item = t.items[0].clone();
        t.restore(&item).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "keep me");
    }

    #[test]
    fn lists_folders_first_and_knows_kinds() {
        let d = test_dir("list");
        fs::write(d.join("b.PNG"), "").unwrap();
        fs::write(d.join("A.txt"), "").unwrap();
        fs::write(d.join(".hidden"), "").unwrap();
        fs::create_dir(d.join("z")).unwrap();
        let names = |h| list(&d, h).unwrap().iter().map(|e| (e.name.clone(), e.kind)).collect::<Vec<_>>();
        assert_eq!(names(false), vec![
            ("z".into(), Kind::Folder),
            ("A.txt".into(), Kind::Text),
            ("b.PNG".into(), Kind::Picture)
        ]);
        assert_eq!(names(true).len(), 4);
        fs::write(d.join("bin"), [0u8, 1, 2]).unwrap();
        assert!(!looks_like_text(&d.join("bin")) && looks_like_text(&d.join("A.txt")));
    }

    #[test]
    fn expands_paths() {
        let (b, h) = (Path::new("/base"), Path::new("/home/me"));
        assert_eq!(expand("~/x", b, h), Path::new("/home/me/x"));
        assert_eq!(expand("/abs", b, h), Path::new("/abs"));
        assert_eq!(expand("rel", b, h), Path::new("/base/rel"));
    }
}
