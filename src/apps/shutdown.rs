//! The Shut Down dialog.

use crate::app::{Answer, App, Cx, Event};
use crate::assets::{self, Look};
use crate::canvas::Canvas;
use crate::geom::Rect;
use crate::sys::Sys;
use crate::term::input::{Button, KeyCode, MouseKind};
use crate::ui::{self, Buttons};

pub struct ShutDown {
    restart: bool,
    buttons: Buttons,
}

impl ShutDown {
    pub fn new() -> ShutDown {
        ShutDown { restart: false, buttons: Buttons::new(&["OK", "Cancel"]) }
    }
    fn done(&self, i: usize, cx: &mut Cx) {
        cx.answer(match i {
            0 => Answer::Text(if self.restart { "restart" } else { "quit" }.into()),
            _ => Answer::Cancel,
        });
    }
}

impl App for ShutDown {
    fn title(&self) -> String {
        "Shut Down tty95".into()
    }
    fn icon(&self) -> &'static str {
        "shutdown"
    }
    fn resizable(&self) -> bool {
        false
    }
    fn size(&self, _: &Sys) -> (i32, i32) {
        (48, 9)
    }
    fn draw(&mut self, c: &mut Canvas, r: Rect, focused: bool) {
        c.fill(r, c.theme.face());
        assets::draw_big(c, "shutdown", r.x + 3, r.y + 1, Look::Normal);
        c.text(r.x + 11, r.y + 1, "What do you want to do?", c.theme.face());
        ui::radio(c, r.x + 11, r.y + 3, !self.restart, "&Shut down", focused && !self.restart);
        ui::radio(c, r.x + 11, r.y + 4, self.restart, "&Restart tty95", focused && self.restart);
        self.buttons.draw(c, r.right() - 2 - self.buttons.width(), r.bottom() - 2, false, focused);
    }
    fn event(&mut self, ev: &Event, cx: &mut Cx) {
        match ev {
            Event::Key(k) => match k.code {
                KeyCode::Esc => cx.answer(Answer::Cancel),
                KeyCode::Up | KeyCode::Down => self.restart = !self.restart,
                KeyCode::Char('s') => self.restart = false,
                KeyCode::Char('r') => self.restart = true,
                _ => {
                    if let Some(i) = self.buttons.key(k) {
                        self.done(i, cx);
                    }
                }
            },
            Event::Mouse(m) => {
                if m.kind == MouseKind::Down(Button::Left) && (3..=4).contains(&m.y) && m.x >= 11 {
                    self.restart = m.y == 4;
                }
                if let Some(i) = self.buttons.mouse(m.kind, cx.area.x + m.x, cx.area.y + m.y) {
                    self.done(i, cx);
                }
            }
            Event::Paste(_) => {}
        }
    }
}
