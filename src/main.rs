mod app;
mod apps;
mod assets;
mod background;
mod canvas;
mod check;
mod config;
mod desktop;
mod dialogs;
mod fileops;
mod files;
mod geom;
mod menu;
mod rng;
mod savers;
mod shell;
mod splash;
mod surface;
mod sys;
mod term;
mod textarea;
mod theme;
mod ui;
mod wm;

use shell::{Exit, Shell};
use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};
use sys::{Msg, Sys};
use term::gfx::Protocol;
use term::reader::Reader;

const HELP: &str = "\
tty95 - a Windows 95 style desktop for your terminal

Usage: tty95 [options] [file or folder]

  --graphics MODE  how to draw pictures: auto, kitty, iterm, sixel or blocks
  --check          show what this terminal supports
  --version        print the version
  --help           print this text

Settings are kept in ~/.config/tty95/config.toml.
Best in Ghostty, Kitty or WezTerm.
";

struct Args {
    graphics: Option<Protocol>,
    check: Option<Option<Duration>>,
    open: Vec<PathBuf>,
}

fn parse_args(args: impl Iterator<Item = OsString>) -> Result<Option<Args>, String> {
    let mut out = Args { graphics: None, check: None, open: Vec::new() };
    let mut args = args.peekable();
    while let Some(a) = args.next() {
        // Not valid text: that can only be the name of a file.
        let Some(text) = a.to_str() else {
            out.open.push(std::path::absolute(&a).map_err(|e| e.to_string())?);
            continue;
        };
        match text {
            "-h" | "--help" => {
                print!("{HELP}");
                return Ok(None);
            }
            "-V" | "--version" => {
                println!("tty95 {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--check" => {
                let secs = args.peek().and_then(|s| s.to_str()?.parse().ok()).map(Duration::from_secs);
                if secs.is_some() {
                    args.next();
                }
                out.check = Some(secs);
            }
            "--graphics" => {
                out.graphics = match args.next().as_ref().map(|s| s.to_string_lossy()).as_deref() {
                    Some("auto") => None,
                    Some("kitty") => Some(Protocol::Kitty),
                    Some("iterm") => Some(Protocol::Iterm),
                    Some("sixel") => Some(Protocol::Sixel),
                    Some("blocks") => Some(Protocol::Blocks),
                    other => return Err(format!("unknown graphics mode: {}", other.unwrap_or("(missing)"))),
                }
            }
            s if s.starts_with('-') => return Err(format!("unknown option: {s}")),
            s => out.open.push(std::path::absolute(s).map_err(|e| e.to_string())?),
        }
    }
    Ok(Some(out))
}

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}

fn main() {
    let args = match parse_args(std::env::args_os().skip(1)) {
        Ok(Some(a)) => a,
        Ok(None) => return,
        Err(e) => {
            eprintln!("tty95: {e}\nTry tty95 --help.");
            std::process::exit(2);
        }
    };
    use std::io::IsTerminal;
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        eprintln!("tty95: needs to run in a terminal.");
        std::process::exit(1);
    }
    for s in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT] {
        let handler: extern "C" fn(libc::c_int) = on_signal;
        unsafe { libc::signal(s, handler as libc::sighandler_t) };
    }
    let result = run(args);
    term::restore();
    if let Err(e) = result {
        eprintln!("tty95: {e}");
        std::process::exit(1);
    }
}

fn run(args: Args) -> io::Result<()> {
    let mut reader = Reader::default();
    let mut terminal = term::Terminal::start(&mut reader, args.graphics)?;
    if let Some(limit) = args.check {
        return check::run(&mut reader, &mut terminal, limit);
    }
    let (tx, rx) = channel();
    let input = tx.clone();
    std::thread::spawn(move || {
        loop {
            for ev in reader.read(None) {
                if input.send(Msg::Input(ev)).is_err() {
                    return;
                }
            }
            if reader.closed {
                let _ = input.send(Msg::Closed);
                return;
            }
        }
    });

    let pixel_mouse = terminal.caps.pixel_mouse && terminal.caps.cell.is_some();
    let (w, h, cell) = terminal.size();
    let mut canvas = canvas::Canvas::new(w, h, cell);
    let mut open = args.open;
    loop {
        let mut sys = Sys::system(tx.clone());
        sys.coarse = terminal.caps.graphics == Protocol::Blocks;
        let mut shell = Shell::new(sys, pixel_mouse, Instant::now());
        let (w, h, cell) = terminal.size();
        shell.resize(w, h, cell);
        if open.is_empty() {
            shell.start_splash(Instant::now());
        }
        for p in open.drain(..) {
            shell.open_path(&p);
        }
        while shell.exit.is_none() && !STOP.load(Ordering::SeqCst) {
            let (w, h, cell) = terminal.size();
            shell.resize(w, h, cell);
            let wait = shell.tick(Instant::now());
            if shell.dirty {
                shell.dirty = false;
                canvas.begin(w, h, cell);
                shell.draw(&mut canvas);
                terminal.draw(&mut canvas)?;
            }
            // Wake now and then to notice a resized terminal window.
            match rx.recv_timeout(wait.min(Duration::from_millis(100))) {
                Ok(first) => {
                    // Handle everything that is waiting before drawing again,
                    // but not what arrives meanwhile: busy Terminal windows
                    // would keep this going for ever.
                    let waiting: Vec<Msg> = std::iter::once(first).chain(rx.try_iter()).collect();
                    for msg in waiting {
                        match msg {
                            Msg::Input(ev) => shell.input(ev, Instant::now()),
                            Msg::Wake => shell.wake(),
                            Msg::Closed => return Ok(()),
                        }
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
        }
        if shell.exit != Some(Exit::Restart) {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStringExt;

    #[test]
    fn arguments() {
        let parse = |a: &[&[u8]]| parse_args(a.iter().map(|b| OsString::from_vec(b.to_vec())));
        let a = parse(&[b"--check", b"5", b"--graphics", b"sixel", b"/a b", b"/caf\xe9"]).unwrap().unwrap();
        assert_eq!((a.check, a.graphics), (Some(Some(Duration::from_secs(5))), Some(Protocol::Sixel)));
        // File names need not be valid text.
        assert_eq!(a.open, [PathBuf::from("/a b"), PathBuf::from(OsString::from_vec(b"/caf\xe9".to_vec()))]);
        assert!(parse(&[b"--nope"]).is_err() && parse(&[b"--graphics"]).is_err() && parse(&[b"--graphics", b"x"]).is_err());
    }
}
