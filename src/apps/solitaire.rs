//! Solitaire (Klondike), with drag and drop.

use crate::app::{Action, App, Cx, Event, Mouse};
use crate::assets;
use crate::canvas::Canvas;
use crate::dialogs::MessageBox;
use crate::geom::{Rect, div_up};
use crate::menu::{Cmd, Item, Menu, item, menu};
use crate::rng::Rng;
use crate::surface::{self, GLYPH_H, Rgb, Surface, bitmap, fill, flipped, glyph};
use crate::sys::Sys;
use crate::term::input::{Button, KeyCode, MouseKind};
use image::{Rgba, RgbaImage, imageops, imageops::FilterType};
use ratatui::style::{Color, Modifier, Style};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Card {
    /// Spades, hearts, clubs, diamonds: odd suits are red.
    suit: u8,
    /// 1 (ace) to 13 (king).
    rank: u8,
    up: bool,
}

impl Card {
    fn red(self) -> bool {
        self.suit % 2 == 1
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Pile {
    Stock,
    Waste,
    Home(usize),
    Column(usize),
}

const PILES: [Pile; 13] = [
    Pile::Stock,
    Pile::Waste,
    Pile::Home(0),
    Pile::Home(1),
    Pile::Home(2),
    Pile::Home(3),
    Pile::Column(0),
    Pile::Column(1),
    Pile::Column(2),
    Pile::Column(3),
    Pile::Column(4),
    Pile::Column(5),
    Pile::Column(6),
];

/// The rules, without any drawing.
#[derive(Clone, PartialEq, Debug)]
pub struct Game {
    stock: Vec<Card>,
    waste: Vec<Card>,
    home: [Vec<Card>; 4],
    columns: [Vec<Card>; 7],
    /// Cards turned at once.
    draw: usize,
}

impl Game {
    pub fn deal(draw: usize, rng: &mut Rng) -> Game {
        let mut deck: Vec<Card> = (0..52).map(|i| Card { suit: i / 13, rank: i % 13 + 1, up: false }).collect();
        rng.shuffle(&mut deck);
        let mut g = Game { stock: Vec::new(), waste: Vec::new(), home: Default::default(), columns: Default::default(), draw };
        for (i, col) in g.columns.iter_mut().enumerate() {
            *col = deck.split_off(deck.len() - i - 1);
            if let Some(c) = col.last_mut() {
                c.up = true;
            }
        }
        g.stock = deck;
        g
    }

    fn pile(&self, p: Pile) -> &Vec<Card> {
        match p {
            Pile::Stock => &self.stock,
            Pile::Waste => &self.waste,
            Pile::Home(i) => &self.home[i],
            Pile::Column(i) => &self.columns[i],
        }
    }

    fn pile_mut(&mut self, p: Pile) -> &mut Vec<Card> {
        match p {
            Pile::Stock => &mut self.stock,
            Pile::Waste => &mut self.waste,
            Pile::Home(i) => &mut self.home[i],
            Pile::Column(i) => &mut self.columns[i],
        }
    }

    /// Turns cards from the stock, or turns the waste back over.
    pub fn turn(&mut self) -> bool {
        if self.stock.is_empty() {
            self.stock = self.waste.drain(..).rev().map(|c| Card { up: false, ..c }).collect();
            return !self.stock.is_empty();
        }
        for _ in 0..self.draw {
            if let Some(c) = self.stock.pop() {
                self.waste.push(Card { up: true, ..c });
            }
        }
        true
    }

    /// Whether card `i` of a pile can be picked up, with those on top of it.
    pub fn can_take(&self, p: Pile, i: usize) -> bool {
        let v = self.pile(p);
        match p {
            Pile::Stock => false,
            Pile::Waste | Pile::Home(_) => i + 1 == v.len(),
            Pile::Column(_) => i < v.len() && v[i].up,
        }
    }

    pub fn can_put(&self, cards: &[Card], to: Pile) -> bool {
        let Some(first) = cards.first() else { return false };
        let top = self.pile(to).last();
        match to {
            Pile::Home(_) => cards.len() == 1 && top.map_or(first.rank == 1, |t| t.suit == first.suit && t.rank + 1 == first.rank),
            Pile::Column(_) => top.map_or(first.rank == 13, |t| t.up && t.red() != first.red() && t.rank == first.rank + 1),
            _ => false,
        }
    }

    pub fn carry(&mut self, from: Pile, i: usize, to: Pile) -> bool {
        if from == to || !self.can_take(from, i) || !self.can_put(&self.pile(from)[i..], to) {
            return false;
        }
        let cards = self.pile_mut(from).split_off(i);
        self.pile_mut(to).extend(cards);
        if let (Pile::Column(_), Some(c)) = (from, self.pile_mut(from).last_mut()) {
            c.up = true;
        }
        true
    }

    /// Home pile that would take the top card of `p`.
    fn way_home(&self, p: Pile) -> Option<Pile> {
        let top = self.pile(p).last().filter(|c| c.up)?;
        (0..4).map(Pile::Home).find(|h| *h != p && self.can_put(std::slice::from_ref(top), *h))
    }

    pub fn won(&self) -> bool {
        self.home.iter().all(|h| h.len() == 13)
    }

    /// Nothing is hidden any more, so the rest plays itself.
    fn decided(&self) -> bool {
        !self.won() && self.stock.is_empty() && self.waste.len() <= 1 && self.columns.iter().flatten().all(|c| c.up)
    }
}

/// Cards being dragged.
struct Held {
    from: Pile,
    index: usize,
    /// Pointer inside the first card, in pixels.
    grip: (i32, i32),
    at: (i32, i32),
    moved: bool,
}

/// Sizes in pixels and cells, worked out from the window.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct Layout {
    cell: (i32, i32),
    /// Card size in cells.
    card: (i32, i32),
    /// Distance between cards in a column, face down and face up, in pixels.
    down: i32,
    up: i32,
    height: i32,
}

const CARD_W: i32 = 7;
const GAP: i32 = 2;

fn card_rows((cw, ch): (u32, u32)) -> i32 {
    ((CARD_W as f32 * cw as f32 * 1.5 / ch as f32).round() as i32).clamp(4, 7)
}

/// Dot size of the rank in a card's corner, and its distance from the edge.
fn index_size(card_w: i32) -> (i32, i32) {
    ((card_w / 28).max(1), 3 * (card_w / 60).max(1) + 1)
}

impl Layout {
    fn new(cell: (u32, u32), h: i32, coarse: bool) -> Layout {
        let (cw, ch) = (cell.0 as i32, cell.1 as i32);
        let rows = if coarse { 4 } else { card_rows(cell) };
        // The corner of a card has to stay visible under the next one.
        let (scale, margin) = index_size(CARD_W * cw);
        let up = if coarse { ch } else { (rows * ch / 5).max(margin + GLYPH_H * scale + 3) };
        let down = if coarse { ch } else { (rows * ch / 12).max(5) };
        Layout { cell: (cw, ch), card: (CARD_W, rows), down, up, height: h }
    }

    /// Top left cell of a pile.
    fn origin(&self, p: Pile) -> (i32, i32) {
        let col = |i: usize| 1 + i as i32 * (CARD_W + GAP);
        match p {
            Pile::Stock => (col(0), 1),
            Pile::Waste => (col(1), 1),
            Pile::Home(i) => (col(3 + i), 1),
            Pile::Column(i) => (col(i), self.card.1 + 2),
        }
    }

    /// Pixel offset of each card in a pile. Long columns are squeezed to fit.
    fn offsets(&self, g: &Game, p: Pile) -> Vec<(i32, i32)> {
        let v = g.pile(p);
        match p {
            Pile::Column(_) => {
                let room = (self.height - self.origin(p).1 - self.card.1) * self.cell.1;
                let want: i32 = v.iter().take(v.len().saturating_sub(1)).map(|c| if c.up { self.up } else { self.down }).sum();
                let squeeze = |d: i32| if want > room && want > 0 { d * room.max(0) / want } else { d };
                let mut y = 0;
                v.iter()
                    .map(|c| {
                        let at = y;
                        y += squeeze(if c.up { self.up } else { self.down });
                        (0, at)
                    })
                    .collect()
            }
            Pile::Waste => {
                // The last few turned cards are fanned out.
                let shown = g.draw.min(3).min(v.len());
                let first = v.len() - shown;
                let step = self.cell.0 * 3 / 2;
                (0..v.len()).map(|i| (i.saturating_sub(first) as i32 * step, 0)).collect()
            }
            _ => vec![(0, 0); v.len()],
        }
    }

    fn card_px(&self) -> (i32, i32) {
        (self.card.0 * self.cell.0, self.card.1 * self.cell.1)
    }
}

pub struct Solitaire {
    game: Game,
    rng: Rng,
    history: Vec<Game>,
    held: Option<Held>,
    /// Keyboard: pile under the cursor, and how many cards deep.
    cursor: Option<(usize, usize)>,
    /// Keyboard: cards picked up.
    lifted: Option<(Pile, usize)>,
    started: Option<Instant>,
    seconds: u32,
    moves: u32,
    finishing: bool,
    layout: Layout,
    surfaces: Vec<Surface>,
    drag_surface: Surface,
}

const RECORD: &str = "solitaire";

impl Solitaire {
    pub fn new(sys: &Sys) -> Solitaire {
        let mut rng = Rng::from_time();
        let draw = if sys.cfg.solitaire_draw_three { 3 } else { 1 };
        Solitaire {
            game: Game::deal(draw, &mut rng),
            rng,
            history: Vec::new(),
            held: None,
            cursor: None,
            lifted: None,
            started: None,
            seconds: 0,
            moves: 0,
            finishing: false,
            layout: Layout::new(sys.cell, 24, sys.coarse),
            surfaces: PILES.iter().map(|_| Surface::default()).collect(),
            drag_surface: Surface::default(),
        }
    }

    fn restart(&mut self, sys: &Sys) {
        let surfaces = std::mem::take(&mut self.surfaces);
        *self = Solitaire { surfaces, layout: self.layout, ..Solitaire::new(sys) };
        // Seeded from the clock again; mix in the old state so that two quick
        // restarts differ.
        self.rng.next();
    }

    /// Runs a change to the game, and keeps the old state if it did something.
    fn act(&mut self, cx: &mut Cx, f: impl FnOnce(&mut Game) -> bool) -> bool {
        let before = self.game.clone();
        if !f(&mut self.game) {
            return false;
        }
        self.let_go();
        self.history.push(before);
        self.moves += 1;
        self.started.get_or_insert_with(Instant::now);
        if self.game.won() {
            self.finishing = false;
            self.update_clock();
            let seconds = self.seconds.max(1);
            self.started = None;
            let best = cx.sys.cfg.record(RECORD, seconds);
            if best {
                cx.out.push(Action::ConfigChanged);
            }
            let text = format!(
                "You won!\n\nTime: {}:{:02}   Moves: {}{}",
                seconds / 60,
                seconds % 60,
                self.moves,
                if best { "\nThat is your best time!" } else { "" }
            );
            cx.dialog("won", MessageBox::info("Solitaire", &text).with_icon("cards"));
        }
        true
    }

    fn undo(&mut self) {
        if let Some(g) = self.history.pop() {
            self.game = g;
            self.let_go();
            self.finishing = false;
            self.moves += 1;
        }
    }

    /// The piles changed, so places in them mean nothing any more.
    fn let_go(&mut self) {
        self.held = None;
        self.lifted = None;
        if let Some((_, depth)) = &mut self.cursor {
            *depth = 0;
        }
    }

    fn update_clock(&mut self) {
        if let Some(t) = self.started {
            self.seconds = t.elapsed().as_secs() as u32;
        }
    }

    /// Pile and card at a pixel. An empty pile has no card.
    fn hit(&self, x: i32, y: i32) -> Option<(Pile, Option<usize>)> {
        let l = self.layout;
        let (w, h) = l.card_px();
        PILES.iter().find_map(|p| {
            let (cx, cy) = l.origin(*p);
            let (ox, oy) = (cx * l.cell.0, cy * l.cell.1);
            let at = l.offsets(&self.game, *p);
            let card = at.iter().rposition(|(dx, dy)| {
                (ox + dx..ox + dx + w).contains(&x) && (oy + dy..oy + dy + h).contains(&y)
            });
            let empty = at.is_empty() && (ox..ox + w).contains(&x) && (oy..oy + h).contains(&y);
            (card.is_some() || empty).then_some((*p, card))
        })
    }

    /// Where dragged cards land: the allowed pile they overlap most.
    fn landing(&self, held: &Held) -> Option<Pile> {
        let l = self.layout;
        let (w, h) = l.card_px();
        let (x, y) = (held.at.0 - held.grip.0, held.at.1 - held.grip.1);
        let cards = &self.game.pile(held.from)[held.index..];
        PILES
            .iter()
            .filter(|p| **p != held.from && self.game.can_put(cards, **p))
            .filter_map(|p| {
                let (cx, cy) = l.origin(*p);
                let last = l.offsets(&self.game, *p).last().copied().unwrap_or((0, 0));
                let (px, py) = (cx * l.cell.0 + last.0, cy * l.cell.1);
                let bottom = py + last.1 + h;
                let across = (x + w).min(px + w) - x.max(px);
                let down = (y + h).min(bottom) - y.max(py);
                (across > 0 && down > 0).then_some((across * down, *p))
            })
            .max_by_key(|(area, _)| *area)
            .map(|(_, p)| p)
    }

    fn mouse(&mut self, m: &Mouse, cx: &mut Cx) {
        match m.kind {
            MouseKind::Down(Button::Left) => {
                self.cursor = None;
                self.lifted = None;
                match self.hit(m.px, m.py) {
                    Some((Pile::Stock, _)) => {
                        self.act(cx, Game::turn);
                    }
                    Some((p, Some(i))) if self.game.can_take(p, i) => {
                        if m.clicks == 2
                            && i + 1 == self.game.pile(p).len()
                            && let Some(h) = self.game.way_home(p)
                        {
                            self.act(cx, |g| g.carry(p, i, h));
                            return;
                        }
                        let l = self.layout;
                        let (ox, oy) = l.origin(p);
                        let (dx, dy) = l.offsets(&self.game, p)[i];
                        let grip = (m.px - ox * l.cell.0 - dx, m.py - oy * l.cell.1 - dy);
                        self.held = Some(Held { from: p, index: i, grip, at: (m.px, m.py), moved: false });
                    }
                    _ => {}
                }
            }
            MouseKind::Drag(Button::Left) => {
                if let Some(h) = &mut self.held {
                    h.moved |= (h.at.0 - m.px).abs() + (h.at.1 - m.py).abs() > 3;
                    if h.moved {
                        h.at = (m.px, m.py);
                    }
                }
            }
            MouseKind::Up(Button::Left) => {
                if let Some(h) = self.held.take().filter(|h| h.moved)
                    && let Some(to) = self.landing(&h)
                {
                    self.act(cx, |g| g.carry(h.from, h.index, to));
                }
            }
            MouseKind::Down(Button::Right) => self.all_home(cx),
            _ => {}
        }
    }

    /// Sends home whatever can go there right now.
    fn all_home(&mut self, cx: &mut Cx) {
        self.act(cx, |g| {
            let mut any = false;
            while let Some((p, h)) = PILES
                .iter()
                .filter(|p| matches!(p, Pile::Waste | Pile::Column(_)))
                .find_map(|p| Some((*p, g.way_home(*p)?)))
            {
                any |= g.carry(p, g.pile(p).len() - 1, h);
            }
            any
        });
    }

    fn key(&mut self, code: KeyCode, cx: &mut Cx) {
        match code {
            KeyCode::F(2) => return self.restart(cx.sys),
            KeyCode::Char(' ' | 'd' | 'D') => {
                self.lifted = None;
                self.act(cx, Game::turn);
                return;
            }
            KeyCode::Char('h' | 'H') => return self.all_home(cx),
            KeyCode::Esc => {
                self.lifted = None;
                self.cursor = None;
                return;
            }
            _ => {}
        }
        let Some((at, depth)) = self.cursor else {
            if matches!(code, KeyCode::Up | KeyCode::Down | KeyCode::Left | KeyCode::Right | KeyCode::Enter) {
                self.cursor = Some((6, 0));
            }
            return;
        };
        let p = PILES[at];
        // Cards in this pile that could be picked up together.
        let takable = (0..self.game.pile(p).len()).filter(|i| self.game.can_take(p, *i)).count();
        self.cursor = Some(match code {
            KeyCode::Left => (if at == 0 { 12 } else { at - 1 }, 0),
            KeyCode::Right => ((at + 1) % 13, 0),
            KeyCode::Up if at >= 6 && depth + 1 < takable && self.lifted.is_none() => (at, depth + 1),
            // The top row has a gap above the third column.
            KeyCode::Up if at >= 6 => ([0, 1, 1, 2, 3, 4, 5][at - 6], 0),
            KeyCode::Down if depth > 0 => (at, depth - 1),
            KeyCode::Down if at < 6 => ([6, 7, 9, 10, 11, 12][at], 0),
            KeyCode::Enter => {
                match self.lifted.take() {
                    Some((from, i)) if from != p => {
                        self.act(cx, |g| g.carry(from, i, p));
                    }
                    Some(_) => {}
                    None if p == Pile::Stock => {
                        self.act(cx, Game::turn);
                    }
                    None if takable > 0 => self.lifted = Some((p, self.game.pile(p).len() - 1 - depth)),
                    None => {}
                }
                (at, 0)
            }
            _ => (at, depth),
        });
    }

    fn draw_pile(&mut self, c: &mut Canvas, r: Rect, n: usize) {
        let l = self.layout;
        let p = PILES[n];
        let hide = self.held.as_ref().filter(|h| h.moved && h.from == p).map(|h| h.index);
        let all = self.game.pile(p);
        let offsets = l.offsets(&self.game, p);
        let shown = hide.unwrap_or(all.len());
        // Of a stack only the top cards can be seen.
        let from = if matches!(p, Pile::Column(_)) { 0 } else { shown.saturating_sub(3) };
        let cards: Vec<(Card, (i32, i32))> = all[from..shown].iter().copied().zip(offsets[from..shown].iter().copied()).collect();
        let mark = match (self.cursor, self.lifted) {
            (_, Some((lp, i))) if lp == p => Some((i.max(from) - from, true)),
            (Some((at, depth)), _) if at == n => Some(((shown - from).saturating_sub(depth + 1), false)),
            _ => None,
        };
        let (cw, ch) = l.card_px();
        let far = cards.last().map_or((0, 0), |x| x.1);
        let w = div_up(cw + far.0, l.cell.0) * l.cell.0;
        let h = div_up(ch + far.1, l.cell.1) * l.cell.1;
        let redeal = p == Pile::Stock && !self.game.waste.is_empty();
        let key = surface::hash(&(&cards, mark, w, h, redeal));
        let (ox, oy) = l.origin(p);
        self.surfaces[n].show_over(c, r.x + ox, r.y + oy, key, || {
            let mut img = RgbaImage::new(w as u32, h as u32);
            if cards.is_empty() {
                draw_slot(&mut img, cw, ch, p, redeal);
            }
            for (i, (card, (dx, dy))) in cards.iter().enumerate() {
                let marked = mark.filter(|(m, lifted)| i == *m || (*lifted && i > *m)).map(|m| m.1);
                draw_card(&mut img, *card, *dx, *dy, cw, ch, marked);
            }
            if cards.is_empty() && mark.is_some() {
                outline(&mut img, 0, 0, cw, ch, 3, [255, 230, 60]);
            }
            img
        });
    }

    fn draw_drag(&mut self, c: &mut Canvas, r: Rect) {
        let Some(h) = self.held.as_ref().filter(|h| h.moved) else { return };
        let l = self.layout;
        let cards = &self.game.pile(h.from)[h.index..];
        let (cw, ch) = l.card_px();
        let (x, y) = (h.at.0 - h.grip.0, h.at.1 - h.grip.1);
        // Images sit on whole cells; the rest of the way is inside the image.
        let (cx, cy) = (x.div_euclid(l.cell.0), y.div_euclid(l.cell.1));
        let (sx, sy) = (x.rem_euclid(l.cell.0), y.rem_euclid(l.cell.1));
        let w = div_up(sx + cw, l.cell.0) * l.cell.0;
        let hh = div_up(sy + ch + (cards.len() as i32 - 1) * l.up, l.cell.1) * l.cell.1;
        let key = surface::hash(&(cards, sx, sy, w, hh));
        self.drag_surface.show_over(c, r.x + cx, r.y + cy, key, || {
            let mut img = RgbaImage::new(w as u32, hh as u32);
            for (i, card) in cards.iter().enumerate() {
                draw_card(&mut img, *card, sx, sy + i as i32 * l.up, cw, ch, None);
            }
            img
        });
    }

    /// Text version for terminals without images.
    fn draw_text(&self, c: &mut Canvas, r: Rect) {
        let l = self.layout;
        for (n, p) in PILES.iter().enumerate() {
            let hide = self.held.as_ref().filter(|h| h.moved && h.from == *p).map(|h| h.index);
            let cards = self.game.pile(*p);
            let (ox, oy) = l.origin(*p);
            let on = |i: usize| match (self.cursor, self.lifted) {
                (_, Some((lp, k))) if lp == *p => i >= k,
                (Some((at, depth)), _) => at == n && i + depth + 1 == cards.len().max(1),
                _ => false,
            };
            if cards.is_empty() || hide == Some(0) {
                let st = Style::new().fg(Color::Rgb(140, 200, 150)).bg(if on(0) { Color::Rgb(120, 120, 20) } else { Color::Rgb(0, 88, 44) });
                c.fill(Rect::new(r.x + ox, r.y + oy, l.card.0, l.card.1), st);
                continue;
            }
            for (i, ((dx, dy), card)) in l.offsets(&self.game, *p).into_iter().zip(cards).enumerate().take(hide.unwrap_or(cards.len())) {
                text_card(c, *card, r.x + ox + dx / l.cell.0, r.y + oy + dy / l.cell.1, l.card, on(i));
            }
        }
        if let Some(h) = self.held.as_ref().filter(|h| h.moved) {
            let (x, y) = ((h.at.0 - h.grip.0).div_euclid(l.cell.0), (h.at.1 - h.grip.1).div_euclid(l.cell.1));
            for (i, card) in self.game.pile(h.from)[h.index..].iter().enumerate() {
                text_card(c, *card, r.x + x, r.y + y + i as i32, l.card, false);
            }
        }
    }
}

const RANKS: [&str; 13] = ["A", "2", "3", "4", "5", "6", "7", "8", "9", "10", "J", "Q", "K"];
const SUITS: [char; 4] = ['♠', '♥', '♣', '♦'];

fn text_card(c: &mut Canvas, card: Card, x: i32, y: i32, (w, h): (i32, i32), marked: bool) {
    let ink = if card.red() { Color::Rgb(200, 0, 0) } else { Color::Rgb(0, 0, 0) };
    let paper = if marked { Color::Rgb(255, 240, 130) } else { Color::Rgb(250, 250, 250) };
    if card.up {
        let st = Style::new().fg(ink).bg(paper).add_modifier(Modifier::BOLD);
        c.fill(Rect::new(x, y, w, h), st);
        c.text(x, y, &format!("▏{}{}", RANKS[card.rank as usize - 1], SUITS[card.suit as usize]), st);
        c.put(x + w - 1, y, '▕', st);
    } else {
        let st = Style::new().fg(Color::Rgb(90, 130, 220)).bg(if marked { Color::Rgb(120, 120, 20) } else { Color::Rgb(20, 40, 120) });
        c.fill_char(Rect::new(x, y, w, h), '░', st);
        c.put(x, y, '▏', st);
    }
}

// ---- Card pictures ---------------------------------------------------------

const PIPS: [[&str; 9]; 4] = [
    ["....#....", "...###...", "..#####..", ".#######.", "#########", "#########", ".##.#.##.", "....#....", "...###..."],
    [".##...##.", "####.####", "#########", "#########", "#########", ".#######.", "..#####..", "...###...", "....#...."],
    ["...###...", "..#####..", "...###...", ".#..#..#.", "#########", "#########", ".#..#..#.", "....#....", "...###..."],
    ["....#....", "...###...", "..#####..", ".#######.", "#########", ".#######.", "..#####..", "...###...", "....#...."],
];

/// Pip places as (column, row), columns 0 to 2 and rows in twelfths.
fn pip_places(rank: u8) -> &'static [(i32, i32)] {
    match rank {
        1 => &[(1, 6)],
        2 => &[(1, 0), (1, 12)],
        3 => &[(1, 0), (1, 6), (1, 12)],
        4 => &[(0, 0), (2, 0), (0, 12), (2, 12)],
        5 => &[(0, 0), (2, 0), (1, 6), (0, 12), (2, 12)],
        6 => &[(0, 0), (2, 0), (0, 6), (2, 6), (0, 12), (2, 12)],
        7 => &[(0, 0), (2, 0), (1, 3), (0, 6), (2, 6), (0, 12), (2, 12)],
        8 => &[(0, 0), (2, 0), (1, 3), (0, 6), (2, 6), (1, 9), (0, 12), (2, 12)],
        9 => &[(0, 0), (2, 0), (0, 4), (2, 4), (1, 6), (0, 8), (2, 8), (0, 12), (2, 12)],
        10 => &[(0, 0), (2, 0), (1, 2), (0, 4), (2, 4), (0, 8), (2, 8), (1, 10), (0, 12), (2, 12)],
        _ => &[],
    }
}

fn outline(img: &mut RgbaImage, x: i32, y: i32, w: i32, h: i32, t: i32, c: Rgb) {
    fill(img, x, y, w, t, c);
    fill(img, x, y + h - t, w, t, c);
    fill(img, x, y, t, h, c);
    fill(img, x + w - t, y, t, h, c);
}

/// Clears the corner pixels so the card looks rounded.
fn round(img: &mut RgbaImage, x: i32, y: i32, w: i32, h: i32, r: i32, edge: Rgb) {
    for j in 0..r {
        let cut = r - ((r * r - (r - j) * (r - j)) as f32).sqrt().round() as i32;
        for i in 0..=cut {
            for (px, py) in [(x + i, y + j), (x + w - 1 - i, y + j), (x + i, y + h - 1 - j), (x + w - 1 - i, y + h - 1 - j)] {
                if px >= 0 && py >= 0 && (px as u32) < img.width() && (py as u32) < img.height() {
                    let p = if i == cut { Rgba([edge[0], edge[1], edge[2], 255]) } else { Rgba([0; 4]) };
                    img.put_pixel(px as u32, py as u32, p);
                }
            }
        }
    }
}

fn picture(name: &str, w: i32, h: i32) -> RgbaImage {
    imageops::resize(assets::art(name), w.max(1) as u32, h.max(1) as u32, if w >= 60 { FilterType::Nearest } else { FilterType::Triangle })
}

/// `marked`: under the keyboard cursor (false) or picked up (true).
fn draw_card(img: &mut RgbaImage, card: Card, x: i32, y: i32, w: i32, h: i32, marked: Option<bool>) {
    // Draw on a card of its own, so that rounding shows what is below.
    let mut own = RgbaImage::new(w as u32, h as u32);
    let t = (w / 60).max(1);
    let edge = [40, 40, 40];
    fill(&mut own, 0, 0, w, h, [255, 255, 255]);
    if card.up {
        let ink = if card.red() { [208, 16, 16] } else { [16, 16, 16] };
        let pip = &PIPS[card.suit as usize];
        // Index in the corner: rank, then a small suit beside it.
        let (s, m) = index_size(w);
        let g = glyph([' ', 'A', '2', '3', '4', '5', '6', '7', '8', '9', 'T', 'J', 'Q', 'K'][card.rank as usize]);
        let gw = if card.rank == 10 { 6 } else { 5 } * s;
        bitmap(&mut own, &g, m, m, s, ink);
        let small = (s * 7 / 9).max(1);
        bitmap(&mut own, pip, m + gw + s, m + (GLYPH_H * s - 9 * small) / 2, small, ink);
        let top = m + GLYPH_H * s + 2 * t;
        match card.rank {
            11..=13 => {
                let name = ["card-jack", "card-queen", "card-king"][card.rank as usize - 11];
                let fh = h - top - m;
                let fw = (fh * 60 / 95).min(w - 2 * m - 2);
                let fh = fw * 95 / 60;
                let (fx, fy) = ((w - fw) / 2, h - m - fh);
                let art = picture(name, fw, fh);
                imageops::overlay(&mut own, &art, fx as i64, fy as i64);
                outline(&mut own, fx - 1, fy - 1, fw + 2, fh + 2, 1, ink);
            }
            rank => {
                let big = if rank == 1 { (w / 18).max(1) } else { (w / 42).max(1) };
                let size = 9 * big;
                let (y0, y1) = (top, h - m - size);
                let step = (w - 2 * m - size) / 2;
                for (col, row) in pip_places(rank) {
                    let px = m + col * step;
                    let py = if rank == 1 { (top + h - m - size) / 2 } else { y0 + (y1 - y0) * row / 12 };
                    // Pips in the lower half are upside down, as on real cards.
                    if *row > 6 { bitmap(&mut own, &flipped(pip), px, py, big, ink) } else { bitmap(&mut own, pip, px, py, big, ink) }
                }
            }
        }
    } else {
        let m = 3 * t;
        let art = picture("card-back", w - 2 * m, h - 2 * m);
        imageops::overlay(&mut own, &art, m as i64, m as i64);
    }
    outline(&mut own, 0, 0, w, h, t, edge);
    if let Some(lifted) = marked {
        outline(&mut own, t, t, w - 2 * t, h - 2 * t, 2 * t + 1, if lifted { [255, 120, 0] } else { [255, 210, 40] });
    }
    round(&mut own, 0, 0, w, h, w / 16 + 1, edge);
    imageops::overlay(img, &own, x as i64, y as i64);
}

/// Empty place for a pile.
fn draw_slot(img: &mut RgbaImage, w: i32, h: i32, p: Pile, redeal: bool) {
    let line = [70, 150, 90];
    outline(img, 0, 0, w, h, (w / 60).max(1), line);
    round(img, 0, 0, w, h, w / 16 + 1, line);
    if redeal {
        // A ring: the waste can be turned over.
        let (cx, cy, r) = (w / 2, h / 2, w / 4);
        for y in -r..=r {
            for x in -r..=r {
                let d = x * x + y * y;
                if d <= r * r && d >= (r * 3 / 4) * (r * 3 / 4) {
                    fill(img, cx + x, cy + y, 1, 1, [110, 200, 130]);
                }
            }
        }
    } else if let Pile::Home(_) = p {
        let s = (w / 22).max(1);
        bitmap(img, &glyph('A'), (w - 5 * s) / 2, (h - GLYPH_H * s) / 2, s, line);
    }
}

impl App for Solitaire {
    fn title(&self) -> String {
        "Solitaire".into()
    }
    fn icon(&self) -> &'static str {
        "cards"
    }
    fn size(&self, sys: &Sys) -> (i32, i32) {
        let rows = if sys.coarse { 4 } else { card_rows(sys.cell) };
        (7 * (CARD_W + GAP), 3 * rows + 6)
    }
    fn min_size(&self) -> (i32, i32) {
        (7 * (CARD_W + GAP), 13)
    }
    fn menu(&self) -> Vec<Menu> {
        vec![
            menu("&Game", vec![
                item("&Deal Again", "deal").keys("F2"),
                item("&Undo", "undo").keys("Ctrl+Z").enabled(!self.history.is_empty()),
                item("Send Cards &Home", "home").keys("H"),
                Item::Sep,
                item("Turn &One Card", "draw").arg(1).radio(self.game.draw == 1),
                item("Turn &Three Cards", "draw").arg(3).radio(self.game.draw == 3),
                Item::Sep,
                item("E&xit", "exit"),
            ]),
            menu("&Help", vec![item("&How to Play", "help")]),
        ]
    }
    fn status(&self) -> Option<String> {
        Some(format!(" Time: {}:{:02}   Moves: {}", self.seconds / 60, self.seconds % 60, self.moves))
    }
    fn draw(&mut self, c: &mut Canvas, r: Rect, _: bool) {
        self.layout = Layout::new(c.cell, r.h, c.coarse);
        let felt = Style::new().bg(Color::Rgb(0, 104, 52));
        c.fill(r, felt);
        c.clipped(r, |c| {
            if c.coarse {
                return self.draw_text(c, r);
            }
            for n in 0..PILES.len() {
                self.draw_pile(c, r, n);
            }
            self.draw_drag(c, r);
        });
    }
    fn event(&mut self, ev: &Event, cx: &mut Cx) {
        if self.finishing {
            return;
        }
        match ev {
            Event::Mouse(m) => self.mouse(m, cx),
            Event::Key(k) if k.is_ctrl('z') => self.undo(),
            Event::Key(k) => self.key(k.code, cx),
            Event::Paste(_) => {}
        }
        // The rest is a formality once every card is face up.
        self.finishing = self.game.decided();
    }
    fn command(&mut self, cmd: &Cmd, cx: &mut Cx) {
        match cmd.0 {
            "deal" => self.restart(cx.sys),
            "undo" => self.undo(),
            "home" => self.all_home(cx),
            "draw" => {
                if self.game.draw != cmd.1 {
                    cx.sys.cfg.solitaire_draw_three = cmd.1 == 3;
                    cx.out.push(Action::ConfigChanged);
                    self.restart(cx.sys);
                }
            }
            "exit" => cx.close(),
            "help" => cx.dialog(
                "",
                MessageBox::info(
                    "How to Play",
                    "Build the four piles at the top right from ace to king, one suit each.\n\n\
                     In the columns, put cards on others that are one higher and of the other colour. Only a king can go to an empty column.\n\n\
                     Drag cards with the mouse. Double-click sends a card home, right-click sends home all that can go.\n\n\
                     Keyboard: arrows move, Enter picks up and puts down, Space turns cards, H sends cards home.",
                )
                .with_icon("cards"),
            ),
            _ => {}
        }
    }
    fn answer(&mut self, tag: &'static str, _: crate::app::Answer, cx: &mut Cx) {
        if tag == "won" {
            self.restart(cx.sys);
        }
    }
    fn tick_every(&self) -> Option<Duration> {
        if self.finishing {
            return Some(Duration::from_millis(90));
        }
        self.started.map(|_| Duration::from_millis(500))
    }
    fn tick(&mut self, cx: &mut Cx) {
        self.update_clock();
        if self.finishing {
            // One card at a time, so it can be seen.
            let next = PILES
                .iter()
                .filter(|p| matches!(p, Pile::Waste | Pile::Column(_)))
                .find_map(|p| Some((*p, self.game.way_home(*p)?)));
            match next {
                Some((p, h)) => {
                    self.act(cx, |g| g.carry(p, g.pile(p).len() - 1, h));
                }
                None => self.finishing = false,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(suit: u8, rank: u8, up: bool) -> Card {
        Card { suit, rank, up }
    }

    fn empty() -> Game {
        Game { stock: vec![], waste: vec![], home: Default::default(), columns: Default::default(), draw: 1 }
    }

    fn count(g: &Game) -> usize {
        PILES.iter().map(|p| g.pile(*p).len()).sum()
    }

    #[test]
    fn deals_a_full_deck() {
        let g = Game::deal(1, &mut Rng::new(1));
        assert_eq!((g.stock.len(), count(&g)), (24, 52));
        for (i, c) in g.columns.iter().enumerate() {
            assert_eq!((c.len(), c.iter().filter(|c| c.up).count()), (i + 1, 1));
        }
        let mut all: Vec<_> = PILES.iter().flat_map(|p| g.pile(*p)).map(|c| (c.suit, c.rank)).collect();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), 52);
    }

    #[test]
    fn follows_the_rules() {
        let mut g = empty();
        g.columns[0] = vec![card(0, 9, false), card(1, 8, true)];
        g.columns[1] = vec![card(2, 9, true)];
        g.columns[2] = vec![card(3, 9, true)];
        assert!(!g.carry(Pile::Column(0), 0, Pile::Column(1)), "face down");
        assert!(!g.carry(Pile::Column(0), 1, Pile::Column(2)), "same colour");
        assert!(!g.carry(Pile::Column(0), 1, Pile::Column(3)), "only kings on empty columns");
        assert!(g.carry(Pile::Column(0), 1, Pile::Column(1)));
        assert!(g.columns[0][0].up, "the next card is turned up");
        g.waste = vec![card(0, 13, true)];
        assert!(g.carry(Pile::Waste, 0, Pile::Column(3)));
        g.waste = vec![card(1, 1, true)];
        assert!(!g.carry(Pile::Column(1), 0, Pile::Home(0)), "one card at a time");
        assert!(g.carry(Pile::Waste, 0, Pile::Home(0)));
        g.waste = vec![card(3, 2, true)];
        assert_eq!(g.way_home(Pile::Waste), None);
    }

    #[test]
    fn the_stock_goes_round_unchanged() {
        for draw in [1, 3] {
            let mut g = Game::deal(draw, &mut Rng::new(9));
            let start = g.clone();
            for _ in 0..24 / draw + 1 {
                assert!(g.turn());
            }
            assert_eq!(g, start);
        }
        assert!(!empty().turn());
    }

    #[test]
    fn random_play_never_loses_a_card_and_undo_returns_to_the_start() {
        let mut sys = Sys::for_test("solitaire-play");
        let mut s = Solitaire::new(&sys);
        let start = s.game.clone();
        let mut rng = Rng::new(4);
        let mut out = Vec::new();
        for _ in 0..3000 {
            let mut cx = Cx { sys: &mut sys, win: 1, area: Rect::new(0, 0, 63, 21), out: &mut out };
            let from = PILES[rng.below(13)];
            let i = rng.below(s.game.pile(from).len().max(1));
            let to = PILES[rng.below(13)];
            if rng.below(8) == 0 {
                s.act(&mut cx, Game::turn);
            } else {
                s.act(&mut cx, |g| g.carry(from, i, to));
            }
            assert_eq!(count(&s.game), 52);
        }
        while !s.history.is_empty() {
            s.undo();
        }
        assert_eq!(s.game, start);
    }

    #[test]
    fn a_decided_game_finishes_by_itself() {
        let mut sys = Sys::for_test("solitaire-finish");
        let mut s = Solitaire::new(&sys);
        s.game = empty();
        // Four columns from king down to ace, colours alternating.
        for c in 0..4u8 {
            s.game.columns[c as usize] = (1..=13).rev().map(|r| card((c + r) % 2 + if c < 2 { 0 } else { 2 }, r, true)).collect();
        }
        assert!(s.game.decided());
        s.finishing = true;
        let mut out = Vec::new();
        for _ in 0..60 {
            s.tick(&mut Cx { sys: &mut sys, win: 1, area: Rect::new(0, 0, 63, 21), out: &mut out });
        }
        assert!(s.game.won() && !s.finishing);
        assert!(out.iter().any(|a| matches!(a, Action::Dialog { tag: "won", .. })));
        assert!(sys.cfg.records.contains_key(RECORD));
    }

    #[test]
    fn dragging_with_the_mouse_moves_cards() {
        use crate::term::input::Mods;
        let mut sys = Sys::for_test("solitaire-drag");
        let mut s = Solitaire::new(&sys);
        s.game = empty();
        s.game.columns[0] = vec![card(0, 5, false), card(1, 8, true), card(0, 7, true)];
        s.game.columns[4] = vec![card(2, 9, true)];
        s.layout = Layout::new((8, 16), 21, false);
        let l = s.layout;
        let (x0, y0) = l.origin(Pile::Column(0));
        let (x4, y4) = l.origin(Pile::Column(4));
        // The visible strip of the red eight, to roughly over the black nine.
        let a = (x0 * 8 + 20, y0 * 16 + l.offsets(&s.game, Pile::Column(0))[1].1 + 4);
        let b = (x4 * 8 + 26, y4 * 16 + 30);
        let mut out = Vec::new();
        for (kind, (px, py)) in [(MouseKind::Down(Button::Left), a), (MouseKind::Drag(Button::Left), b), (MouseKind::Up(Button::Left), b)] {
            let m = Mouse { kind, x: px / 8, y: py / 16, px, py, mods: Mods::NONE, clicks: 1 };
            s.event(&Event::Mouse(m), &mut Cx { sys: &mut sys, win: 1, area: Rect::new(0, 0, 63, 21), out: &mut out });
        }
        assert_eq!((s.game.columns[0].len(), s.game.columns[4].len()), (1, 3));
    }

    #[test]
    fn cards_can_move_while_others_are_held() {
        use crate::term::input::{Key, Mods};
        let mut sys = Sys::for_test("solitaire-held");
        let mut out = Vec::new();
        let area = Rect::new(0, 0, 63, 21);
        let board = |first: Card| {
            let mut s = Solitaire::new(&sys);
            s.game = empty();
            s.game.columns[0] = vec![first, card(0, 1, true)];
            s.game.columns[3] = vec![card(1, 9, false), card(1, 8, true)];
            s.layout = Layout::new((8, 16), 21, false);
            s
        };
        let (mut a, mut b) = (board(card(0, 2, true)), board(card(2, 9, true)));
        // Both cards of the first column go home while the ace is dragged.
        let (x, y) = a.layout.origin(Pile::Column(0));
        let (x, y) = (x * 8 + 10, y * 16 + 50);
        for (kind, by) in [(MouseKind::Down(Button::Left), 0), (MouseKind::Drag(Button::Left), 30)] {
            let (px, py) = (x + by, y + by);
            let m = Mouse { kind, x: px / 8, y: py / 16, px, py, mods: Mods::NONE, clicks: 1 };
            a.event(&Event::Mouse(m), &mut Cx { sys: &mut sys, win: 1, area, out: &mut out });
        }
        assert!(a.held.is_some());
        a.event(&Event::Key(Key::plain(KeyCode::Char('h'))), &mut Cx { sys: &mut sys, win: 1, area, out: &mut out });
        assert!(a.held.is_none() && a.game.columns[0].is_empty());
        a.draw(&mut Canvas::new(63, 21, (8, 16)), area, true);
        // The cursor is on the lower of two cards when the upper one goes.
        for code in [KeyCode::Up, KeyCode::Up, KeyCode::Char('h'), KeyCode::Enter] {
            b.event(&Event::Key(Key::plain(code)), &mut Cx { sys: &mut sys, win: 1, area, out: &mut out });
        }
        assert_eq!(b.lifted, Some((Pile::Column(0), 0)));
    }

    #[test]
    fn long_columns_are_squeezed_into_the_window() {
        let mut g = empty();
        g.columns[6] = (0..19).map(|i| card(0, 13 - (i % 13), i >= 6)).collect();
        for (cell, h) in [((8, 16), 21), ((17, 37), 21), ((14, 25), 24)] {
            let l = Layout::new(cell, h, false);
            let last = l.offsets(&g, Pile::Column(6)).last().unwrap().1;
            assert!(last + l.card_px().1 + l.origin(Pile::Column(6)).1 * l.cell.1 <= h * l.cell.1);
        }
    }
}
