//! The programs.

pub mod bin;
pub mod defrag;
pub mod display;
pub mod explorer;
pub mod minefield;
pub mod notepad;
pub mod paint;
pub mod run;
pub mod shutdown;
pub mod solitaire;
pub mod taskman;
pub mod terminal;

use crate::app::App;
use crate::dialogs::MessageBox;
use crate::sys::Sys;

/// A program that settings can name, for desktop icons and the Start menu.
pub struct Program {
    pub name: &'static str,
    /// "&" marks the shortcut letter in menus.
    pub label: &'static str,
    pub icon: &'static str,
}

const fn program(name: &'static str, label: &'static str, icon: &'static str) -> Program {
    Program { name, label, icon }
}

pub const PROGRAMS: &[Program] = &[
    program("computer", "My &Computer", "computer"),
    program("bin", "&Recycle Bin", "bin-empty"),
    program("web", "&Internet", "web"),
    program("terminal", "&Terminal", "terminal"),
    program("notepad", "&Notepad", "notepad"),
    program("paint", "&Paint", "paint"),
    program("minefield", "&Minefield", "mine"),
    program("solitaire", "&Solitaire", "cards"),
    program("defrag", "&Defrag", "defrag"),
    program("explorer", "&Explorer", "folder-open"),
    program("taskman", "Task &Manager", "monitor"),
    program("display", "&Display", "display"),
    program("config", "Settings &File", "text"),
    program("help", "H&elp", "question"),
    program("run", "&Run...", "run"),
    program("shutdown", "Sh&ut Down...", "shutdown"),
];

pub fn find(name: &str) -> Option<&'static Program> {
    PROGRAMS.iter().find(|p| p.name == name)
}

pub fn icon_of(name: &str) -> &'static str {
    find(name).map_or("program", |p| p.icon)
}

/// Starts a program by name.
pub fn create(name: &str, sys: &Sys) -> Option<Box<dyn App>> {
    Some(match name {
        "computer" => Box::new(explorer::Explorer::computer(sys)),
        "explorer" => Box::new(explorer::Explorer::new(&sys.paths.home, sys)),
        "bin" => Box::new(bin::Bin::new()),
        "terminal" => Box::new(terminal::Terminal::shell(sys)),
        "notepad" => Box::new(notepad::Notepad::new()),
        "paint" => Box::new(paint::Paint::new(sys)),
        "minefield" => Box::new(minefield::Minefield::new()),
        "solitaire" => Box::new(solitaire::Solitaire::new(sys)),
        "defrag" => Box::new(defrag::Defrag::new(sys)),
        "taskman" => match taskman::TaskManager::new() {
            Ok(t) => Box::new(t),
            Err(e) => Box::new(MessageBox::error("Task Manager", &format!("The list of processes cannot be read: {e}"))),
        },
        "display" => Box::new(display::Display::new(sys)),
        "run" => Box::new(run::Run::new()),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Cx, Event, Mouse};
    use crate::canvas::Canvas;
    use crate::geom::Rect;
    use crate::rng::Rng;
    use crate::term::input::{Button, Key, KeyCode, Mods, MouseKind};

    /// Random input must never crash a program. What the programs ask for
    /// (dialogs, menus, launching things) is thrown away, so nothing can be
    /// confirmed and no real file or process is touched.
    #[test]
    fn programs_survive_random_input_at_any_size() {
        std::thread::scope(|scope| {
            // Terminal is left out: it would start a real shell.
            for (n, p) in PROGRAMS.iter().enumerate().filter(|(_, p)| p.name != "terminal") {
                scope.spawn(move || {
                    let mut sys = Sys::for_test(&format!("fuzz-{}", p.name));
                    sys.coarse = n % 2 == 0;
                    let Some(mut app) = create(p.name, &sys) else { return };
                    let mut rng = Rng::new(n as u64);
                    for (w, h) in [app.size(&sys), app.min_size(), (3, 3), (0, 0)] {
                        let area = Rect::new(1, 1, w, h);
                        let mut c = Canvas::new(w + 2, h + 2, sys.cell);
                        c.coarse = sys.coarse;
                        for _ in 0..150 {
                            let (px, py) = (rng.below(w as usize * 8 + 30) as i32 - 15, rng.below(h as usize * 16 + 30) as i32 - 15);
                            let button = [Button::Left, Button::Left, Button::Right, Button::Middle][rng.below(4)];
                            let mods = Mods { shift: rng.below(4) == 0, ..Mods::NONE };
                            let kind = match rng.below(9) {
                                0 | 1 => Some(MouseKind::Down(button)),
                                2 | 3 => Some(MouseKind::Drag(button)),
                                4 => Some(MouseKind::Up(button)),
                                5 => Some(MouseKind::Wheel(1 - 2 * rng.below(2) as i32)),
                                _ => None,
                            };
                            let ev = match kind {
                                Some(kind) => {
                                    let (x, y) = (px.div_euclid(8), py.div_euclid(16));
                                    Event::Mouse(Mouse { kind, x, y, px, py, mods, clicks: 1 + rng.below(2) as u8 })
                                }
                                None => {
                                    use KeyCode::*;
                                    let k = [Up, Down, Left, Right, Home, End, PageUp, PageDown, Tab, Char(' '), Char('5'), Enter, Delete, Esc];
                                    Event::Key(Key::new(k[rng.below(k.len())], mods))
                                }
                            };
                            let mut out = Vec::new();
                            app.event(&ev, &mut Cx { sys: &mut sys, win: 1, area, out: &mut out });
                            if app.tick_every().is_some() && rng.below(30) == 0 {
                                app.tick(&mut Cx { sys: &mut sys, win: 1, area, out: &mut out });
                            }
                            app.menu();
                            app.status();
                            c.begin(w + 2, h + 2, sys.cell);
                            c.clipped(area, |c| app.draw(c, area, true));
                        }
                    }
                });
            }
        });
    }
}
