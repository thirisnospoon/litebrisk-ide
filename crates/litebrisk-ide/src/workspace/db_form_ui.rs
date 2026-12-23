//! The dialog the database tools ask in: fields, choices and checkboxes in rows, a small table
//! that shows what will come of them, and the progress of the work with Cancel. All of it can
//! be used with the keyboard alone.

use super::git_merge_ui::{button, dialog_frame};
use super::menu_ui::Entry;
use super::Workspace;
use crate::editor::Editor;
use crate::theme::{mono_font, ui_px, Theme};
use crate::ui_kit;
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{div, px, Context, Entity, FocusHandle, Focusable, KeyDownEvent, ScrollHandle, Window};
use i18n::{tr, trf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Lines of a script that are shown.
const CODE_LINES: usize = 1000;

/// Names a row: what it is, and which of several.
pub(super) type Key = (&'static str, usize);

pub(super) enum Input {
    /// With the text it had when a change was last told.
    Text(Entity<Editor>, String),
    Choice(Vec<String>, usize, FocusHandle),
    Check(bool, FocusHandle),
}

pub(super) struct Item {
    pub key: Key,
    pub label: String,
    /// After a checkbox, or in an empty field.
    pub hint: &'static str,
    pub input: Input,
}

impl Item {
    pub fn text(name: &'static str, label: &str, value: &str, hint: &'static str, cx: &mut Context<Workspace>) -> Item {
        let e = super::clone_ui::field(value, cx);
        cx.observe(&e, move |this: &mut Workspace, e, cx| {
            let Some(f) = &mut this.form else { return };
            let now = e.read(cx).text_string();
            let Some(Item { input: Input::Text(_, was), .. }) = f.items.iter_mut().find(|i| i.key == (name, 0)) else { return };
            if *was != now {
                *was = now;
                this.form_changed((name, 0), cx);
            }
        })
        .detach();
        Item { key: (name, 0), label: label.into(), hint, input: Input::Text(e, value.into()) }
    }

    pub fn choice(key: Key, label: &str, options: Vec<String>, at: usize, cx: &mut Context<Workspace>) -> Item {
        Item { key, label: label.into(), hint: "", input: Input::Choice(options, at, cx.focus_handle()) }
    }

    pub fn check(name: &'static str, hint: &'static str, on: bool, cx: &mut Context<Workspace>) -> Item {
        Item { key: (name, 0), label: String::new(), hint, input: Input::Check(on, cx.focus_handle()) }
    }

    fn focus(&self, cx: &gpui::App) -> FocusHandle {
        match &self.input {
            Input::Text(e, _) => e.read(cx).focus_handle(cx),
            Input::Choice(_, _, f) | Input::Check(_, f) => f.clone(),
        }
    }
}

/// Work that runs while the dialog waits.
#[derive(Clone)]
pub(super) struct Work {
    pub what: String,
    pub cancel: Arc<AtomicBool>,
    pub done: Arc<AtomicU64>,
    /// 0 while it is not known.
    pub total: u64,
    /// Ends the statement the database is busy with.
    pub statement: Option<db::Canceller>,
}

impl Work {
    pub fn new(what: String, total: u64, statement: Option<db::Canceller>) -> Work {
        Work { what, cancel: Arc::default(), done: Arc::default(), total, statement }
    }

    pub fn stop(&self) {
        if self.cancel.load(Ordering::Relaxed) {
            // A second cancel would reach what comes after this work.
            return;
        }
        let cancel = self.cancel.clone();
        let mark = move || cancel.store(true, Ordering::Relaxed);
        match &self.statement {
            Some(c) => c.start(mark),
            None => mark(),
        }
    }
}

type Changed = Rc<dyn Fn(&mut Workspace, Key, &mut Context<Workspace>)>;
type Done = Rc<dyn Fn(&mut Workspace, &mut Window, &mut Context<Workspace>)>;

pub(super) struct Form {
    pub title: String,
    pub note: String,
    /// A statement or a script, as it will run.
    pub code: String,
    pub warning: Option<String>,
    pub items: Vec<Item>,
    /// The names of the columns and rows of values.
    pub table: Option<(Vec<String>, Vec<db::Row>)>,
    pub ok: &'static str,
    /// Something can be lost: Cancel has the focus first, and Enter presses only the button it
    /// is on.
    pub careful: bool,
    pub error: Option<String>,
    pub work: Option<Work>,
    pub changed: Changed,
    pub done: Done,
    ok_focus: FocusHandle,
    cancel_focus: FocusHandle,
    scroll: ScrollHandle,
}

impl Form {
    pub fn new(title: String, ok: &'static str, items: Vec<Item>, done: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static, cx: &mut Context<Workspace>) -> Form {
        Form {
            title,
            note: String::new(),
            code: String::new(),
            warning: None,
            items,
            table: None,
            ok,
            careful: false,
            error: None,
            work: None,
            changed: Rc::new(|_, _, _| {}),
            done: Rc::new(done),
            ok_focus: cx.focus_handle(),
            cancel_focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
        }
    }

    fn input(&self, key: Key) -> Option<&Input> {
        self.items.iter().find(|i| i.key == key).map(|i| &i.input)
    }

    pub fn text(&self, name: &'static str) -> String {
        match self.input((name, 0)) {
            Some(Input::Text(_, t)) => t.trim().to_string(),
            _ => String::new(),
        }
    }

    pub fn choice(&self, key: Key) -> usize {
        match self.input(key) {
            Some(Input::Choice(_, at, _)) => *at,
            _ => 0,
        }
    }

    pub fn checked(&self, name: &'static str) -> bool {
        matches!(self.input((name, 0)), Some(Input::Check(true, _)))
    }

    pub fn set_choice(&mut self, key: Key, to: usize) {
        if let Some(Input::Choice(_, at, _)) = self.items.iter_mut().find(|i| i.key == key).map(|i| &mut i.input) {
            *at = to;
        }
    }

    pub fn set_check(&mut self, name: &'static str, to: bool) {
        if let Some(Input::Check(on, _)) = self.items.iter_mut().find(|i| i.key == (name, 0)).map(|i| &mut i.input) {
            *on = to;
        }
    }

    /// Other options in a choice, the first chosen.
    pub fn set_options(&mut self, key: Key, new: Vec<String>) {
        if let Some(Input::Choice(o, at, _)) = self.items.iter_mut().find(|i| i.key == key).map(|i| &mut i.input) {
            (*o, *at) = (new, 0);
        }
    }

    fn stops(&self, cx: &gpui::App) -> Vec<FocusHandle> {
        self.items.iter().map(|i| i.focus(cx)).chain([self.ok_focus.clone(), self.cancel_focus.clone()]).collect()
    }
}

impl Drop for Form {
    /// Work nobody waits for any more ends, also when the window closes.
    fn drop(&mut self) {
        if let Some(w) = &self.work {
            w.stop();
        }
    }
}

impl Workspace {
    pub(super) fn open_form(&mut self, f: Form, window: &mut Window, cx: &mut Context<Self>) {
        self.popup = None;
        let first = f.stops(cx).into_iter().next().filter(|_| !f.careful).unwrap_or_else(|| f.cancel_focus.clone());
        window.focus(&first);
        self.form = Some(f);
        cx.notify();
    }

    pub(super) fn close_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.form = None;
        self.focus_editor(window, cx);
        cx.notify();
    }

    pub(super) fn form_fields(&self) -> impl Iterator<Item = Entity<Editor>> + '_ {
        self.form.iter().flat_map(|f| &f.items).filter_map(|i| match &i.input {
            Input::Text(e, _) => Some(e.clone()),
            _ => None,
        })
    }

    fn form_changed(&mut self, key: Key, cx: &mut Context<Self>) {
        let Some(f) = &mut self.form else { return };
        f.error = None;
        let changed = f.changed.clone();
        changed(self, key, cx);
        cx.notify();
    }

    pub(super) fn form_error(&mut self, e: String, cx: &mut Context<Self>) {
        if let Some(f) = &mut self.form {
            f.work = None;
            f.error = Some(e);
        }
        cx.notify();
    }

    /// Shows the progress of `work` until it ends.
    pub(super) fn form_work(&mut self, work: Work, cx: &mut Context<Self>) {
        let Some(f) = &mut self.form else { return };
        f.error = None;
        let cancel = work.cancel.clone();
        f.work = Some(work);
        cx.notify();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(200)).await;
            let on = this.update(cx, |this, cx| {
                cx.notify();
                this.form_works(&cancel)
            });
            if !on.unwrap_or(false) {
                break;
            }
        })
        .detach();
    }

    /// The dialog still waits for this work.
    pub(super) fn form_works(&self, cancel: &Arc<AtomicBool>) -> bool {
        self.form.as_ref().and_then(|f| f.work.as_ref()).is_some_and(|w| Arc::ptr_eq(&w.cancel, cancel))
    }

    fn form_cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.form.as_ref().and_then(|f| f.work.as_ref()) {
            // The dialog stays to say what became of it.
            Some(w) => w.stop(),
            None => self.close_form(window, cx),
        }
        cx.notify();
    }

    pub(super) fn form_ok(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(done) = self.form.as_ref().filter(|f| f.work.is_none()).map(|f| f.done.clone()) else { return };
        done(self, window, cx);
        cx.notify();
    }

    pub(super) fn form_set(&mut self, key: Key, to: usize, cx: &mut Context<Self>) {
        if let Some(f) = &mut self.form {
            f.set_choice(key, to);
        }
        self.form_changed(key, cx);
    }

    pub(super) fn form_toggle(&mut self, key: Key, cx: &mut Context<Self>) {
        if let Some(Input::Check(on, _)) = self.form.as_mut().and_then(|f| f.items.iter_mut().find(|i| i.key == key)).map(|i| &mut i.input) {
            *on = !*on;
        }
        self.form_changed(key, cx);
    }

    /// Keys of the dialog. False lets a key typed in one of its fields reach the field.
    pub(super) fn form_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(f) = &self.form else { return false };
        let k = &e.keystroke;
        let plain = !k.modifiers.control && !k.modifiers.alt && !k.modifiers.platform;
        let stops = f.stops(cx);
        let (n, items) = (stops.len(), f.items.len());
        let at = stops.iter().position(|s| s.is_focused(window));
        if f.work.is_some() {
            if k.key == "escape" || (k.key == "enter" && at == Some(n - 1)) {
                self.form_cancel(window, cx);
            }
            return true;
        }
        let item = at.and_then(|i| f.items.get(i)).map(|i| (i.key, &i.input));
        let step = |back: bool| match at {
            Some(i) if back => (i + n - 1) % n,
            Some(i) => (i + 1) % n,
            None => 0,
        };
        let go = |to: usize, window: &mut Window| {
            window.focus(&stops[to]);
            if to < items {
                f.scroll.scroll_to_item(to);
            }
        };
        match (k.key.as_str(), item) {
            ("escape", _) => self.form_cancel(window, cx),
            ("tab", _) if plain => go(step(k.modifiers.shift), window),
            ("enter", _) if at == Some(n - 1) => self.form_cancel(window, cx),
            ("enter", _) if plain && f.careful && at != Some(n - 2) => go(step(false), window),
            ("enter", _) if plain => self.form_ok(window, cx),
            ("up" | "down", _) if plain => go(step(k.key == "up"), window),
            ("left" | "right" | "space", Some((key, Input::Choice(o, i, _)))) if !o.is_empty() => {
                let next = if k.key == "left" { (i + o.len() - 1) % o.len() } else { (i + 1) % o.len() };
                self.form_set(key, next, cx);
            }
            ("space" | "left" | "right", Some((key, Input::Check(..)))) => self.form_toggle(key, cx),
            // A letter goes to the next option that starts with it.
            (_, Some((key, Input::Choice(o, i, _)))) if plain => {
                let Some(c) = crate::keys::typed_text(k).map(str::to_lowercase) else { return true };
                if let Some(next) = (1..=o.len()).map(|d| (i + d) % o.len()).find(|&j| o[j].to_lowercase().starts_with(&c)) {
                    self.form_set(key, next, cx);
                }
            }
            (_, Some((_, Input::Text(..)))) => return false,
            _ => {}
        }
        cx.notify();
        true
    }

    fn form_input(&self, i: usize, item: &Item, window: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let key = item.key;
        let focused = item.focus(cx).is_focused(window);
        match &item.input {
            Input::Text(e, _) => ui_kit::editor_field(e, item.hint, focused, false, ui_kit::CONTROL_H, cx).flex_1().min_w_0().into_any_element(),
            Input::Check(on, f) => ui_kit::checkbox(("form-check", i), *on, focused, item.hint, "")
                .track_focus(f)
                .on_click(cx.listener(move |this, _, _, cx| this.form_toggle(key, cx)))
                .into_any_element(),
            Input::Choice(options, at, f) => {
                let shown = options.get(*at).cloned().unwrap_or_default();
                ui_kit::input_frame(focused, false, ui_kit::CONTROL_H)
                    .id(("form-choice", i))
                    .track_focus(f)
                    .flex_1()
                    .min_w_0()
                    .px(px(8.))
                    .gap(px(6.))
                    .cursor_pointer()
                    .child(div().flex_1().min_w_0().one_line().child(shown))
                    .child(crate::icons::ui_icon("chevron-down", 12., Theme::text_muted()))
                    .when(focused, |d| d.child(ui_kit::focus_ring(ui_kit::RADIUS, 0.)))
                    .on_click(cx.listener(move |this, e: &gpui::ClickEvent, _, cx| {
                        let Some(Input::Choice(options, ..)) = this.form.as_ref().filter(|f| f.work.is_none()).and_then(|f| f.input(key)) else { return };
                        let entries = options
                            .iter()
                            .enumerate()
                            .map(|(i, o)| Entry::Item { label: o.clone(), shortcut: String::new(), enabled: true, run: Rc::new(move |this, _, cx| this.form_set(key, i, cx)) })
                            .collect();
                        this.open_menu(e.position(), entries, cx);
                    }))
                    .into_any_element()
            }
        }
    }

    pub(super) fn render_form(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let f = self.form.as_ref()?;
        let rows: Vec<_> = f
            .items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .child(div().w(ui_px(150.)).flex_none().one_line().text_color(Theme::text_muted()).child(item.label.clone()))
                    .child(self.form_input(i, item, window, cx))
            })
            .collect();
        let cell = |t: String, dim: bool| {
            div().w(ui_px(110.)).flex_none().px(px(6.)).one_line().when(dim, |d| d.text_color(Theme::text_dim())).child(t)
        };
        let table = f.table.as_ref().map(|(head, rows)| {
            div()
                .id("form-table")
                .mt(px(10.))
                .max_h(ui_px(150.))
                .flex_none()
                .overflow_scroll()
                .rounded(px(ui_kit::RADIUS))
                .bg(Theme::editor_bg())
                .text_size(ui_px(12.))
                .child(div().flex().py(px(3.)).font_weight(gpui::FontWeight::SEMIBOLD).children(head.iter().map(|h| cell(h.clone(), false))))
                .children(rows.iter().map(|r| {
                    div().flex().font_family(mono_font()).children(r.iter().map(|v| match v {
                        Some(v) => cell(v.chars().take(60).map(|c| if c.is_control() { ' ' } else { c }).collect(), false),
                        None => cell("null".into(), true),
                    }))
                }))
        });
        let progress = f.work.as_ref().map(|w| {
            let done = w.done.load(Ordering::Relaxed);
            let text = match (w.cancel.load(Ordering::Relaxed), w.total) {
                (true, _) => tr("Cancelling…").to_string(),
                (_, 0) => w.what.clone(),
                (_, total) => trf("{what} {percent}%", &[("what", &w.what), ("percent", &(done * 100 / total).min(100).to_string())]),
            };
            let part = if w.total == 0 { 0. } else { (done as f32 / w.total as f32).min(1.) };
            div()
                .pt(px(10.))
                .child(div().text_color(Theme::text_muted()).child(text))
                .child(div().mt(px(4.)).h(px(4.)).w_full().rounded(px(2.)).bg(Theme::hover_row()).child(div().h_full().w(gpui::relative(part)).rounded(px(2.)).bg(Theme::accent())))
        });
        let busy = f.work.is_some();
        let buttons = div()
            .pt(px(14.))
            .flex_none()
            .flex()
            .justify_end()
            .gap(px(8.))
            .child(
                button("form-cancel", tr("Cancel"), false)
                    .relative()
                    .track_focus(&f.cancel_focus)
                    .when(f.cancel_focus.is_focused(window), |b| b.child(ui_kit::focus_ring(5., 0.)))
                    .on_click(cx.listener(|this, _, window, cx| this.form_cancel(window, cx))),
            )
            .child(
                button("form-ok", f.ok, true)
                    .relative()
                    .track_focus(&f.ok_focus)
                    .when(busy, |b| b.opacity(0.5))
                    .when(f.ok_focus.is_focused(window), |b| b.child(ui_kit::focus_ring(5., 3.)))
                    .on_click(cx.listener(|this, _, window, cx| this.form_ok(window, cx))),
            );
        let body = dialog_frame("form-dialog", 620., &f.title)
            .occlude()
            .when(!f.note.is_empty(), |d| d.child(div().id("form-note").flex_none().max_h(ui_px(120.)).overflow_y_scroll().pb(px(10.)).text_color(Theme::text_muted()).child(f.note.clone())))
            .child(div().id("form-rows").track_scroll(&f.scroll).flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap(px(6.)).children(rows))
            .children(table)
            .when(!f.code.is_empty(), |d| {
                d.child(
                    div()
                        .id("form-code")
                        .flex_none()
                        .max_h(ui_px(260.))
                        .overflow_y_scroll()
                        .p(px(8.))
                        .rounded(px(ui_kit::RADIUS))
                        .bg(Theme::editor_bg())
                        .font_family(mono_font())
                        .text_size(ui_px(12.))
                        .children(f.code.lines().take(CODE_LINES).map(|l| div().min_h(ui_px(16.)).child(l.replace('\t', "    ")))),
                )
            })
            .children(f.warning.clone().map(|w| div().pt(px(10.)).flex_none().text_color(Theme::warning()).child(w)))
            .children(f.error.clone().map(|e| div().id("form-error").pt(px(10.)).flex_none().max_h(ui_px(90.)).overflow_y_scroll().text_color(Theme::error()).child(e)))
            .children(progress)
            .child(buttons);
        Some(div().absolute().inset_0().occlude().flex().items_center().justify_center().child(body).into_any_element())
    }
}
