//! Find and Replace in a big file. Matches are looked for in the background: the first one
//! after the caret at once, all of them for the count.

use super::{field, BigView, Mode};
use crate::editor::Editor;
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use bigfile::doc::{Kind, Selection};
use bigfile::rows::Row;
use bigfile::shown::Shown;
use bigfile::Job;
use gpui::prelude::*;
use gpui::{div, px, AnyElement, App, Context, Entity, Focusable as _, Keystroke, Subscription, Window};
use i18n::{tr, trf};
use search::{Options, Query};
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

/// More matches than this are not counted: their places alone take 16 bytes each.
const MAX_MATCHES: usize = 2_000_000;
/// Typing in the query or the text pauses this long before everything is searched again.
const PAUSE: Duration = Duration::from_millis(200);
/// Text around a cut row that a match on it may reach into.
const AROUND: usize = 200;

pub(super) struct FindBar {
    query: Entity<Editor>,
    replace: Option<Entity<Editor>>,
    opts: Options,
    /// None: the query is empty or not valid (see `error`).
    compiled: Option<Arc<Query>>,
    error: Option<String>,
    /// Those found so far, in order.
    matches: Vec<Range<usize>>,
    /// All of the text was searched.
    complete: bool,
    count: Job,
    jump: Option<Job>,
    /// Where typing in the query searches from.
    origin: usize,
    _subs: Vec<Subscription>,
}

impl BigView {
    /// The query or replacement field, when it has the keyboard.
    pub fn focused_field(&self, window: &Window, cx: &App) -> Option<Entity<Editor>> {
        let find = self.find.iter().flat_map(|f| std::iter::once(&f.query).chain(&f.replace));
        let log = self.log.iter().filter(|_| self.mode == Mode::Log).map(|l| l.field());
        find.chain(log).find(|e| e.read(cx).focus_handle(cx).is_focused(window)).cloned()
    }

    pub(super) fn open_find(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        let s = self.selection().range();
        // One line of a selection is what to look for.
        let seed = self.source().filter(|_| !s.is_empty() && s.len() < 500).map(|x| x.text(s.clone())).filter(|t| !t.contains('\n'));
        if self.find.is_none() {
            let query = field(&self.last_find.query, cx);
            let sub = cx.observe(&query, |v: &mut Self, _, cx| v.query_changed(false, cx));
            self.find = Some(FindBar {
                query,
                replace: None,
                opts: Options::default(),
                compiled: None,
                error: None,
                matches: Vec::new(),
                complete: false,
                count: Job::default(),
                jump: None,
                origin: s.start,
                _subs: vec![sub],
            });
        }
        let editable = self.doc.is_some();
        let last = self.last_find.clone();
        let Some(f) = &mut self.find else { return };
        f.origin = s.start;
        (f.opts.regex, f.opts.whole_words, f.opts.case_sensitive) = (last.regex, last.whole_words, last.case_sensitive);
        if replace && editable && f.replace.is_none() {
            f.replace = Some(field("", cx));
        }
        let target = f.replace.clone().filter(|_| replace && f.query.read(cx).focus_handle(cx).is_focused(window)).unwrap_or(f.query.clone());
        if let Some(t) = seed {
            f.query.update(cx, |e, cx| {
                e.buffer.set_text(&t);
                cx.notify();
            });
        }
        target.update(cx, |e, _| e.buffer.select_all());
        window.focus(&target.focus_handle(cx));
        self.query_changed(true, cx);
        cx.notify();
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_find();
        self.find = None;
        window.focus(&self.focus);
        cx.notify();
    }

    pub(super) fn stop_find(&mut self) {
        if let Some(f) = &mut self.find {
            f.count.cancel();
            if let Some(j) = f.jump.take() {
                j.cancel();
            }
        }
    }

    /// The query field or a toggle changed: the first match from where the search began, and
    /// all of them.
    fn query_changed(&mut self, force: bool, cx: &mut Context<Self>) {
        let Some(f) = &mut self.find else { return };
        let text = f.query.read(cx).buffer.text();
        if text == f.opts.query && !force {
            return;
        }
        f.opts.query = text;
        self.last_find = f.opts.clone();
        (f.compiled, f.error) = match Query::new(&f.opts) {
            _ if f.opts.query.is_empty() => (None, None),
            Ok(q) => (Some(Arc::new(q)), None),
            Err(e) => (None, Some(e.trim_start_matches("error: ").to_string())),
        };
        let from = f.origin;
        self.recount(cx);
        self.jump(from, true, cx);
        cx.notify();
    }

    /// Finds all matches again: the text or the query is another one now.
    pub(super) fn recount(&mut self, cx: &mut Context<Self>) {
        let source = self.source();
        let only = self.log.as_ref().filter(|_| self.mode == Mode::Log).and_then(|l| l.shared());
        let Some(f) = &mut self.find else { return };
        f.count.cancel();
        f.matches.clear();
        f.complete = false;
        let (Some(source), Some(q)) = (source, f.compiled.clone()) else { return };
        let job = Job::default();
        f.count = job.clone();
        let bg = cx.background_executor().clone();
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Vec<Range<usize>>>();
        let j = job.clone();
        let pause = bg.timer(PAUSE);
        let work = bg.clone().spawn(async move {
            pause.await;
            let mut batch = Vec::new();
            let mut n = 0;
            let mut sent = std::time::Instant::now();
            bigfile::find::each(&source, &q, source.start()..source.len(), &j, |r| {
                if only.as_ref().is_some_and(|o| o.binary_search(&source.line_start(r.start)).is_err()) {
                    return true;
                }
                batch.push(r);
                n += 1;
                if sent.elapsed() > Duration::from_millis(100) {
                    // Fails when nobody waits for it anymore, and then the job is cancelled too.
                    let _ = tx.unbounded_send(std::mem::take(&mut batch));
                    sent = std::time::Instant::now();
                }
                n < MAX_MATCHES
            });
            let _ = tx.unbounded_send(batch);
        });
        cx.spawn(async move |this, cx| {
            use futures::StreamExt as _;
            while let Some(more) = rx.next().await {
                let on = this.update(cx, |v, cx| {
                    let Some(f) = v.find.as_mut().filter(|_| !job.cancelled()) else { return false };
                    f.matches.extend(more);
                    cx.notify();
                    true
                });
                if !on.unwrap_or(false) {
                    return;
                }
            }
            work.await;
            let _ = this.update(cx, |v, cx| {
                if let Some(f) = v.find.as_mut().filter(|_| !job.cancelled()) {
                    f.complete = true;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Selects the nearest match from `at` on, or before it, around the text's ends.
    fn jump(&mut self, at: usize, forward: bool, cx: &mut Context<Self>) {
        let filtered = self.log.as_ref().filter(|_| self.mode == Mode::Log).is_some_and(|l| l.shown().is_some());
        let Some(source) = self.source() else { return };
        let Some(f) = &mut self.find else { return };
        if let Some(j) = f.jump.take() {
            j.cancel();
        }
        let Some(q) = f.compiled.clone() else { return };
        let known = f.complete && f.matches.len() < MAX_MATCHES;
        if known || filtered {
            // In a filtered log only the shown lines count, and the list has just those.
            let n = f.matches.len();
            let i = f.matches.partition_point(|m| m.start < at);
            let hit = if forward { f.matches.get(i).or(f.matches.first()) } else { i.checked_sub(1).or(n.checked_sub(1)).map(|i| &f.matches[i]) };
            if let Some(m) = hit.cloned() {
                self.show_match(m, cx);
            }
            return;
        }
        let job = Job::default();
        f.jump = Some(job.clone());
        let version = self.version();
        let j = job.clone();
        let task = cx.background_executor().spawn(async move { bigfile::find::next(&source, &q, at, forward, &j) });
        cx.spawn(async move |this, cx| {
            let hit = task.await;
            let _ = this.update(cx, |v, cx| {
                if job.cancelled() || v.version() != version {
                    return;
                }
                if let Some(f) = &mut v.find {
                    f.jump = None;
                }
                if let Some(m) = hit {
                    v.show_match(m, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn show_match(&mut self, m: Range<usize>, cx: &mut Context<Self>) {
        self.select(Selection { anchor: m.start, head: m.end });
        self.goal = None;
        self.reveal();
        self.log_scrolled();
        cx.notify();
    }

    pub(super) fn find_next(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_none() {
            return self.open_find(false, window, cx);
        }
        let r = self.selection().range();
        // A match right after the selected one, not the selected one again.
        self.jump(if forward { r.end } else { r.start }, forward, cx);
    }

    fn replace_one(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let r = self.selection().range();
        let editable = self.editable();
        let (Some(f), Some(s)) = (&self.find, self.source()) else { return };
        let (Some(q), Some(with)) = (f.compiled.clone(), f.replace.as_ref().map(|e| e.read(cx).buffer.text())) else { return };
        // The selection is a match, seen in its own line (`^`, `\b` look around it).
        let from = s.floor(s.line_start(r.start).max(r.start.saturating_sub(AROUND)));
        let near = s.text(from..s.floor(s.line_end(r.end).min(r.end + AROUND)));
        let here = r.start - from..r.end - from;
        if editable && !r.is_empty() && q.ranges(&near, usize::MAX).contains(&here) {
            let new = q.expand(&near, here, &with);
            if let Some(d) = &mut self.doc {
                d.replace(r, &new, Kind::Other);
            }
            self.edited(cx);
        }
        self.find_next(true, window, cx);
    }

    pub fn replace_all(&mut self, cx: &mut Context<Self>) {
        if !self.editable() {
            return self.status(tr("This view is read-only").into(), false, cx);
        }
        let (Some(f), Some(d)) = (&self.find, &self.doc) else { return };
        let (Some(q), Some(with)) = (f.compiled.clone(), f.replace.as_ref().map(|e| e.read(cx).buffer.text())) else { return };
        let (rope, version, regex) = (d.rope().clone(), d.version(), f.opts.regex);
        let total = rope.len_bytes();
        self.run_job(
            tr("Replacing").into(),
            total,
            true,
            cx,
            move |job| bigfile::find::replace_all(&rope, &q, &with, regex, job),
            move |v, result, cx| {
                let Some(d) = v.doc.as_mut().filter(|d| d.version() == version) else { return };
                let message = match result {
                    None => tr("Replace All cancelled; the file was not changed").into(),
                    Some((_, 0)) => tr("0 results").into(),
                    Some((new, n)) => {
                        let head = new.char_to_byte(new.byte_to_char(d.selection.head.min(new.len_bytes())));
                        d.set_rope(new, Selection::caret(head));
                        v.snap_top();
                        v.text_changed(cx);
                        trf("Replaced {n} occurrences", &[("n", &n.to_string())])
                    }
                };
                v.status(message, false, cx);
            },
        );
    }

    /// Matches on a row, for drawing: looked for in what is on screen, so they are there
    /// before the whole text is searched.
    pub(super) fn matches_in(&self, row: &Row, shown: &Shown) -> Vec<Range<usize>> {
        let Some(q) = self.find.as_ref().and_then(|f| f.compiled.as_ref()) else { return Vec::new() };
        let Some(s) = self.source() else { return Vec::new() };
        if s.encoding() != text::encoding::encoding_rs::UTF_8 {
            return q.ranges(&shown.text, usize::MAX).into_iter().map(|r| row.start + shown.source_at(r.start)..row.start + shown.source_at(r.end)).collect();
        }
        let from = s.floor(row.start.saturating_sub(AROUND).max(row.line));
        let near = s.text(from..s.floor((row.end + AROUND).min(row.line_text_end)));
        q.ranges(&near, usize::MAX).into_iter().map(|r| from + r.start..from + r.end).filter(|r| r.end > row.start && r.start < row.end).collect()
    }

    /// Keys of the search fields that the bar handles. False: the field edits as usual.
    pub fn field_key(&mut self, k: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let m = &k.modifiers;
        if self.log_field_key(k, window, cx) {
            return true;
        }
        let Some(f) = &self.find else { return false };
        let in_replace = f.replace.as_ref().is_some_and(|r| r.read(cx).focus_handle(cx).is_focused(window));
        if !in_replace && !f.query.read(cx).focus_handle(cx).is_focused(window) {
            return false;
        }
        match (k.key.as_str(), m.control, m.shift, m.alt) {
            ("escape", false, false, false) => self.close_find(window, cx),
            ("enter", false, false, false) if in_replace => self.replace_one(window, cx),
            ("enter", true, false, true) if in_replace => self.replace_all(cx),
            ("enter" | "f3", false, back, false) => self.find_next(!back, window, cx),
            ("down", false, false, false) if !in_replace => self.find_next(true, window, cx),
            ("up", false, false, false) if !in_replace => self.find_next(false, window, cx),
            ("tab", false, _, false) => {
                if let Some(to) = if in_replace { Some(&f.query) } else { f.replace.as_ref() } {
                    window.focus(&to.focus_handle(cx));
                }
            }
            ("f", true, false, false) => self.open_find(false, window, cx),
            ("r", true, false, false) => self.open_find(true, window, cx),
            ("c" | "w" | "x", false, false, true) => self.toggle(k.key.as_str(), cx),
            _ => return false,
        }
        cx.notify();
        true
    }

    fn toggle(&mut self, what: &str, cx: &mut Context<Self>) {
        let Some(f) = &mut self.find else { return };
        match what {
            "c" => f.opts.case_sensitive = !f.opts.case_sensitive,
            "w" => f.opts.whole_words = !f.opts.whole_words,
            _ => f.opts.regex = !f.opts.regex,
        }
        self.query_changed(true, cx);
    }

    /// "3/17", "120+" while it is still searching, "0 results".
    fn count_label(&self) -> String {
        let Some(f) = self.find.as_ref().filter(|f| f.compiled.is_some()) else { return String::new() };
        let n = f.matches.len();
        let total = if f.complete && n < MAX_MATCHES { n.to_string() } else { format!("{n}+") };
        let current = f.matches.binary_search_by_key(&self.selection().range().start, |m| m.start).ok();
        match current {
            _ if n == 0 && !f.complete => tr("Searching…").into(),
            _ if n == 0 => tr("0 results").into(),
            Some(i) => format!("{}/{total}", i + 1),
            None => trf("{n} results", &[("n", &total)]),
        }
    }

    pub(super) fn render_find_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let label = self.count_label();
        let f = self.find.as_ref()?;
        let bad = f.error.is_some() || (f.complete && f.matches.is_empty() && f.compiled.is_some());
        let input = |e: &Entity<Editor>, bad: bool| {
            let focused = e.read(cx).focus_handle(cx).is_focused(window);
            ui_kit::editor_field(e, "", focused, bad, ui_kit::COMPACT_H, cx).w(px(320.)).min_w(px(140.)).flex_shrink()
        };
        let (query, replace) = (input(&f.query, bad), f.replace.as_ref().map(|r| input(r, false)));
        let toggle = |id: &'static str, label: &'static str, on: bool, key: &'static str| {
            div()
                .id(id)
                .flex_none()
                .px(px(6.))
                .h(ui_px(22.))
                .flex()
                .items_center()
                .rounded(px(4.))
                .cursor_pointer()
                .when(on, |d| d.bg(Theme::selection_row()).text_color(Theme::text()))
                .when(!on, |d| d.text_color(Theme::text_muted()).hover(|s| s.bg(Theme::hover_row())))
                .on_click(cx.listener(move |v, _, _, cx| v.toggle(key, cx)))
                .child(label)
        };
        let row = || div().flex().items_center().gap(px(4.)).child(div().w(px(16.)).flex_none());
        let first = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .child(div().w(px(16.)).flex_none().child(crate::icons::icon("search", 14., Theme::text_muted())))
            .child(query)
            .child(toggle("big-find-case", "Cc", f.opts.case_sensitive, "c"))
            .child(toggle("big-find-words", "W", f.opts.whole_words, "w"))
            .child(toggle("big-find-regex", ".*", f.opts.regex, "x"))
            .child(
                div()
                    .min_w(px(80.))
                    .px(px(6.))
                    .whitespace_nowrap()
                    .text_color(if bad { Theme::error() } else { Theme::text_muted() })
                    .child(f.error.clone().unwrap_or(label)),
            )
            .child(ui_kit::icon_button("big-find-prev", "arrow-up", true).on_click(cx.listener(|v, _, window, cx| v.find_next(false, window, cx))))
            .child(ui_kit::icon_button("big-find-next", "arrow-down", true).on_click(cx.listener(|v, _, window, cx| v.find_next(true, window, cx))))
            .child(div().flex_1())
            .child(ui_kit::icon_button("big-find-close", "x", true).on_click(cx.listener(|v, _, window, cx| v.close_find(window, cx))));
        let second = replace.map(|r| {
            row()
                .child(r)
                .child(ui_kit::button("big-replace", tr("Replace"), true, false).on_click(cx.listener(|v, _, window, cx| v.replace_one(window, cx))))
                .child(ui_kit::button("big-replace-all", tr("Replace All"), true, false).on_click(cx.listener(|v, _, _, cx| v.replace_all(cx))))
        });
        Some(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(4.))
                .px(px(8.))
                .py(px(5.))
                .bg(Theme::panel())
                .border_b_1()
                .border_color(Theme::divider())
                .text_size(ui_px(12.))
                .text_color(Theme::text())
                .child(first)
                .children(second)
                .into_any_element(),
        )
    }

    /// Smokes: opens the bar on this query.
    #[cfg(feature = "smoke")]
    pub fn smoke_find(&mut self, query: &str, replace: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        self.open_find(replace.is_some(), window, cx);
        let Some(f) = &self.find else { return };
        for (e, t) in [(Some(&f.query), Some(query)), (f.replace.as_ref(), replace)] {
            if let (Some(e), Some(t)) = (e.cloned(), t) {
                e.update(cx, |e, cx| {
                    e.buffer.set_text(t);
                    cx.notify();
                });
            }
        }
        self.query_changed(true, cx);
    }

    /// Smokes: matches found, and whether that is all of them.
    #[cfg(feature = "smoke")]
    pub fn smoke_found(&self) -> (usize, bool) {
        self.find.as_ref().map_or((0, false), |f| (f.matches.len(), f.complete))
    }
}
