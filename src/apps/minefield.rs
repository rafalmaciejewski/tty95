//! Minefield: find every mine without stepping on one.

use crate::app::{Action, App, Cx, Event};
use crate::canvas::Canvas;
use crate::dialogs::MessageBox;
use crate::geom::Rect;
use crate::menu::{Cmd, Item, Menu, item, menu};
use crate::rng::Rng;
use crate::surface::{self, GLYPH_H, Rgb, Surface, bevel, bitmap, disc, fill, glyph};
use crate::sys::Sys;
use crate::term::input::{Button, KeyCode, MouseKind};
use crate::ui::{self, Look};
use image::RgbaImage;
use ratatui::style::{Color, Modifier, Style};
use std::time::{Duration, Instant};

struct Level {
    label: &'static str,
    key: &'static str,
    w: i32,
    h: i32,
    mines: usize,
}

const LEVELS: [Level; 3] = [
    Level { label: "&Beginner", key: "minefield:beginner", w: 9, h: 9, mines: 10 },
    Level { label: "&Intermediate", key: "minefield:intermediate", w: 16, h: 16, mines: 40 },
    Level { label: "&Expert", key: "minefield:expert", w: 30, h: 16, mines: 99 },
];

#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, Debug)]
pub struct Cell {
    mine: bool,
    open: bool,
    flag: bool,
    near: u8,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum State {
    Ready,
    Playing,
    Won,
    /// Index of the mine that went off.
    Lost(usize),
}

/// The rules, without any drawing.
pub struct Board {
    pub w: i32,
    pub h: i32,
    pub mines: usize,
    pub cells: Vec<Cell>,
    pub state: State,
}

impl Board {
    pub fn new(w: i32, h: i32, mines: usize) -> Board {
        Board { w, h, mines, cells: vec![Cell::default(); (w * h) as usize], state: State::Ready }
    }

    fn around(&self, i: usize) -> impl Iterator<Item = usize> + use<> {
        let (w, h) = (self.w, self.h);
        let (x, y) = (i as i32 % w, i as i32 / w);
        (-1..=1)
            .flat_map(move |dy| (-1..=1).map(move |dx| (dx, dy)))
            .filter(|d| *d != (0, 0))
            .map(move |(dx, dy)| (x + dx, y + dy))
            .filter(move |(x, y)| (0..w).contains(x) && (0..h).contains(y))
            .map(move |(x, y)| (y * w + x) as usize)
    }

    /// Lays the mines after the first step, so it is never on or next to one.
    fn lay(&mut self, first: usize, rng: &mut Rng) {
        let safe: Vec<usize> = self.around(first).chain([first]).collect();
        let mut free: Vec<usize> = (0..self.cells.len()).filter(|i| !safe.contains(i)).collect();
        rng.shuffle(&mut free);
        for i in free.into_iter().take(self.mines) {
            self.cells[i].mine = true;
        }
        for i in 0..self.cells.len() {
            self.cells[i].near = self.around(i).filter(|j| self.cells[*j].mine).count() as u8;
        }
        self.state = State::Playing;
    }

    pub fn over(&self) -> bool {
        matches!(self.state, State::Won | State::Lost(_))
    }

    pub fn step(&mut self, i: usize, rng: &mut Rng) {
        if self.over() || self.cells[i].flag || self.cells[i].open {
            return;
        }
        if self.state == State::Ready {
            self.lay(i, rng);
        }
        if self.cells[i].mine {
            self.state = State::Lost(i);
            return;
        }
        let mut todo = vec![i];
        while let Some(i) = todo.pop() {
            let c = &mut self.cells[i];
            if c.open || c.flag {
                continue;
            }
            c.open = true;
            if c.near == 0 {
                todo.extend(self.around(i));
            }
        }
        if self.cells.iter().all(|c| c.open || c.mine) {
            self.state = State::Won;
            self.cells.iter_mut().filter(|c| c.mine).for_each(|c| c.flag = true);
        }
    }

    pub fn toggle_flag(&mut self, i: usize) {
        if !self.over() && !self.cells[i].open {
            self.cells[i].flag = !self.cells[i].flag;
        }
    }

    /// On a number with enough flags around it, opens the other neighbours.
    pub fn chord(&mut self, i: usize, rng: &mut Rng) {
        let c = self.cells[i];
        if c.open && c.near > 0 && self.around(i).filter(|j| self.cells[*j].flag).count() == c.near as usize {
            for j in self.around(i) {
                self.step(j, rng);
            }
        }
    }

    pub fn left(&self) -> i32 {
        self.mines as i32 - self.cells.iter().filter(|c| c.flag).count() as i32
    }
}

pub struct Minefield {
    level: usize,
    board: Board,
    rng: Rng,
    started: Option<Instant>,
    seconds: u32,
    /// Cell under a held button.
    held: Option<usize>,
    face_held: bool,
    /// Keyboard position, once arrow keys are used.
    cursor: Option<usize>,
    surface: Surface,
}

/// Cells per square, and where the board starts.
const SQ_W: i32 = 2;
const BOARD: (i32, i32) = (2, 4);

impl Minefield {
    pub fn new() -> Minefield {
        let l = &LEVELS[0];
        Minefield {
            level: 0,
            board: Board::new(l.w, l.h, l.mines),
            rng: Rng::from_time(),
            started: None,
            seconds: 0,
            held: None,
            face_held: false,
            cursor: None,
            surface: Surface::default(),
        }
    }

    fn restart(&mut self) {
        let l = &LEVELS[self.level];
        self.board = Board::new(l.w, l.h, l.mines);
        self.started = None;
        self.seconds = 0;
        self.held = None;
        self.cursor = None;
    }

    fn content_size(&self) -> (i32, i32) {
        (self.board.w * SQ_W + 4, self.board.h + BOARD.1 + 1)
    }

    fn at(&self, x: i32, y: i32) -> Option<usize> {
        let (cx, cy) = ((x - BOARD.0).div_euclid(SQ_W), y - BOARD.1);
        ((0..self.board.w).contains(&cx) && (0..self.board.h).contains(&cy)).then(|| (cy * self.board.w + cx) as usize)
    }

    fn act(&mut self, cx: &mut Cx, f: impl FnOnce(&mut Board, &mut Rng)) {
        let before = self.board.state;
        f(&mut self.board, &mut self.rng);
        if self.started.is_none() && self.board.state != State::Ready {
            self.started = Some(Instant::now());
        }
        if before != self.board.state && self.board.state == State::Won {
            self.update_clock();
            let l = &LEVELS[self.level];
            let best = cx.sys.cfg.record(l.key, self.seconds.max(1));
            let text = format!(
                "You cleared the field in {} seconds.{}",
                self.seconds.max(1),
                if best { "\nThat is your best time!" } else { "" }
            );
            if best {
                cx.out.push(Action::ConfigChanged);
            }
            cx.dialog("", MessageBox::info("Minefield", &text).with_icon("mine"));
        }
    }

    fn update_clock(&mut self) {
        if let Some(t) = self.started {
            self.seconds = (t.elapsed().as_secs() as u32).min(999);
        }
    }

    fn face(&self) -> &'static str {
        match self.board.state {
            State::Won => "B)",
            State::Lost(_) => "X(",
            _ if self.held.is_some() => ":O",
            _ => ":)",
        }
    }

    fn face_rect(w: i32) -> Rect {
        Rect::new(w / 2 - 3, 1, 6, 1)
    }
}

const FACE: Rgb = [192, 192, 192];
const NUMBERS: [Rgb; 8] = [
    [0, 0, 255], [0, 128, 0], [255, 0, 0], [0, 0, 128], [128, 0, 0], [0, 128, 128], [0, 0, 0], [128, 128, 128],
];

fn draw_mine(img: &mut RgbaImage, cx: i32, cy: i32, r: i32) {
    let ink = [0, 0, 0];
    disc(img, cx, cy, r * 2 / 3, ink);
    fill(img, cx - r, cy - r / 10, 2 * r + 1, r / 5 + 1, ink);
    fill(img, cx - r / 10, cy - r, r / 5 + 1, 2 * r + 1, ink);
    for (dx, dy) in [(1, 1), (-1, 1), (1, -1), (-1, -1)] {
        disc(img, cx + dx * r * 5 / 8, cy + dy * r * 5 / 8, (r / 8).max(1), ink);
    }
    fill(img, cx - r / 3, cy - r / 3, (r / 4).max(1), (r / 4).max(1), [255, 255, 255]);
}

fn draw_flag(img: &mut RgbaImage, cx: i32, cy: i32, r: i32) {
    let pole = (r / 5).max(1);
    fill(img, cx, cy - r, pole, 2 * r - r / 3, [0, 0, 0]);
    fill(img, cx - r * 2 / 3, cy + r * 2 / 3, r * 4 / 3 + pole, r / 3, [0, 0, 0]);
    for i in 0..r {
        // A triangle pointing left, half as wide in the middle rows.
        let half = i.min(r - 1 - i) * 2 * 9 / 10;
        fill(img, cx - half, cy - r + i, half, 1, [255, 0, 0]);
    }
}

/// Draws the whole board; one square is `sw` x `sh` pixels.
fn render(b: &Board, held: Option<usize>, cursor: Option<usize>, sw: i32, sh: i32) -> RgbaImage {
    let mut img = RgbaImage::new((b.w * sw) as u32, (b.h * sh) as u32);
    let lost = matches!(b.state, State::Lost(_));
    for (i, c) in b.cells.iter().enumerate() {
        let (x, y) = (i as i32 % b.w * sw, i as i32 / b.w * sh);
        let (cx, cy, r) = (x + sw / 2, y + sh / 2, sw.min(sh) * 3 / 8);
        let covered = !c.open && !(lost && c.mine && !c.flag);
        if covered && held != Some(i) {
            bevel(&mut img, x, y, sw, sh, (sw.min(sh) / 11).max(1), FACE);
        } else {
            let hit = b.state == State::Lost(i);
            fill(&mut img, x, y, sw, sh, if hit { [255, 0, 0] } else { FACE });
            fill(&mut img, x, y, sw, 1, [128; 3]);
            fill(&mut img, x, y, 1, sh, [128; 3]);
        }
        if c.flag {
            draw_flag(&mut img, cx, cy, r);
            if lost && !c.mine {
                for d in -r..=r {
                    fill(&mut img, cx + d, cy + d, 2, 2, [0, 0, 0]);
                    fill(&mut img, cx + d, cy - d, 2, 2, [0, 0, 0]);
                }
            }
        } else if c.mine && lost {
            draw_mine(&mut img, cx, cy, r);
        } else if c.open && c.near > 0 {
            let s = ((sh.min(sw) - 4) / GLYPH_H).max(1);
            let g = glyph(char::from(b'0' + c.near));
            bitmap(&mut img, &g, x + (sw - 5 * s) / 2 + 1, y + (sh - GLYPH_H * s) / 2, s, NUMBERS[c.near as usize - 1]);
        }
        if cursor == Some(i) {
            for (dx, dy, w, h) in [(1, 1, sw - 2, 2), (1, sh - 3, sw - 2, 2), (1, 1, 2, sh - 2), (sw - 3, 1, 2, sh - 2)] {
                fill(&mut img, x + dx, y + dy, w, h, [0, 0, 128]);
            }
        }
    }
    img
}

impl App for Minefield {
    fn title(&self) -> String {
        "Minefield".into()
    }
    fn icon(&self) -> &'static str {
        "mine"
    }
    fn resizable(&self) -> bool {
        false
    }
    fn size(&self, _: &Sys) -> (i32, i32) {
        self.content_size()
    }
    fn menu(&self) -> Vec<Menu> {
        let mut items = vec![item("&New", "new").keys("F2"), Item::Sep];
        items.extend(LEVELS.iter().enumerate().map(|(i, l)| item(l.label, "level").arg(i).radio(i == self.level)));
        items.extend([Item::Sep, item("Best &Times...", "best"), Item::Sep, item("E&xit", "exit")]);
        vec![menu("&Game", items), menu("&Help", vec![item("&How to Play", "help")])]
    }
    fn draw(&mut self, c: &mut Canvas, r: Rect, _: bool) {
        let t = c.theme;
        c.fill(r, t.face());
        let led = Style::new().fg(Color::Rgb(255, 40, 40)).bg(crate::theme::BLACK).add_modifier(Modifier::BOLD);
        for (x, v) in [(r.x + 2, self.board.left()), (r.right() - 7, self.seconds as i32)] {
            let box_ = Rect::new(x, r.y + 1, 5, 1);
            ui::well(c, box_);
            c.fill(box_, led);
            c.text(x + 1, box_.y, &format!("{v:03}"), led);
        }
        let f = Self::face_rect(r.w);
        ui::button(c, Rect::new(r.x + f.x, r.y + f.y, f.w, 1), self.face(), Look { pressed: self.face_held, ..Look::default() });

        let area = Rect::new(r.x + BOARD.0, r.y + BOARD.1, self.board.w * SQ_W, self.board.h);
        ui::well(c, area);
        if c.coarse {
            return self.draw_text(c, area);
        }
        let (sw, sh) = (SQ_W * c.cell.0 as i32, c.cell.1 as i32);
        let b = &self.board;
        let key = surface::hash(&(&b.cells, b.state, self.held, self.cursor, sw, sh));
        let (held, cursor) = (self.held, self.cursor);
        self.surface.show(c, area.x, area.y, key, || render(b, held, cursor, sw, sh));
    }
    fn event(&mut self, ev: &Event, cx: &mut Cx) {
        match ev {
            Event::Mouse(m) => {
                let at = self.at(m.x, m.y);
                let on_face = Self::face_rect(cx.area.w).contains(m.x, m.y);
                match m.kind {
                    MouseKind::Down(Button::Left) if on_face => self.face_held = true,
                    MouseKind::Up(Button::Left) if self.face_held => {
                        self.face_held = false;
                        if on_face {
                            self.restart();
                        }
                    }
                    MouseKind::Down(Button::Left) | MouseKind::Drag(Button::Left) if !self.board.over() => {
                        self.cursor = None;
                        self.held = at.filter(|i| !self.board.cells[*i].flag);
                        if let (Some(i), 2) = (at, m.clicks) {
                            self.act(cx, |b, r| b.chord(i, r));
                        }
                    }
                    MouseKind::Up(Button::Left) => {
                        if self.held.take().is_some()
                            && let Some(i) = at
                        {
                            self.act(cx, |b, r| b.step(i, r));
                        }
                    }
                    MouseKind::Down(Button::Right) => {
                        if let Some(i) = at {
                            self.act(cx, |b, _| b.toggle_flag(i));
                        }
                    }
                    MouseKind::Down(Button::Middle) => {
                        if let Some(i) = at {
                            self.act(cx, |b, r| b.chord(i, r));
                        }
                    }
                    _ => {}
                }
            }
            Event::Key(k) => {
                let i = self.cursor.unwrap_or(0) as i32;
                let (w, h) = (self.board.w, self.board.h);
                let (x, y) = (i % w, i / w);
                let to = match k.code {
                    KeyCode::F(2) => return self.restart(),
                    KeyCode::Left => (x - 1, y),
                    KeyCode::Right => (x + 1, y),
                    KeyCode::Up => (x, y - 1),
                    KeyCode::Down => (x, y + 1),
                    KeyCode::Enter | KeyCode::Char(' ') if self.cursor.is_some() => {
                        let i = i as usize;
                        return if self.board.cells[i].open {
                            self.act(cx, |b, r| b.chord(i, r))
                        } else {
                            self.act(cx, |b, r| b.step(i, r))
                        };
                    }
                    KeyCode::Char('f' | 'F') if self.cursor.is_some() => {
                        return self.act(cx, |b, _| b.toggle_flag(i as usize));
                    }
                    _ => return,
                };
                let to = if self.cursor.is_none() { (0, 0) } else { to };
                self.cursor = Some((to.1.clamp(0, h - 1) * w + to.0.clamp(0, w - 1)) as usize);
            }
            Event::Paste(_) => {}
        }
    }
    fn command(&mut self, cmd: &Cmd, cx: &mut Cx) {
        match cmd.0 {
            "new" => self.restart(),
            "level" => {
                self.level = cmd.1.min(LEVELS.len() - 1);
                self.restart();
                let (w, h) = self.content_size();
                cx.out.push(Action::Resize(cx.win, w, h));
            }
            "best" => {
                let lines: Vec<String> = LEVELS
                    .iter()
                    .map(|l| {
                        let best = cx.sys.cfg.records.get(l.key).map_or("-".into(), |s| format!("{s} seconds"));
                        format!("{:14}{best}", ui::plain(l.label))
                    })
                    .collect();
                cx.dialog("", MessageBox::info("Best Times", &lines.join("\n")).with_icon("mine"));
            }
            "exit" => cx.close(),
            "help" => cx.dialog(
                "",
                MessageBox::info(
                    "How to Play",
                    "Open every square that has no mine under it. A number says how many of the eight squares around it hold a mine.\n\n\
                     Left click  open\nRight click  flag a mine\nDouble click a number  open its other neighbours\n\n\
                     Keyboard: arrows, Space to open, F to flag.",
                )
                .with_icon("mine"),
            ),
            _ => {}
        }
    }
    fn tick_every(&self) -> Option<Duration> {
        (self.started.is_some() && !self.board.over()).then_some(Duration::from_millis(250))
    }
    fn tick(&mut self, _: &mut Cx) {
        self.update_clock();
    }
}

impl Minefield {
    /// Text version for terminals without images.
    fn draw_text(&self, c: &mut Canvas, area: Rect) {
        let t = c.theme;
        let lost = matches!(self.board.state, State::Lost(_));
        for (i, q) in self.board.cells.iter().enumerate() {
            let (x, y) = (area.x + i as i32 % self.board.w * SQ_W, area.y + i as i32 / self.board.w);
            let shade = if (i as i32 % self.board.w + i as i32 / self.board.w) % 2 == 0 { t.face } else { t.light };
            let (ch, fg, bg) = if q.flag {
                ('⚑', Color::Rgb(200, 0, 0), shade)
            } else if q.mine && lost {
                ('✹', crate::theme::BLACK, if self.board.state == State::Lost(i) { Color::Rgb(255, 80, 80) } else { t.shadow })
            } else if !q.open {
                (' ', t.text, shade)
            } else if q.near == 0 {
                (' ', t.text, t.shadow)
            } else {
                let n = NUMBERS[q.near as usize - 1];
                (char::from(b'0' + q.near), Color::Rgb(n[0], n[1], n[2]), Color::Rgb(225, 225, 225))
            };
            let st = Style::new().fg(fg).bg(if self.cursor == Some(i) { t.select } else { bg }).add_modifier(Modifier::BOLD);
            c.put(x, y, ch, st);
            c.put(x + 1, y, ' ', st);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_step_is_always_safe_and_opens_an_area() {
        for seed in 0..200 {
            for l in &LEVELS {
                let mut b = Board::new(l.w, l.h, l.mines);
                let mut rng = Rng::new(seed);
                let first = rng.below(b.cells.len());
                b.step(first, &mut rng);
                assert_eq!(b.cells.iter().filter(|c| c.mine).count(), l.mines);
                assert!(!matches!(b.state, State::Lost(_)));
                assert!(b.cells.iter().filter(|c| c.open).count() >= 4);
            }
        }
    }

    #[test]
    fn opening_everything_safe_wins() {
        let mut b = Board::new(9, 9, 10);
        let mut rng = Rng::new(3);
        b.step(40, &mut rng);
        for i in 0..81 {
            if !b.cells[i].mine {
                b.step(i, &mut rng);
            }
        }
        assert_eq!((b.state, b.left()), (State::Won, 0));
    }

    #[test]
    fn flags_protect_and_chords_open() {
        let mut b = Board::new(9, 9, 10);
        let mut rng = Rng::new(5);
        b.step(0, &mut rng);
        let mine = b.cells.iter().position(|c| c.mine).unwrap();
        b.toggle_flag(mine);
        b.step(mine, &mut rng);
        assert_eq!(b.state, State::Playing);
        for i in 0..81 {
            if b.cells[i].mine && !b.cells[i].flag {
                b.toggle_flag(i);
            }
        }
        for _ in 0..81 {
            for i in 0..81 {
                b.chord(i, &mut rng);
            }
        }
        assert!(!matches!(b.state, State::Lost(_)));
        b.toggle_flag(mine);
        b.step(mine, &mut rng);
        assert!(b.over());
    }
}
