//! Who uses the memory: a figure in the status bar, and the list a click on it opens: Litebrisk
//! IDE, its language servers, and the programs, terminals, consoles, kernels and debug sessions
//! started from it, each with the processes it started. A program can be stopped there, a server,
//! a console or a kernel restarted.
//!
//! The list is measured while it is open. The figure has no timer of its own: one measurement
//! follows some seconds after the window was drawn, so an idle window measures nothing.

use super::debug::DebugModel;
use super::{Tab, Workspace};
use crate::notebook_view::NotebookView;
use crate::theme::{ui_px, Theme};
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{div, px, Context, Entity, KeyDownEvent, Task, Window};
use i18n::{mark, tr, trf};
use keymap::Action;
use platform::process::{self, ProcessInfo};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

/// How often the open list is measured.
const LIST_EVERY: Duration = Duration::from_millis(1500);
/// From drawing the window to measuring for the figure.
const FIGURE_REST: Duration = Duration::from_secs(5);

/// The kinds of processes, in the order they are listed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Group {
    Servers,
    Runs,
    Debug,
    Consoles,
    Terminals,
}

impl Group {
    fn title(self) -> &'static str {
        match self {
            Group::Servers => mark("Language servers"),
            Group::Runs => mark("Programs"),
            Group::Debug => mark("Debug sessions"),
            Group::Consoles => mark("Consoles and kernels"),
            Group::Terminals => mark("Terminals"),
        }
    }
}

/// What can be done about a process. A terminal has nothing: its shell may hold work.
#[derive(Clone)]
enum Act {
    None,
    RestartServer(String),
    StopRun(u64),
    StopDebug(Entity<DebugModel>),
    RestartConsole,
    RestartKernel(Entity<NotebookView>),
}

impl Act {
    /// The button and what its tooltip warns of.
    fn label(&self) -> Option<(&'static str, &'static str)> {
        match self {
            Act::None => None,
            Act::RestartServer(_) => Some((tr("Restart"), tr("Start the server again: it reads the project from scratch"))),
            Act::StopRun(_) | Act::StopDebug(_) => Some((tr("Stop"), tr("Stop the program"))),
            Act::RestartConsole | Act::RestartKernel(_) => Some((tr("Restart"), tr("Start again: its variables are lost"))),
        }
    }
}

/// A process Litebrisk IDE started and knows the purpose of.
struct Source {
    group: Group,
    name: String,
    pid: u32,
    act: Act,
}

/// The working sets, in bytes, at one moment.
#[derive(Default, Debug, PartialEq)]
struct Usage {
    ide: u64,
    /// Of each source, with the processes it started.
    sources: Vec<u64>,
    /// The other processes started from here (git, ruff, a tunnel) by program: how many, and
    /// their memory. The biggest first.
    others: Vec<(String, usize, u64)>,
}

impl Usage {
    fn total(&self) -> u64 {
        self.ide + self.sources.iter().sum::<u64>() + self.others.iter().map(|o| o.2).sum::<u64>()
    }
}

/// `ours`: those of `all` that were started from here. Each process counts once.
fn usage(ide: u64, pids: &[u32], all: &[ProcessInfo], ours: &[ProcessInfo]) -> Usage {
    let mut left: HashMap<u32, &ProcessInfo> = ours.iter().map(|p| (p.pid, p)).collect();
    // A source that runs inside another one (a debugged program in a terminal) is its own row.
    let roots: HashSet<u32> = pids.iter().copied().collect();
    let sources = pids
        .iter()
        .map(|&pid| {
            let mut sum = 0;
            let mut next = vec![pid];
            while let Some(p) = next.pop() {
                let Some(info) = left.remove(&p) else { continue };
                sum += info.working_set;
                next.extend(all.iter().filter(|c| c.parent == p && !roots.contains(&c.pid)).map(|c| c.pid));
            }
            sum
        })
        .collect();
    let mut others: HashMap<&str, (usize, u64)> = HashMap::new();
    for p in left.values() {
        let o = others.entry(p.name.as_str()).or_default();
        *o = (o.0 + 1, o.1 + p.working_set);
    }
    let mut others: Vec<(String, usize, u64)> = others.into_iter().map(|(name, (n, m))| (name.to_string(), n, m)).collect();
    others.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
    Usage { ide, sources, others }
}

/// Measures now. Asks the system about every process, so not on the UI thread.
fn measure(pids: &[u32]) -> Usage {
    let all = process::processes();
    let ours = process::started_here(&all);
    usage(process::memory().map_or(0, |m| m.0), pids, &all, &ours)
}

/// "412 MB", "1.3 GB".
fn size(bytes: u64) -> String {
    let mb = bytes as f64 / (1u64 << 20) as f64;
    // From 999.5 on, whole megabytes would read "1000 MB".
    if mb >= 999.5 {
        format!("{:.1} GB", mb / 1024.)
    } else {
        format!("{mb:.0} MB")
    }
}

/// Whether the figure still tells the truth: small changes do not redraw the window.
fn still_right(shown: u64, now: u64) -> bool {
    shown.abs_diff(now) <= (shown / 20).max(16 << 20)
}

#[derive(Default)]
pub struct MemoryUse {
    /// The total the status bar shows; None before the first measurement and where the system
    /// does not tell.
    shown: Option<u64>,
    /// The measurement that follows the last drawing of the window.
    next: RefCell<Option<Task<()>>>,
    popup: Option<Popup>,
}

struct Popup {
    rows: Vec<Row>,
    /// None until the first measurement.
    usage: Option<Usage>,
    /// The process of the selected row, one with a button. Not its place in the list: the next
    /// row moves there when a program ends, and Enter must not stop that one.
    selected: Option<u32>,
    scroll: gpui::ScrollHandle,
    /// Measures until the list closes.
    _task: Task<()>,
}

/// A line of the list with its memory: the sources of the last measurement.
struct Row {
    group: Group,
    name: String,
    pid: u32,
    act: Act,
    memory: u64,
}

impl Workspace {
    fn memory_sources(&self, cx: &gpui::App) -> Vec<Source> {
        let mut out: Vec<Source> = Vec::new();
        for (key, name, pid) in self.lsp.servers.pids() {
            out.push(Source { group: Group::Servers, name: name.into(), pid, act: Act::RestartServer(key) });
        }
        if let Some(p) = &self.runs.panel {
            out.extend(p.read(cx).running_pids().into_iter().map(|(id, name, pid)| Source { group: Group::Runs, name, pid, act: Act::StopRun(id) }));
        }
        for d in self.debugs.list.iter().filter(|d| d.read(cx).is_live()) {
            let m = d.read(cx);
            if let Some(pid) = m.pid() {
                out.push(Source { group: Group::Debug, name: m.name.clone(), pid, act: Act::StopDebug(d.clone()) });
            }
        }
        if let Some(pid) = self.pyc.as_ref().and_then(|p| p.pid()) {
            out.push(Source { group: Group::Consoles, name: tr("Python Console").into(), pid, act: Act::RestartConsole });
        }
        for v in self.all_tabs().filter_map(|t| if let Tab::Notebook(v) = t { Some(v) } else { None }) {
            let n = v.read(cx);
            if let Some(pid) = n.kernel_pid() {
                let name = n.path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
                out.push(Source { group: Group::Consoles, name, pid, act: Act::RestartKernel(v.clone()) });
            }
        }
        if let Some(t) = &self.terminal {
            out.extend(t.read(cx).shell_pids().into_iter().map(|(name, pid)| Source { group: Group::Terminals, name, pid, act: Act::None }));
        }
        out
    }

    /// The figure for the status bar; drawing it also plans the next measurement.
    pub(super) fn memory_figure(&self, cx: &mut Context<Self>) -> Option<String> {
        if !settings::memory_figure() {
            return None;
        }
        let mut next = self.memory.next.borrow_mut();
        if next.is_none() && self.memory.popup.is_none() {
            *next = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(FIGURE_REST).await;
                let Ok(pids) = this.update(cx, |this, cx| this.memory_sources(cx).iter().map(|s| s.pid).collect::<Vec<_>>()) else { return };
                let total = cx.background_executor().spawn(async move { measure(&pids).total() }).await;
                let _ = this.update(cx, |this, cx| {
                    this.memory.next.take();
                    this.show_memory_total(total, cx);
                });
            }));
        }
        self.memory.shown.map(size)
    }

    fn show_memory_total(&mut self, total: u64, cx: &mut Context<Self>) {
        if total > 0 && !self.memory.shown.is_some_and(|s| still_right(s, total)) {
            self.memory.shown = Some(total);
            cx.notify();
        }
    }

    pub(super) fn memory_list_open(&self) -> bool {
        self.memory.popup.is_some()
    }

    pub(super) fn toggle_memory_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.memory.popup.is_some() {
            return self.close_memory_list(window, cx);
        }
        self.popup = None;
        let task = cx.spawn(async move |this, cx| loop {
            let Ok(sources) = this.update(cx, |this, cx| this.memory_sources(cx)) else { return };
            let pids: Vec<u32> = sources.iter().map(|s| s.pid).collect();
            let usage = cx.background_executor().spawn(async move { measure(&pids) }).await;
            let shown = this.update(cx, |this, cx| this.memory_measured(sources, usage, cx));
            if shown.is_err() {
                return;
            }
            cx.background_executor().timer(LIST_EVERY).await;
        });
        self.memory.popup = Some(Popup { rows: Vec::new(), usage: None, selected: None, scroll: Default::default(), _task: task });
        cx.notify();
    }

    fn memory_measured(&mut self, sources: Vec<Source>, usage: Usage, cx: &mut Context<Self>) {
        self.memory.shown = Some(usage.total()).filter(|&t| t > 0);
        let Some(p) = self.memory.popup.as_mut() else { return };
        p.rows = sources.into_iter().zip(&usage.sources).map(|(s, &memory)| Row { group: s.group, name: s.name, pid: s.pid, act: s.act, memory }).collect();
        p.usage = Some(usage);
        cx.notify();
    }

    fn close_memory_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.memory.popup.take().is_some() {
            self.focus_editor(window, cx);
            cx.notify();
        }
    }

    /// ↑/↓ go over the rows that have a button, Enter presses it, Escape closes the list.
    pub(super) fn memory_list_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.memory.popup.as_mut() else { return };
        let choices: Vec<u32> = p.rows.iter().filter(|r| r.act.label().is_some()).map(|r| r.pid).collect();
        let at = p.selected.and_then(|s| choices.iter().position(|&c| c == s));
        match e.keystroke.key.as_str() {
            "escape" => return self.close_memory_list(window, cx),
            "down" => p.selected = choices.get(at.map_or(0, |i| (i + 1).min(choices.len() - 1))).copied(),
            "up" => p.selected = choices.get(at.map_or(choices.len().saturating_sub(1), |i| i.saturating_sub(1))).copied(),
            "enter" => {
                if let Some(act) = p.selected.and_then(|pid| p.rows.iter().find(|r| r.pid == pid)).map(|r| r.act.clone()) {
                    self.memory_act(act, window, cx);
                }
            }
            _ => return,
        }
        cx.notify();
    }

    fn memory_act(&mut self, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            Act::None => {}
            Act::RestartServer(key) => self.restart_server(&key, cx),
            Act::StopRun(id) => self.services_stop(id, cx),
            Act::StopDebug(d) => self.stop_debug_session(&d, cx),
            Act::RestartConsole => self.python_console_action(Action::RerunPythonConsole, window, cx),
            Act::RestartKernel(v) => v.update(cx, |v, cx| v.restart(cx)),
        }
        cx.notify();
    }

    /// The list's rows with their megabytes (smoke tests).
    #[cfg(feature = "smoke")]
    pub(super) fn memory_rows(&self) -> Vec<(String, u64)> {
        let Some((p, u)) = self.memory.popup.as_ref().and_then(|p| Some((p, p.usage.as_ref()?))) else { return Vec::new() };
        let mut out = vec![("Litebrisk IDE".to_string(), u.ide >> 20)];
        out.extend(p.rows.iter().map(|r| (r.name.clone(), r.memory >> 20)));
        out.extend(u.others.iter().map(|(name, _, m)| (name.clone(), m >> 20)));
        out
    }

    pub(super) fn render_memory_list(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let p = self.memory.popup.as_ref()?;
        let line = |name: String, extra: Option<gpui::AnyElement>, memory: String| {
            div()
                .flex_shrink_0()
                .h(ui_px(26.))
                .px(px(14.))
                .flex()
                .items_center()
                .gap(px(10.))
                .child(div().flex_1().min_w_0().overflow_hidden().one_line().child(name))
                .children(extra)
                .child(div().flex_shrink_0().text_color(Theme::text_muted()).child(memory))
        };
        // The button's place, also where there is none: the figures stay in one column.
        let place = || div().flex_shrink_0().w(ui_px(70.)).flex().justify_end();
        let title = |t: &'static str| div().flex_shrink_0().px(px(14.)).pt(px(6.)).text_size(ui_px(11.)).text_color(Theme::text_dim()).child(tr(t));
        let mut list: Vec<gpui::AnyElement> = Vec::new();
        if let Some(u) = &p.usage {
            list.push(line("Litebrisk IDE".into(), None, size(u.ide)).child(place()).into_any_element());
            let mut group = None;
            for (i, r) in p.rows.iter().enumerate() {
                if group.replace(r.group) != Some(r.group) {
                    list.push(title(r.group.title()).into_any_element());
                }
                let button = r.act.label().map(|(label, tip)| {
                    let act = r.act.clone();
                    div()
                        .id(("memory-act", i))
                        .px(px(8.))
                        .py(px(1.))
                        .rounded(px(5.))
                        .cursor_pointer()
                        .text_color(Theme::accent())
                        .hover(|s| s.bg(Theme::press()))
                        .child(label)
                        .tooltip(move |_, cx| cx.new(|_| super::Tip(tip.into())).into())
                        .on_click(cx.listener(move |this, _, window, cx| this.memory_act(act.clone(), window, cx)))
                });
                let threads = if let Act::StopRun(id) = r.act { Some(id).filter(|id| self.can_show_threads(*id, cx)) } else { None };
                let threads = threads.map(|id| {
                    div()
                        .id(("memory-threads", i))
                        .flex_shrink_0()
                        .px(px(8.))
                        .py(px(1.))
                        .rounded(px(5.))
                        .cursor_pointer()
                        .text_color(Theme::accent())
                        .hover(|s| s.bg(Theme::press()))
                        .child(tr("Threads"))
                        .tooltip(move |_, cx| cx.new(|_| super::Tip(tr("What the program is doing now").into())).into())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.close_memory_list(window, cx);
                            this.show_threads_of(id, window, cx);
                        }))
                        .into_any_element()
                });
                let row = line(r.name.clone(), threads, size(r.memory)).when(p.selected == Some(r.pid), |d| d.bg(Theme::selection_row())).child(place().children(button));
                list.push(row.into_any_element());
            }
            if !u.others.is_empty() {
                list.push(title(mark("Other helpers")).into_any_element());
                list.extend(u.others.iter().map(|(name, n, memory)| {
                    let name = if *n > 1 { format!("{name} ×{n}") } else { name.clone() };
                    line(name, None, size(*memory)).child(place()).into_any_element()
                }));
            }
        }
        let total = match &p.usage {
            Some(u) => trf("{size} in all", &[("size", &size(u.total()))]),
            None => tr("Measuring…").into(),
        };
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .items_end()
                .justify_end()
                .pr(px(10.))
                .pb(ui_px(32.))
                .occlude()
                .child(
                    div()
                        .id("memory-list")
                        .on_mouse_down_out(cx.listener(|this, _, window, cx| this.close_memory_list(window, cx)))
                        .w(ui_px(400.))
                        .max_w(gpui::relative(0.95))
                        .max_h(gpui::relative(0.75))
                        .flex()
                        .flex_col()
                        .bg(Theme::panel())
                        .border_1()
                        .border_color(Theme::divider())
                        .rounded(px(10.))
                        .map(crate::ui_kit::floating)
                        .overflow_hidden()
                        .text_size(ui_px(13.))
                        .text_color(Theme::text())
                        .child(
                            div()
                                .flex_shrink_0()
                                .px(px(14.))
                                .py(px(8.))
                                .flex()
                                .border_b_1()
                                .border_color(Theme::divider())
                                .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(tr("Memory")))
                                .child(div().flex_1())
                                .child(div().text_color(Theme::text_muted()).child(total)),
                        )
                        .child(div().id("memory-rows").min_h_0().overflow_y_scroll().track_scroll(&p.scroll).py(px(4.)).flex().flex_col().children(list)),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(pid: u32, parent: u32, name: &str, mb: u64) -> ProcessInfo {
        ProcessInfo { pid, parent, name: name.into(), working_set: mb }
    }

    #[test]
    fn every_process_counts_once() {
        let ours = [
            process(10, 1, "ty.exe", 100),
            process(20, 1, "python.exe", 5),
            process(21, 20, "python.exe", 40),
            process(22, 21, "python.exe", 7),
            // A shell with a program that is a row of its own.
            process(30, 1, "pwsh.exe", 60),
            process(31, 30, "git.exe", 3),
            process(32, 30, "python.exe", 9),
            process(40, 1, "git.exe", 2),
            process(41, 1, "ruff.exe", 30),
            process(42, 1, "git.exe", 4),
        ];
        let mut all = ours.to_vec();
        // Its parent's number was once another process's: not started from here.
        all.push(process(90, 20, "explorer.exe", 1000));
        all.push(process(91, 7, "other.exe", 1000));
        let u = usage(500, &[10, 20, 30, 32, 77], &all, &ours);
        assert_eq!(u.sources, [100, 52, 63, 9, 0]);
        assert_eq!(u.others, [("ruff.exe".into(), 1, 30), ("git.exe".into(), 2, 6)]);
        assert_eq!(u.total(), 500 + ours.iter().map(|p| p.working_set).sum::<u64>());
        // A process that is its own parent, as pid 0 is on Windows.
        assert_eq!(usage(0, &[5], &[process(5, 5, "x", 1)], &[process(5, 5, "x", 1)]).sources, [1]);
        assert_eq!(usage(1, &[], &[], &[]), Usage { ide: 1, sources: vec![], others: vec![] });
    }

    #[test]
    fn figures() {
        let mb = |n: u64| n << 20;
        assert_eq!([0, mb(412), mb(999), mb(1000), mb(1331)].map(size), ["0 MB", "412 MB", "999 MB", "1.0 GB", "1.3 GB"]);
        assert!(still_right(mb(200), mb(216)) && !still_right(mb(200), mb(217)));
        assert!(still_right(mb(2000), mb(1900)) && !still_right(mb(2000), mb(1899)));
    }
}
