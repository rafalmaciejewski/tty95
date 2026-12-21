//! Reads the terminal's input stream with timeouts.

use super::input::{Input, Parser};
use std::time::Duration;

/// How long to wait after ESC before deciding it was the Escape key.
const ESC_WAIT: Duration = Duration::from_millis(30);

#[derive(Default)]
pub struct Reader {
    parser: Parser,
    pub closed: bool,
}

fn readable(timeout: Option<Duration>) -> bool {
    let mut p = libc::pollfd { fd: libc::STDIN_FILENO, events: libc::POLLIN, revents: 0 };
    let ms = timeout.map_or(-1, |t| t.as_millis().min(i32::MAX as u128) as i32);
    unsafe { libc::poll(&mut p, 1, ms) > 0 }
}

impl Reader {
    /// Waits for input and returns every event in it. Empty on timeout.
    pub fn read(&mut self, timeout: Option<Duration>) -> Vec<Input> {
        let mut out = Vec::new();
        if !readable(timeout) {
            return out;
        }
        loop {
            let mut buf = [0u8; 65536];
            let n = unsafe { libc::read(libc::STDIN_FILENO, buf.as_mut_ptr().cast(), buf.len()) };
            if n <= 0 {
                self.closed = true;
                return out;
            }
            self.parser.feed(&buf[..n as usize]);
            while let Some(ev) = self.parser.next(false) {
                out.push(ev);
            }
            if !self.parser.pending() {
                return out;
            }
            if !readable(Some(ESC_WAIT)) {
                while let Some(ev) = self.parser.next(true) {
                    out.push(ev);
                }
                return out;
            }
        }
    }
}
