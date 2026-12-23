//! Writing in the Pull Requests window: a comment in the conversation, review comments on
//! diff lines (single, or pending until the review is submitted), replies and resolving in a
//! thread, submitting a review, merging. One bar at the bottom of the right side holds the
//! text and the buttons; every write is shown as a question there first and goes to GitHub or
//! GitLab (see `forge::Forge::write`) only after Send. Errors stay in the bar in red until the
//! next try.

use super::{text_of, PrEvent, PrModel};
use crate::editor::Editor;
use crate::theme::{mono_font, ui_px, Theme};
use crate::ui_kit::{self, OneLine, CONTROL_H};
use git::github::{self, LineNote, MergeMethod, MergeSettings, PrState, ReviewEvent, Service, ThreadState, Write};
use gpui::prelude::*;
use gpui::{div, px, AnyElement, Context, Entity, Focusable, SharedString, Stateful, Window};
use i18n::{mark, tr, trf};
use std::collections::HashMap;

/// What the bar is open for.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Compose {
    Comment,
    /// A line of the diff: in the new file, or the old one (`left`) for a removed line.
    Line {
        path: String,
        line: u32,
        left: bool,
    },
    /// A thread, by its first comment.
    Reply {
        to: u64,
        author: String,
    },
    Review,
    Merge,
}

pub(super) struct Writing {
    composer: Option<Entity<Editor>>,
    pub compose: Option<Compose>,
    /// Review comments not sent yet, by pull request: they go with Submit review.
    pending: Vec<(u64, LineNote)>,
    event: ReviewEvent,
    confirm: Option<Write>,
    sending: bool,
    error: Option<String>,
    /// The shown pull request's threads (ids and resolved), by their first comment.
    states: (u64, HashMap<u64, ThreadState>),
    settings: Option<Result<MergeSettings, String>>,
    method: Option<MergeMethod>,
    delete_branch: bool,
}

impl Default for Writing {
    fn default() -> Self {
        Self {
            composer: None,
            compose: None,
            pending: Vec::new(),
            event: ReviewEvent::Comment,
            confirm: None,
            sending: false,
            error: None,
            states: (0, HashMap::new()),
            settings: None,
            method: None,
            delete_branch: false,
        }
    }
}

impl Writing {
    pub fn composer(&self) -> Option<Entity<Editor>> {
        self.composer.clone()
    }
}

/// A button like `ui_kit::button` with a label made at run time.
fn button(id: impl Into<SharedString>, label: impl Into<SharedString>, enabled: bool, primary: bool) -> Stateful<gpui::Div> {
    let d = div()
        .id(gpui::ElementId::Name(id.into()))
        .flex_shrink_0()
        .h(ui_px(22.))
        .px(px(10.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .border_1()
        .text_size(ui_px(12.5))
        .when(primary && enabled, |d| d.bg(Theme::accent()).border_color(Theme::accent()).text_color(Theme::on_accent()))
        .when(!(primary && enabled), |d| d.border_color(Theme::divider()))
        .when(!enabled, |d| d.text_color(Theme::text_dim()))
        .child(label.into());
    if enabled {
        ui_kit::button_states(d.cursor_pointer(), primary)
    } else {
        d
    }
}

fn pill(id: impl Into<SharedString>, label: &'static str, on: bool) -> Stateful<gpui::Div> {
    div()
        .id(gpui::ElementId::Name(id.into()))
        .flex_none()
        .px(px(8.))
        .h(ui_px(22.))
        .flex()
        .items_center()
        .rounded(px(4.))
        .cursor_pointer()
        .text_size(ui_px(12.))
        .when(on, |d| d.bg(Theme::selection_row()).text_color(Theme::text()))
        .when(!on, |d| d.text_color(Theme::text_muted()).hover(|s| s.bg(Theme::hover_row())))
        .child(label)
}

impl PrModel {
    fn number(&self) -> Option<u64> {
        self.shown.as_ref().map(|s| s.number)
    }

    fn head_oid(&self) -> String {
        self.shown.as_ref().and_then(|s| s.detail.as_ref()).map(|d| d.head_oid.clone()).unwrap_or_default()
    }

    /// The review comments waiting for Submit review on the shown pull request.
    pub(super) fn pending_here(&self) -> Vec<LineNote> {
        let n = self.number();
        self.w.pending.iter().filter(|(p, _)| Some(*p) == n).map(|(_, l)| l.clone()).collect()
    }

    pub(super) fn thread_state(&self, first: u64) -> Option<&ThreadState> {
        (Some(self.w.states.0) == self.number()).then(|| self.w.states.1.get(&first)).flatten()
    }

    /// Reads the threads' ids and resolved states of pull request `number` (shown now).
    pub(super) fn load_thread_states(&mut self, number: u64, cx: &mut Context<Self>) {
        let Some(forge) = self.forge.clone() else { return };
        let task = cx.background_executor().spawn(async move { forge.thread_states(number) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |t, cx| {
                if t.number() == Some(number) {
                    // Without them (no GraphQL access) Resolve is not offered; the rest works.
                    t.w.states = (number, res.unwrap_or_default());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Opens the bar for `c`, its text field focused.
    pub(super) fn open_compose(&mut self, c: Compose, window: &mut Window, cx: &mut Context<Self>) {
        if self.number().is_none() || self.w.sending {
            return;
        }
        let composer = self.w.composer.get_or_insert_with(|| cx.new(|cx| Editor::scratch("", cx))).clone();
        // The text stays when the bar opens again for the same thing.
        if self.w.compose.as_ref() != Some(&c) {
            composer.update(cx, |e, cx| e.replace_all_text("", cx));
        }
        if c == Compose::Merge {
            self.load_merge_settings(cx);
        } else {
            window.focus(&composer.read(cx).focus_handle(cx));
        }
        self.w.compose = Some(c);
        self.w.confirm = None;
        self.w.error = None;
        cx.notify();
    }

    pub(super) fn close_compose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.w.sending {
            return;
        }
        if self.w.confirm.take().is_none() {
            self.w.compose = None;
            self.w.error = None;
            window.focus(&self.focus);
        }
        cx.notify();
    }

    fn load_merge_settings(&mut self, cx: &mut Context<Self>) {
        if matches!(self.w.settings, Some(Ok(_))) {
            return;
        }
        let Some(forge) = self.forge.clone() else { return };
        self.w.settings = None;
        let task = cx.background_executor().spawn(async move { forge.merge_settings() });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |t, cx| {
                if let Ok(s) = &res {
                    if !t.w.method.is_some_and(|m| s.methods.contains(&m)) {
                        t.w.method = s.methods.first().copied();
                    }
                    t.w.delete_branch = s.delete_branch;
                }
                t.w.settings = Some(res);
                cx.notify();
            });
        })
        .detach();
    }

    fn text(&self, cx: &gpui::App) -> String {
        self.w.composer.as_ref().map(|e| text_of(e, cx)).unwrap_or_default().trim_end().to_string()
    }

    /// The bar's main action (`Ctrl+Enter`): the write it stands for, as a question; on the
    /// question, sends it.
    pub(super) fn primary(&mut self, cx: &mut Context<Self>) {
        if self.w.confirm.is_some() {
            return self.send(cx);
        }
        let (Some(c), Some(number)) = (self.w.compose.clone(), self.number()) else { return };
        let body = self.text(cx);
        let w = match c {
            Compose::Comment => Write::Comment { number, body },
            Compose::Line { path, line, left } => Write::LineComment { number, commit: self.head_oid(), note: LineNote { path, line, left, body } },
            Compose::Reply { to, .. } => Write::Reply { number, to, body },
            Compose::Review => Write::Review { number, commit: self.head_oid(), event: self.w.event, body, notes: self.pending_here() },
            Compose::Merge => {
                let Some(method) = self.w.method else { return };
                Write::Merge { number, commit: self.head_oid(), method, delete_branch: self.w.delete_branch }
            }
        };
        self.ask(w, cx);
    }

    /// Checks `w` and shows it as the question to confirm.
    fn ask(&mut self, w: Write, cx: &mut Context<Self>) {
        let empty = match &w {
            Write::Comment { body, .. } | Write::Reply { body, .. } => body.trim().is_empty(),
            Write::LineComment { note, .. } => note.body.trim().is_empty(),
            Write::Review { event, body, notes, .. } => *event != ReviewEvent::Approve && body.trim().is_empty() && notes.is_empty(),
            Write::Resolve { .. } | Write::Merge { .. } => false,
        };
        let no_commit = matches!(&w, Write::LineComment { commit, .. } | Write::Review { commit, .. } if commit.is_empty());
        self.w.error = if empty {
            Some(tr("Write something first").into())
        } else if no_commit {
            Some(self.service.pick(tr("The pull request is still loading"), tr("The merge request is still loading")).into())
        } else {
            None
        };
        if self.w.error.is_none() {
            self.w.confirm = Some(w);
        }
        cx.notify();
    }

    /// The line's comment goes with the review instead of now.
    fn add_to_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(Compose::Line { path, line, left }), Some(number)) = (self.w.compose.clone(), self.number()) else { return };
        let body = self.text(cx);
        if body.trim().is_empty() {
            self.w.error = Some(tr("Write something first").into());
            return cx.notify();
        }
        self.w.pending.push((number, LineNote { path, line, left, body }));
        self.rows_cache = None;
        let n = self.pending_here().len();
        let msg = if n == 1 {
            mark("Added to the review: {n} pending comment (Review › Submit sends them)")
        } else {
            mark("Added to the review: {n} pending comments (Review › Submit sends them)")
        };
        cx.emit(PrEvent::Toast(trf(msg, &[("n", &n.to_string())]), false));
        self.w.compose = None;
        self.close_compose(window, cx);
    }

    fn resolve(&mut self, to: u64, cx: &mut Context<Self>) {
        let Some(st) = self.thread_state(to).cloned() else { return };
        let Some(number) = self.number() else { return };
        self.ask(Write::Resolve { number, thread: st.id, resolve: !st.resolved }, cx);
    }

    /// Sends the confirmed write.
    fn send(&mut self, cx: &mut Context<Self>) {
        let (Some(w), Some(forge), Some(number)) = (self.w.confirm.clone(), self.forge.clone(), self.number()) else { return };
        if self.w.sending {
            return;
        }
        self.w.sending = true;
        self.w.error = None;
        let call = w.clone();
        let task = cx.background_executor().spawn(async move { forge.write(&call) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |t, cx| {
                t.w.sending = false;
                t.w.confirm = None;
                match res {
                    Ok(_) => {
                        cx.emit(PrEvent::Toast(w.done(t.service), false));
                        match &w {
                            // A resolve keeps the thread open to undo it.
                            Write::Resolve { .. } => {}
                            Write::Review { .. } => {
                                t.w.pending.retain(|(p, _)| *p != number);
                                t.w.compose = None;
                            }
                            _ => t.w.compose = None,
                        }
                        if let Some(e) = &t.w.composer {
                            if t.w.compose.is_none() {
                                e.update(cx, |e, cx| e.replace_all_text("", cx));
                            }
                        }
                        if matches!(w, Write::Merge { .. }) {
                            cx.emit(PrEvent::GitChanged);
                            t.refresh(cx);
                        } else {
                            t.reload_shown(cx);
                        }
                    }
                    Err(e) => {
                        // Line comments that arrived are not sent again by the next try.
                        let mut posted = e.posted;
                        t.w.pending.retain(|(p, _)| {
                            let sent = *p == number && posted > 0;
                            posted -= usize::from(sent);
                            !sent
                        });
                        t.rows_cache = None;
                        let text = format!("{}: {}", t.service.name(), e.text.lines().next().unwrap_or(&e.text));
                        cx.emit(PrEvent::Toast(text, true));
                        t.w.error = Some(e.text);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Reads the shown pull request again (after a write), on the same tab and file.
    fn reload_shown(&mut self, cx: &mut Context<Self>) {
        let file = self.file;
        self.shown = None;
        self.show_selected(cx);
        self.file = file;
    }

    /// A click on a row of the diff: a line opens a comment on it, a comment its thread.
    pub(super) fn pick_row(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.diff_rows();
        let path = self.shown.as_ref().and_then(|s| s.diff.as_ref()?.get(self.file).map(|f| f.0.clone())).unwrap_or_default();
        match rows.get(i) {
            Some(github::DiffRow::Line { kind, old, new, .. }) if !path.is_empty() => {
                let (line, left) = if *kind == '-' { (*old, true) } else { (*new, false) };
                if let Some(line) = line {
                    self.open_compose(Compose::Line { path, line, left }, window, cx);
                }
            }
            Some(github::DiffRow::Comment { thread, author, .. }) if *thread != 0 => {
                let author = self.thread_author(*thread).unwrap_or_else(|| author.clone());
                self.open_compose(Compose::Reply { to: *thread, author }, window, cx);
            }
            _ => {}
        }
    }

    pub(super) fn thread_author(&self, first: u64) -> Option<String> {
        self.shown.as_ref()?.threads.iter().find(|t| t[0].id == first).map(|t| t[0].author.clone())
    }

    /// The header's write buttons: Comment, Review (with the pending count), Merge.
    pub(super) fn header_buttons(&self, state: PrState, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let open = state == PrState::Open && !self.w.sending;
        let pending = self.pending_here().len();
        let merge_tip = self.service.pick(tr("Merge the pull request (gh pr merge)"), tr("Merge the merge request"));
        let review = if pending > 0 { format!("{} {pending}", tr("Review")) } else { tr("Review").into() };
        vec![
            button("pr-w-comment", tr("Comment"), !self.w.sending, false)
                .px(px(7.))
                .tooltip(|_, cx| cx.new(|_| super::super::Tip(tr("Comment on the conversation").into())).into())
                .on_click(cx.listener(|t, _, w, cx| t.open_compose(Compose::Comment, w, cx)))
                .into_any_element(),
            button("pr-w-review", review, open, false)
                .px(px(7.))
                .tooltip(|_, cx| cx.new(|_| super::super::Tip(tr("Approve, request changes or comment; sends the pending line comments").into())).into())
                .when(open, |d| d.on_click(cx.listener(|t, _, w, cx| t.open_compose(Compose::Review, w, cx))))
                .into_any_element(),
            button("pr-w-merge", tr("Merge"), open, false)
                .px(px(7.))
                .tooltip(move |_, cx| cx.new(|_| super::super::Tip(merge_tip.into())).into())
                .when(open, |d| d.on_click(cx.listener(|t, _, w, cx| t.open_compose(Compose::Merge, w, cx))))
                .into_any_element(),
        ]
    }

    /// The merge state in a few words for the header: the first thing in the way, or ready.
    pub(super) fn merge_chip(&self) -> Option<(String, gpui::Hsla)> {
        let d = self.shown.as_ref()?.detail.as_ref()?;
        if d.summary.state != PrState::Open {
            return None;
        }
        let b = github::merge_blockers(d, self.service);
        Some(match b.iter().find(|(_, hard)| *hard).or(b.first()) {
            Some((t, true)) => (t.split(':').next().unwrap_or(t).to_string(), Theme::error()),
            Some((t, false)) => (t.split(':').next().unwrap_or(t).to_string(), Theme::warning()),
            None => (tr("Ready to merge").into(), Theme::file_added()),
        })
    }

    /// The bar at the bottom of the right side, while something is being written.
    pub(super) fn render_write_bar(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let c = self.w.compose.clone()?;
        let number = self.number()?;
        let sending = self.w.sending;
        let title = match &c {
            Compose::Comment => self.service.trf("Comment on #{n}", &[("n", &number.to_string())]),
            Compose::Line { path, line, left } => trf(
                if *left { mark("Comment on {path}:{line} (old)") } else { mark("Comment on {path}:{line}") },
                &[("path", path), ("line", &line.to_string())],
            ),
            Compose::Reply { to, author } => {
                let resolved = self.thread_state(*to).is_some_and(|s| s.resolved);
                trf(if resolved { mark("Reply to {author} · resolved") } else { mark("Reply to {author}") }, &[("author", author)])
            }
            Compose::Review => {
                let n = self.pending_here().len();
                let text = match n {
                    0 => mark("Review #{number}"),
                    1 => mark("Review #{number} · {n} pending comment"),
                    _ => mark("Review #{number} · {n} pending comments"),
                };
                self.service.trf(text, &[("number", &number.to_string()), ("n", &n.to_string())])
            }
            Compose::Merge => self.service.trf("Merge #{n}", &[("n", &number.to_string())]),
        };
        let mut row = div().flex().items_center().gap(px(6.));
        if let Some(w) = &self.w.confirm {
            // The question, in place of the title: nothing is sent before Send.
            let go = if matches!(w, Write::Merge { .. }) { tr("Merge") } else { tr("Send") };
            row = row
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .one_line()
                        .text_size(ui_px(12.5))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(Theme::warning())
                        .child(w.question(self.service)),
                )
                .child(
                    button("pr-w-send", if sending { tr("Sending…") } else { go }, !sending, true)
                        .when(!sending, |d| d.on_click(cx.listener(|t, _, _, cx| t.send(cx)))),
                )
                .child(button("pr-w-back", tr("Back"), !sending, false).when(!sending, |d| d.on_click(cx.listener(|t, _, w, cx| t.close_compose(w, cx)))));
        } else {
            let hint = match c {
                Compose::Merge => String::new(),
                Compose::Line { .. } => tr("Ctrl+Enter: single comment · Esc: cancel").into(),
                _ => tr("Ctrl+Enter: send · Esc: cancel").into(),
            };
            row = row.child(
                div()
                    .id("pr-w-title")
                    .flex_1()
                    .min_w_0()
                    .one_line()
                    .text_size(ui_px(12.5))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(Theme::text())
                    .child(title)
                    .when(!hint.is_empty(), |d| d.tooltip(move |_, cx| cx.new(|_| super::super::Tip(hint.clone().into())).into())),
            );
            row = match &c {
                Compose::Comment => row.child(button("pr-w-go", tr("Comment"), true, true).on_click(cx.listener(|t, _, _, cx| t.primary(cx)))),
                Compose::Line { .. } => row
                    .child(button("pr-w-go", tr("Add single comment"), true, true).on_click(cx.listener(|t, _, _, cx| t.primary(cx))))
                    .child(button("pr-w-add", tr("Add to review"), true, false).on_click(cx.listener(|t, _, w, cx| t.add_to_review(w, cx)))),
                Compose::Reply { to, .. } => {
                    let to = *to;
                    let st = self.thread_state(to).map(|s| s.resolved);
                    row.child(button("pr-w-go", tr("Reply"), true, true).on_click(cx.listener(|t, _, _, cx| t.primary(cx)))).when_some(st, |r, resolved| {
                        r.child(
                            button("pr-w-resolve", if resolved { tr("Unresolve") } else { tr("Resolve") }, true, false)
                                .on_click(cx.listener(move |t, _, _, cx| t.resolve(to, cx))),
                        )
                    })
                }
                Compose::Review => {
                    let n = self.pending_here().len();
                    let service = self.service;
                    // GitLab's API has no verdict against a merge request: a comment says it.
                    let events = ReviewEvent::ALL.into_iter().filter(|e| service == Service::GitHub || *e != ReviewEvent::RequestChanges);
                    row.children(events.map(|e| {
                        pill(format!("pr-w-ev-{}", e.label()), tr(e.label()), self.w.event == e).on_click(cx.listener(move |t, _, _, cx| {
                            t.w.event = e;
                            cx.notify();
                        }))
                    }))
                    .child(button("pr-w-go", tr("Submit"), true, true).on_click(cx.listener(|t, _, _, cx| t.primary(cx))))
                    .when(n > 0, |r| {
                        r.child(button("pr-w-discard", tr("Discard pending"), true, false).on_click(cx.listener(|t, _, _, cx| {
                            let n = t.number();
                            t.w.pending.retain(|(p, _)| Some(*p) != n);
                            t.rows_cache = None;
                            cx.notify();
                        })))
                    })
                }
                Compose::Merge => {
                    let blocked = self.shown.as_ref().and_then(|s| s.detail.as_ref()).is_some_and(|d| github::merge_blockers(d, self.service).iter().any(|b| b.1));
                    let can = !blocked && self.w.method.is_some();
                    row.child(button("pr-w-go", tr("Merge…"), can, true).when(can, |d| d.on_click(cx.listener(|t, _, _, cx| t.primary(cx)))))
                }
            };
            row = row.child(button("pr-w-cancel", tr("Cancel"), true, false).on_click(cx.listener(|t, _, w, cx| {
                t.w.confirm = None;
                t.close_compose(w, cx)
            })));
        }
        let mut bar = div()
            .id("pr-write")
            .flex_none()
            .max_h(px(190.))
            .overflow_y_scroll()
            .border_t_1()
            .border_color(Theme::divider())
            .bg(Theme::panel())
            .px(px(10.))
            .py(px(4.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(row);
        if let Some(e) = &self.w.error {
            bar = bar.child(div().text_size(ui_px(12.)).text_color(Theme::error()).whitespace_normal().child(e.clone()));
        }
        if c == Compose::Merge {
            bar = bar.child(self.render_merge_options(cx));
        } else if let Some(ed) = &self.w.composer {
            let focused = ed.read(cx).focus_handle(cx).is_focused(window);
            bar = bar.child(
                div()
                    .flex_none()
                    .h(ui_px(CONTROL_H * 2.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(if focused { Theme::accent() } else { Theme::divider() })
                    .bg(Theme::editor_bg())
                    .overflow_hidden()
                    .font_family(mono_font())
                    .child(ed.clone()),
            );
        }
        Some(bar.into_any_element())
    }

    /// Merge: what stands in the way, the methods the repository allows, delete the branch.
    fn render_merge_options(&self, cx: &mut Context<Self>) -> AnyElement {
        let blockers = self.shown.as_ref().and_then(|s| s.detail.as_ref()).map(|d| github::merge_blockers(d, self.service)).unwrap_or_default();
        let mut col = div().flex().flex_col().gap(px(3.)).text_size(ui_px(12.));
        if blockers.is_empty() {
            col = col.child(div().text_color(Theme::file_added()).child(tr("✓ No conflicts, checks passed, reviews in order")));
        }
        for (t, hard) in blockers {
            col = col.child(div().text_color(if hard { Theme::error() } else { Theme::warning() }).child(format!("{} {t}", if hard { "✗" } else { "!" })));
        }
        let methods = match &self.w.settings {
            None => div().text_color(Theme::text_dim()).child(tr("Reading the repository's merge settings…")).into_any_element(),
            Some(Err(e)) => div()
                .text_color(Theme::error())
                .whitespace_normal()
                .child(trf("Cannot read the merge settings: {e}", &[("e", &e.to_string())]))
                .into_any_element(),
            Some(Ok(s)) => {
                let del = self.w.delete_branch;
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(4.))
                    .children(s.methods.iter().map(|&m| {
                        pill(format!("pr-w-m-{}", m.label(self.service)), tr(m.label(self.service)), self.w.method == Some(m)).on_click(cx.listener(move |t, _, _, cx| {
                            t.w.method = Some(m);
                            cx.notify();
                        }))
                    }))
                    .child(
                        div()
                            .id("pr-w-delete")
                            .ml(px(8.))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .cursor_pointer()
                            .text_color(Theme::text())
                            .child(
                                div()
                                    .size(ui_px(14.))
                                    .rounded(px(3.))
                                    .border_1()
                                    .border_color(if del { Theme::accent() } else { Theme::text_dim() })
                                    .when(del, |d| d.bg(Theme::accent()))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(ui_px(10.))
                                    .text_color(Theme::on_accent())
                                    .when(del, |d| d.child("✓")),
                            )
                            .child(tr("Delete branch"))
                            .on_click(cx.listener(|t, _, _, cx| {
                                t.w.delete_branch = !t.w.delete_branch;
                                cx.notify();
                            })),
                    )
                    .into_any_element()
            }
        };
        col.child(methods).into_any_element()
    }

    /// The review's Approve, up to its question.
    #[cfg(feature = "smoke")]
    pub(super) fn approve_step(&mut self, cx: &mut Context<Self>) {
        self.w.event = ReviewEvent::Approve;
        self.primary(cx);
    }

    /// The question that waits for Send.
    #[cfg(feature = "smoke")]
    pub(super) fn asked(&self) -> String {
        self.w.confirm.as_ref().map(|w| w.question(self.service)).unwrap_or_default()
    }

    /// `LITEBRISK_IDE_SMOKE_PULLS=write`: the bar for each kind, up to the question, never sent.
    #[cfg(feature = "smoke")]
    pub(super) fn smoke_write_step(&mut self, step: &str, window: &mut Window, cx: &mut Context<Self>) -> String {
        match step {
            "comment" => {
                self.tab = super::PrTab::Overview;
                self.open_compose(Compose::Comment, window, cx);
                if let Some(e) = self.w.composer.clone() {
                    e.update(cx, |e, cx| e.replace_all_text("Looks good", cx));
                }
                self.primary(cx);
            }
            "line" => {
                self.tab = super::PrTab::Files;
                let rows = self.diff_rows();
                if let Some(i) = rows.iter().position(|r| matches!(r, github::DiffRow::Line { kind: '+', .. })) {
                    self.pick_row(i, window, cx);
                    if let Some(e) = self.w.composer.clone() {
                        e.update(cx, |e, cx| e.replace_all_text("Why this?", cx));
                    }
                    self.add_to_review(window, cx);
                }
                self.tab = super::PrTab::Files;
            }
            "review" => {
                self.open_compose(Compose::Review, window, cx);
                self.w.event = ReviewEvent::RequestChanges;
                if let Some(e) = self.w.composer.clone() {
                    e.update(cx, |e, cx| e.replace_all_text("Needs a test", cx));
                }
                self.primary(cx);
            }
            "merge" => self.open_compose(Compose::Merge, window, cx),
            "merge-ask" => self.primary(cx),
            _ => {}
        }
        let q = self.w.confirm.as_ref().map(|w| w.question(self.service)).unwrap_or_default();
        format!("compose {:?} · question {q:?} · error {:?} · pending {}", self.w.compose, self.w.error, self.pending_here().len())
    }
}
