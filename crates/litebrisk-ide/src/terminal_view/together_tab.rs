//! The common log of a Compound: a Run tab without a process of its own that shows the
//! output of all its programs, a colour for each, with a button for every program above it:
//! show or hide its lines, start it again, stop it. The programs keep their own tabs.

use super::{RunEvent, Tab, TerminalPanel};
use crate::theme::{ui_px, Theme};
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{div, px, AnyElement, Context, Hsla};
use i18n::{tr, trf};
use run::together::{Board, COLORS};
use run::RunConfig;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use terminal::{Sink, Tap, TermEvent};

/// The programs of a common log and what it shows.
pub(super) struct Common {
    programs: Vec<String>,
    /// What each is waited for, while it is.
    waits: Vec<Option<String>>,
    /// How each ended last: its own tab may be taken by another run since.
    ended: Vec<Option<Option<i32>>>,
    board: Arc<Mutex<Board>>,
    sink: Sink,
    began: Instant,
    /// Programs are still to be started.
    pending: bool,
}

/// Where the program of a common log is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProgramState {
    /// Its turn has not come.
    NotStarted,
    Running,
    /// With this exit code; `None` when it was stopped.
    Ended(Option<i32>),
}

/// The board's lock: a panic while it was held loses a line at most.
fn lock(b: &Mutex<Board>) -> std::sync::MutexGuard<'_, Board> {
    b.lock().unwrap_or_else(|e| e.into_inner())
}

impl Common {
    /// Under the board's lock, so lines keep their order.
    fn write(&self, make: impl FnOnce(&mut Board) -> String) {
        let mut b = lock(&self.board);
        let text = make(&mut b);
        self.sink.write(text.as_bytes());
    }

    fn redraw(&self, change: impl FnOnce(&mut Board)) {
        self.write(|b| {
            change(b);
            format!("\x1b[0m\x1b[2J\x1b[3J\x1b[H{}", b.all())
        });
    }
}

fn color(i: usize) -> Hsla {
    gpui::rgb(themes::active().ansi[COLORS[i % COLORS.len()] as usize]).into()
}

impl TerminalPanel {
    /// Opens the common log of the Compound `cfg`, in place of its last one, and returns its
    /// tab. The programs that start from now on write into it.
    pub fn open_common(&mut self, cfg: RunConfig, programs: Vec<String>) -> u64 {
        let (mut tab, mut run) = self.offline_tab(cfg.name.clone(), cfg.kind, "");
        let id = tab.id;
        let n = programs.len();
        let sink = tab.session.sink();
        run.common = Some(Common { board: Arc::new(Mutex::new(Board::new(&programs))), programs, waits: vec![None; n], ended: vec![None; n], sink, began: Instant::now(), pending: true });
        (run.running, run.ended) = (true, None);
        run.cfg = cfg;
        let name = run.name.clone();
        tab.run = Some(run);
        match self.tabs.iter().position(|t| t.run.as_ref().is_some_and(|r| r.common.is_some() && r.name == name)) {
            Some(i) => {
                self.tabs[i] = tab;
                self.active = i;
            }
            None => {
                self.tabs.push(tab);
                self.active = self.tabs.len() - 1;
                self.trim_run_tabs();
            }
        }
        id
    }

    fn common(&self, id: u64) -> Option<&Common> {
        self.tabs.iter().find(|t| t.id == id)?.run.as_ref()?.common.as_ref()
    }

    fn common_mut(&mut self, id: u64) -> Option<&mut Common> {
        self.tabs.iter_mut().find(|t| t.id == id)?.run.as_mut()?.common.as_mut()
    }

    /// The newest common log that shows the configuration `name`: its tab, the program's place.
    fn common_with(&self, name: &str) -> Option<(u64, usize, &Common)> {
        let logs = self.tabs.iter().filter_map(|t| Some((t.id, t.run.as_ref()?.common.as_ref()?)));
        logs.filter_map(|(id, c)| Some((id, c.programs.iter().position(|p| p == name)?, c))).max_by_key(|(_, _, c)| c.began)
    }

    /// What copies the output of a new run of `name` into the common log it belongs to.
    /// `terminal`: the run has a console of its own, which cannot be copied line by line.
    pub(super) fn common_tap(&self, name: &str, terminal: bool) -> Option<Tap> {
        let (id, i, c) = self.common_with(name)?;
        if terminal {
            c.write(|b| b.note(i, tr("its output is in its own tab: it runs in an emulated terminal")));
            return None;
        }
        let (board, sink, events) = (c.board.clone(), c.sink.clone(), self.events.clone());
        Some(Arc::new(move |error, bytes| {
            let mut b = lock(&board);
            let text = b.feed(i, error, bytes);
            if !text.is_empty() {
                sink.write(text.as_bytes());
                let _ = events.unbounded_send((id, TermEvent::Wakeup));
            }
        }))
    }

    /// The common log in front stays there when one of its programs starts.
    pub(super) fn keeps_front(&self, name: &str) -> Option<u64> {
        let front = self.tabs.get(self.active)?.id;
        self.common(front)?.programs.iter().any(|p| p == name).then_some(front)
    }

    pub(super) fn bring_front(&mut self, id: Option<u64>) {
        if let Some(i) = id.and_then(|id| self.tabs.iter().position(|t| t.id == id)) {
            self.active = i;
        }
    }

    /// The run of tab `id` ended: its last words and its exit code go to the common log.
    pub(super) fn common_ended(&mut self, id: u64) {
        let Some(r) = self.tabs.iter().find(|t| t.id == id).and_then(|t| t.run.as_ref()).filter(|r| r.common.is_none()) else { return };
        let end = match r.code {
            Some(c) => trf("ended with exit code {code}", &[("code", &c.to_string())]),
            None => tr("stopped").into(),
        };
        let (code, name, started) = (r.code, r.name.clone(), r.started);
        let log = self.common_with(&name).filter(|(_, _, c)| c.began <= started).map(|(log, i, c)| {
            c.write(|b| b.flush(i) + &b.note(i, &end));
            (log, i)
        });
        if let Some((log, i)) = log {
            if let Some(c) = self.common_mut(log) {
                c.ended[i] = Some(code);
            }
        }
        self.settle_common();
    }

    /// A common log runs as long as one of its programs does or is still to start.
    fn settle_common(&mut self) {
        let done: Vec<(usize, Option<i32>)> = self
            .tabs
            .iter()
            .enumerate()
            .filter_map(|(k, t)| {
                let r = t.run.as_ref().filter(|r| r.running)?;
                let c = r.common.as_ref().filter(|c| !c.pending)?;
                let states: Vec<ProgramState> = c.programs.iter().map(|p| self.state_in(c, p)).collect();
                if states.contains(&ProgramState::Running) {
                    return None;
                }
                let bad = states.iter().find_map(|s| if let ProgramState::Ended(Some(c)) = s { (*c != 0).then_some(*c) } else { None });
                Some((k, if r.stopped { None } else { Some(bad.unwrap_or(0)) }))
            })
            .collect();
        for (k, code) in done {
            if let Some(r) = self.tabs[k].run.as_mut() {
                (r.running, r.ended, r.code) = (false, Some(Instant::now()), code);
            }
        }
    }

    fn state_in(&self, c: &Common, name: &str) -> ProgramState {
        let runs = self.tabs.iter().filter_map(|t| t.run.as_ref()).filter(|r| r.common.is_none() && r.name == name && r.started >= c.began);
        match runs.max_by_key(|r| r.started) {
            None => {
                let last = c.programs.iter().position(|p| p == name).and_then(|i| c.ended[i]);
                last.map_or(ProgramState::NotStarted, ProgramState::Ended)
            }
            Some(r) if r.running => ProgramState::Running,
            Some(r) => ProgramState::Ended(r.code),
        }
    }

    /// The state of program `name` of the common log in tab `id`; `None` when that is closed.
    pub fn program_state(&self, id: u64, name: &str) -> Option<ProgramState> {
        self.common(id).map(|c| self.state_in(c, name))
    }

    /// The programs of the common log in tab `id` go on starting: it was not stopped or closed.
    pub fn common_goes_on(&self, id: u64) -> bool {
        self.common(id).is_some_and(|c| c.pending)
    }

    /// Program `name` printed `text` since the common log was opened.
    pub fn program_printed(&self, id: u64, name: &str, text: &str) -> bool {
        self.common(id).is_some_and(|c| c.programs.iter().position(|p| p == name).is_some_and(|i| lock(&c.board).printed(i, text)))
    }

    /// What `name` is waited for (`None`: it is ready), with a line in the log.
    pub fn common_waits(&mut self, id: u64, name: &str, wait: Option<String>, say: &str) {
        let Some(c) = self.common_mut(id) else { return };
        let Some(i) = c.programs.iter().position(|p| p == name) else { return };
        c.waits[i] = wait;
        c.write(|b| b.note(i, say));
    }

    /// Every program was started, or the rest will not be.
    pub fn common_started(&mut self, id: u64) {
        if let Some(c) = self.common_mut(id) {
            c.pending = false;
            c.waits.fill(None);
        }
        self.settle_common();
    }

    /// The programs of a common log that was stopped stop with it.
    pub(super) fn stop_members(&mut self) {
        let mut names: Vec<String> = Vec::new();
        for r in self.tabs.iter_mut().filter_map(|t| t.run.as_mut()).filter(|r| r.stopped && r.running) {
            if let Some(c) = r.common.as_mut() {
                c.pending = false;
                c.waits.fill(None);
                names.extend(c.programs.iter().cloned());
            }
        }
        for t in self.tabs.iter_mut().filter(|t| t.run.as_ref().is_some_and(|r| r.running && !r.stopped && r.common.is_none() && names.contains(&r.name))) {
            t.stop_run();
        }
        self.settle_common();
    }

    #[cfg(feature = "smoke")]
    pub fn filter_common_for_smoke(&mut self, i: usize, only: bool, cx: &mut Context<Self>) {
        self.filter_common(i, only, cx);
    }

    /// The tab of the common log in front.
    #[cfg(feature = "smoke")]
    pub fn common_for_smoke(&self) -> Option<u64> {
        self.tabs.get(self.active).filter(|t| t.is_common()).map(|t| t.id)
    }

    /// Clear All on a common log: its lines do not come back with the filter.
    pub(super) fn clear_common(&self) {
        if let Some(c) = self.tabs.get(self.active).and_then(|t| t.run.as_ref()?.common.as_ref()) {
            lock(&c.board).clear();
        }
    }

    pub(super) fn filter_common(&mut self, i: usize, only: bool, cx: &mut Context<Self>) {
        if let Some(c) = self.tabs.get(self.active).and_then(|t| t.run.as_ref()?.common.as_ref()) {
            c.redraw(|b| b.filter(i, only));
            self.search_output_changed(cx);
        }
        cx.notify();
    }

    /// The programs above the common log.
    pub(super) fn render_programs(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let c = self.tabs.get(self.active)?.run.as_ref()?.common.as_ref()?;
        let shown: Vec<bool> = {
            let b = lock(&c.board);
            (0..c.programs.len()).map(|i| b.is_shown(i)).collect()
        };
        let tip = |t: String| move |_: &mut gpui::Window, cx: &mut gpui::App| cx.new(|_| crate::workspace::Tip(t.clone().into())).into();
        let chips = c.programs.iter().enumerate().map(|(i, name)| {
            let state = self.state_in(c, name);
            let running = state == ProgramState::Running;
            let (note, tint) = match (&state, &c.waits[i]) {
                (_, Some(w)) => (trf("waiting: {what}", &[("what", w)]), Theme::warning()),
                (ProgramState::NotStarted, _) if c.pending => (tr("not started yet").into(), Theme::text_dim()),
                (ProgramState::NotStarted, _) => (tr("not started").into(), Theme::text_dim()),
                (ProgramState::Running, _) => (String::new(), Theme::text_dim()),
                (ProgramState::Ended(Some(0)), _) => (tr("done").into(), Theme::text_dim()),
                (ProgramState::Ended(Some(c)), _) => (trf("exit code {code}", &[("code", &c.to_string())]), Theme::error()),
                (ProgramState::Ended(None), _) => (tr("stopped").into(), Theme::text_dim()),
            };
            let act = |id: &'static str, icon: &'static str, label: String| {
                div()
                    .id((id, i))
                    .size(ui_px(18.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .hover(|s| s.bg(Theme::hover_row()))
                    .active(|s| s.bg(Theme::press()))
                    .child(crate::icons::tool_icon(icon, 13., Theme::text_muted()))
                    .tooltip(tip(label))
            };
            let (again, stop) = (name.clone(), name.clone());
            div()
                .id(("program", i))
                .h(ui_px(24.))
                .pl(px(8.))
                .pr(px(4.))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded(px(5.))
                .border_1()
                .border_color(Theme::divider())
                .cursor_pointer()
                .hover(|s| s.bg(Theme::hover_row()))
                .when(!shown[i], |d| d.opacity(0.5))
                .child(div().size(px(8.)).flex_none().rounded_full().bg(color(i)).when(!shown[i], |d| d.bg(gpui::transparent_black()).border_1().border_color(color(i))))
                .child(div().max_w(ui_px(180.)).one_line().text_size(ui_px(12.)).child(name.clone()))
                .when(!note.is_empty(), |d| d.child(div().text_size(ui_px(11.5)).text_color(tint).child(note)))
                .tooltip(tip(if shown[i] { tr("Click hides its lines, Ctrl+click shows only them").into() } else { tr("Click shows its lines").into() }))
                .on_click(cx.listener(move |this, e: &gpui::ClickEvent, _, cx| this.filter_common(i, e.modifiers().secondary(), cx)))
                .child(act("program-again", "rerun", trf("Start '{name}' again", &[("name", name)])).on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(RunEvent::RestartProgram(again.clone()));
                })))
                .when(running, |d| {
                    d.child(act("program-stop", "stop", trf("Stop '{name}'", &[("name", name)])).on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.stop_named(&stop);
                        cx.notify();
                    })))
                })
        });
        Some(div().flex_none().px(px(8.)).py(px(5.)).flex().flex_wrap().gap(px(6.)).border_b_1().border_color(Theme::divider()).children(chips).into_any_element())
    }
}

impl TerminalPanel {
    /// The tab in front is a common log.
    pub(super) fn shows_common(&self) -> bool {
        self.tabs.get(self.active).is_some_and(Tab::is_common)
    }
}

impl Tab {
    pub(super) fn is_common(&self) -> bool {
        self.run.as_ref().is_some_and(|r| r.common.is_some())
    }
}
