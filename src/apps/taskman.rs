//! Task Manager: real processes, with a way to end one.

use crate::app::{Answer, App, Cx, Event};
use crate::canvas::{Canvas, text_width};
use crate::dialogs::MessageBox;
use crate::files;
use crate::geom::Rect;
use crate::menu::{Cmd, Item, Menu, item, menu};
use crate::sys::Sys;
use crate::term::input::{Button, KeyCode, MouseKind};
use crate::ui::{BAR_W, Buttons, List, ListEvent};
use ratatui::style::Modifier;
use std::cmp::Ordering;
use std::time::Duration;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, Signal, System};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sort {
    Name,
    Pid,
    Cpu,
    Memory,
}

const COLUMNS: [(&str, Sort); 4] = [("Name", Sort::Name), ("PID", Sort::Pid), ("CPU", Sort::Cpu), ("Memory", Sort::Memory)];

#[derive(Clone, Debug, PartialEq)]
struct Proc {
    pid: u32,
    /// Start time, to tell a process from a later one with the same number.
    since: u64,
    name: String,
    cpu: f32,
    memory: u64,
}

pub struct TaskManager {
    system: System,
    procs: Vec<Proc>,
    sort: Sort,
    list: List,
    selected: Option<u32>,
    samples: u32,
    button: Buttons,
    ending: Option<(Proc, bool)>,
}

fn order(v: &mut [Proc], by: Sort) {
    v.sort_by(|a, b| {
        let first = match by {
            Sort::Name => Ordering::Equal,
            Sort::Pid => a.pid.cmp(&b.pid),
            Sort::Cpu => b.cpu.total_cmp(&a.cpu),
            Sort::Memory => b.memory.cmp(&a.memory),
        };
        first.then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())).then(a.pid.cmp(&b.pid))
    });
}

impl TaskManager {
    pub fn new() -> Result<TaskManager, String> {
        let mut t = TaskManager {
            system: System::new().map_err(|e| e.to_string())?,
            procs: Vec::new(),
            sort: Sort::Cpu,
            list: List::default(),
            selected: None,
            samples: 0,
            button: Buttons::new(&["&End Process"]),
            ending: None,
        };
        t.refresh();
        Ok(t)
    }

    fn refresh(&mut self) {
        self.system.refresh_cpu_usage();
        self.system.refresh_memory();
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_cpu().with_memory().without_tasks(),
        );
        self.samples += 1;
        // Per-process use counts one core as 100%; show it as a share of all.
        let cores = self.system.cpus().len().max(1) as f32;
        self.procs = self
            .system
            .processes()
            .values()
            .filter(|p| p.thread_kind().is_none())
            .map(|p| Proc {
                pid: p.pid().as_u32(),
                since: p.start_time(),
                name: p.name().to_string_lossy().chars().filter(|c| !c.is_control()).collect(),
                cpu: p.cpu_usage() / cores,
                memory: p.memory(),
            })
            .collect();
        self.sorted();
    }

    fn sorted(&mut self) {
        order(&mut self.procs, self.sort);
        // Once the user picked a process, follow it while rows move about.
        if let Some(i) = self.procs.iter().position(|p| Some(p.pid) == self.selected) {
            self.list.sel = i;
        } else {
            self.selected = None;
        }
    }

    fn rows(w: i32, h: i32) -> Rect {
        Rect::new(1, 2, w - 2, (h - 6).max(1))
    }

    /// Left edges of the columns.
    fn columns(w: i32) -> [i32; 4] {
        let right = w - 1 - BAR_W;
        [2, right - 27, right - 18, right - 10]
    }

    fn ask(&mut self, force: bool, cx: &mut Cx) {
        let Some(p) = self.procs.get(self.list.sel).cloned() else { return };
        if p.pid == std::process::id() {
            return cx.error("Task Manager", "This is tty95 itself.\nTo leave, use Shut Down in the Start menu.");
        }
        let how = if force { "It gets no chance to save its work." } else { "It is asked to quit. Unsaved work may be lost." };
        let q = format!("End {} (PID {})?\n\n{how}", p.name, p.pid);
        self.ending = Some((p, force));
        cx.dialog("end", MessageBox::confirm("End Process", &q));
    }

    fn end(&mut self, cx: &mut Cx) {
        let Some((p, force)) = self.ending.take() else { return };
        self.refresh();
        let target = self.system.process(Pid::from_u32(p.pid)).filter(|q| q.start_time() == p.since);
        let Some(target) = target else {
            return cx.dialog("", MessageBox::info("End Process", &format!("{} has already ended.", p.name)));
        };
        let signal = if force { Signal::Kill } else { Signal::Term };
        if !target.kill_with(signal).unwrap_or(false) {
            cx.error("End Process", &format!("{} could not be ended.\nIt probably belongs to another user.", p.name));
        }
    }
}

impl App for TaskManager {
    fn title(&self) -> String {
        "Task Manager".into()
    }
    fn icon(&self) -> &'static str {
        "monitor"
    }
    fn size(&self, _: &Sys) -> (i32, i32) {
        (64, 20)
    }
    fn min_size(&self) -> (i32, i32) {
        (46, 10)
    }
    fn menu(&self) -> Vec<Menu> {
        vec![
            menu("&File", vec![item("E&xit", "exit")]),
            menu("&Process", vec![
                item("&End", "end").keys("Del"),
                item("&Force to End", "force"),
                Item::Sep,
                item("&Refresh", "refresh").keys("F5"),
            ]),
            menu("&Sort", COLUMNS.iter().enumerate().map(|(i, (n, s))| item(format!("By &{n}"), "sort").arg(i).radio(*s == self.sort)).collect()),
        ]
    }
    fn status(&self) -> Option<String> {
        Some(format!(
            " Processes: {}   CPU: {:.0}%   Memory: {} of {}",
            self.procs.len(),
            self.system.global_cpu_usage(),
            files::size_text(self.system.used_memory()),
            files::size_text(self.system.total_memory()),
        ))
    }
    fn draw(&mut self, c: &mut Canvas, r: Rect, focused: bool) {
        let t = c.theme;
        c.fill(r, t.face());
        let cols = Self::columns(r.w);
        let q = Self::rows(r.w, r.h);
        let procs = &self.procs;
        let samples = self.samples;
        self.list.draw(c, Rect::new(r.x + q.x, r.y + q.y, q.w, q.h), procs.len(), focused, |c, i, rr, on| {
            let p = &procs[i];
            let st = match (on, focused) {
                (true, true) => t.selected(),
                (true, false) => t.face(),
                _ => t.field(),
            };
            c.text_in(r.x + cols[0], rr.y, cols[1] - cols[0] - 1, &p.name, st);
            c.text(r.x + cols[1], rr.y, &p.pid.to_string(), st);
            let cpu = if samples < 2 { "-".into() } else { format!("{:.1}%", p.cpu) };
            c.text(r.x + cols[2] + 6 - text_width(&cpu), rr.y, &cpu, st);
            let mem = files::size_text(p.memory);
            c.text(r.x + cols[3] + 9 - text_width(&mem), rr.y, &mem, st);
        });
        for ((name, s), x) in COLUMNS.iter().zip(cols) {
            let st = if *s == self.sort { t.face().add_modifier(Modifier::BOLD) } else { t.face() };
            c.text(r.x + x, r.y, name, st);
            if *s == self.sort {
                c.text(r.x + x + text_width(name), r.y, if matches!(s, Sort::Cpu | Sort::Memory) { "▾" } else { "▴" }, st);
            }
        }
        self.button.draw(c, r.right() - 2 - self.button.width(), r.bottom() - 2, false, false);
    }
    fn event(&mut self, ev: &Event, cx: &mut Cx) {
        let q = Self::rows(cx.area.w, cx.area.h);
        let before = self.list.sel;
        match ev {
            Event::Key(k) => match k.code {
                KeyCode::Delete => self.ask(false, cx),
                KeyCode::F(5) => self.refresh(),
                KeyCode::Char(ch) if k.mods.is_plain() && !self.procs.is_empty() => {
                    let n = self.procs.len();
                    let want = ch.to_lowercase().to_string();
                    if let Some(i) = (1..=n).map(|d| (self.list.sel + d) % n).find(|i| self.procs[*i].name.to_lowercase().starts_with(&want)) {
                        self.list.sel = i;
                        self.list.bar.reveal(i, q.h as usize);
                    }
                }
                _ => {
                    self.list.key(k, self.procs.len(), q.h as usize);
                }
            },
            Event::Mouse(m) => {
                if self.button.mouse(m.kind, cx.area.x + m.x, cx.area.y + m.y).is_some() {
                    return self.ask(false, cx);
                }
                if m.kind == MouseKind::Down(Button::Left) && m.y == 0 {
                    if let Some(i) = Self::columns(cx.area.w).iter().rposition(|x| m.x >= *x) {
                        self.command(&Cmd("sort", i), cx);
                    }
                    return;
                }
                let hit = self.list.mouse(m, q, self.procs.len());
                if hit == ListEvent::Moved && m.kind == MouseKind::Down(Button::Right) {
                    self.selected = self.procs.get(self.list.sel).map(|p| p.pid);
                    return cx.popup(m.x, m.y, vec![item("&End", "end"), item("&Force to End", "force")]);
                }
            }
            Event::Paste(_) => {}
        }
        let clicked = matches!(ev, Event::Mouse(m) if matches!(m.kind, MouseKind::Down(_)) && q.contains(m.x, m.y));
        if clicked || self.list.sel != before {
            self.selected = self.procs.get(self.list.sel).map(|p| p.pid);
        }
    }
    fn command(&mut self, cmd: &Cmd, cx: &mut Cx) {
        match cmd.0 {
            "exit" => cx.close(),
            "end" => self.ask(false, cx),
            "force" => self.ask(true, cx),
            "refresh" => self.refresh(),
            "sort" => {
                self.sort = COLUMNS[cmd.1.min(3)].1;
                self.selected = None;
                self.list = List::default();
                self.sorted();
            }
            _ => {}
        }
    }
    fn answer(&mut self, tag: &'static str, a: Answer, cx: &mut Cx) {
        match (tag, a) {
            ("end", Answer::Yes) => self.end(cx),
            ("end", _) => self.ending = None,
            _ => {}
        }
    }
    fn tick_every(&self) -> Option<Duration> {
        // CPU use needs two samples, so take the second one soon.
        Some(Duration::from_millis(if self.samples < 2 { 400 } else { 2000 }))
    }
    fn tick(&mut self, _: &mut Cx) {
        self.refresh();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Action;

    fn proc(pid: u32, name: &str, cpu: f32, memory: u64) -> Proc {
        Proc { pid, since: 0, name: name.into(), cpu, memory }
    }

    #[test]
    fn sorts_by_each_column() {
        let mut v = vec![proc(3, "b", 1.0, 5), proc(1, "C", 9.0, 1), proc(2, "a", 1.0, 9)];
        let ids = |v: &[Proc]| v.iter().map(|p| p.pid).collect::<Vec<_>>();
        order(&mut v, Sort::Name);
        assert_eq!(ids(&v), [2, 3, 1]);
        order(&mut v, Sort::Pid);
        assert_eq!(ids(&v), [1, 2, 3]);
        order(&mut v, Sort::Cpu);
        assert_eq!(ids(&v), [1, 2, 3]);
        order(&mut v, Sort::Memory);
        assert_eq!(ids(&v), [2, 3, 1]);
    }

    #[test]
    fn ends_only_the_process_that_was_confirmed() {
        let mut sys = Sys::for_test("taskman");
        // Our own child, so nothing else on this computer is at risk.
        let mut child = std::process::Command::new("/bin/sleep").arg("60").spawn().unwrap();
        let mut t = TaskManager::new().unwrap();
        let i = t.procs.iter().position(|p| p.pid == child.id()).expect("child is listed");
        let mut out = Vec::new();
        let mut cx = Cx { sys: &mut sys, win: 1, area: Rect::new(0, 0, 64, 20), out: &mut out };
        t.list.sel = i;
        t.ask(false, &mut cx);
        // A different process that happens to have the same number is safe.
        t.ending.as_mut().unwrap().0.since += 1;
        t.answer("end", Answer::Yes, &mut cx);
        assert!(child.try_wait().unwrap().is_none());
        t.list.sel = t.procs.iter().position(|p| p.pid == child.id()).unwrap();
        t.ask(false, &mut cx);
        t.answer("end", Answer::No, &mut cx);
        assert!(child.try_wait().unwrap().is_none() && t.ending.is_none());
        t.ask(false, &mut cx);
        t.answer("end", Answer::Yes, &mut cx);
        let status = child.wait().unwrap();
        assert!(!status.success());
        // Our own process is refused.
        t.list.sel = t.procs.iter().position(|p| p.pid == std::process::id()).unwrap();
        out.clear();
        let mut cx = Cx { sys: &mut sys, win: 1, area: Rect::new(0, 0, 64, 20), out: &mut out };
        t.ask(true, &mut cx);
        assert!(t.ending.is_none() && matches!(out[..], [Action::Dialog { tag: "", .. }]));
    }
}
