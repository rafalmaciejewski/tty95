//! Defrag: an original puzzle. Slide the scattered blocks of each file until
//! they touch. A block keeps sliding until something stops it, and bad sectors
//! never move.

use crate::app::{Action, App, Cx, Event};
use crate::canvas::Canvas;
use crate::dialogs::MessageBox;
use crate::geom::Rect;
use crate::menu::{Cmd, Item, Menu, item, menu};
use crate::rng::Rng;
use crate::surface::{self, GLYPH_H, Rgb, Surface, bevel, bitmap, fill, glyph};
use crate::sys::Sys;
use crate::term::input::{Button, KeyCode, MouseKind};
use crate::ui;
use image::RgbaImage;
use ratatui::style::{Color, Modifier, Style};

pub const W: usize = 10;
pub const H: usize = 7;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Sector {
    Free,
    Bad,
    File(u8),
}

pub type Map = [Sector; W * H];

/// Right, down, left, up.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Dir(pub usize);

fn next(i: usize, d: Dir) -> Option<usize> {
    let (x, y) = (i % W, i / W);
    match d.0 {
        0 if x + 1 < W => Some(i + 1),
        1 if y + 1 < H => Some(i + W),
        2 if x > 0 => Some(i - 1),
        3 if y > 0 => Some(i - W),
        _ => None,
    }
}

/// Where a block at `i` stops when pushed in direction `d`.
pub fn slide(m: &Map, i: usize, d: Dir) -> usize {
    let mut at = i;
    while let Some(n) = next(at, d).filter(|n| m[*n] == Sector::Free) {
        at = n;
    }
    at
}

/// Number of separate pieces a file is in.
fn pieces(m: &Map, file: u8) -> usize {
    let mut seen = [false; W * H];
    let mut n = 0;
    for start in 0..W * H {
        if m[start] != Sector::File(file) || seen[start] {
            continue;
        }
        n += 1;
        let mut todo = vec![start];
        seen[start] = true;
        while let Some(i) = todo.pop() {
            for j in (0..4).filter_map(|d| next(i, Dir(d))) {
                if m[j] == Sector::File(file) && !seen[j] {
                    seen[j] = true;
                    todo.push(j);
                }
            }
        }
    }
    n
}

pub fn solved(m: &Map, files: u8) -> bool {
    (0..files).all(|f| pieces(m, f) == 1)
}

pub struct Level {
    pub map: Map,
    pub files: u8,
    /// The level can be solved in this many moves.
    pub target: usize,
    /// One solution, for the hint and the tests.
    #[cfg_attr(not(test), expect(dead_code, reason = "tests replay it"))]
    pub answer: Vec<(usize, Dir)>,
}

/// Builds level `n`. It starts from a tidy disk and pulls blocks apart with
/// slides run backwards, so playing those slides forwards solves it.
pub fn level(n: usize) -> Level {
    let files = (2 + n / 3).min(5) as u8;
    let target = (3 + n / 2).min(14);
    // More would leave no room for the files.
    let bad = (4 + (n % 5) + n / 6).min(28);
    let mut rng = Rng::new(0x95 + n as u64 * 7919);
    loop {
        let mut m: Map = [Sector::Free; W * H];
        for _ in 0..bad {
            m[rng.below(W * H)] = Sector::Bad;
        }
        let sizes: Vec<usize> = (0..files).map(|_| 3 + rng.below(3)).collect();
        if !(0..files).all(|f| grow(&mut m, f, sizes[f as usize], &mut rng)) {
            continue;
        }
        let mut answer: Vec<(usize, Dir)> = Vec::new();
        let mut last = None;
        for _ in 0..400 {
            if answer.len() == target {
                break;
            }
            let i = rng.below(W * H);
            let d = Dir(rng.below(4));
            let Sector::File(f) = m[i] else { continue };
            // The block must be resting against something in direction d...
            if slide(&m, i, d) != i || last == Some(i) {
                continue;
            }
            // ...so it could have arrived from anywhere along the free line
            // behind it.
            let mut from = Vec::new();
            let mut at = i;
            while let Some(b) = next(at, Dir((d.0 + 2) % 4)).filter(|b| m[*b] == Sector::Free) {
                at = b;
                from.push(b);
            }
            if from.is_empty() {
                continue;
            }
            // Long slides scatter the blocks better than short ones.
            let start = from[from.len() - 1 - rng.below(from.len().div_ceil(2))];
            m[i] = Sector::Free;
            m[start] = Sector::File(f);
            answer.push((start, d));
            last = Some(start);
        }
        // Every file has to need some work.
        if answer.len() == target && (0..files).all(|f| pieces(&m, f) > 1) {
            answer.reverse();
            return Level { map: m, files, target, answer };
        }
    }
}

/// Places a connected file of `size` blocks.
fn grow(m: &mut Map, file: u8, size: usize, rng: &mut Rng) -> bool {
    for _ in 0..60 {
        let mut t = *m;
        let start = rng.below(W * H);
        if t[start] != Sector::Free {
            continue;
        }
        t[start] = Sector::File(file);
        let mut own = vec![start];
        for _ in 0..80 {
            if own.len() == size {
                *m = t;
                return true;
            }
            let from = own[rng.below(own.len())];
            if let Some(n) = next(from, Dir(rng.below(4))).filter(|n| t[*n] == Sector::Free) {
                t[n] = Sector::File(file);
                own.push(n);
            }
        }
    }
    false
}

pub struct Defrag {
    number: usize,
    level: Level,
    map: Map,
    history: Vec<Map>,
    selected: Option<usize>,
    drag: Option<(i32, i32)>,
    done: bool,
    surface: Surface,
}

const KEY: &str = "defrag:level";
/// Cells per sector.
const SW: i32 = 4;
const SH: i32 = 2;
const BOARD: (i32, i32) = (2, 3);

impl Defrag {
    pub fn new(sys: &Sys) -> Defrag {
        Defrag::at(sys.cfg.records.get(KEY).copied().unwrap_or(0) as usize)
    }

    fn at(number: usize) -> Defrag {
        let level = level(number);
        Defrag {
            number,
            map: level.map,
            level,
            history: Vec::new(),
            selected: None,
            drag: None,
            done: false,
            surface: Surface::default(),
        }
    }

    fn load(&mut self, number: usize) {
        let surface = std::mem::take(&mut self.surface);
        *self = Defrag { surface, ..Defrag::at(number) };
    }

    fn push(&mut self, d: Dir, cx: &mut Cx) {
        let Some(i) = self.selected.filter(|_| !self.done) else { return };
        let to = slide(&self.map, i, d);
        if to == i {
            return;
        }
        self.history.push(self.map);
        self.map.swap(i, to);
        self.selected = Some(to);
        if solved(&self.map, self.level.files) {
            self.done = true;
            self.selected = None;
            let reached = cx.sys.cfg.records.entry(KEY.into()).or_insert(0);
            *reached = (*reached).max(self.number as u32 + 1);
            cx.out.push(Action::ConfigChanged);
            let n = self.history.len();
            let note = match n.cmp(&self.level.target) {
                std::cmp::Ordering::Less => "Better than the target. Impressive!",
                std::cmp::Ordering::Equal => "Right on target!",
                std::cmp::Ordering::Greater => "Can you do it in fewer?",
            };
            let text = format!("Disk {} is tidy.\n\nMoves: {n}   Target: {}\n{note}", self.number + 1, self.level.target);
            cx.dialog("won", MessageBox::info("Defrag", &text).with_icon("defrag"));
        }
    }

    fn undo(&mut self) {
        if let Some(m) = self.history.pop() {
            self.map = m;
            self.selected = None;
            self.done = false;
        }
    }

    fn sector_at(x: i32, y: i32) -> Option<usize> {
        let (cx, cy) = ((x - BOARD.0).div_euclid(SW), (y - BOARD.1).div_euclid(SH));
        ((0..W as i32).contains(&cx) && (0..H as i32).contains(&cy)).then(|| cy as usize * W + cx as usize)
    }

    /// How tidy the disk is, in percent.
    fn percent(&self) -> i32 {
        let blocks: usize = self.map.iter().filter(|s| matches!(s, Sector::File(_))).count();
        let loose: usize = (0..self.level.files).map(|f| pieces(&self.map, f) - 1).sum();
        let most = blocks - self.level.files as usize;
        (100 * (most - loose) / most.max(1)) as i32
    }
}

const COLOURS: [Rgb; 5] = [[60, 90, 230], [220, 60, 50], [40, 160, 70], [230, 180, 30], [150, 70, 190]];

fn render(m: &Map, selected: Option<usize>, sw: i32, sh: i32) -> RgbaImage {
    let mut img = RgbaImage::new((W as i32 * sw) as u32, (H as i32 * sh) as u32);
    let t = (sh / 18).max(1);
    for (i, s) in m.iter().enumerate() {
        let (x, y) = ((i % W) as i32 * sw, (i / W) as i32 * sh);
        fill(&mut img, x, y, sw, sh, [208, 212, 220]);
        fill(&mut img, x, y, sw - 1, sh - 1, [250, 250, 250]);
        match *s {
            Sector::Free => {}
            Sector::Bad => {
                fill(&mut img, x, y, sw - 1, sh - 1, [70, 70, 76]);
                for k in 0..(sw + sh) {
                    if (k / (3 * t)) % 3 == 0 {
                        for j in 0..sh - 1 {
                            if (0..sw - 1).contains(&(k - j)) {
                                fill(&mut img, x + k - j, y + j, 1, 1, [110, 110, 118]);
                            }
                        }
                    }
                }
            }
            Sector::File(f) => {
                bevel(&mut img, x + t, y + t, sw - 2 * t - 1, sh - 2 * t - 1, 2 * t, COLOURS[f as usize]);
                // A letter as well as a colour, for people who cannot tell the
                // colours apart.
                let k = (sh / 2 / GLYPH_H).max(1);
                let g = glyph(char::from(b'A' + f));
                bitmap(&mut img, &g, x + (sw - 5 * k) / 2, y + (sh - GLYPH_H * k) / 2, k, [255, 255, 255]);
            }
        }
        if selected == Some(i) {
            for (dx, dy, w, h) in [(0, 0, sw, 2 * t), (0, sh - 2 * t, sw, 2 * t), (0, 0, 2 * t, sh), (sw - 2 * t, 0, 2 * t, sh)] {
                fill(&mut img, x + dx, y + dy, w, h, [0, 0, 0]);
            }
        }
    }
    img
}

impl App for Defrag {
    fn title(&self) -> String {
        format!("Defrag - Disk {}", self.number + 1)
    }
    fn icon(&self) -> &'static str {
        "defrag"
    }
    fn resizable(&self) -> bool {
        false
    }
    fn size(&self, _: &Sys) -> (i32, i32) {
        (W as i32 * SW + 4, H as i32 * SH + BOARD.1 + 1)
    }
    fn menu(&self) -> Vec<Menu> {
        vec![
            menu("&Game", vec![
                item("&Restart Disk", "restart").keys("F2"),
                item("&Undo", "undo").keys("Ctrl+Z").enabled(!self.history.is_empty()),
                Item::Sep,
                item("&Next Disk", "next").enabled(self.done),
                item("&Previous Disk", "previous").enabled(self.number > 0),
                item("&First Disk", "first").enabled(self.number > 0),
                Item::Sep,
                item("E&xit", "exit"),
            ]),
            menu("&Help", vec![item("&How to Play", "help")]),
        ]
    }
    fn status(&self) -> Option<String> {
        Some(format!(" Moves: {}   Target: {}   {}% tidy", self.history.len(), self.level.target, self.percent()))
    }
    fn draw(&mut self, c: &mut Canvas, r: Rect, _: bool) {
        let t = c.theme;
        c.fill(r, t.face());
        let bar = Rect::new(r.x + 2, r.y + 1, r.w - 4, 1);
        ui::well(c, bar);
        c.fill(bar, t.field());
        c.fill(Rect::new(bar.x, bar.y, bar.w * self.percent() / 100, 1), t.selected());
        let area = Rect::new(r.x + BOARD.0, r.y + BOARD.1, W as i32 * SW, H as i32 * SH);
        ui::well(c, area);
        if c.coarse {
            return self.draw_text(c, area);
        }
        let (sw, sh) = (SW * c.cell.0 as i32, SH * c.cell.1 as i32);
        let (map, sel) = (&self.map, self.selected);
        self.surface.show(c, area.x, area.y, surface::hash(&(map, sel, sw, sh)), || render(map, sel, sw, sh));
    }
    fn event(&mut self, ev: &Event, cx: &mut Cx) {
        match ev {
            Event::Mouse(m) => match m.kind {
                MouseKind::Down(Button::Left) if !self.done => {
                    let Some(i) = Self::sector_at(m.x, m.y) else { return };
                    if matches!(self.map[i], Sector::File(_)) {
                        self.selected = Some(i);
                        self.drag = Some((m.x, m.y));
                    } else if let Some(s) = self.selected {
                        // A click in line with the block pushes it that way.
                        let (sx, sy, x, y) = (s % W, s / W, i % W, i / W);
                        let d = match (x.cmp(&sx), y.cmp(&sy)) {
                            (std::cmp::Ordering::Greater, std::cmp::Ordering::Equal) => Dir(0),
                            (std::cmp::Ordering::Less, std::cmp::Ordering::Equal) => Dir(2),
                            (std::cmp::Ordering::Equal, std::cmp::Ordering::Greater) => Dir(1),
                            (std::cmp::Ordering::Equal, std::cmp::Ordering::Less) => Dir(3),
                            _ => return,
                        };
                        self.push(d, cx);
                    }
                }
                MouseKind::Drag(Button::Left) => {
                    if let Some((x, y)) = self.drag {
                        let (dx, dy) = (m.x - x, (m.y - y) * 2);
                        if dx.abs().max(dy.abs()) >= 3 {
                            self.drag = None;
                            let d = if dx.abs() > dy.abs() { if dx > 0 { 0 } else { 2 } } else if dy > 0 { 1 } else { 3 };
                            self.push(Dir(d), cx);
                        }
                    }
                }
                MouseKind::Up(_) => self.drag = None,
                _ => {}
            },
            Event::Key(k) => match k.code {
                KeyCode::Right => self.push(Dir(0), cx),
                KeyCode::Down => self.push(Dir(1), cx),
                KeyCode::Left => self.push(Dir(2), cx),
                KeyCode::Up => self.push(Dir(3), cx),
                KeyCode::Tab => {
                    let blocks: Vec<usize> = (0..W * H).filter(|i| matches!(self.map[*i], Sector::File(_))).collect();
                    let at = self.selected.and_then(|s| blocks.iter().position(|b| *b == s));
                    let n = blocks.len();
                    let to = match (at, k.mods.shift) {
                        (None, _) => 0,
                        (Some(i), false) => (i + 1) % n,
                        (Some(i), true) => (i + n - 1) % n,
                    };
                    self.selected = Some(blocks[to]);
                }
                KeyCode::F(2) => self.load(self.number),
                _ if k.is_ctrl('z') => self.undo(),
                _ => {}
            },
            Event::Paste(_) => {}
        }
    }
    fn command(&mut self, cmd: &Cmd, cx: &mut Cx) {
        match cmd.0 {
            "restart" => self.load(self.number),
            "undo" => self.undo(),
            "next" => self.load(self.number + 1),
            "previous" => self.load(self.number.saturating_sub(1)),
            "first" => self.load(0),
            "exit" => cx.close(),
            "help" => cx.dialog(
                "",
                MessageBox::info(
                    "How to Play",
                    "The files on this disk are in pieces. Slide the blocks so that all blocks with the same letter touch.\n\n\
                     A block slides until it hits another block, a dark bad sector or the edge.\n\n\
                     Mouse: drag a block, or click it and then click where to push it.\n\
                     Keyboard: Tab picks a block, arrows push it, Ctrl+Z takes a move back.",
                )
                .with_icon("defrag"),
            ),
            _ => {}
        }
    }
    fn answer(&mut self, tag: &'static str, a: crate::app::Answer, _: &mut Cx) {
        if tag == "won" && a == crate::app::Answer::Ok {
            self.load(self.number + 1);
        }
    }
}

impl Defrag {
    /// Text version for terminals without images.
    fn draw_text(&self, c: &mut Canvas, area: Rect) {
        for (i, s) in self.map.iter().enumerate() {
            let r = Rect::new(area.x + (i % W) as i32 * SW, area.y + (i / W) as i32 * SH, SW, SH);
            let (bg, ch) = match s {
                Sector::Free => (if (i % W + i / W).is_multiple_of(2) { [250; 3] } else { [232; 3] }, ' '),
                Sector::Bad => ([70, 70, 76], '╳'),
                Sector::File(f) => (COLOURS[*f as usize], char::from(b'A' + f)),
            };
            let st = Style::new().fg(crate::theme::WHITE).bg(Color::Rgb(bg[0], bg[1], bg[2])).add_modifier(Modifier::BOLD);
            c.fill(r, st);
            let on = self.selected == Some(i);
            c.text(r.x, r.y, &if on { format!("[{ch}{ch}]") } else { format!(" {ch}{ch} ") }, st);
            if on {
                c.text(r.x, r.y + 1, "[  ]", st);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_level_is_scrambled_and_its_answer_works() {
        for n in 0..120 {
            let l = level(n);
            assert!(!solved(&l.map, l.files), "level {n} starts solved");
            assert_eq!(l.answer.len(), l.target);
            let mut m = l.map;
            for (i, d) in &l.answer {
                let to = slide(&m, *i, *d);
                assert_ne!(to, *i, "level {n} has a move that does nothing");
                m.swap(*i, to);
            }
            assert!(solved(&m, l.files), "level {n} cannot be solved by its answer");
        }
    }

    #[test]
    fn levels_do_not_change_between_runs() {
        assert_eq!(level(4).map, level(4).map);
        assert_ne!(level(4).map, level(5).map);
        // A number from an edited settings file must not take for ever.
        assert_eq!(level(1_000_000).files, 5);
    }

    #[test]
    fn blocks_stop_at_obstacles() {
        let mut m: Map = [Sector::Free; W * H];
        m[0] = Sector::File(0);
        m[5] = Sector::Bad;
        assert_eq!(slide(&m, 0, Dir(0)), 4);
        assert_eq!(slide(&m, 0, Dir(1)), W * (H - 1));
        assert_eq!(slide(&m, 0, Dir(2)), 0);
        m[2] = Sector::File(1);
        assert_eq!(slide(&m, 0, Dir(0)), 1);
        m[1] = Sector::File(0);
        assert_eq!((pieces(&m, 0), pieces(&m, 1)), (1, 1));
        assert!(solved(&m, 2));
    }
}
