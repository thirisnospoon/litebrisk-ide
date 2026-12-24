//! What the end of a run's output says: the address of the server it started, for Open in
//! Browser in the toolbar, and the last error, whose likely cause in plain words stands under it.
//!
//! The end of the output is read off the UI thread, a moment after something was printed and
//! once more when the run ends; nothing runs while a program prints nothing.

use super::{RunEvent, TerminalPanel, TracePaths};
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use gpui::prelude::*;
use gpui::{div, px, AnyElement, Context, HighlightStyle, SharedString, StyledText};
use run::crash::Crash;
use run::traceback::Traceback;
use i18n::tr;
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

/// Lines at the end of the output that are looked at.
const TAIL: usize = 200;
/// Output that keeps coming is looked at this often.
const PAUSE: Duration = Duration::from_millis(400);
/// A bigger module is not read for the settings of its FastAPI application.
const MAX_SOURCE: u64 = 1 << 20;

#[derive(Default)]
pub(super) struct Notes {
    server: Option<Server>,
    error: Option<Error>,
    /// The call that failed, as the hook in the program kept it.
    crash: Option<Rc<Crash>>,
    /// The error whose note was closed: it does not come back.
    dismissed: Option<String>,
    /// A look at the output is planned or going on.
    looking: bool,
    /// Something was printed since that look began.
    more: bool,
}

#[derive(Clone, PartialEq)]
pub(super) struct Server {
    pub url: String,
    pub docs: bool,
}

struct Error {
    /// Tells it from another one: its text, or the test it belongs to.
    key: String,
    trace: Traceback,
    /// Sentences with the names between backticks.
    why: Vec<Why>,
}

struct Why {
    text: SharedString,
    names: Vec<Range<usize>>,
}

/// An error of the Run window and the run it is from.
pub struct ErrorSource {
    pub trace: Traceback,
    pub cfg: run::RunConfig,
    pub cmd: run::Command,
    /// A pasted stack trace: the files it names.
    pub paths: Option<Rc<TracePaths>>,
    pub crash: Option<Rc<Crash>>,
}

/// `sentence` without its backticks, and the ranges that were between them.
fn why(sentence: &str) -> Why {
    let mut text = String::with_capacity(sentence.len());
    let mut names = Vec::new();
    for (i, part) in sentence.split('`').enumerate() {
        if i % 2 == 1 {
            names.push(text.len()..text.len() + part.len());
        }
        text.push_str(part);
    }
    Why { text: text.into(), names }
}

/// The server's address and whether its API has documentation; the error's class and explanation.
#[cfg(feature = "smoke")]
pub type NotesForSmoke = (Option<(String, bool)>, Option<(String, Vec<String>)>);

impl Notes {
    /// The error with something to tell: its cause, or the call that failed.
    fn shown(&self) -> Option<&Error> {
        self.error.as_ref().filter(|e| !e.why.is_empty() || self.crash.is_some())
    }
}

fn wanted() -> bool {
    settings::explain_errors() || settings::server_links()
}

impl TerminalPanel {
    /// Tab `id` printed something, or ended (`now`).
    pub(super) fn look_at_output(&mut self, id: u64, now: bool, cx: &mut Context<Self>) {
        if !wanted() {
            return;
        }
        let Some(r) = self.tabs.iter_mut().find(|t| t.id == id).and_then(|t| t.run.as_mut()) else { return };
        if std::mem::replace(&mut r.notes.looking, true) {
            r.notes.more = true;
            return;
        }
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let mut wait = !now;
            loop {
                if wait {
                    cx.background_executor().timer(PAUSE).await;
                }
                wait = true;
                let job = this.update(cx, |this, _| {
                    let t = this.tabs.iter_mut().find(|t| t.id == id)?;
                    let output = t.session.last_lines(TAIL);
                    let r = t.run.as_mut()?;
                    r.notes.more = false;
                    Some((output, r.cfg.clone(), r.cmd.clone(), r.tests.is_some()))
                });
                let Ok(Some((output, cfg, cmd, tests))) = job else { return };
                let root = root.clone();
                let found = cx.background_executor().spawn(async move {
                    let server = run::server::find(&output, &cfg, &cmd).map(|s| {
                        let read = |p: &std::path::Path| {
                            std::fs::metadata(p).ok().filter(|m| m.is_file() && m.len() <= MAX_SOURCE)?;
                            std::fs::read_to_string(p).ok()
                        };
                        Server { docs: run::server::has_docs(&cfg, &root, &cmd, &read), url: s.url }
                    });
                    // The errors of tests are told one by one, for the selected test.
                    let trace = if tests { None } else { run::traceback::last(&output) };
                    let crash = trace.as_ref().and_then(|t| run::crash::of(&cmd, t));
                    (server, trace, crash)
                });
                let (server, trace, crash) = found.await;
                let more = this.update(cx, |this, cx| {
                    let r = this.tabs.iter_mut().find(|t| t.id == id)?.run.as_mut()?;
                    // The address may have scrolled away since.
                    let server = server.filter(|_| r.running).filter(|s| r.notes.server.as_ref() != Some(s));
                    if let Some(s) = server {
                        r.notes.server = Some(s);
                        cx.notify();
                    }
                    if r.notes.crash.as_deref() != crash.as_ref() {
                        r.notes.crash = crash.map(Rc::new);
                        cx.notify();
                    }
                    if !tests {
                        this.show_error(id, trace.map(|t| (t.text.clone(), t)), cx);
                    }
                    let notes = &mut this.tabs.iter_mut().find(|t| t.id == id)?.run.as_mut()?.notes;
                    notes.looking = notes.more;
                    Some(notes.more)
                });
                if !matches!(more, Ok(Some(true))) {
                    return;
                }
            }
        })
        .detach();
    }

    /// Makes `error` (its key and itself) the one the note of tab `id` is about.
    fn show_error(&mut self, id: u64, error: Option<(String, Traceback)>, cx: &mut Context<Self>) {
        let Some(r) = self.tabs.iter_mut().find(|t| t.id == id).and_then(|t| t.run.as_mut()) else { return };
        // The same again, or one whose note was closed: nothing to draw anew.
        let error = error.filter(|(key, _)| settings::explain_errors() && r.notes.dismissed.as_ref() != Some(key));
        if r.notes.error.as_ref().map(|e| &e.key) == error.as_ref().map(|(key, _)| key) {
            return;
        }
        r.notes.error = error.map(|(key, trace)| Error { key, trace, why: Vec::new() });
        if r.notes.error.is_some() {
            cx.emit(RunEvent::ErrorSeen(id));
        }
        cx.notify();
    }

    /// The error of the selected test, before each drawing: a comparison unless it changed.
    pub(super) fn sync_test_note(&mut self, cx: &mut Context<Self>) {
        let Some(t) = self.tabs.get(self.active).filter(|_| settings::explain_errors()) else { return };
        let Some(r) = t.run.as_ref().filter(|r| r.tests.is_some()) else { return };
        let shown = r.notes.error.as_ref().map(|e| e.key.as_str());
        let new = r.tests.as_ref().and_then(|tests| {
            let feed = tests.tree();
            let n = feed.tree.nodes.get(tests.selected).filter(|n| n.is_test)?;
            let error = n.error.as_ref()?;
            let same = shown.is_some_and(|key| key.strip_prefix(n.id.as_str()).is_some_and(|m| m == error.message));
            Some((!same).then(|| (format!("{}{}", n.id, error.message), Traceback::of_test(error))))
        });
        let id = t.id;
        match new {
            // Still the same error, or none and none shown.
            Some(None) => {}
            None if shown.is_none() => {}
            other => self.show_error(id, other.flatten(), cx),
        }
    }

    /// What the workspace found out about the error `trace` of tab `id`.
    pub fn explain_error(&mut self, id: u64, trace: &Traceback, sentences: &[String], cx: &mut Context<Self>) {
        let notes = self.tabs.iter_mut().find(|t| t.id == id).and_then(|t| t.run.as_mut()).map(|r| &mut r.notes);
        if let Some(e) = notes.and_then(|n| n.error.as_mut()).filter(|e| e.trace == *trace) {
            e.why = sentences.iter().map(|s| why(s)).collect();
            cx.notify();
        }
    }

    /// The error tab `id` (the active one by default) shows, or the last one it printed.
    pub fn error_source(&self, id: Option<u64>) -> Option<ErrorSource> {
        let t = match id {
            Some(id) => self.tabs.iter().find(|t| t.id == id)?,
            None => self.tabs.get(self.active)?,
        };
        let r = t.run.as_ref()?;
        let selected = || {
            let tests = r.tests.as_ref()?;
            let feed = tests.tree();
            feed.tree.nodes.get(tests.selected)?.error.as_deref().map(Traceback::of_test)
        };
        let trace = r.notes.error.as_ref().map(|e| e.trace.clone()).or_else(selected).or_else(|| run::traceback::last(&t.session.last_lines(TAIL * 5)))?;
        Some(ErrorSource { trace, cfg: r.cfg.clone(), cmd: r.cmd.clone(), paths: r.trace.clone(), crash: r.notes.crash.clone() })
    }

    /// Clear All: the error is gone from the console, the server still runs.
    pub(super) fn clear_error_note(&mut self) {
        if let Some(r) = self.tabs.get_mut(self.active).and_then(|t| t.run.as_mut()) {
            r.notes.error = None;
            r.notes.crash = None;
        }
    }

    fn dismiss_error(&mut self, cx: &mut Context<Self>) {
        if let Some(n) = self.tabs.get_mut(self.active).and_then(|t| t.run.as_mut()).map(|r| &mut r.notes) {
            n.dismissed = n.error.take().map(|e| e.key);
            cx.notify();
        }
    }

    /// The server the active tab's running program announced, while the setting is on.
    pub(super) fn server(&self) -> Option<&Server> {
        let r = self.tabs.get(self.active)?.run.as_ref()?;
        r.notes.server.as_ref().filter(|_| r.running && settings::server_links())
    }

    /// The configuration of the active run, when it is a server whose requests are listed.
    pub(super) fn active_requests(&self) -> Option<String> {
        let r = self.tabs.get(self.active)?.run.as_ref()?;
        self.requests_of.contains(&r.cfg.name).then(|| r.cfg.name.clone())
    }

    pub fn server_url(&self) -> Option<String> {
        self.server().map(|s| s.url.clone())
    }

    /// Before the grid is painted: how far up the note may move to stand right under the output.
    pub(super) fn set_blank_rows(&mut self, screen: &terminal::Snapshot, cx: &mut Context<Self>) {
        let used = screen.cells.iter().rposition(|c| !matches!(c.c, ' ' | '\0')).map_or(0, |i| i / screen.cols.max(1) + 1);
        let blank = screen.rows.saturating_sub(used);
        if std::mem::replace(&mut self.blank_rows, blank) != blank && self.shows_note() {
            cx.notify();
        }
    }

    fn shows_note(&self) -> bool {
        self.tabs.get(self.active).and_then(|t| t.run.as_ref()).is_some_and(|r| r.notes.shown().is_some())
    }

    pub(super) fn console_menu(&mut self, e: &gpui::MouseDownEvent, _: &mut gpui::Window, cx: &mut Context<Self>) {
        // On an address, its own menu; with text selected, the one that copies it.
        if self.has_selection() || !self.address_menu(e.position, cx) {
            cx.emit(RunEvent::ConsoleMenu(e.position));
        }
    }

    /// The whole line of output at `at`, also when it goes over several rows.
    pub fn line_at(&self, at: gpui::Point<gpui::Pixels>) -> Option<String> {
        let (row, _, _) = self.cell_at(at)?;
        Some(super::line_text(&self.session()?.snapshot(), row).0.trim_end().to_string()).filter(|l| !l.is_empty())
    }

    pub fn has_selection(&self) -> bool {
        self.selection().is_some()
    }

    pub fn selection(&self) -> Option<String> {
        self.session()?.selection_text()
    }

    pub fn copy_selection(&self, cx: &mut Context<Self>) {
        if let Some(text) = self.selection() {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        }
    }

    /// The likely cause of the error, right under the output on the `grid` or under the details
    /// of a test.
    pub(super) fn render_note(&self, grid: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let notes = &self.tabs.get(self.active)?.run.as_ref()?.notes;
        let e = notes.shown().filter(|_| settings::explain_errors())?;
        let name = HighlightStyle { background_color: Some(Theme::hover_row()), color: Some(Theme::syntax(syntax::Highlight::String)), ..Default::default() };
        let lines = e.why.iter().map(|w| StyledText::new(w.text.clone()).with_highlights(w.names.iter().map(|r| (r.clone(), name))));
        let up = if grid { self.blank_rows as f32 * super::CELL_H } else { 0. };
        Some(
            div()
                .id("run-note")
                .relative()
                // Only its place moves: the grid keeps its size, and so its rows.
                .top(px(-up))
                .flex_shrink_0()
                .max_h(gpui::relative(0.5))
                .overflow_y_scroll()
                .flex()
                .items_start()
                .gap(px(8.))
                .px(px(8.))
                .py(px(4.))
                .bg(Theme::console_bg())
                .text_size(ui_px(12.5))
                .text_color(Theme::text_muted())
                .child(div().flex_1().min_w_0().flex().flex_col().children(lines).children(notes.crash.as_ref().map(|_| {
                    let link = div().id("create-crash-test").text_color(super::hsla(super::link_color())).underline().cursor_pointer();
                    let link = link.child(tr("Create Test from This Crash")).on_click(cx.listener(|_, _, _, cx| cx.emit(RunEvent::CreateCrashTest)));
                    div().flex().child(link)
                })))
                .child(
                    div()
                        .id("run-note-close")
                        .flex_shrink_0()
                        .size(ui_px(20.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(ui_kit::RADIUS))
                        .cursor_pointer()
                        .hover(|s| s.bg(Theme::hover_row()))
                        .on_click(cx.listener(|this, _, _, cx| this.dismiss_error(cx)))
                        .child(crate::icons::ui_icon("x", 12., Theme::text_dim())),
                )
                .into_any_element(),
        )
    }

    #[cfg(feature = "smoke")]
    pub fn notes_for_smoke(&self) -> NotesForSmoke {
        let Some(n) = self.tabs.get(self.active).and_then(|t| t.run.as_ref()).map(|r| &r.notes) else { return (None, None) };
        let error = n.error.as_ref().map(|e| (e.trace.class().to_string(), e.why.iter().map(|w| w.text.to_string()).collect()));
        (self.server().map(|s| (s.url.clone(), s.docs)), error)
    }

    #[cfg(feature = "smoke")]
    pub fn dismiss_error_for_smoke(&mut self, cx: &mut Context<Self>) {
        self.dismiss_error(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::why;

    #[test]
    fn names_are_marked() {
        let w = why("`день` is None: `f()` gave it.");
        assert_eq!(w.text.as_ref(), "день is None: f() gave it.");
        assert_eq!(w.names.iter().map(|r| &w.text[r.clone()]).collect::<Vec<_>>(), ["день", "f()"]);
        assert!(why("nothing").names.is_empty() && why("").text.is_empty());
    }
}
