//! The Log view: levels colored and switched on and off, a text filter, and following what is
//! written to the file. Lines are looked through in the background; the ones that match are
//! shown as they are found.

use super::{field, paint, BigView, Mode};
use crate::editor::Editor;
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use bigfile::log::{Filter, Level, Spec, LEVELS, MAX_LINES};
use bigfile::Job;
use gpui::prelude::*;
use gpui::{div, px, AnyElement, Context, Entity, Focusable as _, Keystroke, Subscription, Task, Window};
use i18n::{tr, trf};
use std::sync::Arc;
use std::time::{Duration, Instant};

const PAUSE: Duration = Duration::from_millis(200);
const SHOW: Duration = Duration::from_millis(100);
/// How often a followed file is looked at.
const FOLLOW: Duration = Duration::from_millis(500);

pub(super) struct LogState {
    levels: u8,
    text: Entity<Editor>,
    /// The text the filter uses now.
    wanted: String,
    /// The starts of the shown lines; none: all lines are.
    only: Option<Arc<Vec<usize>>>,
    job: Option<Job>,
    /// The filter after the last line it has seen, to go on when the file grows.
    seen: Option<(Filter, usize)>,
    /// Looks at the file again and again; on while there is one.
    follow: Option<Task<()>>,
    /// Scrolled away from the end: new lines do not move the text.
    paused: bool,
    _sub: Subscription,
}

impl LogState {
    pub fn new(cx: &mut Context<BigView>) -> Self {
        let text = field("", cx);
        let sub = cx.observe(&text, |v: &mut BigView, _, cx| v.log_text_changed(cx));
        LogState { levels: Spec::ALL, text, wanted: String::new(), only: None, job: None, seen: None, follow: None, paused: false, _sub: sub }
    }

    pub fn stop(&mut self) {
        if let Some(j) = self.job.take() {
            j.cancel();
        }
    }

    /// The lines are of another file now.
    pub fn forget(&mut self) {
        self.stop();
        (self.only, self.seen) = (None, None);
    }

    pub fn unfollow(&mut self) {
        self.follow = None;
    }

    pub fn shown(&self) -> Option<&[usize]> {
        self.only.as_ref().map(|o| o.as_slice())
    }
    pub fn shared(&self) -> Option<Arc<Vec<usize>>> {
        self.only.clone()
    }
    pub fn field(&self) -> &Entity<Editor> {
        &self.text
    }

    fn spec(&self) -> Spec {
        let query = search::Options { query: self.wanted.clone(), ..Default::default() };
        // Not a regex, so it always compiles unless it is empty.
        Spec { levels: self.levels, text: search::Query::new(&query).ok().map(Arc::new) }
    }
}

impl BigView {
    fn log_text_changed(&mut self, cx: &mut Context<Self>) {
        let Some(l) = &mut self.log else { return };
        let t = l.text.read(cx).buffer.text();
        if t != l.wanted {
            l.wanted = t;
            self.refilter(cx);
        }
    }

    fn toggle_level(&mut self, level: Level, cx: &mut Context<Self>) {
        if let Some(l) = &mut self.log {
            l.levels ^= level.bit();
            self.refilter(cx);
        }
    }

    /// Looks through all lines again.
    pub(super) fn refilter(&mut self, cx: &mut Context<Self>) {
        if self.mode != Mode::Log {
            return;
        }
        let Some(l) = &mut self.log else { return };
        l.stop();
        l.seen = None;
        let spec = l.spec();
        if spec.shows_all() {
            l.only = None;
            self.snap_top();
            self.recount(cx);
            return cx.notify();
        }
        self.scan(Filter::new(spec), None, true, cx);
    }

    /// Runs the filter from where it was. `fresh`: its lines take the place of the shown ones,
    /// once there are some, so the text does not blink while typing.
    fn scan(&mut self, mut filter: Filter, from: Option<usize>, fresh: bool, cx: &mut Context<Self>) {
        let Some(source) = self.source() else { return };
        let Some(l) = &mut self.log else { return };
        let job = Job::default();
        l.job = Some(job.clone());
        let from = from.unwrap_or(source.start());
        let bg = cx.background_executor().clone();
        let pause = bg.timer(if fresh { PAUSE } else { Duration::ZERO });
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Vec<usize>>();
        let j = job.clone();
        let work = bg.spawn(async move {
            pause.await;
            let (mut batch, mut n, mut sent) = (Vec::new(), 0, Instant::now());
            let end = filter.scan(&source, from, &j, |lines| {
                n += lines.len();
                batch.extend(lines);
                if sent.elapsed() > SHOW {
                    // Fails when nobody waits for it anymore, and then the job is cancelled too.
                    let _ = tx.unbounded_send(std::mem::take(&mut batch));
                    sent = Instant::now();
                }
                n < MAX_LINES
            });
            let _ = tx.unbounded_send(batch);
            (filter, end)
        });
        cx.spawn(async move |this, cx| {
            use futures::StreamExt as _;
            let mut fresh = fresh;
            while let Some(lines) = rx.next().await {
                let on = this.update(cx, |v, cx| {
                    let Some(l) = v.log.as_mut().filter(|_| !job.cancelled()) else { return false };
                    let only = Arc::make_mut(l.only.get_or_insert_with(Default::default));
                    if std::mem::take(&mut fresh) {
                        only.clear();
                    }
                    only.extend(lines);
                    v.follow_end(cx);
                    v.snap_top();
                    cx.notify();
                    true
                });
                if !on.unwrap_or(false) {
                    return;
                }
            }
            let state = work.await;
            let _ = this.update(cx, |v, cx| {
                let Some(l) = v.log.as_mut().filter(|_| !job.cancelled()) else { return };
                l.job = None;
                l.seen = Some(state);
                v.recount(cx);
                v.scan_rest(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Lines written since the filter ran.
    fn scan_rest(&mut self, cx: &mut Context<Self>) {
        let len = self.source().map_or(0, |s| s.len());
        let Some(l) = self.log.as_mut().filter(|l| l.job.is_none() && l.seen.as_ref().is_some_and(|s| s.1 < len)) else { return };
        if let Some((filter, from)) = l.seen.take() {
            self.scan(filter, Some(from), false, cx);
        }
    }

    /// The file has more lines than before.
    pub(super) fn log_grew(&mut self, cx: &mut Context<Self>) {
        self.scan_rest(cx);
        if self.log.as_ref().is_some_and(|l| l.only.is_none()) {
            self.recount(cx);
        }
        self.follow_end(cx);
    }

    // --- Following --------------------------------------------------------------------------

    pub fn toggle_follow(&mut self, cx: &mut Context<Self>) {
        let Some(l) = &mut self.log else { return };
        l.paused = false;
        if l.follow.take().is_none() {
            l.follow = Some(cx.spawn(async move |this, cx| loop {
                if this.update(cx, |v, cx| v.check_disk(cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(FOLLOW).await;
            }));
            self.follow_end(cx);
        }
        cx.notify();
    }

    pub(super) fn follow_end(&mut self, cx: &mut Context<Self>) {
        if self.log.as_ref().is_some_and(|l| l.follow.is_some() && !l.paused) {
            (self.top, self.offset) = (usize::MAX, 0.);
            self.snap_top();
            cx.notify();
        }
    }

    /// The user scrolled or moved the caret: following waits until the end is on screen again.
    pub(super) fn log_scrolled(&mut self) {
        let at_end = self.at_end();
        if let Some(l) = &mut self.log {
            l.paused = !at_end;
        }
    }

    // --- The bar ------------------------------------------------------------------------------

    /// Keys of the filter field.
    pub(super) fn log_field_key(&mut self, k: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(l) = self.log.as_ref().filter(|l| self.mode == Mode::Log && l.text.read(cx).focus_handle(cx).is_focused(window)) else { return false };
        if k.modifiers.modified() {
            return false;
        }
        match k.key.as_str() {
            "escape" if !l.wanted.is_empty() => l.text.clone().update(cx, |e, cx| {
                e.buffer.set_text("");
                cx.notify();
            }),
            "escape" | "enter" | "down" | "tab" => window.focus(&self.focus),
            _ => return false,
        }
        cx.notify();
        true
    }

    /// How many lines are shown, or how far the file is read.
    fn log_note(&self) -> String {
        let Some(s) = self.source() else { return String::new() };
        let Some(l) = &self.log else { return String::new() };
        let percent = |done: usize| (done * 100).checked_div(s.len()).unwrap_or(100).min(100).to_string();
        match (&l.only, &l.job, &self.loading) {
            (Some(o), Some(j), _) => trf("{n} lines, {percent}%", &[("n", &o.len().to_string()), ("percent", &percent(j.done()))]),
            (Some(o), None, _) if o.len() >= MAX_LINES => trf("the first {n} lines", &[("n", &o.len().to_string())]),
            (Some(o), None, _) => trf("{n} lines", &[("n", &o.len().to_string())]),
            (None, _, Some(j)) => trf("Reading… {percent}%", &[("percent", &percent(j.done()))]),
            (None, _, None) => {
                let size = crate::file_open::size_label(self.stamp.len);
                trf("{n} lines, {size}", &[("n", &s.lines().0.to_string()), ("size", &size)])
            }
        }
    }

    pub(super) fn render_log_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let l = self.log.as_ref().filter(|_| self.mode == Mode::Log && self.error.is_none())?;
        let focused = l.text.read(cx).focus_handle(cx).is_focused(window);
        let name = |level: Level| match level {
            Level::Trace => "Trace",
            Level::Debug => "Debug",
            Level::Info => "Info",
            Level::Warn => "Warn",
            Level::Error => "Error",
            Level::Fatal => "Fatal",
        };
        let chips = LEVELS.map(|level| {
            let on = l.levels & level.bit() != 0;
            div()
                .id(name(level))
                .flex_none()
                .px(px(6.))
                .h(ui_px(20.))
                .flex()
                .items_center()
                .rounded(px(4.))
                .cursor_pointer()
                .hover(|s| s.bg(Theme::hover_row()))
                .text_color(if on { paint::level_color(level) } else { Theme::text_dim() })
                .when(!on, |d| d.line_through())
                .on_click(cx.listener(move |v, _, _, cx| v.toggle_level(level, cx)))
                .child(name(level))
        });
        let follow = div()
            .id("big-follow")
            .flex_none()
            .px(px(6.))
            .h(ui_px(20.))
            .flex()
            .items_center()
            .gap(px(4.))
            .rounded(px(4.))
            .cursor_pointer()
            .when(l.follow.is_some(), |d| d.bg(Theme::selection_row()))
            .when(l.follow.is_none(), |d| d.hover(|s| s.bg(Theme::hover_row())))
            .tooltip(|_, cx| cx.new(|_| crate::workspace::Tip(tr("Show new lines as they are written").into())).into())
            .on_click(cx.listener(|v, _, _, cx| v.toggle_follow(cx)))
            .child(crate::icons::ui_icon("arrow-down-to-line", 13., Theme::text_muted()))
            .child(if l.follow.is_some() && l.paused { tr("Paused") } else { tr("Follow") });
        Some(
            div()
                .flex_none()
                .h(ui_px(30.))
                .flex()
                .items_center()
                .gap(px(4.))
                .pl(px(8.))
                .pr(px(18.))
                .border_b_1()
                .border_color(Theme::divider())
                .font_family(crate::theme::ui_font())
                .text_size(ui_px(12.))
                .text_color(Theme::text())
                .child(ui_kit::editor_field(&l.text, tr("Filter lines"), focused, false, ui_kit::COMPACT_H, cx).w(px(180.)).min_w(px(100.)).flex_shrink())
                .children(chips)
                .child(follow)
                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(Theme::text_muted()).child(self.log_note()))
                .children(self.switch(cx))
                .into_any_element(),
        )
    }

    /// Smokes: shows only these levels and lines with `text`.
    #[cfg(feature = "smoke")]
    pub fn smoke_filter(&mut self, levels: &[Level], text: &str, cx: &mut Context<Self>) {
        let Some(l) = &mut self.log else { return };
        l.levels = if levels.is_empty() { Spec::ALL } else { levels.iter().map(|x| x.bit()).sum() };
        l.wanted = text.into();
        l.text.clone().update(cx, |e, _| e.buffer.set_text(text));
        self.refilter(cx);
    }

    /// Smokes: the number of shown lines when the filter is done.
    #[cfg(feature = "smoke")]
    pub fn smoke_shown(&self) -> Option<usize> {
        let l = self.log.as_ref()?;
        l.job.is_none().then(|| l.only.as_ref().map(|o| o.len())).flatten()
    }
}
