//! The history slider: over a file's text, the file as it was at each moment of its past, with
//! a slider through the moments of Local History and Git. What changed since the moment
//! before is highlighted. Versions are loaded in the background, around the slider first;
//! until one is there the nearest loaded one shows. The file itself is not touched: Restore
//! is an event for the workspace.

mod timeline;

use crate::diff_view::{expand_tabs, line_text, tool};
use crate::editor::{masked, masked_message, Editor};
use crate::scrollbar::{scrollbar, BarState, Source as BarSource};
use crate::theme::{mono_font, ui_font, ui_px, Theme};
use crate::ui_kit;
use futures::channel::mpsc;
use futures::StreamExt as _;
use git::{LineChangeKind, Repo};
use gpui::prelude::*;
use gpui::{
    canvas, div, fill, point, px, size, uniform_list, Animation, AnimationExt as _, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent,
    ListHorizontalSizingBehavior, MouseButton, MouseMoveEvent, MouseUpEvent, Pixels, ScrollStrategy, SharedString, UniformListScrollHandle, WeakEntity, Window,
};
use i18n::{mark, tr, trf};
use settings::{font_size, line_height};
use std::cell::Cell;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use timeline::{Loaded, Moment, Source, Store, Text, Version};

/// How long the changed lines take to settle.
const FADE: Duration = Duration::from_millis(420);
/// Characters of a line that are drawn.
const MAX_LINE: usize = 2000;
const TRACK_H: f32 = 26.;
/// Room at the ends of the track for the thumb.
const TRACK_PAD: f32 = 9.;

pub enum HistoryEvent {
    Close,
    /// The file has no past to show.
    Nothing,
    /// The text to put into the file, and what it is.
    Restore(Arc<Text>, String),
}

/// Stops the work behind a flag when it is dropped or replaced.
#[derive(Default)]
struct Stop(Arc<AtomicBool>);

impl Drop for Stop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

pub struct HistoryView {
    editor: WeakEntity<Editor>,
    path: PathBuf,
    repo: Option<Repo>,
    lang: Option<syntax::Lang>,
    moments: Vec<Moment>,
    /// Why Git's versions are missing.
    git_error: Option<String>,
    store: Store,
    /// The moment the slider is at.
    at: usize,
    /// The moment whose text is on screen: `at`, or the nearest loaded one.
    shown: usize,
    /// The buffer version that Now shows.
    now_version: u64,
    /// The versions being loaded, and what stops that.
    batch: Vec<usize>,
    stop: Stop,
    /// After the next load the first change comes into view.
    reveal: bool,
    dragging: bool,
    track: Rc<Cell<Bounds<Pixels>>>,
    scroll: UniformListScrollHandle,
    bar: BarState,
    focus: FocusHandle,
    _editor_changes: gpui::Subscription,
}

impl EventEmitter<HistoryEvent> for HistoryView {}

impl Focusable for HistoryView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

/// "2026-12-22 14:05" in local time, for milliseconds in UTC.
pub(crate) fn date_time(at: i64) -> String {
    let secs = at.div_euclid(1000) + platform::clock::local_offset_secs();
    let of_day = secs.rem_euclid(86_400);
    format!("{} {:02}:{:02}", crate::editor::annotate::date(secs), of_day / 3600, of_day / 60 % 60)
}

/// The moment at `x` of a track with `n` of them, `w` wide.
fn moment_at(x: f32, w: f32, n: usize) -> usize {
    let part = (x - TRACK_PAD) / (w - 2. * TRACK_PAD).max(1.);
    (part.clamp(0., 1.) * n.saturating_sub(1) as f32).round() as usize
}

fn place_of(i: usize, w: f32, n: usize) -> f32 {
    TRACK_PAD + (w - 2. * TRACK_PAD).max(1.) * i as f32 / n.saturating_sub(1).max(1) as f32
}

impl HistoryView {
    /// The history of `editor`'s file at `path`, with the commits of `repo`.
    pub fn new(editor: &Entity<Editor>, path: PathBuf, repo: Option<Repo>, top_line: usize, cx: &mut Context<Self>) -> Self {
        let changes = cx.observe(editor, |this, _, cx| this.editor_changed(cx));
        let lang = syntax::Lang::from_path(&path);
        let v = Self {
            editor: editor.downgrade(),
            path,
            repo,
            lang,
            moments: Vec::new(),
            git_error: None,
            store: Store::default(),
            at: 0,
            shown: 0,
            now_version: 0,
            batch: Vec::new(),
            stop: Stop::default(),
            reveal: false,
            dragging: false,
            track: Default::default(),
            scroll: UniformListScrollHandle::new(),
            bar: Default::default(),
            focus: cx.focus_handle(),
            _editor_changes: changes,
        };
        v.scroll.scroll_to_item_strict(top_line, ScrollStrategy::Top);
        let (path, repo, cancel) = (v.path.clone(), v.repo.clone(), v.stop.0.clone());
        let read = cx.background_executor().spawn(async move { timeline::read(&path, repo.as_ref(), &cancel) });
        cx.spawn(async move |this, cx| {
            let (moments, error) = read.await;
            let _ = this.update(cx, |this, cx| this.found(moments, error, cx));
        })
        .detach();
        v
    }

    fn found(&mut self, moments: Vec<Moment>, error: Option<String>, cx: &mut Context<Self>) {
        self.git_error = error;
        if moments.len() < 2 && self.git_error.is_none() {
            return cx.emit(HistoryEvent::Nothing);
        }
        self.store = Store::new(moments.len());
        self.at = moments.len() - 1;
        self.shown = self.at;
        self.moments = moments;
        self.read_now(cx);
        cx.notify();
    }

    /// The text of the editor is what Now shows; it is prepared in the background.
    fn read_now(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.upgrade() else { return };
        let e = editor.read(cx);
        self.now_version = e.buffer.version();
        let (rope, error, lang, version) = (e.buffer.rope().clone(), e.read_error.clone(), self.lang, self.now_version);
        let now = cx.background_executor().spawn(async move {
            match error {
                Some(e) if rope.len_bytes() == 0 => Version::None(e),
                _ => Version::Text(Arc::new(Text::new(rope.to_string(), lang))),
            }
        });
        let last = self.moments.len() - 1;
        // Its neighbor again too, for the changes between them.
        let before = last.checked_sub(1).and_then(|i| self.store.version(i)).cloned();
        cx.spawn(async move |this, cx| {
            let now = now.await;
            let changes = match (before.as_ref().and_then(Version::text).cloned(), now.text().cloned()) {
                (Some(a), Some(b)) => Some(cx.background_executor().spawn(async move { git::line_changes(a.as_str(), b.as_str()) }).await),
                _ => None,
            };
            let _ = this.update(cx, |this, cx| {
                if this.now_version != version {
                    return;
                }
                this.take(Loaded::Version(last, now), cx);
                if let Some(c) = changes {
                    this.take(Loaded::Changes(last, c), cx);
                }
                this.load_more(cx);
            });
        })
        .detach();
    }

    fn editor_changed(&mut self, cx: &mut Context<Self>) {
        let version = self.editor.upgrade().map(|e| e.read(cx).buffer.version());
        if !self.moments.is_empty() && version.is_some_and(|v| v != self.now_version) {
            self.read_now(cx);
        }
    }

    fn take(&mut self, loaded: Loaded, cx: &mut Context<Self>) {
        self.store.put(loaded, self.at);
        self.show_nearest();
        cx.notify();
    }

    /// Loads what is next around the slider, unless a load is under way.
    fn load_more(&mut self, cx: &mut Context<Self>) {
        if !self.batch.is_empty() {
            return;
        }
        // Now comes from the editor.
        let last = self.moments.len().saturating_sub(1);
        self.batch = self.store.wanted(self.at).into_iter().filter(|i| *i != last).collect();
        if self.batch.is_empty() {
            return;
        }
        let wanted: Vec<(usize, Source)> = self.batch.iter().map(|i| (*i, self.moments[*i].source.clone())).collect();
        let beside = self.batch.iter().flat_map(|i| [i.checked_sub(1), Some(i + 1)]).flatten();
        let known = beside.filter_map(|i| Some((i, self.store.version(i)?.clone()))).collect();
        self.stop = Stop::default();
        let (repo, lang, cancel) = (self.repo.clone(), self.lang, self.stop.0.clone());
        let (tx, mut rx) = mpsc::unbounded();
        cx.background_executor()
            .spawn(async move {
                timeline::load(&wanted, known, repo.as_ref(), lang, &cancel, &mut |l| {
                    // The view is gone: `cancel` is set too.
                    let _ = tx.unbounded_send(l);
                });
            })
            .detach();
        cx.spawn(async move |this, cx| {
            while let Some(l) = rx.next().await {
                if this.update(cx, |this, cx| this.take(l, cx)).is_err() {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.batch.clear();
                this.load_more(cx);
            });
        })
        .detach();
    }

    /// Puts the text of the moment nearest to the slider on screen, at the same place.
    fn show_nearest(&mut self) {
        let Some(to) = self.store.nearest(self.at) else { return };
        if to != self.shown {
            let old = self.text(self.shown).cloned();
            if let (Some(old), Some(new)) = (old, self.text(to)) {
                let top = self.top_line();
                let moved = old.line_in(new, top);
                if moved != top {
                    self.scroll.scroll_to_item_strict(moved, ScrollStrategy::Top);
                }
            }
            self.shown = to;
        }
        if self.reveal && self.shown == self.at && (self.at == 0 || self.store.changes(self.at).is_some() || self.text(self.at).is_none()) {
            self.reveal = false;
            self.reveal_change();
        }
    }

    fn text(&self, i: usize) -> Option<&Arc<Text>> {
        self.store.version(i)?.text()
    }

    fn top_line(&self) -> usize {
        (-f32::from(self.scroll.0.borrow().base_handle.offset().y) / line_height()).max(0.) as usize
    }

    fn page(&self) -> usize {
        (f32::from(self.scroll.0.borrow().base_handle.bounds().size.height) / line_height()).max(1.) as usize
    }

    /// The first change of the shown version comes into view when none is.
    fn reveal_change(&mut self) {
        let (top, page) = (self.top_line(), self.page());
        let Some(changes) = self.store.changes(self.shown).filter(|c| !c.is_empty()) else { return };
        let visible = changes.iter().any(|c| c.lines.start < top + page && c.lines.end.max(c.lines.start + 1) > top);
        if !visible {
            self.scroll.scroll_to_item(changes[0].lines.start, ScrollStrategy::Center);
        }
    }

    fn go(&mut self, to: usize, reveal: bool, cx: &mut Context<Self>) {
        let to = to.min(self.moments.len().saturating_sub(1));
        if to == self.at {
            return;
        }
        self.at = to;
        self.reveal = reveal;
        // The load under way is for another place.
        if self.store.version(to).is_none() && !self.batch.contains(&to) {
            self.stop = Stop::default();
        }
        self.show_nearest();
        self.load_more(cx);
        cx.notify();
    }

    /// The next (previous) change of the shown version.
    fn jump(&mut self, next: bool, cx: &mut Context<Self>) {
        let Some(changes) = self.store.changes(self.shown) else { return };
        let middle = self.top_line() + self.page() / 2;
        let mut starts = changes.iter().map(|c| c.lines.start);
        let to = if next { starts.find(|s| *s > middle) } else { starts.rfind(|s| *s < middle) };
        if let Some(to) = to {
            self.scroll.scroll_to_item_strict(to, ScrollStrategy::Center);
            cx.notify();
        }
    }

    fn scroll_lines(&self, lines: isize) {
        let to = self.top_line().saturating_add_signed(lines);
        self.scroll.scroll_to_item_strict(to.min(self.text(self.shown).map_or(0, |t| t.lines() - 1)), ScrollStrategy::Top);
    }

    /// Whether the slider's version is on screen and is not what the file is now.
    fn restorable(&self) -> Option<&Arc<Text>> {
        let last = self.moments.len().checked_sub(1)?;
        self.text(self.at).filter(|_| self.at < last && self.shown == self.at)
    }

    fn restore(&mut self, cx: &mut Context<Self>) {
        if let Some(t) = self.restorable().cloned() {
            cx.emit(HistoryEvent::Restore(t, date_time(self.moments[self.at].at)));
        }
    }

    /// True when the key was the slider's.
    pub fn key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let k = &e.keystroke;
        let m = k.modifiers;
        if m.alt || m.platform {
            return false;
        }
        match (k.key.as_str(), m.control) {
            ("escape", false) => cx.emit(HistoryEvent::Close),
            ("enter", true) => self.restore(cx),
            ("left", _) => self.go(self.at.saturating_sub(if m.control { 10 } else { 1 }), true, cx),
            ("right", _) => self.go(self.at + if m.control { 10 } else { 1 }, true, cx),
            ("home", false) => self.go(0, true, cx),
            ("end", false) => self.go(usize::MAX, true, cx),
            ("up", false) => self.scroll_lines(-1),
            ("down", false) => self.scroll_lines(1),
            ("pageup", false) => self.scroll_lines(1 - self.page() as isize),
            ("pagedown", false) => self.scroll_lines(self.page() as isize - 1),
            ("f7", false) => self.jump(!m.shift, cx),
            _ => return false,
        }
        cx.notify();
        true
    }

    fn drag(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let b = self.track.get();
        self.go(moment_at(f32::from(x - b.left()), f32::from(b.size.width), self.moments.len()), false, cx);
    }

    fn row(&self, t: &Text, i: usize) -> gpui::AnyElement {
        let (line, colors) = t.line(i);
        let cut = line.char_indices().nth(MAX_LINE).map_or(line.len(), |(at, _)| at);
        // A secret that is cut is known by what follows.
        let masked = settings::hide_secrets().then(|| masked(line, Some(&self.path), t.pem)).filter(|m| *m != line);
        let (shown, map) = match &masked {
            // One bullet for a character: the colors move by characters.
            Some(m) => {
                let mut map = vec![0; line.len() + 1];
                for ((from, c), (to, b)) in line.char_indices().zip(m.char_indices()) {
                    map[from..from + c.len_utf8()].fill(to);
                    map[from + c.len_utf8()] = to + b.len_utf8();
                }
                (&m[..map[cut]], Some(map))
            }
            None => (&line[..cut], None),
        };
        let (expanded, tabs) = expand_tabs(shown);
        let to = |at: usize| tabs[map.as_ref().map_or(at, |m| m[at]).min(tabs.len() - 1)];
        let colors: Vec<_> = colors.into_iter().map(|(r, kind)| (to(r.start)..to(r.end), kind)).filter(|c| !c.0.is_empty()).collect();
        let changes = self.store.changes(self.shown).unwrap_or_default();
        let near = changes.partition_point(|c| c.lines.end.max(c.lines.start + 1) <= i);
        let change = changes.get(near).filter(|c| c.lines.contains(&i)).map(|c| c.kind);
        // Lines that went are marked between the ones that are left.
        let gone = changes.get(near).is_some_and(|c| c.lines.is_empty() && c.lines.start == i);
        let gone_after = i + 1 == t.lines() && changes.last().is_some_and(|c| c.lines.is_empty() && c.lines.start > i);
        let color = change.map(|k| if k == LineChangeKind::Added { (Theme::diff_added_bg(), Theme::vcs_added()) } else { (Theme::diff_modified_bg(), Theme::vcs_modified()) });
        let digits = t.lines().to_string().len().max(3);
        let row = div()
            .relative()
            .w_full()
            .h(px(line_height()))
            .flex()
            .items_center()
            .whitespace_nowrap()
            .children(color.map(|(bg, _)| {
                let back = div().absolute().top_0().left_0().size_full().bg(bg);
                if settings::animations() {
                    let id = SharedString::from(format!("history-{}-{i}", self.shown));
                    back.with_animation(id, Animation::new(FADE).with_easing(gpui::ease_out_quint()), |d, t| d.opacity(t)).into_any_element()
                } else {
                    back.into_any_element()
                }
            }))
            .child(
                div()
                    .relative()
                    .flex_none()
                    .w(px(font_size() * 0.62 * digits as f32 + 22.))
                    .pr(px(12.))
                    .flex()
                    .justify_end()
                    .text_color(Theme::gutter_fg())
                    .child((i + 1).to_string())
                    .children(color.map(|(_, edge)| div().absolute().right(px(2.)).top_0().w(px(3.)).h(px(line_height())).bg(edge))),
            )
            .child(div().relative().child(line_text(expanded.into(), &colors, &[], gpui::transparent_black())));
        let mark = || div().absolute().left_0().w_full().h(px(2.)).bg(Theme::vcs_deleted());
        row.when(gone, |r| r.child(mark().top_0())).when(gone_after, |r| r.child(mark().bottom_0())).into_any_element()
    }

    /// Time, author and message of the moment at the slider.
    fn about(&self) -> (String, String) {
        let Some(m) = self.moments.get(self.at) else { return (tr("Loading…").into(), String::new()) };
        let when = format!("{}  ·  {}", date_time(m.at), crate::ago::ago(m.at / 1000));
        match &m.source {
            Source::Now => (tr("Now").into(), tr("The file as it is").into()),
            Source::Local(r) => (when, trf("Local History: {what}", &[("what", r.label.title())])),
            Source::Commit(c) => {
                let hash = c.commit.short();
                (when, format!("{}  ·  {}  ·  {hash}", c.commit.author, masked_message(&c.commit.subject)))
            }
        }
    }

    /// What changed, or why that is not on screen.
    fn note(&self) -> String {
        if self.moments.is_empty() {
            return String::new();
        }
        if self.shown != self.at || self.store.version(self.at).is_none() {
            return tr("Loading…").into();
        }
        let renamed = match &self.moments[self.at].source {
            Source::Commit(c) if self.repo.as_ref().and_then(|r| r.rel(&self.path)).is_some_and(|now| now != c.path) => Some(trf("then {path}", &[("path", &c.path)])),
            _ => None,
        };
        let changes = match self.store.changes(self.at) {
            Some([]) => Some(tr("No changes").to_string()),
            Some(c) => {
                let (added, removed) = c.iter().fold((0, 0), |(a, r), c| (a + c.lines.len(), r + c.base.len()));
                Some(format!("+{added}  −{removed}"))
            }
            None if self.at == 0 => Some(tr("The oldest version").to_string()),
            None => None,
        };
        changes.into_iter().chain(renamed).collect::<Vec<_>>().join("  ·  ")
    }

    fn render_track(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (n, at, bounds, view) = (self.moments.len(), self.at, self.track.clone(), cx.entity());
        let commits: Vec<bool> = self.moments.iter().map(|m| matches!(m.source, Source::Commit(_))).collect();
        let dragging = self.dragging;
        div()
            .id("history-track")
            .h(ui_px(TRACK_H))
            .flex_1()
            .min_w_0()
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &gpui::MouseDownEvent, _, cx| {
                    this.dragging = true;
                    this.drag(e.position.x, cx);
                    cx.notify();
                }),
            )
            .child(
                canvas(
                    move |b, _, _| bounds.set(b),
                    move |b, _, window, _| {
                        let (w, middle) = (f32::from(b.size.width), b.top() + b.size.height / 2.);
                        let x = |i: usize| b.left() + px(place_of(i, w, n));
                        let bar = |from: Pixels, to: Pixels, color| fill(Bounds::new(point(from, middle - px(1.5)), size(to - from, px(3.))), color).corner_radii(px(1.5));
                        if n == 0 {
                            return;
                        }
                        window.paint_quad(bar(x(0), x(n - 1), Theme::divider()));
                        window.paint_quad(bar(x(0), x(at), Theme::accent()));
                        // Marks that would touch are left out: the commits are the ones to see.
                        let mut last = [f32::MIN; 2];
                        for (i, commit) in commits.iter().enumerate() {
                            let (at, last) = (place_of(i, w, n), &mut last[usize::from(*commit)]);
                            if at - *last < 4. {
                                continue;
                            }
                            *last = at;
                            let (h, color) = if *commit { (12., Theme::text_muted()) } else { (6., Theme::text_dim()) };
                            window.paint_quad(fill(Bounds::new(point(x(i) - px(1.), middle - px(h / 2.)), size(px(2.), px(h))), color));
                        }
                        let r = 7.;
                        window.paint_quad(fill(Bounds::new(point(x(at) - px(r), middle - px(r)), size(px(2. * r), px(2. * r))), Theme::accent()).corner_radii(px(r)));
                        if dragging {
                            // Anywhere in the window, until the button is up.
                            window.on_mouse_event({
                                let view = view.clone();
                                move |e: &MouseMoveEvent, phase, _, cx| {
                                    if phase.capture() {
                                        view.update(cx, |this, cx| if e.pressed_button == Some(MouseButton::Left) { this.drag(e.position.x, cx) } else { this.drag_end(cx) });
                                    }
                                }
                            });
                            window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                                if phase.capture() {
                                    view.update(cx, |this, cx| this.drag_end(cx));
                                }
                            });
                        }
                    },
                )
                .size_full(),
            )
    }

    fn drag_end(&mut self, cx: &mut Context<Self>) {
        self.dragging = false;
        // Where the slider was left, the change is what one looks for.
        self.reveal = true;
        self.show_nearest();
        cx.notify();
    }

    /// Smokes: (moments, the slider's place, whether its version is on screen, that text, its changes).
    #[cfg(feature = "smoke")]
    pub fn for_smoke(&self) -> (usize, usize, bool, String, usize) {
        let text = self.text(self.shown).map_or(String::new(), |t| t.as_str().to_string());
        (self.moments.len(), self.at, self.shown == self.at && self.store.version(self.at).is_some(), text, self.store.changes(self.at).map_or(0, <[_]>::len))
    }
}

impl Render for HistoryView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (when, what) = self.about();
        let ready = self.restorable().is_some();
        let count = if self.moments.is_empty() { String::new() } else { format!("{} / {}", self.at + 1, self.moments.len()) };
        let body = match self.store.version(self.shown) {
            Some(Version::Text(t)) => {
                let (n, longest) = (t.lines(), t.longest);
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        uniform_list(
                            "history-lines",
                            n,
                            cx.processor(|this, range: Range<usize>, _, _| match this.text(this.shown).cloned() {
                                Some(t) => range.filter(|i| *i < t.lines()).map(|i| this.row(&t, i)).collect(),
                                None => Vec::new(),
                            }),
                        )
                        .track_scroll(self.scroll.clone())
                        .with_width_from_item(Some(longest))
                        .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
                        .size_full()
                        .font_family(mono_font())
                        .text_size(px(font_size()))
                        .text_color(Theme::text()),
                    )
                    .child(scrollbar(BarSource::list(&self.scroll), self.bar.clone()))
            }
            other => {
                let why = if let Some(Version::None(why)) = other { why.clone() } else { tr("Loading…").into() };
                div().flex_1().min_h_0().flex().items_center().justify_center().font_family(ui_font()).text_color(Theme::text_dim()).child(why)
            }
        };
        div()
            .id("history-view")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(Theme::editor_bg())
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .px(px(12.))
                    .py(px(6.))
                    .bg(Theme::panel())
                    .border_b_1()
                    .border_color(Theme::divider())
                    .font_family(ui_font())
                    .text_size(ui_px(12.5))
                    .text_color(Theme::text())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(div().flex_none().font_weight(gpui::FontWeight::SEMIBOLD).child(when))
                            .child(div().flex_1().min_w_0().truncate().text_color(Theme::text_muted()).child(what))
                            .child(
                                ui_kit::button("history-restore", tr("Restore This Version"), ready, true)
                                    .tooltip(|_, cx| cx.new(|_| crate::workspace::Tip(tr("Puts this text into the file (Ctrl+Enter); Ctrl+Z takes it back").into())).into())
                                    .when(ready, |b| b.on_click(cx.listener(|this, _, _, cx| this.restore(cx)))),
                            )
                            .child(tool("history-close", "x", mark("Close (Esc)"), false).on_click(cx.listener(|_, _, _, cx| cx.emit(HistoryEvent::Close)))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_color(Theme::text_dim())
                            .child(tool("history-older", "chevron-left", mark("Older (Left)"), false).on_click(cx.listener(|this, _, _, cx| this.go(this.at.saturating_sub(1), true, cx))))
                            .child(self.render_track(cx))
                            .child(tool("history-newer", "chevron-right", mark("Newer (Right)"), false).on_click(cx.listener(|this, _, _, cx| this.go(this.at + 1, true, cx))))
                            .child(div().flex_none().min_w(ui_px(60.)).child(count))
                            .child(div().flex_none().min_w(ui_px(90.)).max_w(ui_px(260.)).truncate().child(self.note())),
                    )
                    .children(self.git_error.as_ref().map(|e| div().truncate().text_color(Theme::warning()).child(trf("The commits are not shown: {error}", &[("error", e)])))),
            )
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_on_the_track() {
        for n in [1, 2, 7, 700] {
            for i in 0..n {
                assert_eq!(moment_at(place_of(i, 900., n), 900., n), i, "{i} of {n}");
            }
        }
        assert_eq!((moment_at(-50., 900., 7), moment_at(5000., 900., 7), moment_at(3., 0., 7)), (0, 6, 0));
        assert_eq!(moment_at(100., 900., 0), 0);
    }
}
