//! Settings, kept in a small TOML file.

use crate::theme;
use ratatui::style::Color;
use serde::de::{MapAccess, Visitor, value::MapAccessDeserializer};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    /// Top to bottom.
    #[default]
    Down,
    /// Left to right.
    Across,
    /// Top left to bottom right.
    Diagonal,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Fit {
    /// Cover the screen, cropping what does not fit.
    #[default]
    Fill,
    /// Show the whole picture, with the desktop colour around it.
    Fit,
    Stretch,
    Tile,
    Centre,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Background {
    /// One of the built-in pictures.
    Picture { name: String },
    /// "#rrggbb", or empty for the colour scheme's own desktop colour.
    Colour { colour: String },
    Gradient { from: String, to: String, direction: Direction },
    File { path: PathBuf, fit: Fit },
}

impl Default for Background {
    fn default() -> Self {
        Background::Picture { name: "Field".into() }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Config {
    pub scheme: String,
    /// Show the startup screen.
    pub splash: bool,
    pub screensaver: String,
    pub screensaver_minutes: u32,
    pub solitaire_draw_three: bool,
    pub background: Background,
    pub desktop: Desktop,
    pub taskbar: Taskbar,
    /// Best results in the games.
    pub records: BTreeMap<String, u32>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Desktop {
    /// Programs with an icon on the desktop.
    pub icons: Vec<String>,
    /// Where icons are: column and row, counted from the top left. Icons
    /// without an entry fill the free places.
    pub places: BTreeMap<String, (i32, i32)>,
}

impl Default for Desktop {
    fn default() -> Self {
        let icons = ["computer", "bin", "web", "terminal", "notepad", "paint", "minefield", "solitaire"];
        Desktop { icons: icons.map(String::from).to_vec(), places: BTreeMap::new() }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Taskbar {
    /// Written by `Config::to_toml`, as nested lists that are easy to edit.
    #[serde(skip_serializing, deserialize_with = "start_items")]
    pub start_menu: Vec<StartItem>,
}

/// One line of the Start menu: a program of tty95, a shell command, a folder
/// of more items, or a separator. In the settings file, a program can be
/// written as just its name and a separator as "-".
#[derive(Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default, deny_unknown_fields)]
pub struct StartItem {
    /// "&" goes before the shortcut letter.
    pub label: Option<String>,
    pub icon: Option<String>,
    pub app: Option<String>,
    /// Runs in a Terminal window.
    pub command: Option<String>,
    pub separator: bool,
    #[serde(deserialize_with = "start_items")]
    pub items: Vec<StartItem>,
}

fn start_items<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<StartItem>, D::Error> {
    struct Line(StartItem);
    impl<'de> Deserialize<'de> for Line {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Line, D::Error> {
            struct V;
            impl<'de> Visitor<'de> for V {
                type Value = Line;
                fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                    f.write_str("a program name, \"-\" or { label = ..., ... }")
                }
                fn visit_str<E>(self, s: &str) -> Result<Line, E> {
                    Ok(Line(if s == "-" { StartItem::separator() } else { StartItem::app(s) }))
                }
                fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Line, A::Error> {
                    StartItem::deserialize(MapAccessDeserializer::new(map)).map(Line)
                }
            }
            d.deserialize_any(V)
        }
    }
    Ok(Vec::<Line>::deserialize(d)?.into_iter().map(|l| l.0).collect())
}

impl StartItem {
    pub fn app(name: &str) -> StartItem {
        StartItem { app: Some(name.into()), ..StartItem::default() }
    }

    pub fn separator() -> StartItem {
        StartItem { separator: true, ..StartItem::default() }
    }

    fn write(&self, depth: usize, out: &mut String) {
        let quoted = |s: &str| toml::Value::String(s.into()).to_string();
        out.push_str(&"    ".repeat(depth));
        if let Some(app) = &self.app
            && *self == StartItem::app(app)
        {
            out.push_str(&quoted(app));
        } else if *self == StartItem::separator() {
            out.push_str("\"-\"");
        } else {
            let fields = [("label", &self.label), ("icon", &self.icon), ("app", &self.app), ("command", &self.command)];
            let mut parts: Vec<String> =
                fields.iter().filter_map(|(k, v)| Some(format!("{k} = {}", quoted(v.as_deref()?)))).collect();
            if self.separator {
                parts.push("separator = true".into());
            }
            if !self.items.is_empty() {
                let mut list = String::from("items = [\n");
                self.items.iter().for_each(|i| i.write(depth + 1, &mut list));
                parts.push(list + &"    ".repeat(depth) + "]");
            }
            out.push_str(&format!("{{ {} }}", parts.join(", ")));
        }
        out.push_str(",\n");
    }

    /// True if this item or anything inside it starts `app`.
    pub fn has(&self, app: &str) -> bool {
        self.app.as_deref() == Some(app) || self.items.iter().any(|i| i.has(app))
    }
}

impl Default for Taskbar {
    fn default() -> Self {
        let app = StartItem::app;
        let folder = |label: &str, icon: &str, items| StartItem {
            label: Some(label.into()),
            icon: Some(icon.into()),
            items,
            ..StartItem::default()
        };
        Taskbar {
            start_menu: vec![
                folder("&Programs", "program", vec![
                    folder("&Accessories", "folder", vec![app("notepad"), app("paint"), app("terminal")]),
                    folder("&Games", "folder", vec![app("defrag"), app("minefield"), app("solitaire")]),
                    app("explorer"),
                    app("taskman"),
                    app("web"),
                ]),
                folder("&Settings", "display", vec![app("display"), app("config")]),
                app("help"),
                app("run"),
                StartItem::separator(),
                app("shutdown"),
            ],
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Config {
            scheme: "Standard".into(),
            splash: true,
            screensaver: "Starfield".into(),
            screensaver_minutes: 5,
            solitaire_draw_three: false,
            background: Background::default(),
            desktop: Desktop::default(),
            taskbar: Taskbar::default(),
            records: BTreeMap::new(),
        }
    }
}

const HEADER: &str = "\
# Settings of tty95. Changes are used right away. tty95 writes this file again
# when you change something in the desktop, so comments you add are not kept.
#
# A line of the Start menu is one of:
#   \"notepad\"                                 a program
#   \"-\"                                       a separator
#   { label = \"&Htop\", command = \"htop\" }     a command, run in a Terminal window
#   { label = \"&Tools\", items = [ ... ] }     a submenu
# \"&\" goes before the shortcut letter.
";

impl Config {
    /// Reads the settings. A file that cannot be read or understood is set
    /// aside, not overwritten, and the defaults are used.
    pub fn load(path: &Path) -> Config {
        let text = match std::fs::read_to_string(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Config::default(),
            text => text.ok(),
        };
        text.and_then(|t| toml::from_str(&t).ok()).unwrap_or_else(|| {
            Config::set_aside(path);
            Config::default()
        })
    }

    /// Keeps a file that cannot be understood, under another name.
    pub fn set_aside(path: &Path) {
        let _ = std::fs::rename(path, path.with_extension("toml.broken"));
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        write_atomic(path, self.to_toml().map_err(std::io::Error::other)?.as_bytes())
    }

    fn to_toml(&self) -> Result<String, toml::ser::Error> {
        let names: Vec<&str> = crate::apps::PROGRAMS.iter().map(|p| p.name).collect();
        let names: Vec<String> = names.chunks(8).map(|c| c.join(", ")).collect();
        let mut menu = String::from("[taskbar]\nstart_menu = [\n");
        self.taskbar.start_menu.iter().for_each(|i| i.write(1, &mut menu));
        menu.push_str("]\n");
        let rest = toml::to_string_pretty(self)?.replacen("[taskbar]\n", &menu, 1);
        Ok(format!("{}#\n# Programs:\n#   {}\n\n{rest}", HEADER, names.join(",\n#   ")))
    }

    /// Records a result if it beats the old one. Lower is better.
    pub fn record(&mut self, game: &str, value: u32) -> bool {
        let best = self.records.get(game).is_none_or(|old| value < *old);
        if best {
            self.records.insert(game.to_string(), value);
        }
        best
    }
}

/// Writes next to the target and renames, so a crash cannot leave half a file.
/// Like writing to the file itself, this follows links and keeps permissions.
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::fs::{self, OpenOptions};
    use std::io::Write;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let old = fs::metadata(&path).ok().map(|m| m.permissions());
    if old.as_ref().is_some_and(|p| p.readonly()) {
        // Replacing it would work, but somebody protected it on purpose.
        return Err(std::io::Error::other("the file is read-only"));
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    if old.is_some() {
        // Nobody else may look before the old permissions are in place.
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    }
    // A name that is not taken: the file next door may be somebody's work.
    let mut n = 0;
    let (tmp, mut file) = loop {
        let tmp = path.with_file_name(format!(".tty95-{}-{n}.tmp", std::process::id()));
        match options.open(&tmp) {
            Ok(file) => break (tmp, file),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 1000 => n += 1,
            Err(e) => return Err(e),
        }
    };
    let written = file.write_all(data);
    if let Some(old) = old {
        // Some disks have no permissions to set, and nothing to give away.
        let _ = file.set_permissions(old);
    }
    let done = written.and_then(|_| fs::rename(&tmp, &path));
    if done.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    done
}

pub fn parse_colour(s: &str) -> Option<Color> {
    let v = u32::from_str_radix(s.strip_prefix('#')?, 16).ok()?;
    (s.len() == 7).then(|| Color::Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

impl Config {
    pub fn theme(&self) -> theme::Theme {
        let mut t = theme::Theme::by_name(&self.scheme);
        if let Background::Colour { colour } = &self.background
            && let Some(c) = parse_colour(colour)
        {
            t.desktop = c;
        }
        t
    }
}

pub struct Paths {
    pub config: PathBuf,
    pub trash: PathBuf,
    /// Folder whose files appear on the desktop.
    pub desktop: PathBuf,
    pub home: PathBuf,
}

impl Paths {
    pub fn system() -> Paths {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into()));
        let dir = |var: &str, default: &str| {
            std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home.join(default)).join("tty95")
        };
        let data = dir("XDG_DATA_HOME", ".local/share");
        Paths {
            config: dir("XDG_CONFIG_HOME", ".config").join("config.toml"),
            trash: data.join("trash.toml"),
            desktop: data.join("Desktop"),
            home,
        }
    }

    /// Everything under one folder.
    #[cfg(test)]
    pub fn under(root: &Path) -> Paths {
        Paths {
            config: root.join("config.toml"),
            trash: root.join("trash.toml"),
            desktop: root.join("Desktop"),
            home: root.to_path_buf(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_every_background() {
        for background in [
            Background::default(),
            Background::Colour { colour: "#102030".into() },
            Background::Gradient { from: "#000000".into(), to: "#ffffff".into(), direction: Direction::Diagonal },
            Background::File { path: "/a b/c.png".into(), fit: Fit::Tile },
        ] {
            let mut c = Config { background, ..Config::default() };
            c.desktop.places.insert("app:notepad".into(), (1, 2));
            c.desktop.icons = vec!["defrag".into()];
            c.taskbar.start_menu[0].items.push(StartItem {
                label: Some("htop".into()),
                command: Some("htop -d 5".into()),
                ..StartItem::default()
            });
            c.records.insert("mine:easy".into(), 42);
            c.taskbar.start_menu.push(StartItem { label: Some("My \"notes\"".into()), ..StartItem::app("notepad") });
            let text = c.to_toml().unwrap();
            assert_eq!(toml::from_str::<Config>(&text).unwrap(), c, "{text}");
        }
    }

    #[test]
    fn start_menu_can_be_written_by_hand() {
        let c: Config = toml::from_str(
            "[taskbar]\nstart_menu = [\"paint\", \"-\", { label = \"&Tools\", items = [{ label = \"Htop\", command = \"htop\" }] }]",
        )
        .unwrap();
        let m = &c.taskbar.start_menu;
        assert_eq!((&m[0], &m[1]), (&StartItem::app("paint"), &StartItem::separator()));
        assert_eq!(m[2].items[0].command.as_deref(), Some("htop"));
        // Mistakes are reported instead of silently ignored.
        let e = toml::from_str::<Config>("[taskbar]\nstart_menu = [{ lable = \"x\" }]").unwrap_err().to_string();
        assert!(e.contains("lable") && e.contains("line 2"), "{e}");
        assert!(toml::from_str::<Config>("[taskbar]\nstart_menu = [5]").is_err());
    }

    #[test]
    fn settings_in_the_docs_work() {
        let docs = include_str!("../docs/settings.md");
        let example = docs.split("```toml\n").nth(1).and_then(|b| b.split("```").next()).unwrap();
        let c: Config = toml::from_str(example).unwrap();
        assert_eq!((c.desktop.places["app:solitaire"], c.taskbar.start_menu.len()), ((3, 0), 5));
        assert!(matches!(c.background, Background::Gradient { .. }));
        // Every name that can be used is listed.
        let programs = crate::apps::PROGRAMS.iter().map(|p| p.name);
        let schemes = theme::SCHEMES.iter().map(|(name, _)| *name);
        for name in programs.chain(schemes).chain(crate::savers::NAMES.iter().copied()) {
            assert!(docs.contains(&format!("`{name}`")), "{name}");
        }
    }

    #[test]
    fn missing_fields_use_defaults_and_broken_files_are_kept() {
        let dir = crate::files::test_dir("config");
        let p = dir.join("config.toml");
        std::fs::write(&p, "scheme = \"Terracotta\"\n").unwrap();
        let c = Config::load(&p);
        assert_eq!((c.scheme.as_str(), c.screensaver_minutes), ("Terracotta", 5));
        std::fs::write(&p, "scheme = [[[").unwrap();
        assert_eq!(Config::load(&p), Config::default());
        assert!(dir.join("config.toml.broken").exists());
        // The same goes for a file that is not even text.
        std::fs::write(&p, b"scheme = \"caf\xe9\"").unwrap();
        assert_eq!(Config::load(&p), Config::default());
        assert_eq!(std::fs::read(dir.join("config.toml.broken")).unwrap(), b"scheme = \"caf\xe9\"");
    }

    #[test]
    fn replacing_a_file_keeps_links_permissions_and_neighbours() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::files::test_dir("atomic");
        let (real, link) = (dir.join("dotfiles.toml"), dir.join("config.toml"));
        std::fs::write(&real, "old").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        std::fs::write(dir.join("config.toml.tmp"), "mine").unwrap();
        write_atomic(&link, b"new").unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "new");
        assert_eq!(std::fs::metadata(&real).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read_to_string(dir.join("config.toml.tmp")).unwrap(), "mine");
        // A protected file stays as it is.
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o400)).unwrap();
        assert!(write_atomic(&link, b"newer").is_err());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "new");
        // Nothing stays behind, also when it fails.
        std::fs::create_dir_all(dir.join("folder/full")).unwrap();
        assert!(write_atomic(&dir.join("folder"), b"x").is_err());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 4);
    }

    #[test]
    fn default_layout_names_real_programs() {
        fn check(i: &StartItem) {
            assert!(i.app.as_deref().is_none_or(|a| crate::apps::find(a).is_some()), "{i:?}");
            i.items.iter().for_each(check);
        }
        let c = Config::default();
        c.taskbar.start_menu.iter().for_each(check);
        assert!(c.desktop.icons.iter().all(|a| crate::apps::find(a).is_some()));
        // Defrag is only in the Start menu.
        assert!(!c.desktop.icons.contains(&"defrag".to_string()));
        assert!(c.taskbar.start_menu.iter().any(|i| i.has("defrag")));
    }

    #[test]
    fn colours_and_records() {
        assert_eq!(parse_colour("#0080ff"), Some(Color::Rgb(0, 128, 255)));
        assert_eq!(parse_colour("#08f"), None);
        assert_eq!(parse_colour("teal"), None);
        let mut c = Config::default();
        assert!(c.record("x", 10) && !c.record("x", 12) && c.record("x", 9));
    }
}
