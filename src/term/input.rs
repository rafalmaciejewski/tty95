//! Turns raw terminal bytes into keys, mouse events, pastes and query replies.
//!
//! We parse input ourselves because pixel mouse reports (mode 1016) and the
//! replies to the start-up capability queries both arrive on the same stream.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
    pub sup: bool,
}

impl Mods {
    pub const NONE: Mods = Mods { shift: false, alt: false, ctrl: false, sup: false };

    /// Decodes the xterm "1 + bitmask" modifier parameter.
    fn from_param(p: u32) -> Mods {
        let b = p.saturating_sub(1);
        Mods { shift: b & 1 != 0, alt: b & 2 != 0, ctrl: b & 4 != 0, sup: b & 8 != 0 }
    }

    pub fn param(self) -> u32 {
        1 + self.shift as u32 + 2 * self.alt as u32 + 4 * self.ctrl as u32 + 8 * self.sup as u32
    }

    pub fn is_plain(self) -> bool {
        !self.alt && !self.ctrl && !self.sup
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyCode {
    Char(char),
    Enter,
    Tab,
    Backspace,
    Esc,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    F(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    pub code: KeyCode,
    pub mods: Mods,
}

impl Key {
    #[cfg(test)]
    pub fn new(code: KeyCode, mods: Mods) -> Key {
        Key { code, mods }
    }
    pub fn plain(code: KeyCode) -> Key {
        Key { code, mods: Mods::NONE }
    }
    /// True for Ctrl+`c` (case-insensitive), without Alt.
    pub fn is_ctrl(&self, c: char) -> bool {
        self.mods.ctrl
            && !self.mods.alt
            && matches!(self.code, KeyCode::Char(k) if k.eq_ignore_ascii_case(&c))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseKind {
    Down(Button),
    Up(Button),
    Drag(Button),
    Move,
    /// Positive scrolls down.
    Wheel(i32),
}

/// Mouse report as sent by the terminal: zero-based cells, or zero-based
/// pixels when mode 1016 is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RawMouse {
    pub kind: MouseKind,
    pub x: i32,
    pub y: i32,
    pub mods: Mods,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    /// DA1: always sent last, so it marks the end of the start-up queries.
    DeviceAttributes(Vec<u32>),
    Version(String),
    /// (width, height)
    CellPixels(u32, u32),
    WindowPixels(u32, u32),
    /// (mode, state): state 1 or 2 means the mode is supported.
    Mode(u32, u32),
    KittyKeyboard,
    KittyGraphics(bool),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    Key(Key),
    Mouse(RawMouse),
    Paste(String),
    Focus(bool),
    Reply(Reply),
}

#[derive(Default)]
pub struct Parser {
    buf: Vec<u8>,
    paste: Option<Vec<u8>>,
}

enum Step {
    /// Consumed this many bytes and maybe produced an event.
    Done(usize, Option<Input>),
    /// Needs more bytes.
    More,
}

const PASTE_END: &[u8] = b"\x1b[201~";

impl Parser {
    pub fn feed(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// True when bytes are waiting that may be the start of a longer sequence.
    pub fn pending(&self) -> bool {
        !self.buf.is_empty()
    }

    /// Returns the next event. With `flush`, an incomplete sequence is taken at
    /// face value, so a lone ESC byte becomes the Escape key.
    pub fn next(&mut self, flush: bool) -> Option<Input> {
        loop {
            if self.paste.is_some() {
                return self.next_paste();
            }
            if self.buf.is_empty() {
                return None;
            }
            match parse(&self.buf) {
                Step::Done(n, ev) => {
                    self.buf.drain(..n);
                    match ev {
                        // Marker for the start of a bracketed paste.
                        Some(Input::Paste(_)) => self.paste = Some(Vec::new()),
                        Some(ev) => return Some(ev),
                        None => {}
                    }
                }
                Step::More if flush => {
                    let first = self.buf[0];
                    if first == 0x1b && self.buf.len() > 1 {
                        // Alt plus whatever follows, e.g. Alt+[ or Alt+O.
                        let rest = self.buf[1];
                        self.buf.clear();
                        if let Step::Done(_, Some(Input::Key(mut k))) = parse(&[rest]) {
                            k.mods.alt = true;
                            return Some(Input::Key(k));
                        }
                        return Some(Input::Key(Key::plain(KeyCode::Esc)));
                    }
                    self.buf.clear();
                    if first == 0x1b {
                        return Some(Input::Key(Key::plain(KeyCode::Esc)));
                    }
                }
                Step::More => return None,
            }
        }
    }

    fn next_paste(&mut self) -> Option<Input> {
        let acc = self.paste.as_mut()?;
        acc.append(&mut self.buf);
        let end = acc.windows(PASTE_END.len()).position(|w| w == PASTE_END)?;
        self.buf = acc.split_off(end + PASTE_END.len());
        acc.truncate(end);
        let text = String::from_utf8_lossy(acc).replace("\r\n", "\n").replace('\r', "\n");
        self.paste = None;
        Some(Input::Paste(text))
    }
}

fn key(code: KeyCode, mods: Mods) -> Option<Input> {
    Some(Input::Key(Key { code, mods }))
}

fn parse(b: &[u8]) -> Step {
    match b[0] {
        0x1b => parse_escape(b),
        c if c < 0x20 || c == 0x7f => Step::Done(1, control(c)),
        c if c < 0x80 => Step::Done(1, char_key(c as char)),
        c => {
            let len = match c {
                0xc0..=0xdf => 2,
                0xe0..=0xef => 3,
                0xf0..=0xf7 => 4,
                _ => return Step::Done(1, None),
            };
            if b.len() < len {
                return Step::More;
            }
            let ch = std::str::from_utf8(&b[..len]).ok().and_then(|s| s.chars().next());
            Step::Done(len, ch.and_then(char_key))
        }
    }
}

fn char_key(c: char) -> Option<Input> {
    key(KeyCode::Char(c), Mods { shift: c.is_uppercase(), ..Mods::NONE })
}

fn control(c: u8) -> Option<Input> {
    let ctrl = Mods { ctrl: true, ..Mods::NONE };
    match c {
        b'\r' | b'\n' => key(KeyCode::Enter, Mods::NONE),
        b'\t' => key(KeyCode::Tab, Mods::NONE),
        0x7f => key(KeyCode::Backspace, Mods::NONE),
        0x08 => key(KeyCode::Backspace, ctrl),
        0 => key(KeyCode::Char(' '), ctrl),
        1..=26 => key(KeyCode::Char((b'a' + c - 1) as char), ctrl),
        _ => key(KeyCode::Char((c + 0x40) as char), ctrl),
    }
}

fn parse_escape(b: &[u8]) -> Step {
    let Some(&second) = b.get(1) else { return Step::More };
    match second {
        b'[' => parse_csi(b),
        b'O' => {
            let Some(&f) = b.get(2) else { return Step::More };
            let code = match f {
                b'A' => KeyCode::Up,
                b'B' => KeyCode::Down,
                b'C' => KeyCode::Right,
                b'D' => KeyCode::Left,
                b'H' => KeyCode::Home,
                b'F' => KeyCode::End,
                b'M' => KeyCode::Enter,
                b'P'..=b'S' => KeyCode::F(f - b'P' + 1),
                _ => return Step::Done(3, None),
            };
            Step::Done(3, key(code, Mods::NONE))
        }
        b'P' | b'_' | b']' | b'^' | b'X' => parse_string(b, second),
        0x1b => match parse_escape(&b[1..]) {
            // ESC-prefixed sequence: Alt plus that key.
            Step::Done(n, Some(Input::Key(mut k))) => {
                k.mods.alt = true;
                Step::Done(n + 1, Some(Input::Key(k)))
            }
            Step::Done(n, ev) => Step::Done(n + 1, ev),
            Step::More => Step::More,
        },
        _ => match parse(&b[1..]) {
            Step::Done(n, Some(Input::Key(mut k))) => {
                k.mods.alt = true;
                Step::Done(n + 1, Some(Input::Key(k)))
            }
            Step::Done(n, _) => Step::Done(n + 1, None),
            Step::More => Step::More,
        },
    }
}

/// DCS, APC, OSC, PM and SOS strings, ended by ST (or BEL for OSC).
fn parse_string(b: &[u8], kind: u8) -> Step {
    let mut i = 2;
    while i < b.len() {
        let end = if b[i] == 0x07 && kind == b']' {
            Some(1)
        } else if b[i] == 0x1b && b.get(i + 1) == Some(&b'\\') {
            Some(2)
        } else {
            None
        };
        if let Some(n) = end {
            let body = String::from_utf8_lossy(&b[2..i]);
            let reply = match kind {
                b'P' => body.strip_prefix(">|").map(|v| Reply::Version(v.to_string())),
                b'_' => body.strip_prefix('G').map(|v| Reply::KittyGraphics(v.ends_with(";OK"))),
                _ => None,
            };
            return Step::Done(i + n, reply.map(Input::Reply));
        }
        i += 1;
    }
    // An unterminated string this long is not something we asked for.
    if b.len() > 65536 { Step::Done(b.len(), None) } else { Step::More }
}

fn parse_csi(b: &[u8]) -> Step {
    let mut i = 2;
    while i < b.len() && (0x20..=0x3f).contains(&b[i]) {
        i += 1;
    }
    let Some(&last) = b.get(i) else {
        return if b.len() > 256 { Step::Done(b.len(), None) } else { Step::More };
    };
    let n = i + 1;
    if !(0x40..=0x7e).contains(&last) {
        return Step::Done(n, None);
    }
    let body = std::str::from_utf8(&b[2..i]).unwrap_or("");
    Step::Done(n, csi_event(body, last))
}

fn csi_event(body: &str, last: u8) -> Option<Input> {
    let (prefix, rest) = match body.chars().next() {
        Some(c @ ('<' | '?' | '>' | '=')) => (Some(c), &body[1..]),
        _ => (None, body),
    };
    let nums = |s: &str| -> Vec<u32> {
        s.split(';').map(|p| p.split(':').next().unwrap_or("").parse().unwrap_or(0)).collect()
    };
    match (prefix, last) {
        (Some('<'), b'M' | b'm') => sgr_mouse(&nums(rest), last == b'm'),
        (Some('?'), b'c') => Some(Input::Reply(Reply::DeviceAttributes(nums(rest)))),
        (Some('?'), b'u') => Some(Input::Reply(Reply::KittyKeyboard)),
        (Some('?'), b'y') => {
            let p = nums(rest.trim_end_matches('$'));
            (p.len() == 2).then(|| Input::Reply(Reply::Mode(p[0], p[1])))
        }
        (None, b't') => {
            let p = nums(rest);
            match (p.first(), p.len()) {
                (Some(4), 3) => Some(Input::Reply(Reply::WindowPixels(p[2], p[1]))),
                (Some(6), 3) => Some(Input::Reply(Reply::CellPixels(p[2], p[1]))),
                _ => None,
            }
        }
        (None, b'I') => Some(Input::Focus(true)),
        (None, b'O') => Some(Input::Focus(false)),
        (None, b'Z') => key(KeyCode::Tab, Mods { shift: true, ..Mods::NONE }),
        (None, b'u') => csi_u(rest),
        (None, b'~') => {
            let p = nums(rest);
            let mods = Mods::from_param(p.get(1).copied().unwrap_or(1));
            let code = match p[0] {
                1 | 7 => KeyCode::Home,
                2 => KeyCode::Insert,
                3 => KeyCode::Delete,
                4 | 8 => KeyCode::End,
                5 => KeyCode::PageUp,
                6 => KeyCode::PageDown,
                n @ 11..=15 => KeyCode::F((n - 10) as u8),
                n @ 17..=21 => KeyCode::F((n - 11) as u8),
                n @ 23..=24 => KeyCode::F((n - 12) as u8),
                // modifyOtherKeys: CSI 27 ; mods ; code ~
                27 => return unicode_key(p.get(2).copied()?, mods),
                200 => return Some(Input::Paste(String::new())),
                _ => return None,
            };
            key(code, mods)
        }
        (None, f) => {
            let p = nums(rest);
            let mods = Mods::from_param(p.get(1).copied().unwrap_or(1));
            let code = match f {
                b'A' => KeyCode::Up,
                b'B' => KeyCode::Down,
                b'C' => KeyCode::Right,
                b'D' => KeyCode::Left,
                b'H' => KeyCode::Home,
                b'F' => KeyCode::End,
                b'P' | b'Q' | b'S' => KeyCode::F(f - b'P' + 1),
                _ => return None,
            };
            key(code, mods)
        }
        _ => None,
    }
}

/// Kitty keyboard protocol: CSI code[:shifted[:base]] ; mods[:event] ; text u
fn csi_u(body: &str) -> Option<Input> {
    let mut parts = body.split(';');
    let mut codes = parts.next()?.split(':');
    let code: u32 = codes.next()?.parse().ok()?;
    let shifted = codes.next().and_then(|s| s.parse().ok());
    let mut m = parts.next().unwrap_or("1").split(':');
    let mods = Mods::from_param(m.next().and_then(|v| v.parse().ok()).unwrap_or(1));
    if m.next() == Some("3") {
        return None; // key release
    }
    unicode_key(shifted.filter(|_| mods.shift).unwrap_or(code), mods)
}

fn unicode_key(code: u32, mods: Mods) -> Option<Input> {
    let k = match code {
        9 => KeyCode::Tab,
        13 | 57414 => KeyCode::Enter,
        27 => KeyCode::Esc,
        8 | 127 => KeyCode::Backspace,
        // Private-use codes: the keypad, then lone modifier keys and others.
        57399..=57408 => KeyCode::Char(char::from_digit(code - 57399, 10)?),
        57409 => KeyCode::Char('.'),
        57410 => KeyCode::Char('/'),
        57411 => KeyCode::Char('*'),
        57412 => KeyCode::Char('-'),
        57413 => KeyCode::Char('+'),
        57415 => KeyCode::Char('='),
        57416 => KeyCode::Char(','),
        57417 => KeyCode::Left,
        57418 => KeyCode::Right,
        57419 => KeyCode::Up,
        57420 => KeyCode::Down,
        57421 => KeyCode::PageUp,
        57422 => KeyCode::PageDown,
        57423 => KeyCode::Home,
        57424 => KeyCode::End,
        57425 => KeyCode::Insert,
        57426 => KeyCode::Delete,
        57344..=63743 => return None,
        c => {
            let ch = char::from_u32(c)?;
            // Without the shifted key, all we can do is make it a capital.
            KeyCode::Char(if mods.shift { ch.to_uppercase().next().unwrap_or(ch) } else { ch })
        }
    };
    key(k, mods)
}

fn sgr_mouse(p: &[u32], release: bool) -> Option<Input> {
    let [cb, x, y] = p else { return None };
    if cb & 256 != 0 {
        return None; // Kitty's "pointer left the window" report.
    }
    if cb & 128 != 0 {
        return None; // Extra buttons, such as back and forward.
    }
    let mods = Mods { shift: cb & 4 != 0, alt: cb & 8 != 0, ctrl: cb & 16 != 0, sup: false };
    let button = match cb & 3 {
        0 => Some(Button::Left),
        1 => Some(Button::Middle),
        2 => Some(Button::Right),
        _ => None,
    };
    let kind = if cb & 64 != 0 {
        match cb & 3 {
            0 => MouseKind::Wheel(-1),
            1 => MouseKind::Wheel(1),
            _ => return None,
        }
    } else if cb & 32 != 0 {
        button.map_or(MouseKind::Move, MouseKind::Drag)
    } else if release {
        MouseKind::Up(button?)
    } else {
        MouseKind::Down(button?)
    };
    Some(Input::Mouse(RawMouse { kind, x: *x as i32 - 1, y: *y as i32 - 1, mods }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(bytes: &[u8]) -> Vec<Input> {
        let mut p = Parser::default();
        p.feed(bytes);
        let mut out = Vec::new();
        while let Some(ev) = p.next(true) {
            out.push(ev);
        }
        out
    }

    fn k(code: KeyCode, mods: Mods) -> Input {
        Input::Key(Key { code, mods })
    }

    const ALT: Mods = Mods { alt: true, ..Mods::NONE };
    const CTRL: Mods = Mods { ctrl: true, ..Mods::NONE };
    const SHIFT: Mods = Mods { shift: true, ..Mods::NONE };

    #[test]
    fn plain_keys_and_utf8() {
        assert_eq!(all("aż".as_bytes()), vec![
            k(KeyCode::Char('a'), Mods::NONE),
            k(KeyCode::Char('ż'), Mods::NONE)
        ]);
        assert_eq!(all(b"\r\x7f\x13"), vec![
            k(KeyCode::Enter, Mods::NONE),
            k(KeyCode::Backspace, Mods::NONE),
            k(KeyCode::Char('s'), CTRL)
        ]);
    }

    #[test]
    fn alt_tab_in_both_encodings() {
        assert_eq!(all(b"\x1b\t"), vec![k(KeyCode::Tab, ALT)]);
        assert_eq!(all(b"\x1b[9;3u"), vec![k(KeyCode::Tab, ALT)]);
        assert_eq!(all(b"\x1b[27;3;9~"), vec![k(KeyCode::Tab, ALT)]);
    }

    #[test]
    fn kitty_keypad_and_shifted_keys() {
        let alt_shift = Mods { alt: true, ..SHIFT };
        assert_eq!(all(b"\x1b[57404u\x1b[57409u\x1b[57413u\x1b[57419u\x1b[57424;5u\x1b[57414u\x1b[57441;2u"), vec![
            k(KeyCode::Char('5'), Mods::NONE),
            k(KeyCode::Char('.'), Mods::NONE),
            k(KeyCode::Char('+'), Mods::NONE),
            k(KeyCode::Up, Mods::NONE),
            k(KeyCode::End, CTRL),
            k(KeyCode::Enter, Mods::NONE)
        ]);
        // Alt+Shift+. is Alt+>, and only the terminal knows the layout.
        assert_eq!(all(b"\x1b[46:62;4u\x1b[97:65;4u\x1b[97;4u\x1b[46:62;3u"), vec![
            k(KeyCode::Char('>'), alt_shift),
            k(KeyCode::Char('A'), alt_shift),
            k(KeyCode::Char('A'), alt_shift),
            k(KeyCode::Char('.'), ALT)
        ]);
    }

    #[test]
    fn function_and_arrow_keys() {
        assert_eq!(all(b"\x1b[17~\x1bOP\x1b[1;5C\x1b[Z"), vec![
            k(KeyCode::F(6), Mods::NONE),
            k(KeyCode::F(1), Mods::NONE),
            k(KeyCode::Right, CTRL),
            k(KeyCode::Tab, SHIFT)
        ]);
    }

    #[test]
    fn escape_waits_until_flushed() {
        let mut p = Parser::default();
        p.feed(b"\x1b");
        assert_eq!(p.next(false), None);
        assert!(p.pending());
        assert_eq!(p.next(true), Some(k(KeyCode::Esc, Mods::NONE)));
        p.feed(b"\x1b[");
        assert_eq!(p.next(false), None);
        p.feed(b"A");
        assert_eq!(p.next(false), Some(k(KeyCode::Up, Mods::NONE)));
    }

    #[test]
    fn mouse_reports() {
        let m = |kind, x, y, mods| Input::Mouse(RawMouse { kind, x, y, mods });
        assert_eq!(all(b"\x1b[<0;10;5M\x1b[<32;1200;700M\x1b[<0;10;5m\x1b[<65;1;1M\x1b[<35;3;4M"), vec![
            m(MouseKind::Down(Button::Left), 9, 4, Mods::NONE),
            m(MouseKind::Drag(Button::Left), 1199, 699, Mods::NONE),
            m(MouseKind::Up(Button::Left), 9, 4, Mods::NONE),
            m(MouseKind::Wheel(1), 0, 0, Mods::NONE),
            m(MouseKind::Move, 2, 3, Mods::NONE)
        ]);
        // Pixel reports may start at zero; that must not underflow.
        assert_eq!(all(b"\x1b[<2;0;0M"), vec![m(MouseKind::Down(Button::Right), -1, -1, Mods::NONE)]);
        assert_eq!(all(b"\x1b[<291;5;5M"), vec![]);
        // The back button is not the left button.
        assert_eq!(all(b"\x1b[<128;5;5M\x1b[<128;5;5m"), vec![]);
    }

    #[test]
    fn paste_split_across_reads() {
        let mut p = Parser::default();
        p.feed(b"\x1b[200~one\r\ntw");
        assert_eq!(p.next(false), None);
        p.feed(b"o\x1b[A\x1b[20");
        assert_eq!(p.next(false), None);
        p.feed(b"1~x");
        assert_eq!(p.next(false), Some(Input::Paste("one\ntwo\x1b[A".into())));
        assert_eq!(p.next(false), Some(k(KeyCode::Char('x'), Mods::NONE)));
    }

    #[test]
    fn replies_seen_in_real_terminals() {
        assert_eq!(
            all(b"\x1bP>|ghostty 1.4.0\x1b\\\x1b[6;37;17t\x1b[4;1295;1972t\x1b[?1016;2$y\x1b[?0u\x1b_Gi=31;OK\x1b\\\x1b[?62;22;52c"),
            vec![
                Input::Reply(Reply::Version("ghostty 1.4.0".into())),
                Input::Reply(Reply::CellPixels(17, 37)),
                Input::Reply(Reply::WindowPixels(1972, 1295)),
                Input::Reply(Reply::Mode(1016, 2)),
                Input::Reply(Reply::KittyKeyboard),
                Input::Reply(Reply::KittyGraphics(true)),
                Input::Reply(Reply::DeviceAttributes(vec![62, 22, 52])),
            ]
        );
    }
}
