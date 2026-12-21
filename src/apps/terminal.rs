//! A window running a real shell. The child gets its own pseudo-terminal, and
//! alacritty's emulator turns its output into a grid we draw.

use crate::app::{Action, Answer, App, Cx, Event, Mouse};
use crate::canvas::Canvas;
use crate::dialogs::MessageBox;
use crate::files;
use crate::geom::Rect;
use crate::menu::{Cmd, Item, item};
use crate::sys::{Msg, Sys};
use crate::term::input::{Button, Key, KeyCode, MouseKind};
use crate::ui::{BAR_W, ScrollBar};
use alacritty_terminal::event::{Event as TermEvent, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{Color as AnsiColor, CursorShape, NamedColor, Processor, Rgb};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use ratatui::style::{Color, Modifier, Style};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use std::time::Duration;

const COLS: i32 = 80;
const ROWS: i32 = 24;

#[derive(Clone)]
struct Proxy(Sender<TermEvent>);

impl EventListener for Proxy {
    fn send_event(&self, event: TermEvent) {
        let _ = self.0.send(event);
    }
}

struct Size {
    cols: usize,
    rows: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

/// The running child and the threads that talk to it.
struct Process {
    master: Box<dyn MasterPty + Send>,
    child: Option<Box<dyn Child + Send + Sync>>,
    /// Bytes for the child. A thread writes them, so a child that does not
    /// read cannot freeze the desktop.
    input: Sender<Vec<u8>>,
    /// Output, in order. Closed when the child is gone. Bounded, so a noisy
    /// child waits for us instead of filling memory.
    output: Receiver<Vec<u8>>,
    waking: Arc<AtomicBool>,
}

pub struct Terminal {
    term: Term<Proxy>,
    parser: Processor,
    events: Receiver<TermEvent>,
    process: Option<Process>,
    size: (i32, i32),
    cell: (u32, u32),
    name: String,
    title: Option<String>,
    /// Keep the window after the program ends, so its output can be read.
    hold: bool,
    ended: bool,
    /// The program's output has ended. It may still be running.
    closed: bool,
    bar: ScrollBar,
    selecting: bool,
}

fn shell_path() -> String {
    std::env::var("SHELL").ok().filter(|s| Path::new(s).exists()).unwrap_or_else(|| "/bin/sh".into())
}

impl Terminal {
    pub fn shell(sys: &Sys) -> Terminal {
        let shell = shell_path();
        let mut cmd = CommandBuilder::new(&shell);
        cmd.arg("-l");
        Terminal::start(cmd, "Terminal".into(), false, sys)
    }

    /// Runs a command line in the user's shell and keeps its output on show.
    pub fn command(line: &str, sys: &Sys) -> Terminal {
        let mut cmd = CommandBuilder::new(shell_path());
        cmd.args(["-l", "-c", line]);
        Terminal::start(cmd, line.to_string(), true, sys)
    }

    pub fn program(path: &Path, sys: &Sys) -> Terminal {
        let mut cmd = CommandBuilder::new(path);
        if let Some(dir) = path.parent() {
            cmd.cwd(dir);
        }
        Terminal::start(cmd, files::name_of(path), true, sys)
    }

    fn start(mut cmd: CommandBuilder, name: String, hold: bool, sys: &Sys) -> Terminal {
        if cmd.get_cwd().is_none() {
            cmd.cwd(&sys.paths.home);
        }
        // The child talks to our emulator, so nothing about the outer terminal
        // may leak in: programs would try to use its graphics and keys.
        for (k, _) in std::env::vars_os() {
            // Names that are not valid text are none of these.
            let Some(k) = k.to_str() else { continue };
            let outer = ["KITTY_", "GHOSTTY_", "WEZTERM_", "ITERM_", "LC_TERMINAL", "TERMINFO", "TMUX", "STY"];
            if outer.iter().any(|p| k.starts_with(p)) || k == "TERM_SESSION_ID" {
                cmd.env_remove(k);
            }
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("TERM_PROGRAM", "tty95");
        cmd.env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"));
        // Tells a tty95 started inside this window that it is nested.
        cmd.env("TTY95", "1");

        let (tx, events) = channel();
        let size = (COLS, ROWS);
        let term = Term::new(Config::default(), &Size { cols: COLS as usize, rows: ROWS as usize }, Proxy(tx));
        let mut t = Terminal {
            term,
            parser: Processor::new(),
            events,
            process: None,
            size,
            cell: sys.cell,
            name,
            title: None,
            hold,
            ended: false,
            closed: false,
            bar: ScrollBar::default(),
            selecting: false,
        };
        match spawn(cmd, size, sys.cell, sys.wake.clone()) {
            Ok(p) => t.process = Some(p),
            Err(e) => {
                t.ended = true;
                t.hold = true;
                let text = format!("Could not start {}: {e}\r\n\r\nPress any key to close.", t.name);
                t.parser.advance(&mut t.term, text.as_bytes());
            }
        }
        t
    }

    fn send(&self, bytes: impl Into<Vec<u8>>) {
        if let Some(p) = &self.process {
            let _ = p.input.send(bytes.into());
        }
    }

    fn mode(&self) -> TermMode {
        *self.term.mode()
    }

    /// True while a program other than the shell itself is running.
    fn busy(&self) -> bool {
        let Some(p) = &self.process else { return false };
        if self.ended {
            return false;
        }
        let shell = p.child.as_ref().and_then(|c| c.process_id()).map(|p| p as i32);
        self.hold || p.master.process_group_leader() != shell
    }

    fn resize(&mut self, cols: i32, rows: i32, cell: (u32, u32)) {
        let (cols, rows) = (cols.max(2), rows.max(1));
        if (cols, rows) == self.size && cell == self.cell {
            return;
        }
        self.size = (cols, rows);
        self.cell = cell;
        self.term.resize(Size { cols: cols as usize, rows: rows as usize });
        if let Some(p) = &self.process {
            let _ = p.master.resize(pty_size(self.size, cell));
        }
    }

    /// Feeds waiting output to the emulator. True if anything arrived.
    fn drain(&mut self, sys: &mut Sys) -> bool {
        let Some(p) = &self.process else { return false };
        p.waking.store(false, Ordering::SeqCst);
        let mut any = false;
        let mut budget = 1 << 20;
        loop {
            match p.output.try_recv() {
                Ok(data) => {
                    any = true;
                    budget -= data.len() as i64;
                    self.parser.advance(&mut self.term, &data);
                    if budget <= 0 {
                        // Let the desktop draw, then carry on.
                        if !p.waking.swap(true, Ordering::SeqCst) {
                            let _ = sys.wake.send(Msg::Wake);
                        }
                        break;
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    any |= !self.closed;
                    self.finish();
                    break;
                }
            }
        }
        self.handle_events(sys);
        any
    }

    /// Shows that the program ended, once it has. On Linux a program can close
    /// its terminal and run on; `tick` keeps looking then, and we never wait.
    fn finish(&mut self) {
        if self.ended {
            return;
        }
        // The output ends a moment before the exit code is there.
        let mut tries = if std::mem::replace(&mut self.closed, true) { 0 } else { 20 };
        let code = loop {
            match self.process.as_mut().and_then(|p| p.child.as_mut()).map(|c| c.try_wait()) {
                Some(Ok(Some(code))) => break Some(code),
                Some(Ok(None)) if tries > 0 => {
                    tries -= 1;
                    std::thread::sleep(Duration::from_millis(1));
                }
                Some(Ok(None)) => return,
                Some(Err(_)) | None => break None,
            }
        };
        self.ended = true;
        if self.hold {
            let how = match code {
                Some(s) if s.success() => "Finished".to_string(),
                Some(s) => format!("Ended with exit code {}", s.exit_code()),
                None => "Ended".to_string(),
            };
            let text = format!("\x1b[0m\r\n\x1b[30;47m {how}. Press any key to close. \x1b[0m\x1b[?25l");
            self.parser.advance(&mut self.term, text.as_bytes());
        }
    }

    fn handle_events(&mut self, sys: &mut Sys) {
        while let Ok(ev) = self.events.try_recv() {
            match ev {
                TermEvent::PtyWrite(s) => self.send(s),
                TermEvent::Title(t) => self.title = Some(t.chars().filter(|c| !c.is_control()).collect()),
                TermEvent::ResetTitle => self.title = None,
                TermEvent::ClipboardStore(_, s) => sys.clip.set_text(s),
                TermEvent::ColorRequest(i, reply) => {
                    let (r, g, b) = crate::theme::to_rgb(palette(i));
                    self.send(reply(Rgb { r, g, b }));
                }
                TermEvent::TextAreaSizeRequest(reply) => self.send(reply(WindowSize {
                    num_lines: self.size.1 as u16,
                    num_cols: self.size.0 as u16,
                    cell_width: self.cell.0 as u16,
                    cell_height: self.cell.1 as u16,
                })),
                // Reading the clipboard is refused: any program, even over
                // ssh, could ask for it.
                _ => {}
            }
        }
    }

    fn history(&self) -> usize {
        self.term.grid().history_size()
    }

    fn sync_bar(&mut self) {
        self.bar.pos = self.history() - self.term.grid().display_offset();
    }

    fn point(&self, m: &Mouse) -> (Point, Side) {
        let x = m.x.clamp(0, self.size.0 - 1);
        let y = m.y.clamp(0, self.size.1 - 1);
        let line = Line(y - self.term.grid().display_offset() as i32);
        let half = m.px - m.x * self.cell.0 as i32 >= self.cell.0 as i32 / 2;
        let side = if m.x >= self.size.0 || (half && m.x >= 0) { Side::Right } else { Side::Left };
        (Point::new(line, Column(x as usize)), side)
    }

    /// Reports the mouse to the program. False if it did not ask for this.
    fn report_mouse(&self, m: &Mouse) -> bool {
        let mode = self.mode();
        if !mode.intersects(TermMode::MOUSE_MODE) || m.mods.shift {
            return false;
        }
        let num = |b: Button| match b {
            Button::Left => 0,
            Button::Middle => 1,
            Button::Right => 2,
        };
        let (code, up) = match m.kind {
            MouseKind::Down(b) => (num(b), false),
            MouseKind::Up(b) => (num(b), true),
            MouseKind::Drag(b) if mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) => (32 + num(b), false),
            MouseKind::Move if mode.contains(TermMode::MOUSE_MOTION) => (35, false),
            MouseKind::Wheel(d) => (if d < 0 { 64 } else { 65 }, false),
            _ => return true,
        };
        let code = code + 8 * m.mods.alt as u32 + 16 * m.mods.ctrl as u32;
        let x = m.x.clamp(0, self.size.0 - 1) as u32 + 1;
        let y = m.y.clamp(0, self.size.1 - 1) as u32 + 1;
        if mode.contains(TermMode::SGR_MOUSE) {
            self.send(format!("\x1b[<{code};{x};{y}{}", if up { 'm' } else { 'M' }));
        } else if x < 224 && y < 224 {
            let code = if up { 3 } else { code };
            self.send(vec![0x1b, b'[', b'M', 32 + code as u8, 32 + x as u8, 32 + y as u8]);
        }
        true
    }

    fn mouse(&mut self, m: &Mouse, cx: &mut Cx) {
        let bar = Rect::new(self.size.0, 0, BAR_W, self.size.1);
        let total = self.history() + self.size.1 as usize;
        self.sync_bar();
        if self.bar.mouse(m, bar, total, self.size.1 as usize) {
            let offset = self.history() - self.bar.pos;
            let now = self.term.grid().display_offset();
            self.term.scroll_display(Scroll::Delta(offset as i32 - now as i32));
            return;
        }
        if !self.selecting && self.report_mouse(m) {
            return;
        }
        match m.kind {
            MouseKind::Wheel(d) => {
                let mode = self.mode();
                if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
                    // Full-screen programs without mouse support get arrows.
                    let key = Key::plain(if d < 0 { KeyCode::Up } else { KeyCode::Down });
                    self.send(encode(&key, mode).repeat(3));
                } else {
                    self.term.scroll_display(Scroll::Delta(-d * 3));
                }
            }
            MouseKind::Down(Button::Left) => {
                let (p, side) = self.point(m);
                let ty = if m.clicks == 2 { SelectionType::Semantic } else { SelectionType::Simple };
                self.term.selection = Some(Selection::new(ty, p, side));
                self.selecting = true;
            }
            MouseKind::Drag(Button::Left) if self.selecting => {
                // Dragging past an edge scrolls.
                if m.y < 0 {
                    self.term.scroll_display(Scroll::Delta(1));
                } else if m.y >= self.size.1 {
                    self.term.scroll_display(Scroll::Delta(-1));
                }
                let (p, side) = self.point(m);
                if let Some(s) = &mut self.term.selection {
                    s.update(p, side);
                }
            }
            MouseKind::Up(Button::Left) => {
                self.selecting = false;
                if self.term.selection.as_ref().is_some_and(|s| s.is_empty()) {
                    self.term.selection = None;
                }
            }
            MouseKind::Down(Button::Right) => {
                let sel = self.term.selection.is_some();
                cx.popup(m.x, m.y, vec![
                    item("&Copy", "copy").keys("Ctrl+Shift+C").enabled(sel),
                    item("&Paste", "paste").keys("Ctrl+Shift+V"),
                    Item::Sep,
                    item("&New Terminal", "new"),
                ]);
            }
            _ => {}
        }
    }

    fn paste(&mut self, s: &str) {
        let s = s.replace("\r\n", "\r").replace('\n', "\r");
        if self.mode().contains(TermMode::BRACKETED_PASTE) {
            // The text must not be able to end the paste early.
            self.send(format!("\x1b[200~{}\x1b[201~", s.replace('\x1b', "")));
        } else {
            self.send(s);
        }
    }
}

fn pty_size((cols, rows): (i32, i32), cell: (u32, u32)) -> PtySize {
    PtySize {
        rows: rows as u16,
        cols: cols as u16,
        pixel_width: (cols as u32 * cell.0) as u16,
        pixel_height: (rows as u32 * cell.1) as u16,
    }
}

fn spawn(cmd: CommandBuilder, size: (i32, i32), cell: (u32, u32), wake: Sender<Msg>) -> Result<Process, String> {
    let err = |e: &dyn std::fmt::Display| e.to_string();
    let pair = native_pty_system().openpty(pty_size(size, cell)).map_err(|e| err(&e))?;
    let child = pair.slave.spawn_command(cmd).map_err(|e| err(&e))?;
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader().map_err(|e| err(&e))?;
    let mut writer = pair.master.take_writer().map_err(|e| err(&e))?;
    let waking = Arc::new(AtomicBool::new(false));
    let (out_tx, output): (SyncSender<Vec<u8>>, _) = sync_channel(64);
    let flag = waking.clone();
    std::thread::spawn(move || {
        let notify = || {
            if !flag.swap(true, Ordering::SeqCst) {
                let _ = wake.send(Msg::Wake);
            }
        };
        let mut buf = [0u8; 16384];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 || out_tx.send(buf[..n].to_vec()).is_err() {
                break;
            }
            notify();
        }
        drop(out_tx);
        notify();
    });
    let (input, in_rx) = channel::<Vec<u8>>();
    std::thread::spawn(move || {
        while let Ok(data) = in_rx.recv() {
            if writer.write_all(&data).and_then(|_| writer.flush()).is_err() {
                break;
            }
        }
    });
    Ok(Process { master: pair.master, child: Some(child), input, output, waking })
}

impl Drop for Process {
    fn drop(&mut self) {
        if let Some(mut c) = self.child.take() {
            // Its number may belong to another program by now.
            if matches!(c.try_wait(), Ok(Some(_))) {
                return;
            }
            // Killing waits a moment for the child to go quietly.
            std::thread::spawn(move || {
                let _ = c.kill();
                let _ = c.wait();
            });
        }
    }
}

/// The 256-colour palette plus the default foreground and background.
fn palette(i: usize) -> Color {
    const BASE: [u32; 16] = [
        0x000000, 0xc02020, 0x20a020, 0xb0a000, 0x3050d8, 0xb030b0, 0x20a0a0, 0xc0c0c0, 0x808080, 0xff5050, 0x50e050,
        0xf8f060, 0x7090ff, 0xf060f0, 0x50e8e8, 0xffffff,
    ];
    let hex = |v: u32| Color::Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
    match i {
        0..=15 => hex(BASE[i]),
        16..=231 => {
            let n = i - 16;
            let v = |k: usize| if k == 0 { 0 } else { (55 + k * 40) as u8 };
            Color::Rgb(v(n / 36), v(n / 6 % 6), v(n % 6))
        }
        232..=255 => {
            let g = (8 + (i - 232) * 10) as u8;
            Color::Rgb(g, g, g)
        }
        i if i == NamedColor::Background as usize => hex(BASE[0]),
        i if i == NamedColor::DimForeground as usize => hex(BASE[8]),
        i if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize).contains(&i) => {
            dim(hex(BASE[i - NamedColor::DimBlack as usize]))
        }
        i if i == NamedColor::BrightForeground as usize => hex(BASE[15]),
        _ => hex(BASE[7]),
    }
}

fn dim(c: Color) -> Color {
    let (r, g, b) = crate::theme::to_rgb(c);
    let f = |v: u8| (v as u16 * 2 / 3) as u8;
    Color::Rgb(f(r), f(g), f(b))
}

/// Bytes a real xterm would send for a key.
pub fn encode(k: &Key, mode: TermMode) -> Vec<u8> {
    let m = k.mods;
    let app = mode.contains(TermMode::APP_CURSOR);
    let p = m.param();
    let esc = |s: String| -> Vec<u8> { s.into_bytes() };
    let cursor = |c: char| {
        if p > 1 {
            esc(format!("\x1b[1;{p}{c}"))
        } else if app {
            esc(format!("\x1bO{c}"))
        } else {
            esc(format!("\x1b[{c}"))
        }
    };
    let tilde = |n: u32| esc(if p > 1 { format!("\x1b[{n};{p}~") } else { format!("\x1b[{n}~") });
    let alt = |mut v: Vec<u8>| {
        if m.alt {
            v.insert(0, 0x1b);
        }
        v
    };
    match k.code {
        // Shortcuts of the outer system, such as Cmd+C, are not typed text.
        KeyCode::Char(_) if m.sup => Vec::new(),
        KeyCode::Char(c) if m.ctrl => {
            let b = match c.to_ascii_lowercase() {
                l @ 'a'..='z' => l as u8 - b'a' + 1,
                ' ' | '@' | '2' => 0,
                '[' | '3' => 0x1b,
                '\\' | '4' => 0x1c,
                ']' | '5' => 0x1d,
                '^' | '6' => 0x1e,
                '_' | '7' | '/' | '-' => 0x1f,
                '8' | '?' => 0x7f,
                other => return alt(other.to_string().into_bytes()),
            };
            alt(vec![b])
        }
        KeyCode::Char(c) => alt(c.to_string().into_bytes()),
        KeyCode::Enter => alt(vec![b'\r']),
        KeyCode::Tab if m.shift => esc("\x1b[Z".into()),
        KeyCode::Tab => alt(vec![b'\t']),
        KeyCode::Backspace => alt(vec![if m.ctrl { 0x08 } else { 0x7f }]),
        KeyCode::Esc => alt(vec![0x1b]),
        KeyCode::Up => cursor('A'),
        KeyCode::Down => cursor('B'),
        KeyCode::Right => cursor('C'),
        KeyCode::Left => cursor('D'),
        KeyCode::Home => cursor('H'),
        KeyCode::End => cursor('F'),
        KeyCode::Insert => tilde(2),
        KeyCode::Delete => tilde(3),
        KeyCode::PageUp => tilde(5),
        KeyCode::PageDown => tilde(6),
        KeyCode::F(n @ 1..=4) => {
            let c = (b'P' + n - 1) as char;
            esc(if p > 1 { format!("\x1b[1;{p}{c}") } else { format!("\x1bO{c}") })
        }
        KeyCode::F(n) => tilde(match n {
            5 => 15,
            6..=10 => n as u32 + 11,
            _ => n as u32 + 12,
        }),
    }
}

impl App for Terminal {
    fn title(&self) -> String {
        match &self.title {
            Some(t) if !t.trim().is_empty() => format!("{t} - Terminal"),
            _ if self.name == "Terminal" => self.name.clone(),
            _ => format!("{} - Terminal", self.name),
        }
    }
    fn icon(&self) -> &'static str {
        "terminal"
    }
    fn size(&self, _: &Sys) -> (i32, i32) {
        (COLS + BAR_W, ROWS)
    }
    fn min_size(&self) -> (i32, i32) {
        (12 + BAR_W, 3)
    }
    fn grabs_keys(&self) -> bool {
        true
    }
    fn draw(&mut self, c: &mut Canvas, r: Rect, focused: bool) {
        self.resize(r.w - BAR_W, r.h, c.cell);
        let content = self.term.renderable_content();
        let colours = content.colors;
        let resolve = |col: AnsiColor, bold: bool| -> Color {
            let i = match col {
                AnsiColor::Spec(Rgb { r, g, b }) => return Color::Rgb(r, g, b),
                AnsiColor::Indexed(i) => i as usize,
                AnsiColor::Named(n) => n as usize,
            };
            let i = if bold && i < 8 { i + 8 } else { i };
            colours[i].map_or_else(|| palette(i), |Rgb { r, g, b }| Color::Rgb(r, g, b))
        };
        let offset = content.display_offset as i32;
        let body = Rect::new(r.x, r.y, r.w - BAR_W, r.h);
        let blank = Style::new()
            .fg(resolve(AnsiColor::Named(NamedColor::Foreground), false))
            .bg(resolve(AnsiColor::Named(NamedColor::Background), false));
        c.fill(body, blank);
        let selection = content.selection;
        let cursor = content.cursor;
        c.clipped(body, |c| {
            for ix in content.display_iter {
                let f = ix.cell.flags;
                if f.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    continue;
                }
                let bold = f.contains(Flags::BOLD);
                let (mut fg, mut bg) = (resolve(ix.cell.fg, bold), resolve(ix.cell.bg, false));
                if f.contains(Flags::DIM) {
                    fg = dim(fg);
                }
                if f.contains(Flags::INVERSE) {
                    std::mem::swap(&mut fg, &mut bg);
                }
                if selection.is_some_and(|s| s.contains(ix.point)) {
                    (fg, bg) = (c.theme.select_text, c.theme.select);
                }
                let mut st = Style::new().fg(fg).bg(bg);
                for (flag, m) in [
                    (Flags::BOLD, Modifier::BOLD),
                    (Flags::ITALIC, Modifier::ITALIC),
                    (Flags::STRIKEOUT, Modifier::CROSSED_OUT),
                ] {
                    if f.contains(flag) {
                        st = st.add_modifier(m);
                    }
                }
                if f.intersects(Flags::ALL_UNDERLINES) {
                    st = st.add_modifier(Modifier::UNDERLINED);
                }
                let ch = if f.contains(Flags::HIDDEN) { ' ' } else { ix.cell.c };
                let (x, y) = (r.x + ix.point.column.0 as i32, r.y + ix.point.line.0 + offset);
                if ch != ' ' || st != blank {
                    c.put(x, y, ch, st);
                }
                if ch != ' ' {
                    ix.cell.zerowidth().into_iter().flatten().for_each(|mark| c.join(x, y, *mark));
                }
            }
        });
        let (cx, cy) = (cursor.point.column.0 as i32, cursor.point.line.0 + offset);
        if cursor.shape != CursorShape::Hidden && !self.ended && (0..r.h).contains(&cy) {
            if focused {
                c.cursor = Some((r.x + cx, r.y + cy));
            } else {
                c.restyle(Rect::new(r.x + cx, r.y + cy, 1, 1), Style::new().bg(palette(8)));
            }
        }
        self.sync_bar();
        let total = self.history() + r.h as usize;
        self.bar.draw(c, Rect::new(r.right() - BAR_W, r.y, BAR_W, r.h), total, r.h as usize);
    }
    fn event(&mut self, ev: &Event, cx: &mut Cx) {
        match ev {
            Event::Key(k) => {
                let sh = k.mods.shift;
                match k.code {
                    KeyCode::Char('c' | 'C') if k.mods.ctrl && sh => return self.command(&Cmd("copy", 0), cx),
                    KeyCode::Char('v' | 'V') if k.mods.ctrl && sh => return self.command(&Cmd("paste", 0), cx),
                    KeyCode::PageUp if sh => return self.term.scroll_display(Scroll::PageUp),
                    KeyCode::PageDown if sh => return self.term.scroll_display(Scroll::PageDown),
                    _ if self.ended && self.hold => return cx.close(),
                    _ => {}
                }
                self.term.selection = None;
                self.term.scroll_display(Scroll::Bottom);
                self.send(encode(k, self.mode()));
            }
            Event::Paste(s) => self.paste(s),
            Event::Mouse(m) => self.mouse(m, cx),
        }
    }
    fn command(&mut self, cmd: &Cmd, cx: &mut Cx) {
        match cmd.0 {
            "copy" => {
                if let Some(s) = self.term.selection_to_string() {
                    cx.sys.clip.set_text(s);
                }
            }
            "paste" => {
                let s = cx.sys.clip.text();
                self.paste(&s);
            }
            "new" => cx.out.push(Action::Launch("terminal")),
            _ => {}
        }
    }
    fn wake(&mut self, cx: &mut Cx) {
        self.drain(cx.sys);
        if self.ended && !self.hold {
            cx.close();
        }
    }
    fn tick_every(&self) -> Option<Duration> {
        (!self.ended).then_some(Duration::from_millis(700))
    }
    fn tick(&mut self, cx: &mut Cx) {
        // A background job can keep the pseudo-terminal open after the shell
        // itself is gone.
        let gone = self
            .process
            .as_mut()
            .and_then(|p| p.child.as_mut())
            .is_some_and(|c| matches!(c.try_wait(), Ok(Some(_))));
        if gone {
            self.drain(cx.sys);
            self.finish();
            if !self.hold {
                cx.close();
            }
        }
    }
    fn can_close(&mut self, cx: &mut Cx) -> bool {
        if self.busy() {
            let q = "A program is still running in this window.\n\nClose it and end the program?";
            cx.dialog("close", MessageBox::confirm("Terminal", q));
            return false;
        }
        true
    }
    fn answer(&mut self, tag: &'static str, a: Answer, cx: &mut Cx) {
        if (tag, a) == ("close", Answer::Yes) {
            cx.close();
        }
    }
    fn unsaved(&self) -> Option<String> {
        self.busy().then(|| format!("Terminal: a running program ({})", self.title().trim_end_matches(" - Terminal")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::input::Mods;
    use std::time::Instant;

    fn screen(t: &mut Terminal, w: i32, h: i32) -> String {
        let mut c = Canvas::new(w, h, (8, 16));
        t.draw(&mut c, Rect::new(0, 0, w, h), true);
        (0..h)
            .map(|y| (0..w - BAR_W).map(|x| c.buf.content[c.index(x, y)].symbol().to_string()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Runs until the screen contains `want`, or fails after a few seconds.
    fn wait_for(t: &mut Terminal, sys: &mut Sys, want: &str) -> String {
        let end = Instant::now() + Duration::from_secs(8);
        loop {
            t.drain(sys);
            let s = screen(t, 60, 12);
            if s.contains(want) {
                return s;
            }
            assert!(Instant::now() < end, "no {want:?} in:\n{s}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn sh(script: &str, sys: &Sys) -> Terminal {
        let mut cmd = CommandBuilder::new("/bin/sh");
        cmd.args(["-c", script]);
        Terminal::start(cmd, "test".into(), true, sys)
    }

    #[test]
    fn runs_programs_and_reports_the_exit_code() {
        let mut sys = Sys::for_test("term-run");
        let mut t = sh("printf '\\033[1;31mred\\033[0m %s\\n' \"$TERM\"; exit 3", &sys);
        let s = wait_for(&mut t, &mut sys, "exit code 3");
        assert!(s.contains("red xterm-256color"), "{s}");
        assert!(t.ended && !t.busy());
    }

    #[test]
    fn never_waits_for_a_program_that_closed_its_terminal() {
        let mut sys = Sys::for_test("term-closed");
        let mut t = sh("exec </dev/null >/dev/null 2>&1; sleep 1.5; exit 4", &sys);
        let start = Instant::now();
        let mut slowest = Duration::ZERO;
        while !t.ended && start.elapsed() < Duration::from_secs(8) {
            let one = Instant::now();
            t.drain(&mut sys);
            t.tick(&mut Cx { sys: &mut sys, win: 1, area: Rect::default(), out: &mut Vec::new() });
            slowest = slowest.max(one.elapsed());
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(slowest < Duration::from_millis(700), "stood still for {slowest:?}");
        assert!(start.elapsed() > Duration::from_secs(1));
        wait_for(&mut t, &mut sys, "exit code 4");
    }

    #[test]
    fn passes_keys_and_window_size() {
        let mut sys = Sys::for_test("term-keys");
        let mut t = sh("read x; echo got:$x; stty size; read y", &sys);
        screen(&mut t, 60, 12);
        t.send(encode(&Key::plain(KeyCode::Char('h')), TermMode::empty()));
        t.send(encode(&Key::plain(KeyCode::Char('é')), TermMode::empty()));
        t.send(encode(&Key::plain(KeyCode::Enter), TermMode::empty()));
        let s = wait_for(&mut t, &mut sys, "12 58");
        assert!(s.contains("got:hé"), "{s}");
        assert!(t.busy());
    }

    #[test]
    fn heavy_output_keeps_scrollback_and_stays_responsive() {
        let mut sys = Sys::for_test("term-flood");
        let mut t = sh("i=0; while [ $i -lt 3000 ]; do echo line$i; i=$((i+1)); done; echo done", &sys);
        wait_for(&mut t, &mut sys, "done");
        assert!(t.history() > 2900);
        t.term.scroll_display(Scroll::Top);
        assert!(screen(&mut t, 60, 12).starts_with("line0 "));
    }

    #[test]
    fn a_finished_program_can_still_be_read_and_copied() {
        let mut sys = Sys::for_test("term-finished");
        let mut t = sh("printf 'cafe\\314\\201 e\\314\\201nd\\n'", &sys);
        let s = wait_for(&mut t, &mut sys, "Press any key");
        assert!(s.contains("cafe\u{301} e\u{301}nd"), "{s}");
        t.term.selection = Some(Selection::new(SelectionType::Lines, Point::new(Line(0), Column(0)), Side::Left));
        let mut press = |code, mods| {
            let mut out = Vec::new();
            t.event(&Event::Key(Key::new(code, mods)), &mut Cx { sys: &mut sys, win: 1, area: Rect::default(), out: &mut out });
            matches!(out[..], [Action::Close(1)])
        };
        let shift = Mods { shift: true, ..Mods::NONE };
        assert!(!press(KeyCode::Char('c'), Mods { ctrl: true, ..shift }) && !press(KeyCode::PageUp, shift));
        assert!(press(KeyCode::Char('x'), Mods::NONE));
        assert!(sys.clip.text().starts_with("cafe\u{301} "));
    }

    #[test]
    fn missing_programs_show_an_error() {
        let sys = Sys::for_test("term-missing");
        let mut t = Terminal::start(CommandBuilder::new("/no/such/program"), "x".into(), false, &sys);
        let s = screen(&mut t, COLS + BAR_W, ROWS);
        assert!(s.contains("Could not start"), "{s}");
        assert!(!t.busy());
    }

    #[test]
    fn key_encoding() {
        let m = |shift, alt, ctrl| Mods { shift, alt, ctrl, sup: false };
        let e = |code, mods| encode(&Key::new(code, mods), TermMode::empty());
        assert_eq!(e(KeyCode::Up, Mods::NONE), b"\x1b[A");
        assert_eq!(encode(&Key::plain(KeyCode::Up), TermMode::APP_CURSOR), b"\x1bOA");
        assert_eq!(e(KeyCode::Right, m(false, false, true)), b"\x1b[1;5C");
        assert_eq!(e(KeyCode::Char('c'), m(false, false, true)), [3]);
        assert_eq!(e(KeyCode::Char('b'), m(false, true, false)), b"\x1bb");
        assert_eq!(e(KeyCode::F(5), Mods::NONE), b"\x1b[15~");
        assert_eq!(e(KeyCode::F(12), Mods::NONE), b"\x1b[24~");
        assert_eq!(e(KeyCode::Tab, m(true, false, false)), b"\x1b[Z");
        assert_eq!(e(KeyCode::Delete, Mods::NONE), b"\x1b[3~");
        assert_eq!(e(KeyCode::Char('c'), Mods { sup: true, ..Mods::NONE }), b"");
    }

    #[test]
    fn pasted_text_cannot_escape_bracketed_paste() {
        let mut sys = Sys::for_test("term-paste");
        let mut t = sh("printf '\\033[?2004h'; echo ready; cat -v", &sys);
        wait_for(&mut t, &mut sys, "ready");
        t.paste("a\x1b[201~b\n");
        t.send("\r");
        let s = wait_for(&mut t, &mut sys, "[201~b");
        // The marker inside the text lost its escape character, so the shell
        // does not take "b" for something typed.
        assert!(s.contains("a[201~b") && !s.contains("^[[201~b"), "{s}");
    }
}
