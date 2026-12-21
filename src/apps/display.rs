//! Display Properties: background, screensaver and colour scheme, with a
//! small monitor that previews the choice before it is applied.

use crate::app::{Action, App, Cx, Event};
use crate::assets::PICTURES;
use crate::background;
use crate::canvas::{Canvas, text_width};
use crate::config::{Background, Config, Direction, Fit, parse_colour};
use crate::dialogs::{FileDialog, Filter};
use crate::files;
use crate::geom::Rect;
use crate::savers::{self, Saver};
use crate::sys::Sys;
use crate::term::input::{Button, Key, KeyCode, MouseKind};
use crate::theme::{self, SCHEMES};
use crate::ui::{self, Buttons, List, TextField};
use ratatui::style::{Modifier, Style};
use std::path::{Path, PathBuf};
use std::time::Duration;

const TABS: [&str; 3] = ["Background", "Screen Saver", "Appearance"];
const KINDS: [&str; 4] = ["&Picture", "Solid &colour", "&Gradient", "&Image file"];
const DIRECTIONS: [(&str, Direction); 3] = [("Down", Direction::Down), ("Across", Direction::Across), ("Diagonal", Direction::Diagonal)];
const FITS: [(&str, Fit); 5] =
    [("Fill", Fit::Fill), ("Fit", Fit::Fit), ("Stretch", Fit::Stretch), ("Tile", Fit::Tile), ("Centre", Fit::Centre)];

const PALETTE: [&str; 24] = [
    "#000000", "#404040", "#808080", "#c0c0c0", "#ffffff", "#800000", "#c04020", "#e07830", //
    "#808000", "#e0b040", "#f0e090", "#206020", "#40a050", "#a0d0a0", "#008080", "#40a0b0", //
    "#000080", "#2050a0", "#3a6ea5", "#90b8e0", "#400060", "#804080", "#c080b0", "#5a4a42",
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Ctl {
    Tabs,
    Kind,
    Pictures,
    Colour,
    From,
    To,
    Palette,
    Direction,
    File,
    Browse,
    Fit,
    Savers,
    Minutes,
    Test,
    Schemes,
    Buttons,
}

pub struct Display {
    tab: usize,
    kind: usize,
    pictures: List,
    colour: TextField,
    from: TextField,
    to: TextField,
    /// The colour box that the palette fills in.
    target: Ctl,
    swatch: usize,
    direction: usize,
    file: TextField,
    fit: usize,
    savers: List,
    minutes: u32,
    schemes: List,
    browse: Buttons,
    test: Buttons,
    buttons: Buttons,
    focus: Ctl,
    /// Control that a held mouse button started on.
    grab: Option<Ctl>,
    saver: Option<(usize, Box<dyn Saver>)>,
    home: PathBuf,
}

const SIZE: (i32, i32) = (66, 20);
const SCREEN: Rect = Rect::new(4, 4, 22, 8);
/// Left edge of the controls beside the monitor.
const COL: i32 = 30;

fn position<T: PartialEq>(all: &[(&str, T)], v: &T) -> usize {
    all.iter().position(|(_, x)| x == v).unwrap_or(0)
}

/// "#rrggbb", also when typed without the "#".
fn tidy(s: &str) -> Option<String> {
    let s = s.trim().trim_start_matches('#');
    let s = format!("#{}", s.to_lowercase());
    parse_colour(&s).map(|_| s)
}

impl Display {
    pub fn new(sys: &Sys) -> Display {
        let cfg = &sys.cfg;
        let mut d = Display {
            tab: 0,
            kind: 0,
            pictures: List::default(),
            colour: TextField::new("#008080"),
            from: TextField::new("#000080"),
            to: TextField::new("#40a0b0"),
            target: Ctl::Colour,
            swatch: 14,
            direction: 0,
            file: TextField::new(""),
            fit: 0,
            savers: List::default(),
            // 0 for never and more than an hour can be set in the file, and
            // stay as they are until somebody presses a button here.
            minutes: cfg.screensaver_minutes,
            schemes: List::default(),
            browse: Buttons::new(&["&Browse..."]),
            test: Buttons::new(&["Pre&view"]),
            buttons: Buttons::new(&["OK", "Cancel", "&Apply"]),
            focus: Ctl::Tabs,
            grab: None,
            saver: None,
            home: sys.paths.home.clone(),
        };
        d.savers.sel = savers::NAMES.iter().position(|n| *n == cfg.screensaver).unwrap_or(0);
        d.schemes.sel = SCHEMES.iter().position(|(n, _)| *n == cfg.scheme).unwrap_or(0);
        d.set_background(&cfg.background);
        d
    }

    fn set_background(&mut self, bg: &Background) {
        match bg {
            Background::Picture { name } => {
                self.kind = 0;
                self.pictures.sel = PICTURES.iter().position(|(n, _)| n == name).unwrap_or(0);
            }
            Background::Colour { colour } => {
                self.kind = 1;
                self.colour = TextField::new(colour);
                self.target = Ctl::Colour;
            }
            Background::Gradient { from, to, direction } => {
                self.kind = 2;
                self.from = TextField::new(from);
                self.to = TextField::new(to);
                self.direction = position(&DIRECTIONS, direction);
                self.target = Ctl::From;
            }
            Background::File { path, fit } => {
                self.kind = 3;
                self.file = TextField::new(&path.display().to_string());
                self.fit = position(&FITS, fit);
            }
        }
    }

    fn background(&self) -> Background {
        let hex = |f: &TextField| tidy(&f.text()).unwrap_or_default();
        match self.kind {
            0 => Background::Picture { name: PICTURES[self.pictures.sel.min(PICTURES.len() - 1)].0.into() },
            1 => Background::Colour { colour: hex(&self.colour) },
            2 => Background::Gradient { from: hex(&self.from), to: hex(&self.to), direction: DIRECTIONS[self.direction].1 },
            _ => Background::File { path: files::expand(&self.file.text(), &self.home, &self.home), fit: FITS[self.fit].1 },
        }
    }

    /// The settings as chosen here, on top of the current ones.
    fn merged(&self, cfg: &Config) -> Config {
        Config {
            scheme: SCHEMES[self.schemes.sel.min(SCHEMES.len() - 1)].0.into(),
            screensaver: savers::NAMES[self.savers.sel.min(savers::NAMES.len() - 1)].into(),
            screensaver_minutes: self.minutes,
            background: self.background(),
            ..cfg.clone()
        }
    }

    /// Why the chosen background cannot be used, if so.
    fn problem(&self) -> Option<String> {
        let bad = |f: &TextField| {
            tidy(&f.text()).is_none().then(|| format!("\"{}\" is not a colour.\nUse the form #rrggbb, for example #008080.", f.text()))
        };
        match self.kind {
            1 if self.colour.text().trim().is_empty() => None,
            1 => bad(&self.colour),
            2 => bad(&self.from).or_else(|| bad(&self.to)),
            3 if self.file.text().trim().is_empty() => Some("Choose an image file first.".into()),
            3 => match self.background() {
                Background::File { path, .. } => {
                    background::open(&path).err().map(|e| format!("{} cannot be used as a background.\n{e}", files::name_of(&path)))
                }
                _ => None,
            },
            _ => None,
        }
    }

    fn apply(&mut self, cx: &mut Cx) -> bool {
        if let Some(p) = self.problem() {
            self.tab = 0;
            self.focus = Ctl::Kind;
            cx.error("Display Properties", &p);
            return false;
        }
        let new = self.merged(&cx.sys.cfg);
        if new != cx.sys.cfg {
            cx.sys.cfg = new;
            cx.out.push(Action::ConfigChanged);
        }
        true
    }

    /// The controls on show, in Tab order.
    fn controls(&self) -> Vec<(Ctl, Rect)> {
        let c = COL;
        let mut v = vec![(Ctl::Tabs, Rect::new(1, 0, SIZE.0 - 2, 1))];
        match self.tab {
            0 => {
                v.push((Ctl::Kind, Rect::new(c, 3, 32, 4)));
                match self.kind {
                    0 => v.push((Ctl::Pictures, Rect::new(c + 1, 9, 31, 5))),
                    1 => {
                        v.push((Ctl::Colour, Rect::new(c + 8, 9, 9, 1)));
                        v.push((Ctl::Palette, Rect::new(c + 1, 11, 24, 3)));
                    }
                    2 => {
                        v.push((Ctl::From, Rect::new(c + 6, 9, 9, 1)));
                        v.push((Ctl::To, Rect::new(c + 21, 9, 9, 1)));
                        v.push((Ctl::Palette, Rect::new(c + 1, 11, 24, 3)));
                        v.push((Ctl::Direction, Rect::new(3, 15, 34, 1)));
                    }
                    _ => {
                        v.push((Ctl::File, Rect::new(c + 1, 9, 31, 1)));
                        v.push((Ctl::Browse, Rect::new(c, 12, 15, 1)));
                        v.push((Ctl::Fit, Rect::new(3, 15, 58, 1)));
                    }
                }
            }
            1 => {
                v.push((Ctl::Savers, Rect::new(c + 1, 4, 31, 5)));
                if self.savers.sel > 0 {
                    v.push((Ctl::Minutes, Rect::new(c + 7, 11, 17, 1)));
                    v.push((Ctl::Test, Rect::new(c, 14, 13, 1)));
                }
            }
            _ => v.push((Ctl::Schemes, Rect::new(c + 1, 4, 31, 6))),
        }
        v.push((Ctl::Buttons, Rect::new(SIZE.0 - 2 - self.buttons.width(), SIZE.1 - 2, self.buttons.width(), 1)));
        v
    }

    fn field(&mut self, c: Ctl) -> Option<&mut TextField> {
        match c {
            Ctl::Colour => Some(&mut self.colour),
            Ctl::From => Some(&mut self.from),
            Ctl::To => Some(&mut self.to),
            Ctl::File => Some(&mut self.file),
            _ => None,
        }
    }

    fn set_focus(&mut self, c: Ctl) {
        self.focus = c;
        if matches!(c, Ctl::Colour | Ctl::From | Ctl::To) {
            self.target = c;
        }
    }

    fn set_kind(&mut self, k: usize) {
        self.kind = k;
        match k {
            1 => self.target = Ctl::Colour,
            2 => self.target = Ctl::From,
            _ => {}
        }
    }

    fn change_minutes(&mut self, by: i32) {
        self.minutes = (self.minutes.min(61) as i32 + by).clamp(1, 60) as u32;
    }

    fn pick(&mut self, i: usize) {
        self.swatch = i.min(PALETTE.len() - 1);
        let t = self.target;
        let s = PALETTE[self.swatch];
        if let Some(f) = self.field(t) {
            *f = TextField::new(s);
        }
    }

    fn press(&mut self, i: usize, cx: &mut Cx) {
        match i {
            0 => {
                if self.apply(cx) {
                    cx.close();
                }
            }
            1 => cx.close(),
            _ => {
                self.apply(cx);
            }
        }
    }

    fn browse(&mut self, cx: &mut Cx) {
        let now = files::expand(&self.file.text(), &self.home, &self.home);
        let dir = now.parent().filter(|_| !self.file.text().is_empty()).filter(|d| d.is_dir()).unwrap_or(&self.home);
        cx.dialog("file", FileDialog::open(dir, Filter::Pictures));
    }

    fn preview_saver(&self, cx: &mut Cx) {
        cx.out.push(Action::PreviewSaver(savers::NAMES[self.savers.sel].into()));
    }

    /// Positions of one-line radio buttons.
    fn spread(labels: impl Iterator<Item = &'static str>) -> Vec<(i32, &'static str)> {
        let mut x = 0;
        labels
            .map(|l| {
                let at = x;
                x += text_width(l) + 6;
                (at, l)
            })
            .collect()
    }

    fn key(&mut self, k: &Key, cx: &mut Cx) {
        let turn = |v: usize, n: usize| match k.code {
            KeyCode::Left | KeyCode::Up => (v + n - 1) % n,
            KeyCode::Right | KeyCode::Down | KeyCode::Char(' ') => (v + 1) % n,
            _ => v,
        };
        match self.focus {
            Ctl::Tabs => self.tab = turn(self.tab, TABS.len()),
            Ctl::Kind => {
                let to = turn(self.kind, KINDS.len());
                self.set_kind(to);
            }
            Ctl::Direction => self.direction = turn(self.direction, DIRECTIONS.len()),
            Ctl::Fit => self.fit = turn(self.fit, FITS.len()),
            Ctl::Pictures => {
                self.pictures.key(k, PICTURES.len(), 5);
            }
            Ctl::Savers => {
                self.savers.key(k, savers::NAMES.len(), 5);
            }
            Ctl::Schemes => {
                self.schemes.key(k, SCHEMES.len(), 6);
            }
            Ctl::Palette => {
                let to = match k.code {
                    KeyCode::Left => self.swatch.saturating_sub(1),
                    KeyCode::Right => self.swatch + 1,
                    KeyCode::Up => self.swatch.saturating_sub(8),
                    KeyCode::Down => (self.swatch + 8).min(PALETTE.len() - 1),
                    KeyCode::Char(' ') => self.swatch,
                    _ => return,
                };
                self.pick(to);
            }
            Ctl::Minutes => match k.code {
                KeyCode::Right | KeyCode::Up | KeyCode::Char('+') => self.change_minutes(1),
                KeyCode::Left | KeyCode::Down | KeyCode::Char('-') => self.change_minutes(-1),
                _ => {}
            },
            Ctl::Browse => {
                if self.browse.key(k).is_some() {
                    self.browse(cx);
                }
            }
            Ctl::Test => {
                if self.test.key(k).is_some() {
                    self.preview_saver(cx);
                }
            }
            Ctl::Buttons => {
                if let Some(i) = self.buttons.key(k) {
                    self.press(i, cx);
                }
            }
            c => {
                if let Some(f) = self.field(c) {
                    f.key(k, &mut cx.sys.clip);
                }
            }
        }
    }

    fn draw_monitor(&mut self, c: &mut Canvas, r: Rect, cfg: &Config) {
        let s = Rect::new(r.x + SCREEN.x, r.y + SCREEN.y, SCREEN.w, SCREEN.h);
        let t = c.theme;
        // Half blocks keep the case as thin above and below as at the sides.
        let case = Style::new().fg(t.shadow).bg(t.face);
        c.fill_char(Rect::new(s.x - 1, s.y - 1, s.w + 2, 1), '▄', case);
        c.fill(Rect::new(s.x - 1, s.y, s.w + 2, s.h), Style::new().bg(t.shadow));
        c.fill_char(Rect::new(s.x - 1, s.bottom(), s.w + 2, 1), '▀', case);
        c.fill_char(Rect::new(s.x + s.w / 2 - 3, s.bottom(), 6, 1), '█', case);
        c.fill_char(Rect::new(s.x + s.w / 2 - 6, s.bottom() + 1, 12, 1), '▀', case);
        let old = c.theme;
        c.theme = cfg.theme();
        c.clipped(s, |c| match (self.tab, &mut self.saver) {
            (1, Some((_, saver))) => saver.draw(c, s),
            (1, None) => c.fill(s, Style::new().bg(theme::BLACK)),
            (tab, _) => {
                background::draw(c, &cfg.background, s);
                if tab == 2 {
                    draw_sample(c, s);
                }
            }
        });
        c.theme = old;
    }
}

/// Two little windows in the current theme.
fn draw_sample(c: &mut Canvas, s: Rect) {
    let t = c.theme;
    let a = Rect::new(s.x + 1, s.y + 1, 14, 4);
    ui::panel(c, a);
    c.fill(Rect::new(a.x + 1, a.y, a.w - 2, 1), Style::new().fg(t.idle_title_text).bg(t.idle_title));
    c.text(a.x + 2, a.y, "Inactive", Style::new().fg(t.idle_title_text).bg(t.idle_title));
    let b = Rect::new(s.x + 4, s.y + 3, 16, 5);
    ui::panel(c, b);
    let st = Style::new().fg(t.title_text).bg(t.title).add_modifier(Modifier::BOLD);
    c.fill(Rect::new(b.x + 1, b.y, b.w - 2, 1), st);
    c.text(b.x + 2, b.y, "Active", st);
    c.fill(Rect::new(b.x + 1, b.y + 1, b.w - 2, 3), t.field());
    c.text(b.x + 2, b.y + 1, "Text", t.field());
    c.text(b.x + 2, b.y + 2, " Selected ", t.selected());
}

impl App for Display {
    fn title(&self) -> String {
        "Display Properties".into()
    }
    fn icon(&self) -> &'static str {
        "display"
    }
    fn resizable(&self) -> bool {
        false
    }
    fn size(&self, _: &Sys) -> (i32, i32) {
        SIZE
    }
    fn draw(&mut self, c: &mut Canvas, r: Rect, focused: bool) {
        let t = c.theme;
        c.fill(r, t.face());
        // The page, then the tabs on its top edge.
        ui::panel(c, Rect::new(r.x + 1, r.y + 1, r.w - 2, r.h - 4));
        let edge = Style::new().fg(t.light).bg(t.face);
        let mut x = r.x + 2;
        for (i, name) in TABS.iter().enumerate() {
            let w = text_width(name) + 4;
            let on = i == self.tab;
            let mut st = t.face();
            if on {
                st = st.add_modifier(Modifier::BOLD);
                // The open tab joins its page.
                c.fill(Rect::new(x, r.y + 1, w, 1), t.face());
            }
            if on && focused && self.focus == Ctl::Tabs {
                st = st.add_modifier(Modifier::UNDERLINED);
            }
            c.put(x, r.y, '▏', edge);
            c.text(x + 2, r.y, name, st);
            c.put(x + w - 1, r.y, '▕', Style::new().fg(t.dark).bg(t.face));
            x += w;
        }

        let cfg = self.merged(&Config::default());
        self.draw_monitor(c, r, &cfg);

        let focus = self.focus;
        let is = |ctl: Ctl| focused && focus == ctl;
        for (ctl, q) in self.controls() {
            let q = Rect::new(r.x + q.x, r.y + q.y, q.w, q.h);
            match ctl {
                Ctl::Tabs => {}
                Ctl::Kind => {
                    for (i, k) in KINDS.iter().enumerate() {
                        ui::radio(c, q.x, q.y + i as i32, i == self.kind, k, is(ctl) && i == self.kind);
                    }
                }
                Ctl::Pictures => self.pictures.draw(c, q, PICTURES.len(), is(ctl), |c, i, rr, on| {
                    c.text(rr.x + 1, rr.y, PICTURES[i].0, if !on { t.field() } else if is(ctl) { t.selected() } else { t.face() });
                }),
                Ctl::Savers => self.savers.draw(c, q, savers::NAMES.len(), is(ctl), |c, i, rr, on| {
                    c.text(rr.x + 1, rr.y, savers::NAMES[i], if !on { t.field() } else if is(ctl) { t.selected() } else { t.face() });
                }),
                Ctl::Schemes => self.schemes.draw(c, q, SCHEMES.len(), is(ctl), |c, i, rr, on| {
                    c.text(rr.x + 1, rr.y, SCHEMES[i].0, if !on { t.field() } else if is(ctl) { t.selected() } else { t.face() });
                }),
                Ctl::Colour | Ctl::From | Ctl::To => {
                    let name = match ctl {
                        Ctl::Colour => "Colour:",
                        Ctl::From => "From:",
                        _ => "To:",
                    };
                    c.text(q.x - text_width(name) - 1, q.y, name, t.face());
                    if let Some(f) = self.field(ctl) {
                        f.draw(c, q, is(ctl));
                    }
                }
                Ctl::Palette => {
                    ui::well(c, q);
                    let target = self.target;
                    let now = self.field(target).and_then(|f| tidy(&f.text()));
                    for (i, p) in PALETTE.iter().enumerate() {
                        let Some(col) = parse_colour(p) else { continue };
                        let (r8, g8, b8) = theme::to_rgb(col);
                        let ink = if r8 as u32 * 3 + g8 as u32 * 6 + b8 as u32 > 1300 { theme::BLACK } else { theme::WHITE };
                        let st = Style::new().fg(ink).bg(col).add_modifier(Modifier::BOLD);
                        let mark = match (now.as_deref() == Some(*p), is(ctl) && i == self.swatch) {
                            (_, true) => "[•]",
                            (true, _) => " • ",
                            _ => "   ",
                        };
                        c.text(q.x + (i % 8) as i32 * 3, q.y + (i / 8) as i32, mark, st);
                    }
                }
                Ctl::Direction | Ctl::Fit => {
                    let (labels, on): (Vec<&'static str>, usize) = if ctl == Ctl::Fit {
                        (FITS.iter().map(|f| f.0).collect(), self.fit)
                    } else {
                        (DIRECTIONS.iter().map(|d| d.0).collect(), self.direction)
                    };
                    for (i, (x, l)) in Self::spread(labels.into_iter()).into_iter().enumerate() {
                        ui::radio(c, q.x + x, q.y, i == on, l, is(ctl) && i == on);
                    }
                }
                Ctl::File => {
                    c.text(q.x - 1, q.y - 1, "File:", t.face());
                    self.file.draw(c, q, is(ctl));
                    c.text(q.x - 1, q.y - 1, "File:", t.face());
                }
                Ctl::Browse => {
                    self.browse.active = focus == ctl;
                    self.browse.draw(c, q.x, q.y, false, focused);
                }
                Ctl::Minutes => {
                    c.text(q.x - 7, q.y, "Wait:", t.face());
                    ui::button(c, Rect::new(q.x, q.y, 3, 1), "-", ui::Look::default());
                    ui::button(c, Rect::new(q.x + 14, q.y, 3, 1), "+", ui::Look::default());
                    let s = if self.minutes == 0 { "never".into() } else { format!("{} min", self.minutes) };
                    let st = if is(ctl) { t.selected() } else { t.face() };
                    c.text(q.x + 8 - text_width(&s) / 2, q.y, &s, st);
                }
                Ctl::Test => {
                    self.test.active = focus == ctl;
                    self.test.draw(c, q.x, q.y, false, focused);
                }
                Ctl::Buttons => {
                    self.buttons.active = focus == ctl;
                    self.buttons.draw(c, q.x, q.y, false, focused);
                }
            }
        }
        if self.tab == 0 && self.kind == 1 {
            c.text(r.x + 3, r.y + 15, "Leave the colour empty to follow the colour scheme.", t.face());
        }
    }
    fn event(&mut self, ev: &Event, cx: &mut Cx) {
        match ev {
            Event::Key(k) => match k.code {
                KeyCode::Esc => cx.close(),
                KeyCode::Tab if k.mods.ctrl => self.tab = (self.tab + 1) % TABS.len(),
                KeyCode::Tab => {
                    let all: Vec<Ctl> = self.controls().iter().map(|c| c.0).collect();
                    let n = all.len();
                    let i = all.iter().position(|c| *c == self.focus).unwrap_or(0);
                    self.set_focus(all[if k.mods.shift { (i + n - 1) % n } else { (i + 1) % n }]);
                }
                KeyCode::Enter if !matches!(self.focus, Ctl::Browse | Ctl::Test | Ctl::Buttons) => self.press(0, cx),
                _ => self.key(k, cx),
            },
            Event::Paste(s) => {
                let f = self.focus;
                if let Some(f) = self.field(f) {
                    f.insert(s);
                }
            }
            Event::Mouse(m) => {
                let all = self.controls();
                let hit = match m.kind {
                    MouseKind::Drag(_) | MouseKind::Up(_) => self.grab.and_then(|g| all.iter().find(|c| c.0 == g)),
                    _ => all.iter().find(|c| c.1.contains(m.x, m.y)),
                };
                let Some(&(ctl, q)) = hit else { return };
                let down = m.kind == MouseKind::Down(Button::Left);
                if down {
                    self.set_focus(ctl);
                    self.grab = Some(ctl);
                } else if matches!(m.kind, MouseKind::Up(_)) {
                    self.grab = None;
                }
                let (sx, sy) = (cx.area.x + m.x, cx.area.y + m.y);
                match ctl {
                    Ctl::Tabs if down => {
                        let mut x = 2;
                        for (i, name) in TABS.iter().enumerate() {
                            let w = text_width(name) + 4;
                            if (x..x + w).contains(&m.x) {
                                self.tab = i;
                            }
                            x += w;
                        }
                    }
                    Ctl::Kind if down => self.set_kind((m.y - q.y) as usize),
                    Ctl::Direction | Ctl::Fit if down => {
                        let labels: Vec<&'static str> =
                            if ctl == Ctl::Fit { FITS.iter().map(|f| f.0).collect() } else { DIRECTIONS.iter().map(|d| d.0).collect() };
                        let at = Self::spread(labels.into_iter()).iter().rposition(|(x, _)| m.x - q.x >= *x).unwrap_or(0);
                        if ctl == Ctl::Fit { self.fit = at } else { self.direction = at }
                    }
                    Ctl::Palette if down => self.pick(((m.y - q.y) * 8 + (m.x - q.x) / 3) as usize),
                    Ctl::Pictures => {
                        self.pictures.mouse(m, q, PICTURES.len());
                    }
                    Ctl::Savers => {
                        self.savers.mouse(m, q, savers::NAMES.len());
                    }
                    Ctl::Schemes => {
                        self.schemes.mouse(m, q, SCHEMES.len());
                    }
                    Ctl::Minutes if down && m.x < q.x + 3 => self.change_minutes(-1),
                    Ctl::Minutes if down && m.x >= q.x + 14 => self.change_minutes(1),
                    Ctl::Browse => {
                        if self.browse.mouse(m.kind, sx, sy).is_some() {
                            self.browse(cx);
                        }
                    }
                    Ctl::Test => {
                        if self.test.mouse(m.kind, sx, sy).is_some() {
                            self.preview_saver(cx);
                        }
                    }
                    Ctl::Buttons => {
                        if let Some(i) = self.buttons.mouse(m.kind, sx, sy) {
                            self.press(i, cx);
                        }
                    }
                    _ => {
                        if let Some(f) = self.field(ctl) {
                            f.mouse(m, m.x - q.x);
                        }
                    }
                }
            }
        }
        // Keep the running preview in step with the list.
        let want = if self.tab == 1 { self.savers.sel } else { 0 };
        if self.saver.as_ref().map_or(0, |s| s.0) != want {
            self.saver = savers::create(savers::NAMES[want]).map(|s| (want, s));
        }
    }
    fn answer(&mut self, tag: &'static str, a: crate::app::Answer, _: &mut Cx) {
        if let ("file", crate::app::Answer::Path(p)) = (tag, a) {
            self.use_file(&p);
        }
    }
    fn tick_every(&self) -> Option<Duration> {
        self.saver.is_some().then_some(Duration::from_millis(80))
    }
}

impl Display {
    fn use_file(&mut self, p: &Path) {
        self.kind = 3;
        self.file = TextField::new(&p.display().to_string());
        self.focus = Ctl::Buttons;
        self.buttons.focus = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::WinId;

    fn send(d: &mut Display, sys: &mut Sys, codes: &[KeyCode]) -> Vec<Action> {
        let mut out = Vec::new();
        for k in codes {
            let mut cx = Cx { sys, win: 1 as WinId, area: Rect::new(0, 0, SIZE.0, SIZE.1), out: &mut out };
            d.event(&Event::Key(Key::plain(*k)), &mut cx);
        }
        out
    }

    #[test]
    fn shows_the_saved_settings_and_changes_nothing_by_itself() {
        let mut sys = Sys::for_test("display-keep");
        for bg in [
            Background::Picture { name: "Harbour".into() },
            Background::Colour { colour: String::new() },
            Background::Gradient { from: "#102030".into(), to: "#405060".into(), direction: Direction::Diagonal },
            Background::File { path: "/a/b.png".into(), fit: Fit::Tile },
        ] {
            sys.cfg.background = bg;
            sys.cfg.scheme = "Terracotta".into();
            sys.cfg.screensaver = "Pipes".into();
            for minutes in [5, 0, 90] {
                sys.cfg.screensaver_minutes = minutes;
                assert_eq!(Display::new(&sys).merged(&sys.cfg), sys.cfg);
            }
        }
        let mut d = Display::new(&sys);
        d.change_minutes(-1);
        assert_eq!(d.minutes, 60);
        d.minutes = 0;
        d.change_minutes(1);
        assert_eq!(d.minutes, 1);
    }

    #[test]
    fn keyboard_can_choose_and_apply() {
        let mut sys = Sys::for_test("display-keys");
        let mut d = Display::new(&sys);
        // To the kind buttons, "Solid colour", then the palette, one to the right.
        use KeyCode::*;
        let out = send(&mut d, &mut sys, &[Tab, Down, Tab, Tab, Right, Enter]);
        assert_eq!(sys.cfg.background, Background::Colour { colour: PALETTE[15].into() });
        assert!(matches!(out[0], Action::ConfigChanged) && matches!(out[1], Action::Close(1)));
    }

    #[test]
    fn bad_values_are_refused() {
        let mut sys = Sys::for_test("display-bad");
        let before = sys.cfg.clone();
        for (kind, text) in [(1, "teal"), (2, "#12"), (3, ""), (3, "/no/such/file.png")] {
            let mut d = Display::new(&sys);
            d.set_kind(kind);
            for c in [Ctl::Colour, Ctl::From, Ctl::File] {
                *d.field(c).unwrap() = TextField::new(text);
            }
            let out = send(&mut d, &mut sys, &[KeyCode::Enter]);
            assert!(matches!(out[..], [Action::Dialog { .. }]), "{kind} {text}");
            assert_eq!(sys.cfg, before);
        }
        assert_eq!(tidy("0080FF").as_deref(), Some("#0080ff"));
    }

    #[test]
    fn every_page_draws_inside_the_window() {
        let sys = Sys::for_test("display-draw");
        let mut d = Display::new(&sys);
        for tab in 0..3 {
            for kind in 0..4 {
                (d.tab, d.kind) = (tab, kind);
                let mut c = Canvas::new(SIZE.0, SIZE.1, (8, 16));
                d.draw(&mut c, Rect::new(0, 0, SIZE.0, SIZE.1), true);
                for (ctl, q) in d.controls() {
                    assert!(q.x >= 0 && q.right() <= SIZE.0 && q.bottom() <= SIZE.1, "{ctl:?} {q:?}");
                }
            }
        }
    }
}
