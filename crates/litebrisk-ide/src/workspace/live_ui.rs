//! Live results: a Python scratch file runs after each pause in typing, and what its lines
//! gave appears after them (`editor/results.rs`). Only where it was switched on, in the corner
//! of the scratch file's tab; a strip above the text says that it runs. Another file has no
//! switch, and the action asks first there.
//!
//! The code runs in a process of its own (`run::live`). One that does not end, takes too much
//! memory or crashes is stopped, and the next edit starts a new one.

use super::problems_ui::Intent;
use super::{PopupItem, PopupKind, Target, Workspace};
use crate::editor::{Editor, LineResult, LiveCmd, LiveState, ResultKind};
use futures::channel::mpsc::unbounded;
use futures::StreamExt;
use gpui::{Context, Entity, EntityId, WeakEntity};
use i18n::{tr, trf};
use run::live::{Event, Live};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// How long typing pauses before the code runs.
const PAUSE: Duration = Duration::from_millis(500);
/// A run is stopped after this long, or with this much memory.
const TIME_LIMIT: Duration = Duration::from_secs(10);
const MEMORY_LIMIT: u64 = 2 << 30;
/// How often a run is looked at.
const CHECK: Duration = Duration::from_millis(250);

/// One editor with live results.
pub(super) struct LiveRun {
    editor: WeakEntity<Editor>,
    process: Option<Live>,
    python: PathBuf,
    /// Counts the processes: what an older one still says is dropped.
    started: u64,
    /// Counts the runs, and since when the last one runs.
    run: u64,
    running: Option<Instant>,
    /// The text version of the last run, and what it gave so far.
    version: u64,
    lines: BTreeMap<usize, LineResult>,
    /// The line that runs.
    at: Option<usize>,
    /// The latest version an edit was seen of; its pause starts the run.
    edited: u64,
}

/// By editor.
pub(super) type LiveRuns = HashMap<EntityId, LiveRun>;

impl LiveRun {
    fn publish(&self, cx: &mut Context<Workspace>) {
        let lines = self.lines.iter().map(|(l, r)| (*l, r.clone())).collect();
        let _ = self.editor.update(cx, |e, cx| e.set_live_results(self.version, lines, cx));
    }

    fn show(&self, state: LiveState, cx: &mut Context<Workspace>) {
        let _ = self.editor.update(cx, |e, cx| {
            if e.live_state() != Some(&state) {
                e.set_live_state(Some(state), cx);
            }
        });
    }

    /// Ends the process, away from the UI thread: it waits for the end of it.
    fn end_process(&mut self, cx: &mut Context<Workspace>) {
        self.started += 1;
        if let Some(p) = self.process.take() {
            cx.background_executor().spawn(async move { drop(p) }).detach();
        }
    }

    /// The run is over before its end.
    fn stop(&mut self, why: String, cx: &mut Context<Workspace>) {
        self.end_process(cx);
        self.running = None;
        if let Some(l) = self.at {
            self.lines.insert(l, LineResult { kind: ResultKind::Error, text: tr("Stopped here").into(), full: why.clone() });
        }
        self.publish(cx);
        self.show(LiveState::Stopped(why), cx);
    }
}

fn is_scratch(e: &Editor) -> bool {
    e.path.as_ref().is_some_and(|p| p.starts_with(super::scratch_ui::scratch_dir()))
}

impl Workspace {
    /// A Python scratch file has the switch in its corner.
    pub(super) fn offer_live(&mut self, ed: &Entity<Editor>, cx: &mut Context<Self>) {
        if ed.read(cx).is_python() && is_scratch(ed.read(cx)) {
            ed.update(cx, |e, _| e.live_switch = true);
        }
    }

    /// The Live Results action: on or off in the active editor.
    pub(super) fn toggle_live(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = self.active_editor().filter(|e| e.read(cx).is_python() && e.read(cx).path.is_some()).cloned() else {
            self.status = tr("Live results work in Python files; File > New > Scratch File makes one for them").into();
            return cx.notify();
        };
        if self.live.contains_key(&ed.entity_id()) {
            return self.live_off(&ed, cx);
        }
        if is_scratch(ed.read(cx)) {
            return self.live_on(&ed, cx);
        }
        // A project's code may write files, call services: it runs only after a clear yes.
        let item = |label: &str, detail: &str, yes: bool| PopupItem {
            label: label.into(),
            detail: detail.into(),
            hint: String::new(),
            target: Target::Intention(Box::new(Intent::LiveResults(yes))),
        };
        self.problems.intents = vec![
            item(tr("Cancel"), "", false),
            item(tr("Run this file as I type"), tr("all of its code, after each pause"), true),
        ];
        self.problems.intents_title = Some(tr("Not a scratch file: run its code as you type?"));
        self.open_popup(PopupKind::Intentions);
        cx.notify();
    }

    pub(super) fn live_on(&mut self, ed: &Entity<Editor>, cx: &mut Context<Self>) {
        if !self.require_trust(cx) {
            return;
        }
        if self.env.read(cx).ssh().is_some() {
            self.status = tr("Live results need a local interpreter; the project interpreter is on an SSH host").into();
            return cx.notify();
        }
        let id = ed.entity_id();
        let run = LiveRun {
            editor: ed.downgrade(),
            process: None,
            python: PathBuf::new(),
            started: 0,
            run: 0,
            running: None,
            version: 0,
            lines: BTreeMap::new(),
            at: None,
            edited: ed.read(cx).buffer.version(),
        };
        self.live.insert(id, run);
        ed.update(cx, |e, cx| e.set_live_state(Some(LiveState::Running(None)), cx));
        // The tab closed: the process goes.
        cx.observe_release(ed, move |this, _, cx| {
            if let Some(mut l) = this.live.remove(&id) {
                l.end_process(cx);
            }
        })
        .detach();
        self.live_start(id, cx);
    }

    fn live_off(&mut self, ed: &Entity<Editor>, cx: &mut Context<Self>) {
        if let Some(mut l) = self.live.remove(&ed.entity_id()) {
            l.end_process(cx);
        }
        ed.update(cx, |e, cx| e.set_live_state(None, cx));
        cx.notify();
    }

    pub(super) fn live_cmd(&mut self, ed: &Entity<Editor>, cmd: LiveCmd, cx: &mut Context<Self>) {
        match cmd {
            LiveCmd::Run => self.live_start(ed.entity_id(), cx),
            LiveCmd::Toggle => self.toggle_live(cx),
        }
    }

    /// The editor changed: its code runs once the typing pauses.
    pub(super) fn live_edited(&mut self, ed: &Entity<Editor>, cx: &mut Context<Self>) {
        let (id, version) = (ed.entity_id(), ed.read(cx).buffer.version());
        let Some(l) = self.live.get_mut(&id).filter(|l| l.edited != version) else { return };
        l.edited = version;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            let _ = this.update(cx, |this, cx| {
                if this.live.get(&id).is_some_and(|l| l.edited == version) {
                    this.live_start(id, cx);
                }
            });
        })
        .detach();
    }

    /// Runs the editor's text as it is now, instead of a run that still goes on.
    fn live_start(&mut self, id: EntityId, cx: &mut Context<Self>) {
        let python = self.interpreter(cx).map(|i| i.path).unwrap_or_else(|| platform::python::Layout::host().default_python());
        let Some(l) = self.live.get_mut(&id) else { return };
        let Some(ed) = l.editor.upgrade() else { return };
        let Some(path) = ed.read(cx).path.clone() else { return };
        if l.running.is_some() || l.python != python {
            l.end_process(cx);
            l.python = python.clone();
        }
        let e = ed.read(cx);
        (l.version, l.edited) = (e.buffer.version(), e.buffer.version());
        let code = e.text_string();
        l.run += 1;
        l.running = Some(Instant::now());
        l.at = None;
        l.lines.clear();
        let run = l.run;
        self.live_watch(id, run, cx);
        let Some(l) = self.live.get_mut(&id) else { return };
        if let Some(p) = &l.process {
            return p.run(run, &code, &path);
        }
        let started = l.started;
        let root = self.root.clone();
        let (tx, mut rx) = unbounded::<Event>();
        let start = cx.background_executor().spawn(async move {
            let p = Live::start(&python, &root, move |e| drop(tx.unbounded_send(e)))?;
            p.run(run, &code, &path);
            std::io::Result::Ok(p)
        });
        cx.spawn(async move |this, cx| {
            let res = start.await;
            let mine = this.update(cx, |this, cx| {
                // Another one took its place meanwhile, or live results are off.
                let Some(l) = this.live.get_mut(&id).filter(|l| l.started == started) else {
                    cx.background_executor().spawn(async move { drop(res) }).detach();
                    return false;
                };
                match res {
                    Ok(p) => l.process = Some(p),
                    Err(e) => l.stop(trf("Cannot start {program}: {error}", &[("program", &l.python.display().to_string()), ("error", &e.to_string())]), cx),
                }
                l.process.is_some()
            });
            if !mine.unwrap_or(false) {
                return;
            }
            while let Some(e) = rx.next().await {
                if this.update(cx, |this, cx| this.live_event(id, started, e, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// Looks at a run until it ends: how long it takes, and how much memory.
    fn live_watch(&mut self, id: EntityId, run: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(CHECK).await;
            let goes_on = this.update(cx, |this, cx| {
                let Some(l) = this.live.get_mut(&id).filter(|l| l.run == run) else { return false };
                let Some(since) = l.running else { return false };
                if since.elapsed() >= TIME_LIMIT {
                    l.stop(trf("Stopped after {n} seconds", &[("n", &TIME_LIMIT.as_secs().to_string())]), cx);
                } else if l.process.as_ref().and_then(Live::memory).is_some_and(|m| m > MEMORY_LIMIT) {
                    l.stop(trf("Stopped at {n} GB of memory", &[("n", &(MEMORY_LIMIT >> 30).to_string())]), cx);
                } else {
                    l.show(LiveState::Running(l.at), cx);
                }
                l.running.is_some()
            });
            if !goes_on.unwrap_or(false) {
                return;
            }
        })
        .detach();
    }

    fn live_event(&mut self, id: EntityId, started: u64, e: Event, cx: &mut Context<Self>) {
        let Some(l) = self.live.get_mut(&id).filter(|l| l.started == started) else { return };
        match e {
            Event::Lines { id: run, lines, at } if run == l.run => {
                l.at = at;
                l.lines.extend(lines.into_iter().map(|x| {
                    let kind = if x.error { ResultKind::Error } else { ResultKind::Value };
                    (x.line, LineResult { kind, text: x.text, full: x.full })
                }));
                l.publish(cx);
            }
            // The results of the text before stay: a line is being typed.
            Event::Syntax { id: run, line, .. } if run == l.run => {
                l.running = None;
                l.show(LiveState::Syntax(line), cx);
            }
            Event::Done { id: run, ms, clean } if run == l.run => {
                l.running = None;
                l.publish(cx);
                l.show(LiveState::Done(ms), cx);
                if !clean {
                    l.end_process(cx);
                }
            }
            Event::Exited(err) => {
                let running = l.running.is_some();
                if running {
                    let why = if err.is_empty() { tr("Python ended while the code ran").into() } else { err };
                    l.stop(why, cx);
                } else {
                    l.end_process(cx);
                }
            }
            _ => {}
        }
    }

    /// Smokes: whether a process waits for the next run, or runs.
    #[cfg(feature = "smoke")]
    pub(super) fn live_processes_for_smoke(&self) -> usize {
        self.live.values().filter(|l| l.process.is_some()).count()
    }
}
