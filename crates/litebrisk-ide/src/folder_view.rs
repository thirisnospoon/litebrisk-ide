//! Two folders compared, in a tab: what is only on one side and what differs, with a filter by
//! name and by kind of difference. The comparison runs in the background and can be stopped.
//! The view lists and selects; opening a diff, copying and deleting are the workspace's
//! ([`FolderEvent`]). One side may be a server: see `workspace/deploy_ui.rs`.

use crate::editor::{annotate::date, Editor};
use crate::file_open::size_label;
use crate::theme::{ui_font, ui_px, Theme};
use crate::ui_kit::{self, OneLine as _};
use compare::{Entry, Kind, Progress, Row, Status};
use gpui::prelude::*;
use gpui::{
    div, px, uniform_list, App, Context, Entity, FocusHandle, Focusable, Hsla, KeyDownEvent, Modifiers, MouseButton, MouseDownEvent, ScrollStrategy,
    SharedString, UniformListScrollHandle, Window,
};
use i18n::{tr, trf};
use std::collections::HashSet;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

const ROW_H: f32 = 24.;
/// The columns of a side's size and date, and of the sign between them.
const SIDE_W: f32 = 168.;
const SIGN_W: f32 = 34.;

/// What is compared.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sides {
    Local(PathBuf, PathBuf),
    /// The project's folder `sub` (`""` for all of it) on its server `place`, on the left, and
    /// here.
    Server { place: String, sub: String },
}

/// How it is compared; the switches of the bar.
#[derive(Clone, Copy, Debug, Default)]
pub struct Ask {
    pub ignore_line_ends: bool,
    /// Also the folders that the IDE excludes and the files that match the patterns.
    pub everything: bool,
}

pub struct Compared {
    pub rows: Vec<Row>,
    /// Files and folders that could not be read.
    pub unreadable: Vec<String>,
}

pub type CompareFn = Arc<dyn Fn(Ask, &Arc<Progress>) -> Result<Compared, String> + Send + Sync>;

pub enum FolderEvent {
    Open(Row),
    Copy { to_right: bool, rows: Vec<Row> },
    /// Delete the left side's files, on the server.
    Delete(Vec<Row>),
    UndoCopy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    LeftOnly,
    RightOnly,
    Different,
    Equal,
}

impl Class {
    const ALL: [Class; 4] = [Class::LeftOnly, Class::RightOnly, Class::Different, Class::Equal];

    fn of(s: &Status) -> Class {
        match s {
            Status::LeftOnly => Class::LeftOnly,
            Status::RightOnly => Class::RightOnly,
            Status::Equal | Status::EqualText => Class::Equal,
            Status::Different | Status::Undecided | Status::Unreadable(_) => Class::Different,
        }
    }

    fn color(self) -> Hsla {
        match self {
            Class::LeftOnly => Theme::file_deleted(),
            Class::RightOnly => Theme::file_added(),
            Class::Different => Theme::file_modified(),
            Class::Equal => Theme::text_dim(),
        }
    }

    fn sign(self) -> &'static str {
        match self {
            Class::LeftOnly => "←",
            Class::RightOnly => "→",
            Class::Different => "≠",
            Class::Equal => "=",
        }
    }
}

/// What can be done with the selection (looked up when it changes, not at every frame).
#[derive(Clone, Copy, Default)]
struct Can {
    copy_left: bool,
    copy_right: bool,
    delete: bool,
}

/// Whether the row can go to a side: a file that is not the same there.
fn can_copy(r: &Row, to_right: bool) -> bool {
    let (from, to) = if to_right { (&r.left, &r.right) } else { (&r.right, &r.left) };
    r.status != Status::Equal && is_file(from) && (to.is_none() || is_file(to))
}

fn is_file(e: &Option<Entry>) -> bool {
    e.as_ref().is_some_and(|e| e.kind == Kind::File)
}

pub struct FolderView {
    pub title: String,
    pub sides: Sides,
    names: [String; 2],
    compare: CompareFn,
    ask: Ask,
    rows: Vec<Row>,
    counts: [usize; 4],
    shown: [bool; 4],
    /// The rows that pass the filters.
    visible: Vec<usize>,
    /// Chosen rows, by index in `rows`.
    chosen: HashSet<usize>,
    /// The current line of the list, and where a Shift selection started.
    cursor: usize,
    anchor: usize,
    can: Can,
    unreadable: Vec<String>,
    error: Option<String>,
    running: Option<Arc<Progress>>,
    /// There is a copy to take back.
    undo: Option<Vec<compare::transfer::Done>>,
    filter: Entity<Editor>,
    filter_text: String,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
}

impl gpui::EventEmitter<FolderEvent> for FolderView {}

impl Focusable for FolderView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Drop for FolderView {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl FolderView {
    pub fn new(title: String, sides: Sides, names: [String; 2], compare: CompareFn, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| {
            let mut e = Editor::scratch("", cx);
            e.buffer.auto_pairs = false;
            e.is_field = true;
            e
        });
        cx.observe(&filter, |this: &mut Self, f, cx| {
            let text = f.read(cx).text_string().trim().to_lowercase();
            if text != this.filter_text {
                this.filter_text = text;
                this.arrange(cx);
            }
        })
        .detach();
        let mut v = Self {
            title,
            sides,
            names,
            compare,
            ask: Ask::default(),
            rows: Vec::new(),
            counts: [0; 4],
            shown: [true, true, true, false],
            visible: Vec::new(),
            chosen: HashSet::new(),
            cursor: 0,
            anchor: 0,
            can: Can::default(),
            unreadable: Vec::new(),
            error: None,
            running: None,
            undo: None,
            filter,
            filter_text: String::new(),
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
        };
        v.refresh(cx);
        v
    }

    pub fn filter_field(&self) -> &Entity<Editor> {
        &self.filter
    }

    /// The files of the last copy, which Undo Copy takes back.
    pub fn set_undo(&mut self, done: Vec<compare::transfer::Done>, cx: &mut Context<Self>) {
        self.undo = Some(done).filter(|d| !d.is_empty());
        cx.notify();
    }

    pub fn take_undo(&mut self) -> Option<Vec<compare::transfer::Done>> {
        self.undo.take()
    }

    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    fn cancel(&mut self) {
        if let Some(p) = &self.running {
            p.cancel();
        }
    }

    /// Compares again, in the background; the rows of the last time stay until it is done.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.cancel();
        let progress = Arc::new(Progress::default());
        self.running = Some(progress.clone());
        self.error = None;
        let (compare, ask, p) = (self.compare.clone(), self.ask, progress.clone());
        let task = cx.background_executor().spawn(async move { compare(ask, &p) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |v, cx| {
                // A newer comparison has taken its place.
                if !v.running.as_ref().is_some_and(|r| Arc::ptr_eq(r, &progress)) {
                    return;
                }
                v.running = None;
                match res {
                    Ok(c) => {
                        v.unreadable = c.unreadable;
                        v.set_rows(c.rows, cx);
                    }
                    Err(_) if progress.is_cancelled() => v.error = Some(tr("The comparison was cancelled").into()),
                    Err(e) => v.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
        // The count of files is redrawn a few times a second while it runs.
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(200)).await;
            let more = this.update(cx, |v, cx| {
                cx.notify();
                v.running.is_some()
            });
            if !more.unwrap_or(false) {
                break;
            }
        })
        .detach();
        cx.notify();
    }

    fn set_rows(&mut self, rows: Vec<Row>, cx: &mut Context<Self>) {
        let at = self.current().map(|r| r.path.clone());
        self.rows = rows;
        self.counts = [0; 4];
        for r in &self.rows {
            self.counts[Class::of(&r.status) as usize] += 1;
        }
        self.chosen.clear();
        self.arrange(cx);
        // Stay at the same file.
        if let Some(i) = at.and_then(|p| self.visible.iter().position(|i| self.rows[*i].path == p)) {
            (self.cursor, self.anchor) = (i, i);
            self.selection_changed();
        }
    }

    fn arrange(&mut self, cx: &mut Context<Self>) {
        let q = &self.filter_text;
        self.visible = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| self.shown[Class::of(&r.status) as usize] && (q.is_empty() || r.path.to_lowercase().contains(q)))
            .map(|(i, _)| i)
            .collect();
        // What is not seen is not copied.
        let visible: HashSet<usize> = self.visible.iter().copied().collect();
        self.chosen.retain(|i| visible.contains(i));
        self.cursor = self.cursor.min(self.visible.len().saturating_sub(1));
        self.anchor = self.cursor;
        self.selection_changed();
        cx.notify();
    }

    fn current(&self) -> Option<&Row> {
        self.visible.get(self.cursor).map(|i| &self.rows[*i])
    }

    /// The chosen rows in the list's order, else the current one.
    fn selection(&self) -> impl Iterator<Item = &Row> {
        let current = if self.chosen.is_empty() { self.current() } else { None };
        let chosen: &[usize] = if self.chosen.is_empty() { &[] } else { &self.visible };
        current.into_iter().chain(chosen.iter().filter(move |i| self.chosen.contains(*i)).map(move |i| &self.rows[*i]))
    }

    fn selection_changed(&mut self) {
        let server = matches!(self.sides, Sides::Server { .. });
        let can = Can {
            copy_left: self.selection().any(|r| can_copy(r, false)),
            copy_right: self.selection().any(|r| can_copy(r, true)),
            delete: server && self.selection().any(|r| is_file(&r.left)),
        };
        self.can = can;
    }

    fn copy(&mut self, to_right: bool, cx: &mut Context<Self>) {
        let rows: Vec<Row> = self.selection().filter(|r| can_copy(r, to_right)).cloned().collect();
        if !rows.is_empty() && !self.is_running() {
            cx.emit(FolderEvent::Copy { to_right, rows });
        }
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        if self.can.delete && !self.is_running() {
            cx.emit(FolderEvent::Delete(self.selection().filter(|r| is_file(&r.left)).cloned().collect()));
        }
    }

    fn go(&mut self, to: usize, extend: bool, cx: &mut Context<Self>) {
        self.cursor = to.min(self.visible.len().saturating_sub(1));
        self.chosen.clear();
        if extend {
            let (a, b) = (self.anchor.min(self.cursor), self.anchor.max(self.cursor));
            self.chosen.extend(self.visible.iter().skip(a).take(b - a + 1));
        } else {
            self.anchor = self.cursor;
        }
        self.selection_changed();
        self.scroll.scroll_to_item(self.cursor, ScrollStrategy::Top);
        cx.notify();
    }

    fn click(&mut self, line: usize, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus);
        let Modifiers { control, shift, .. } = e.modifiers;
        if control {
            let Some(&row) = self.visible.get(line) else { return };
            if self.chosen.is_empty() {
                self.chosen.extend(self.visible.get(self.cursor));
            }
            if !self.chosen.remove(&row) {
                self.chosen.insert(row);
            }
            (self.cursor, self.anchor) = (line, line);
            self.selection_changed();
            cx.notify();
        } else {
            self.cursor = line;
            self.go(line, shift, cx);
            if e.click_count == 2 {
                self.open(cx);
            }
        }
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        if let Some(r) = self.current() {
            cx.emit(FolderEvent::Open(r.clone()));
        }
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, m) = (e.keystroke.key.as_str(), e.keystroke.modifiers);
        if m.alt || m.platform {
            return;
        }
        if self.filter.read(cx).focus_handle(cx).is_focused(window) {
            match key {
                _ if m.modified() => return,
                "enter" | "down" | "tab" => window.focus(&self.focus),
                "escape" if self.filter_text.is_empty() => window.focus(&self.focus),
                "escape" => self.filter.update(cx, |f, cx| f.replace_all_text("", cx)),
                _ => return,
            }
            return cx.stop_propagation();
        }
        if !self.focus.is_focused(window) {
            return;
        }
        let page = 20;
        let last = self.visible.len().saturating_sub(1);
        match (key, m.control) {
            ("up", false) => self.go(self.cursor.saturating_sub(1), m.shift, cx),
            ("down", false) => self.go(self.cursor + 1, m.shift, cx),
            ("pageup", false) => self.go(self.cursor.saturating_sub(page), m.shift, cx),
            ("pagedown", false) => self.go(self.cursor + page, m.shift, cx),
            ("home", _) => self.go(0, m.shift, cx),
            ("end", _) => self.go(last, m.shift, cx),
            ("a", true) => {
                self.chosen = self.visible.iter().copied().collect();
                self.selection_changed();
                cx.notify();
            }
            ("enter", false) => self.open(cx),
            ("right", true) => self.copy(true, cx),
            ("left", true) => self.copy(false, cx),
            ("delete", false) => self.delete(cx),
            ("z", true) if self.undo.is_some() => cx.emit(FolderEvent::UndoCopy),
            ("f", true) => window.focus(&self.filter.read(cx).focus_handle(cx)),
            ("f5", false) => self.refresh(cx),
            ("escape", false) if self.is_running() => self.cancel(),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// The line under the bar: the progress, an error, or what cannot be compared.
    fn note(&self) -> Option<(String, Hsla)> {
        if let Some(p) = &self.running {
            return Some((trf("Comparing… files: {n}", &[("n", &p.done().to_string())]), Theme::text_muted()));
        }
        if let Some(e) = &self.error {
            return Some((e.clone(), Theme::error()));
        }
        let first = self.unreadable.first()?;
        let first = if first.is_empty() { "/" } else { first };
        let text = trf("Could not be read: {n}, the first is {first}", &[("n", &self.unreadable.len().to_string()), ("first", first)]);
        Some((text, Theme::warning()))
    }

    fn toggle(&self, id: &'static str, label: &'static str, on: bool, set: fn(&mut Ask), cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id(id)
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(6.))
            .px(px(6.))
            .h(ui_px(24.))
            .rounded(px(4.))
            .cursor_pointer()
            .hover(|s| s.bg(Theme::hover_row()))
            .child(crate::workspace::checkbox(Some(on)))
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                set(&mut this.ask);
                this.refresh(cx);
            }))
    }

    fn render_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.filter.read(cx).focus_handle(cx).is_focused(window);
        let server = matches!(self.sides, Sides::Server { .. });
        let label = |c: Class| match c {
            Class::LeftOnly if server => tr("Only on Server"),
            Class::RightOnly if server => tr("Only Here"),
            Class::LeftOnly => tr("Only Left"),
            Class::RightOnly => tr("Only Right"),
            Class::Different => tr("Different"),
            Class::Equal => tr("Equal"),
        };
        let chips = Class::ALL.map(|c| {
            let i = c as usize;
            ui_kit::chip(("folder-class", i), format!("{} {}", label(c), self.counts[i]), self.shown[i], false).flex_shrink_0().on_click(cx.listener(
                move |this, _, _, cx| {
                    this.shown[i] = !this.shown[i];
                    this.arrange(cx);
                },
            ))
        });
        let idle = !self.is_running();
        let can = self.can;
        let button = |id, label: &'static str, on: bool| ui_kit::button(id, label, on, false).h(ui_px(ui_kit::COMPACT_H));
        div()
            .flex_shrink_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .py(px(5.))
            .border_b_1()
            .border_color(Theme::divider())
            .text_size(ui_px(12.))
            .child(ui_kit::editor_field(&self.filter, tr("Filter files"), focused, false, ui_kit::COMPACT_H, cx).w(px(190.)))
            .children(chips)
            .child(self.toggle("folder-eol", tr("Ignore line endings"), self.ask.ignore_line_ends, |a| a.ignore_line_ends = !a.ignore_line_ends, cx))
            .child(self.toggle("folder-all", tr("Show excluded"), self.ask.everything, |a| a.everything = !a.everything, cx))
            .child(
                button("folder-left", if server { tr("← Upload") } else { tr("← Copy to Left") }, idle && can.copy_left)
                    .on_click(cx.listener(|this, _, _, cx| this.copy(false, cx))),
            )
            .child(
                button("folder-right", if server { tr("Download →") } else { tr("Copy to Right →") }, idle && can.copy_right)
                    .on_click(cx.listener(|this, _, _, cx| this.copy(true, cx))),
            )
            .when(server, |d| {
                d.child(button("folder-delete", tr("Delete on Server…"), idle && can.delete).on_click(cx.listener(|this, _, _, cx| this.delete(cx))))
            })
            .when(self.undo.is_some(), |d| {
                d.child(button("folder-undo", tr("Undo Copy"), idle).on_click(cx.listener(|_, _, _, cx| cx.emit(FolderEvent::UndoCopy))))
            })
            .child(match idle {
                true => button("folder-refresh", tr("Refresh"), true).on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                false => button("folder-cancel", tr("Cancel"), true).on_click(cx.listener(|this, _, _, _| this.cancel())),
            })
    }

    fn render_row(&self, line: usize, focused: bool, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(&i) = self.visible.get(line) else { return div().into_any_element() };
        let r = &self.rows[i];
        let class = Class::of(&r.status);
        let on = self.chosen.contains(&i) || (self.chosen.is_empty() && line == self.cursor);
        let side = |e: &Option<Entry>| {
            let text = match e {
                None => String::new(),
                Some(Entry { kind: Kind::Dir, .. }) => tr("empty folder").into(),
                Some(Entry { kind: Kind::Link(to), .. }) => format!("→ {to}"),
                Some(e) => format!("{} · {}", size_label(e.size), date(e.mtime.div_euclid(1000))),
            };
            div().w(ui_px(SIDE_W)).flex_shrink_0().px(px(6.)).text_color(Theme::text_muted()).child(div().one_line().child(text))
        };
        let detail = match &r.status {
            Status::EqualText => Some(tr("only line endings differ").to_string()),
            Status::Unreadable(e) => Some(e.clone()),
            _ => r.right_path.clone(),
        };
        div()
            .id(("folder-row", line))
            .h(ui_px(ROW_H))
            .w_full()
            .flex()
            .items_center()
            .text_size(ui_px(12.5))
            .when(on, |d| d.bg(if focused { Theme::selection_row() } else { Theme::hover_row() }))
            .when(!on, |d| d.hover(|s| s.bg(Theme::hover_row())))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .pl(px(10.))
                    .flex()
                    .gap(px(8.))
                    .child(div().min_w_0().one_line().text_color(if class == Class::Equal { Theme::text_muted() } else { class.color() }).child(r.path.clone()))
                    .children(detail.map(|t| div().flex_1().min_w(px(40.)).one_line().text_color(Theme::text_dim()).child(t))),
            )
            .child(side(&r.left))
            .child(div().w(ui_px(SIGN_W)).flex_shrink_0().text_center().text_color(class.color()).child(class.sign()))
            .child(side(&r.right))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, window, cx| this.click(line, e, window, cx)))
            .into_any_element()
    }

    fn render_head(&self) -> impl IntoElement {
        let side = |t: &str| div().w(ui_px(SIDE_W)).flex_shrink_0().px(px(6.)).child(div().one_line().child(t.to_string()));
        div()
            .h(ui_px(ROW_H))
            .flex_shrink_0()
            .flex()
            .items_center()
            .border_b_1()
            .border_color(Theme::divider())
            .bg(Theme::panel())
            .text_size(ui_px(12.))
            .text_color(Theme::text_muted())
            .child(div().flex_1().min_w_0().pl(px(10.)).one_line().child(tr("File")))
            .child(side(&self.names[0]))
            .child(div().w(ui_px(SIGN_W)).flex_shrink_0())
            .child(side(&self.names[1]))
    }

    /// Why the list is empty.
    fn empty_text(&self) -> &'static str {
        if self.is_running() {
            tr("Comparing…")
        } else if self.error.is_some() {
            tr("Nothing was compared")
        } else if self.rows.is_empty() {
            tr("Both folders are empty")
        } else if self.counts[..3].iter().all(|n| *n == 0) && self.filter_text.is_empty() {
            tr("The folders are the same")
        } else {
            tr("No file matches the filters")
        }
    }
}

impl Render for FolderView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = uniform_list(
            "folder-rows",
            self.visible.len(),
            cx.processor(|this, range: Range<usize>, window: &mut Window, cx| {
                let focused = this.focus.is_focused(window);
                range.map(|l| this.render_row(l, focused, cx)).collect::<Vec<_>>()
            }),
        )
        .track_scroll(self.scroll.clone())
        .size_full();
        let empty = self.visible.is_empty();
        div()
            .size_full()
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .bg(Theme::editor_bg())
            .font_family(ui_font())
            .text_color(Theme::text())
            .on_key_down(cx.listener(Self::key))
            .child(self.render_bar(window, cx))
            .children(self.note().map(|(text, color)| {
                div().id("folder-note").flex_shrink_0().px(px(10.)).py(px(4.)).text_size(ui_px(12.)).text_color(color).child(SharedString::from(text))
            }))
            .child(self.render_head())
            .child(div().flex_1().min_h_0().map(|d| if empty { d.child(ui_kit::empty_state("folder", self.empty_text())) } else { d.child(list) }))
    }
}

#[cfg(feature = "smoke")]
impl FolderView {
    /// The shown rows: sign and path.
    pub fn lines(&self) -> Vec<String> {
        self.visible.iter().map(|i| &self.rows[*i]).map(|r| format!("{} {}", Class::of(&r.status).sign(), r.path)).collect()
    }

    pub fn select_all(&mut self) {
        self.chosen = self.visible.iter().copied().collect();
        self.selection_changed();
    }

    pub fn select_last(&mut self) {
        self.chosen = self.visible.last().copied().into_iter().collect();
        self.selection_changed();
    }

    pub fn open_first(&mut self, cx: &mut Context<Self>) {
        self.go(0, false, cx);
        self.open(cx);
    }

    pub fn copy_selected(&mut self, to_right: bool, cx: &mut Context<Self>) {
        self.copy(to_right, cx);
    }

    pub fn delete_selected(&mut self, cx: &mut Context<Self>) {
        self.delete(cx);
    }
}
