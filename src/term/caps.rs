//! Finds out what the terminal can do by asking it.

use super::gfx::Protocol;
use super::input::{Input, Reply};
use super::reader::Reader;
use std::io::Write;
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct Caps {
    pub name: String,
    pub graphics: Protocol,
    pub truecolor: bool,
    /// Cell size in pixels, if the terminal told us.
    pub cell: Option<(u32, u32)>,
    pub pixel_mouse: bool,
    pub sync: bool,
    pub kitty_keyboard: bool,
}

impl Caps {
    pub fn is_wezterm(&self) -> bool {
        self.name.starts_with("WezTerm")
    }
}

/// Asks everything at once. DA1 goes last: every terminal answers it, so its
/// reply means no more answers are coming.
pub fn detect(reader: &mut Reader, forced: Option<Protocol>) -> Caps {
    let env = |k: &str| std::env::var(k).unwrap_or_default();
    let term_program = env("TERM_PROGRAM");
    let apple = term_program == "Apple_Terminal";
    let mut q = String::from("\x1b[>0q\x1b[16t\x1b[14t\x1b[?1016$p\x1b[?2026$p\x1b[?u");
    if !apple {
        q.push_str("\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\");
    }
    q.push_str("\x1b[c");
    let mut out = std::io::stdout();
    let _ = out.write_all(q.as_bytes());
    let _ = out.flush();

    let mut caps = Caps {
        name: String::new(),
        graphics: Protocol::Blocks,
        truecolor: matches!(env("COLORTERM").as_str(), "truecolor" | "24bit"),
        cell: None,
        pixel_mouse: false,
        sync: false,
        kitty_keyboard: false,
    };
    let (mut kitty, mut sixel, mut window) = (false, false, None);
    let deadline = Instant::now() + Duration::from_millis(1500);
    'wait: while Instant::now() < deadline {
        for ev in reader.read(Some(deadline.saturating_duration_since(Instant::now()))) {
            let Input::Reply(r) = ev else { continue };
            match r {
                Reply::Version(v) => caps.name = v,
                Reply::CellPixels(w, h) if w > 0 && h > 0 => caps.cell = Some((w, h)),
                Reply::CellPixels(..) => {}
                Reply::WindowPixels(w, h) => window = Some((w, h)),
                Reply::Mode(1016, s) => caps.pixel_mouse = s == 1 || s == 2,
                Reply::Mode(2026, s) => caps.sync = s == 1 || s == 2,
                Reply::Mode(..) => {}
                Reply::KittyKeyboard => caps.kitty_keyboard = true,
                Reply::KittyGraphics(ok) => kitty = ok,
                Reply::DeviceAttributes(a) => {
                    sixel = a.contains(&4);
                    break 'wait;
                }
            }
        }
    }
    if caps.cell.is_none()
        && let (Some((w, h)), Ok((cols, rows))) = (window, crossterm::terminal::size())
        && cols > 0
        && rows > 0
        && w >= cols as u32
        && h >= rows as u32
    {
        caps.cell = Some((w / cols as u32, h / rows as u32));
    }
    if caps.name.is_empty() {
        caps.name = if term_program.is_empty() { env("TERM") } else { term_program.clone() };
    }
    let iterm = caps.name.starts_with("iTerm2") || term_program == "iTerm.app";
    caps.truecolor |= kitty || iterm;
    caps.graphics = match forced {
        Some(p) => p,
        // Without a cell size, pictures cannot be lined up with the text.
        None if caps.cell.is_none() => Protocol::Blocks,
        None if iterm => Protocol::Iterm,
        None if kitty => Protocol::Kitty,
        None if sixel => Protocol::Sixel,
        None => Protocol::Blocks,
    };
    caps
}
