//! Settings (Ctrl+Alt+S): a tree of pages with a search over it on the left, the page on the
//! right. What is on the pages is declared in `settings_ui/*.rs`. Also font zoom
//! (Alt+Shift+. / Alt+Shift+, / Ctrl+wheel).

mod appearance;
mod editor;
mod page;
#[cfg(feature = "smoke")]
mod smoke;
mod work;

use super::Workspace;
use crate::theme::ui_px;
use crate::theme::Theme;
use crate::ui_kit::{self, OneLine as _};
use gpui::prelude::*;
use gpui::{div, px, Context, Window};
use i18n::{tr, trf};
use keymap::Action;
pub(super) use page::Row;
use page::{Control, Found, Page};
use settings::{self as settings, Settings};
use std::rc::Rc;
use std::sync::LazyLock;

/// A control's `on_click` handler.
pub(super) type ClickHandler = Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static>;

/// The tree, from the top down.
static PAGES: LazyLock<Vec<&'static Page>> = LazyLock::new(|| [appearance::PAGES, editor::PAGES, work::PAGES].into_iter().flatten().collect());

/// The project's state file with the page that was open last.
const LAST_PAGE: &str = "settings-page";

/// The labels of fields and choices stand in a column of this width.
const LABEL_W: f32 = 150.;

pub struct SettingsDialog {
    /// The settings when the dialog opened (Cancel goes back to them).
    orig: Settings,
    pub draft: Settings,
    /// Installed monospaced fonts we offer.
    fonts: Vec<String>,
    /// Its place in `PAGES`.
    page: usize,
    focus: Focus,
    query: String,
    found: Found,
    /// The row the dialog was opened for.
    marked: Option<&'static str>,
    tree_scroll: gpui::ScrollHandle,
    body_scroll: gpui::ScrollHandle,
    theme_scroll: gpui::ScrollHandle,
    theme_bar: crate::scrollbar::BarState,
    pub startup: super::startup_ui::Draft,
    /// The bottom left of the page's button that opens a menu.
    menu_at: Rc<std::cell::Cell<gpui::Point<gpui::Pixels>>>,
}

/// What has the keyboard. Tab goes from the search over the page's rows to the buttons.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Focus {
    /// The search, and the tree under it: the arrows go over the pages.
    Search,
    /// The row with this id.
    Row(&'static str),
    Cancel,
    Ok,
}

/// The part of a row that is pressed.
#[derive(Clone, Copy)]
enum Part {
    Whole,
    /// − or + of a stepper.
    Step(f32),
    /// One of the choices.
    At(usize),
}

/// A line of the page.
#[derive(Clone, Copy)]
enum Line {
    Title(&'static str),
    Row(&'static Row),
}

fn row_of(id: &str) -> Option<&'static Row> {
    PAGES.iter().flat_map(|p| p.groups).flat_map(|g| g.rows).find(|r| r.id == id)
}

/// The rows that can be found by name elsewhere (Find Action), with the page each is on.
pub(super) fn all_rows() -> impl Iterator<Item = (&'static Row, String)> {
    let s = settings::current();
    let on = |i: usize| page::path(&PAGES, i).iter().map(|p| tr(p.name)).collect::<Vec<_>>().join(" › ");
    PAGES.iter().enumerate().flat_map(move |(i, p)| {
        let s = s.clone();
        p.groups.iter().flat_map(|g| g.rows).filter(move |r| !r.label.is_empty() && (r.when)(&s)).map(move |r| (r, on(i)))
    })
}

impl SettingsDialog {
    /// The levels were saved by their own dialog: neither OK nor Cancel takes them back.
    pub(super) fn keep_inspections(&mut self, levels: &std::collections::BTreeMap<String, settings::InspectionLevel>) {
        self.draft.inspections = levels.clone();
        self.orig.inspections = levels.clone();
    }

    /// The page from top to bottom, as it is drawn and as Tab goes over it.
    fn lines(&self) -> Vec<Line> {
        let mut out = Vec::new();
        for g in PAGES[self.page].groups {
            let mut rows = g.rows.iter().filter(|r| (r.when)(&self.draft)).map(Line::Row).peekable();
            if rows.peek().is_some() && !g.title.is_empty() {
                out.push(Line::Title(g.title));
            }
            out.extend(rows);
        }
        out
    }

    fn stops(&self) -> Vec<Focus> {
        let rows = self.lines().into_iter().filter_map(|l| match l {
            Line::Row(r) if r.takes_focus() => Some(Focus::Row(r.id)),
            _ => None,
        });
        [Focus::Search].into_iter().chain(rows).chain([Focus::Cancel, Focus::Ok]).collect()
    }

    /// The row with the focus.
    fn row(&self) -> Option<&'static Row> {
        match self.focus {
            Focus::Row(id) => row_of(id),
            _ => None,
        }
    }

    /// Typing goes into it.
    fn typing(&self) -> bool {
        self.focus == Focus::Search || self.row().is_some_and(|r| matches!(r.control, Control::Text(_)))
    }

    fn set_focus(&mut self, f: Focus) {
        self.focus = f;
        if let Focus::Row(id) = f {
            if let Some(i) = self.lines().iter().position(|l| matches!(l, Line::Row(r) if r.id == id)) {
                self.body_scroll.scroll_to_item(i);
            }
        }
    }

    /// Tab and Shift+Tab; the arrows go over the rows only.
    fn step_focus(&mut self, back: bool, rows_only: bool) {
        let stops = self.stops();
        // From the search down is to what it found: that row is the one that looks chosen.
        let found = stops.iter().find(|f| matches!(f, Focus::Row(id) if self.found.rows.contains(id)));
        if let Some(f) = found.filter(|_| !back && self.focus == Focus::Search) {
            return self.set_focus(*f);
        }
        let at = stops.iter().position(|f| *f == self.focus).unwrap_or(0);
        let next = stops[if back { at + stops.len() - 1 } else { at + 1 } % stops.len()];
        if !rows_only || matches!(next, Focus::Row(_)) {
            self.set_focus(next);
        }
    }

    fn set_page(&mut self, page: usize) {
        self.page = page;
        self.body_scroll = gpui::ScrollHandle::new();
        if let Some(i) = self.shown_pages().iter().position(|p| *p == page) {
            self.tree_scroll.scroll_to_item(i);
        }
    }

    /// The pages in the tree: all, or what the search found and what is above it.
    fn shown_pages(&self) -> Vec<usize> {
        if self.query.trim().is_empty() {
            (0..PAGES.len()).collect()
        } else {
            self.found.pages.clone()
        }
    }

    fn search(&mut self, f: impl FnOnce(&mut String)) {
        self.focus = Focus::Search;
        self.marked = None;
        f(&mut self.query);
        self.found = page::search(&PAGES, &self.query);
        if let Some(first) = self.found.hits.first().filter(|_| !self.found.hits.contains(&self.page)) {
            self.set_page(*first);
        }
        // The first row that was found is in sight.
        let found = self.lines().iter().position(|l| matches!(l, Line::Row(r) if self.found.rows.contains(&r.id)));
        self.body_scroll.scroll_to_item(found.unwrap_or(0));
    }
}

impl Workspace {
    pub(super) fn settings_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            Action::Settings => self.open_settings(window),
            Action::IncreaseFontSize | Action::DecreaseFontSize | Action::ResetFontSize => {
                let size = settings::zoom(match action {
                    Action::IncreaseFontSize => Some(1.0),
                    Action::DecreaseFontSize => Some(-1.0),
                    _ => None,
                });
                self.status = format!("Editor font size: {size}");
                window.refresh();
            }
            Action::ZoomInIde | Action::ZoomOutIde | Action::ResetIdeZoom => {
                let z = settings::zoom_ide(match action {
                    Action::ZoomInIde => Some(0.1),
                    Action::ZoomOutIde => Some(-0.1),
                    _ => None,
                });
                self.status = format!("IDE zoom: {:.0}%", z * 100.);
                window.refresh();
            }
            Action::QuickSwitchTheme => self.open_theme_switch(cx),
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn open_settings(&mut self, window: &mut Window) {
        let s = settings::current();
        let fonts = font_choices(&s.editor_font, window);
        let theme_scroll = gpui::ScrollHandle::new();
        super::theme_ui::grid_reveal(&s.theme, &theme_scroll);
        let last = std::fs::read_to_string(project::state_file(&self.root, LAST_PAGE)).unwrap_or_default();
        let mut d = SettingsDialog {
            orig: s.clone(),
            draft: s,
            fonts,
            page: 0,
            focus: Focus::Search,
            query: String::new(),
            found: Found::default(),
            marked: None,
            tree_scroll: Default::default(),
            body_scroll: Default::default(),
            theme_scroll,
            theme_bar: Default::default(),
            startup: self.startup_draft(),
            menu_at: Default::default(),
        };
        d.set_page(PAGES.iter().position(|p| p.id == last.trim()).unwrap_or(1));
        self.settings_dialog = Some(d);
    }

    /// Settings with its page `id` open.
    pub(super) fn open_settings_page(&mut self, id: &str, window: &mut Window) {
        self.open_settings(window);
        if let (Some(d), Some(i)) = (self.settings_dialog.as_mut(), PAGES.iter().position(|p| p.id == id)) {
            d.set_page(i);
        }
    }

    /// The setting `id` on its page, marked and with the keyboard; opens the dialog if need be.
    pub(super) fn settings_show_row(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_dialog.is_none() {
            self.open_settings(window);
        }
        if let (Some(d), Some(page)) = (self.settings_dialog.as_mut(), page::page_of(&PAGES, id)) {
            d.search(String::clear);
            d.set_page(page);
            d.set_focus(Focus::Row(id));
            d.marked = Some(id);
        }
        cx.notify();
    }

    fn keep_settings_page(&mut self, id: &str) {
        let path = project::state_file(&self.root, LAST_PAGE);
        if std::fs::read_to_string(&path).is_ok_and(|t| t == id) {
            return;
        }
        // Only a convenience: without it the dialog opens on its first page.
        if let Err(e) = project::create_state_dir(&self.root).and_then(|_| std::fs::write(path, id)) {
            eprintln!("litebrisk: the settings page was not remembered: {e}");
        }
    }

    /// Change the draft and show it at once.
    pub(super) fn settings_edit(&mut self, f: impl FnOnce(&mut Settings), window: &mut Window) {
        let Some(mut d) = self.settings_dialog.take() else { return };
        f(&mut d.draft);
        self.show_settings(&mut d.draft, window);
        self.settings_dialog = Some(d);
    }

    /// The action of a switch of this dialog: turns it over and says which way.
    pub(super) fn toggle_setting(&mut self, action: Action, flag: fn(&mut Settings) -> &mut bool, window: &mut Window) {
        let mut s = settings::current();
        let on = flag(&mut s);
        *on = !*on;
        let name = tr(action.info().title);
        self.status = if *on { trf("{setting}: on", &[("setting", name)]) } else { trf("{setting}: off", &[("setting", name)]) };
        self.keep_settings(&s, window);
    }

    fn settings_theme(&mut self, id: &'static str, window: &mut Window, _: &mut Context<Self>) {
        self.settings_edit(|s| s.theme = id.into(), window);
        if let Some(d) = self.settings_dialog.as_mut() {
            d.focus = Focus::Row("theme");
        }
    }

    /// The theme that was just made is the dialog's choice.
    pub(super) fn settings_set_theme(&mut self, id: &str, window: &mut Window) {
        self.settings_edit(|s| s.theme = id.into(), window);
        if let Some(d) = &self.settings_dialog {
            super::theme_ui::grid_reveal(id, &d.theme_scroll);
        }
    }

    /// The theme `id` was deleted: Cancel must not bring it back, nor the settings file name it.
    pub(super) fn settings_forget_theme(&mut self, id: &str, instead: &str, window: &mut Window) {
        let Some(mut d) = self.settings_dialog.take() else { return };
        if d.draft.theme == id {
            d.draft.theme = instead.into();
            self.show_settings(&mut d.draft, window);
        }
        if d.orig.theme == id {
            d.orig.theme = instead.into();
            if let Err(e) = settings::save(&d.orig) {
                self.status = trf("Cannot save settings: {err}", &[("err", &e.to_string())]);
            }
        }
        self.settings_dialog = Some(d);
    }

    /// Brings the sizes of `s` within their limits and applies it, without saving.
    pub(super) fn show_settings(&mut self, s: &mut Settings, window: &mut Window) {
        s.font_size = s.font_size.clamp(settings::MIN_FONT_SIZE, settings::MAX_FONT_SIZE);
        s.ui_font_size = s.ui_font_size.clamp(settings::MIN_UI_FONT_SIZE, settings::MAX_UI_FONT_SIZE);
        s.line_spacing = (s.line_spacing.clamp(0.8, 2.0) * 10.0).round() / 10.0;
        settings::apply(s);
        // The Scratches root keeps its name in the tree; it follows a language switch.
        let scratch = super::scratch_ui::scratch_dir();
        if let Some(n) = self.tree.nodes.iter_mut().find(|n| n.parent.is_none() && n.path == scratch) {
            n.name = tr(super::scratch_ui::ROOT_NAME).into();
        }
        window.refresh();
    }

    pub(super) fn settings_close(&mut self, ok: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.settings_dialog.take() else { return };
        if ok {
            settings::apply(&d.draft);
            if let Err(e) = settings::save(&d.draft) {
                self.status = trf("Cannot save settings: {err}", &[("err", &e.to_string())]);
            }
            self.startup_save(&d.startup, cx);
            if d.draft.taskbar_recent != d.orig.taskbar_recent {
                self.update_taskbar_recent(cx);
            }
            let checks = |s: &Settings| [s.env_names, s.package_versions, s.config_files, s.docstring_params, s.vulnerable_packages, s.type_ignores];
            if checks(&d.draft) != checks(&d.orig) {
                self.relint_all(cx);
            }
            if (d.draft.complexity_hints, d.draft.complexity_limit) != (d.orig.complexity_hints, d.orig.complexity_limit) {
                self.relint_all(cx);
            }
            if (d.draft.notebook_problems, d.draft.type_ignores) != (d.orig.notebook_problems, d.orig.type_ignores) {
                self.check_notebooks(cx);
            }
        } else {
            settings::apply(&d.orig);
        }
        self.power_changed(cx);
        self.keep_settings_page(PAGES[d.page].id);
        window.refresh();
        self.focus_editor(window, cx);
        cx.notify();
    }

    pub(super) fn settings_key(&mut self, e: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let Some(d) = self.settings_dialog.as_mut() else { return };
        cx.notify();
        let row = d.row();
        let plain = !k.modifiers.control && !k.modifiers.alt;
        match k.key.as_str() {
            "escape" => return self.settings_close(false, window, cx),
            // Enter is OK, unless Cancel has the focus.
            "enter" => {
                let ok = d.focus != Focus::Cancel;
                return self.settings_close(ok, window, cx);
            }
            "tab" => return d.step_focus(k.modifiers.shift, false),
            "f" if k.modifiers.control => return d.focus = Focus::Search,
            "backspace" if d.typing() => {
                let all = k.modifiers.control;
                return self.settings_type(
                    |t| {
                        if all {
                            t.clear();
                        } else {
                            t.pop();
                        }
                    },
                    window,
                );
            }
            "v" if k.modifiers.control => {
                if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    self.settings_type(|s| s.push_str(t.lines().next().unwrap_or_default().trim()), window);
                }
                return;
            }
            "space" if plain && !d.typing() => {
                return match d.focus {
                    Focus::Row(id) => self.settings_press(id, Part::Whole, window, cx),
                    f => self.settings_close(f == Focus::Ok, window, cx),
                };
            }
            key @ ("up" | "down") if d.focus == Focus::Search => {
                let pages = d.shown_pages();
                let at = pages.iter().position(|p| *p == d.page).unwrap_or(0);
                let next = if key == "up" { at.saturating_sub(1) } else { (at + 1).min(pages.len().saturating_sub(1)) };
                if let Some(p) = pages.get(next) {
                    d.set_page(*p);
                }
                return;
            }
            key @ ("up" | "down" | "left" | "right" | "home" | "end") if row.is_some_and(|r| matches!(r.control, Control::Themes)) => {
                if let Some(id) = super::theme_ui::grid_step(&d.draft.theme, key) {
                    super::theme_ui::grid_reveal(id, &d.theme_scroll);
                    self.settings_theme(id, window, cx);
                }
                return;
            }
            key @ ("up" | "down") => return d.step_focus(key == "up", true),
            key @ ("left" | "right") => {
                if let Some(r) = row {
                    self.settings_step(r, if key == "left" { -1 } else { 1 }, window, cx);
                }
                return;
            }
            _ => {}
        }
        if let Some(t) = crate::keys::typed_text(k).filter(|_| plain) {
            let t = t.to_string();
            // Typing that no field of the page takes is a search.
            if !d.typing() {
                d.focus = Focus::Search;
            }
            self.settings_type(|s| s.push_str(&t), window);
        }
    }

    /// Changes the search or the text field that has the focus.
    fn settings_type(&mut self, f: impl FnOnce(&mut String), window: &mut Window) {
        let Some(d) = self.settings_dialog.as_mut() else { return };
        match d.row().map(|r| &r.control) {
            Some(Control::Text(field)) => self.settings_edit(|s| f(field(s)), window),
            Some(_) => {}
            None if d.focus == Focus::Search => d.search(f),
            None => {}
        }
    }

    /// ← and → on a row with a value.
    fn settings_step(&mut self, r: &'static Row, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.settings_dialog.as_ref() else { return };
        let (at, n) = match r.control {
            Control::Stepper { .. } => return self.settings_press(r.id, Part::Step(by as f32), window, cx),
            Control::Choice { names, at, .. } => (at(&d.draft), names().len()),
            Control::Fonts => (d.fonts.iter().position(|f| f.eq_ignore_ascii_case(&d.draft.editor_font)).unwrap_or(0), d.fonts.len()),
            _ => return,
        };
        self.settings_press(r.id, Part::At(at.saturating_add_signed(by).min(n.saturating_sub(1))), window, cx);
    }

    /// Presses a row (a click, or Space when it has the focus).
    fn settings_press(&mut self, id: &'static str, part: Part, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        match (row_of(id).map(|r| &r.control), part) {
            (Some(Control::Check(flag)), _) => self.settings_edit(
                |s| {
                    let on = flag(s);
                    *on = !*on;
                },
                window,
            ),
            (Some(Control::Stepper { step, .. }), Part::Step(by)) => self.settings_edit(|s| step(s, by), window),
            (Some(Control::Choice { set, .. }), Part::At(i)) => self.settings_edit(|s| set(s, i), window),
            (Some(Control::Fonts), Part::At(i)) => {
                if let Some(name) = self.settings_dialog.as_ref().and_then(|d| d.fonts.get(i).cloned()) {
                    self.settings_edit(|s| s.editor_font = name, window);
                }
            }
            (Some(Control::Open { open, .. }), _) => open(self, window, cx),
            (Some(Control::Language), _) => self.language_menu(cx),
            (Some(Control::StartupTasks), _) => self.startup_menu(cx),
            _ => {}
        }
    }

    /// A click on a part of the row `id`: the row takes the focus and the part is pressed.
    fn settings_click(id: &'static str, part: Part, cx: &mut Context<Self>) -> ClickHandler {
        Box::new(cx.listener(move |this, _: &gpui::ClickEvent, w, cx| {
            if let Some(d) = this.settings_dialog.as_mut() {
                d.focus = Focus::Row(id);
            }
            this.settings_press(id, part, w, cx);
        }))
    }

    /// The Language menu under its button: System, then each language by its own name; the
    /// one chosen is checked.
    fn language_menu(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.settings_dialog.as_ref() else { return };
        let (at, entries) = (d.menu_at.get(), language_entries(&d.draft.language, |this, code, w| this.settings_edit(|s| s.language = code.into(), w)));
        self.open_menu(at, entries, cx);
    }

    fn startup_menu(&mut self, cx: &mut Context<Self>) {
        if let Some(at) = self.settings_dialog.as_ref().map(|d| d.menu_at.get()) {
            self.startup_add_menu(at, cx);
        }
    }

    /// The value of a row: what stands right of its label.
    fn settings_value(&self, d: &SettingsDialog, r: &'static Row, focused: bool, cx: &mut Context<Self>) -> gpui::Div {
        let s = &d.draft;
        let line = || div().flex().flex_wrap().items_center().gap(px(6.));
        let chip = |i: usize, label: String, on: bool, part: Part, cx: &mut Context<Self>| {
            ui_kit::chip((r.id, i), label, on, false).on_click(Self::settings_click(r.id, part, cx))
        };
        // A button whose menu opens under it.
        let menu_button = |label: String, cx: &mut Context<Self>| {
            let at = d.menu_at.clone();
            div()
                .relative()
                .child(ui_kit::chip((r.id, 0usize), format!("{label}  \u{25be}"), false, focused).on_click(Self::settings_click(r.id, Part::Whole, cx)))
                .child(gpui::canvas(move |b, _, _| at.set(gpui::point(b.origin.x, b.bottom() + px(2.))), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
        };
        match &r.control {
            Control::Stepper { show, .. } => line()
                .child(chip(0, "−".into(), false, Part::Step(-1.), cx))
                .child(div().w(px(44.)).flex().justify_center().child(show(s)))
                .child(chip(1, "+".into(), false, Part::Step(1.), cx)),
            Control::Choice { names, at, .. } => {
                let on = at(s);
                let chips: Vec<_> = names().into_iter().enumerate().map(|(i, name)| chip(i, name, i == on, Part::At(i), cx)).collect();
                line().children(chips).children(forced_style(r.id))
            }
            Control::Fonts => {
                let one = |(i, f): (usize, &String)| chip(i, f.clone(), f.eq_ignore_ascii_case(&s.editor_font), Part::At(i), cx).font_family(f.clone());
                line().children(d.fonts.iter().enumerate().map(one).collect::<Vec<_>>())
            }
            Control::Text(field) => {
                let text = field(&mut s.clone()).clone();
                div().flex().child(
                    div()
                        .id(r.id)
                        .flex_1()
                        .child(text_field(text, "", focused))
                        .on_click(Self::settings_click(r.id, Part::Whole, cx)),
                )
            }
            Control::Open { value, button, .. } => {
                let value = value(self, cx);
                line()
                    .when(!value.is_empty(), |l| l.child(div().min_w_0().mr(px(4.)).one_line().child(value)))
                    .child(ui_kit::chip((r.id, 0usize), tr(button).into(), false, focused).on_click(Self::settings_click(r.id, Part::Whole, cx)))
            }
            Control::Language => line().child(menu_button(language_label(&s.language), cx)),
            Control::StartupTasks => {
                let names = self.startup_labels(&d.startup.names);
                let remove = |i: usize| -> ClickHandler {
                    Box::new(cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                        if let Some(d) = this.settings_dialog.as_mut().filter(|d| i < d.startup.names.len()) {
                            d.startup.names.remove(i);
                        }
                        cx.notify();
                    }))
                };
                let chips: Vec<_> = names.into_iter().enumerate().map(|(i, n)| ui_kit::chip((r.id, i + 1), format!("{n}  ×"), false, false).on_click(remove(i))).collect();
                line().children(chips).child(menu_button(tr("Add").into(), cx))
            }
            Control::Check(_) | Control::Themes | Control::FontPreview => div(),
        }
    }

    fn render_settings_row(&self, d: &SettingsDialog, r: &'static Row, cx: &mut Context<Self>) -> gpui::AnyElement {
        let focused = d.focus == Focus::Row(r.id);
        let content = match &r.control {
            Control::Check(flag) => {
                let on = *flag(&mut d.draft.clone());
                let note = if r.note.is_empty() { "" } else { tr(r.note) };
                ui_kit::checkbox(r.id, on, focused, tr(r.label), note).on_click(Self::settings_click(r.id, Part::Whole, cx)).into_any_element()
            }
            Control::Themes => {
                super::theme_ui::theme_grid(&d.draft.theme, focused, px(232.).into(), (&d.theme_scroll, &d.theme_bar), Self::settings_theme, cx).into_any_element()
            }
            Control::FontPreview => font_preview(&d.draft).into_any_element(),
            _ => {
                // Choices and steppers have the ring around them all: the arrows go through them.
                let around = focused && matches!(r.control, Control::Stepper { .. } | Control::Choice { .. } | Control::Fonts);
                let value = self.settings_value(d, r, focused, cx).relative().when(around, |v| v.child(ui_kit::focus_ring(6., 3.)));
                let label = if r.label.is_empty() { "" } else { tr(r.label) };
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(div().w(ui_px(LABEL_W)).flex_shrink_0().text_color(Theme::text_muted()).child(label))
                    .child(value.when(!matches!(r.control, Control::Text(_)), |v| v.flex_initial()).when(matches!(r.control, Control::Text(_)), |v| v.flex_1()).min_w_0())
                    .into_any_element()
            }
        };
        let marked = d.marked == Some(r.id) || d.found.rows.contains(&r.id);
        div()
            .flex_shrink_0()
            .py(px(5.))
            .px(px(8.))
            .rounded(px(5.))
            .when(r.under, |x| x.ml(px(24.)))
            .when(marked, |x| x.bg(Theme::selection_row()))
            .child(content)
            .into_any_element()
    }

    /// A page's name in the tree and over the page.
    fn settings_page_name(&self, p: &Page) -> String {
        if p.id == work::PROJECT {
            let name = self.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            return trf("Project: {name}", &[("name", &name)]);
        }
        tr(p.name).into()
    }

    fn settings_goto(page: usize, cx: &mut Context<Self>) -> ClickHandler {
        Box::new(cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
            if let Some(d) = this.settings_dialog.as_mut() {
                d.set_page(page);
                d.focus = Focus::Search;
            }
            cx.notify();
        }))
    }

    fn render_settings_tree(&self, d: &SettingsDialog, cx: &mut Context<Self>) -> gpui::Div {
        let pages = d.shown_pages();
        let rows: Vec<_> = pages
            .iter()
            .map(|&i| {
                let p = PAGES[i];
                div()
                    .id(("settings-page", i))
                    .flex_shrink_0()
                    .h(ui_px(24.))
                    .pl(px(10. + 14. * p.level as f32))
                    .pr(px(6.))
                    .flex()
                    .items_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .when(i == d.page, |x| x.bg(Theme::selection_row()))
                    .when(i != d.page, |x| x.hover(|s| s.bg(Theme::hover_row())))
                    .when(p.level == 0, |x| x.font_weight(gpui::FontWeight::MEDIUM))
                    .child(div().min_w_0().one_line().child(self.settings_page_name(p)))
                    .on_click(Self::settings_goto(i, cx))
            })
            .collect();
        let none = rows.is_empty();
        div()
            .w(ui_px(230.))
            .flex_shrink_0()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(10.))
            .border_r_1()
            .border_color(Theme::divider())
            .child(
                div()
                    .id("settings-search")
                    .flex_shrink_0()
                    .child(text_field(d.query.clone(), tr("Search settings"), d.focus == Focus::Search))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(d) = this.settings_dialog.as_mut() {
                            d.focus = Focus::Search;
                        }
                        cx.notify();
                    })),
            )
            .child(div().id("settings-tree").flex_1().min_h_0().overflow_y_scroll().track_scroll(&d.tree_scroll).flex().flex_col().children(rows))
            .when(none, |x| x.child(div().absolute().top(ui_px(56.)).left(px(20.)).text_color(Theme::text_dim()).child(tr("No settings found"))))
    }

    pub(super) fn render_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let page = self.settings_dialog.as_ref()?.page;
        let own = PAGES[page].own.map(|draw| draw(self, window, cx));
        let d = self.settings_dialog.as_ref()?;
        let title = page::path(&PAGES, page).iter().map(|p| self.settings_page_name(p)).collect::<Vec<_>>().join("  ›  ");
        let rows: Vec<_> = d
            .lines()
            .into_iter()
            .map(|l| match l {
                Line::Title(t) => div().flex_shrink_0().px(px(8.)).pt(px(12.)).pb(px(2.)).font_weight(gpui::FontWeight::SEMIBOLD).child(tr(t)).into_any_element(),
                Line::Row(r) => self.render_settings_row(d, r, cx),
            })
            .collect();
        // A page that only holds others leads to them.
        let level = PAGES[page].level;
        let under = PAGES.iter().enumerate().skip(page + 1).take_while(|(_, p)| p.level > level).filter(|(_, p)| p.level == level + 1);
        let links: Vec<_> = under
            .filter(|_| rows.is_empty() && own.is_none())
            .map(|(i, p)| {
                div()
                    .id(("settings-link", i))
                    .px(px(8.))
                    .py(px(4.))
                    .cursor_pointer()
                    .text_color(Theme::accent())
                    .hover(|s| s.underline())
                    .child(self.settings_page_name(p))
                    .on_click(Self::settings_goto(i, cx))
            })
            .collect();
        let button = |id: &'static str, label: &'static str, primary: bool, f: Focus, cx: &mut Context<Self>| {
            ui_kit::button(id, label, true, primary)
                .text_size(ui_px(13.))
                .px(px(14.))
                .when(d.focus == f, |b| b.child(ui_kit::focus_ring(ui_kit::RADIUS, if primary { 3. } else { 0. })))
                .on_click(cx.listener(move |this, _, w, cx| this.settings_close(f == Focus::Ok, w, cx)))
        };
        let body = div()
            .id("settings-body")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&d.body_scroll)
            .flex()
            .flex_col()
            .gap(px(2.))
            .px(px(12.))
            .pb(px(12.))
            .children(rows)
            .children(own.map(|e| div().px(px(8.)).py(px(4.)).child(e)))
            .children(links);
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .justify_center()
                .items_center()
                .occlude()
                .child(
                    div()
                        .id("settings-dialog")
                        .w(ui_px(920.))
                        .max_w(gpui::relative(0.95))
                        .h(ui_px(660.))
                        .max_h(gpui::relative(0.92))
                        .flex()
                        .flex_col()
                        .bg(Theme::panel())
                        .border_1()
                        .border_color(Theme::divider())
                        .rounded(px(10.))
                        .overflow_hidden()
                        .map(ui_kit::floating)
                        .text_size(ui_px(13.))
                        .text_color(Theme::text())
                        .child(
                            div().flex_shrink_0().px(px(16.)).py(px(10.)).border_b_1().border_color(Theme::divider()).font_weight(gpui::FontWeight::SEMIBOLD).child(tr("Settings")),
                        )
                        .child(
                            div().flex_1().min_h_0().flex().child(self.render_settings_tree(d, cx).relative()).child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .min_h_0()
                                    .flex()
                                    .flex_col()
                                    .child(div().flex_shrink_0().px(px(20.)).pt(px(14.)).pb(px(8.)).font_weight(gpui::FontWeight::SEMIBOLD).one_line().child(title))
                                    .child(body),
                            ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .px(px(16.))
                                .py(px(10.))
                                .border_t_1()
                                .border_color(Theme::divider())
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap(px(8.))
                                .child(button("set-cancel", tr("Cancel"), false, Focus::Cancel, cx))
                                .child(button("set-ok", tr("OK"), true, Focus::Ok, cx)),
                        ),
                )
                .into_any_element(),
        )
    }
}

/// A plain one-line field, the caret at its end.
fn text_field(text: String, placeholder: &'static str, focused: bool) -> gpui::Div {
    div()
        .h(ui_px(26.))
        .px(px(8.))
        .flex()
        .items_center()
        .rounded(px(4.))
        .border_1()
        .border_color(if focused { Theme::accent() } else { Theme::divider() })
        .bg(Theme::editor_bg())
        .cursor_text()
        .overflow_hidden()
        .child(text.clone())
        .when(focused, |x| x.child(div().w(px(1.5)).h(ui_px(15.)).flex_shrink_0().bg(Theme::caret())))
        .when(text.is_empty(), |x| x.child(div().text_color(Theme::text_dim()).child(placeholder)))
}

/// LITEBRISK_IDE_DESIGN, when it names a style, wins over the setting (and says so).
fn forced_style(row: &str) -> Option<gpui::Div> {
    let on = crate::theme::floating_override().filter(|_| row == "ui_style")?;
    let text = format!("LITEBRISK_IDE_DESIGN sets {} for this run", if on { "Floating" } else { "Classic" });
    Some(div().pl(px(6.)).text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(text))
}

fn font_preview(s: &Settings) -> gpui::Div {
    div()
        .p(px(10.))
        .rounded(px(6.))
        .bg(Theme::editor_bg())
        .border_1()
        .border_color(Theme::divider())
        .font_family(s.editor_font.clone())
        .text_size(px(s.font_size))
        .line_height(px(settings::line_height()))
        .child(
            div()
                .flex()
                .child(div().text_color(Theme::syntax(syntax::Highlight::Keyword)).child("def "))
                .child(div().text_color(Theme::syntax(syntax::Highlight::Function)).child("greet"))
                .child(div().text_color(Theme::text()).child("(name):")),
        )
        .child(
            div()
                .flex()
                .child(div().text_color(Theme::syntax(syntax::Highlight::Keyword)).child("    return "))
                .child(div().text_color(Theme::syntax(syntax::Highlight::String)).child("f\"Hello, {name}!\""))
                .child(div().text_color(Theme::syntax(syntax::Highlight::Comment)).child("  # 0O1lI")),
        )
}

/// The monospaced fonts to offer: those of `FONT_CHOICES` that are installed, and `current`.
pub(super) fn font_choices(current: &str, window: &Window) -> Vec<String> {
    let installed = window.text_system().all_font_names();
    let mut fonts: Vec<String> = settings::FONT_CHOICES.iter().filter(|f| installed.iter().any(|i| i.eq_ignore_ascii_case(f))).map(|f| f.to_string()).collect();
    if !fonts.iter().any(|f| f.eq_ignore_ascii_case(current)) {
        fonts.insert(0, current.to_string());
    }
    fonts
}

/// The Language menu: System, then each language by its own name; `current` is checked.
pub(super) fn language_entries(current: &str, pick: fn(&mut Workspace, &'static str, &mut Window)) -> Vec<super::menu_ui::Entry> {
    let item = |label: String, code: &'static str| super::menu_ui::Entry::Item {
        label,
        shortcut: if current == code { "\u{2713}".into() } else { String::new() },
        enabled: true,
        run: std::rc::Rc::new(move |this: &mut Workspace, w: &mut Window, _: &mut Context<Workspace>| pick(this, code, w)),
    };
    let mut entries = vec![item(tr("System").to_string(), ""), super::menu_ui::Entry::Separator];
    entries.extend(i18n::LANGUAGES.iter().map(|(code, name)| item(name.to_string(), code)));
    entries
}

/// The Language button's text: the language's own name, or "System (<name>)".
pub(super) fn language_label(setting: &str) -> String {
    let name = |code: &str| i18n::LANGUAGES.iter().find(|(c, _)| *c == code).map_or("English", |(_, n)| *n);
    if setting.is_empty() {
        i18n::trf("System ({language})", &[("language", name(settings::language_in_use("")))])
    } else {
        name(setting).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Kept by the place they are changed in, not by this dialog.
    const ELSEWHERE: &[(&str, &str)] = &[
        ("ui_zoom", "View › Appearance › Zoom IDE"),
        ("db_page_size", "the page size of a table"),
        ("picture_title", "Copy Code as Picture"),
        ("picture_numbers", "Copy Code as Picture"),
        ("picture_signature", "Copy Code as Picture"),
        ("weak_problems", "the count of weak warnings in the Problems window"),
        ("schema_hosts", "the question before a schema is downloaded"),
        ("tool_button_order", "dragging the buttons"),
        ("hidden_tool_buttons", "the buttons' context menu"),
    ];

    fn rows() -> Vec<&'static Row> {
        PAGES.iter().flat_map(|p| p.groups).flat_map(|g| g.rows).collect()
    }

    fn json(s: &Settings) -> serde_json::Map<String, serde_json::Value> {
        settings::to_json(s).as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn every_setting_is_on_one_page() {
        let mut ids: Vec<&str> = rows().iter().map(|r| r.id).collect();
        let all = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), all, "a row is there twice");
        for key in json(&Settings::default()).keys() {
            let here = ids.contains(&key.as_str());
            let elsewhere = ELSEWHERE.iter().any(|(k, _)| k == key);
            assert!(here != elsewhere, "{key}: on a page {here}, kept elsewhere {elsewhere}");
        }
    }

    /// A row changes the setting it is named after and no other.
    #[test]
    fn rows_change_their_own_setting() {
        for r in rows() {
            let before = Settings::default();
            let mut after = before.clone();
            match r.control {
                Control::Check(flag) => {
                    let on = flag(&mut after);
                    *on = !*on;
                }
                Control::Stepper { step, .. } => step(&mut after, 1.),
                Control::Choice { names, at, set } => {
                    let i = at(&before);
                    assert!(i < names().len(), "{}", r.id);
                    set(&mut after, if i == 0 { 1 } else { 0 });
                }
                Control::Text(field) => field(&mut after).push('x'),
                _ => continue,
            }
            let (a, b) = (json(&before), json(&after));
            let changed: Vec<&String> = a.keys().filter(|k| a[*k] != b[*k]).collect();
            assert_eq!(changed, [r.id]);
        }
    }

    #[test]
    fn the_tree_goes_down_one_level_at_a_time() {
        assert_eq!(PAGES[0].level, 0);
        assert!(PAGES.windows(2).all(|w| w[1].level <= w[0].level + 1));
        let mut ids: Vec<_> = PAGES.iter().map(|p| p.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), PAGES.len());
    }

    #[test]
    fn search_finds_rows_and_pages() {
        let found = page::search(&PAGES, "sticky");
        assert_eq!(found.rows, ["sticky_lines"]);
        let names: Vec<_> = found.pages.iter().map(|i| PAGES[*i].id).collect();
        assert_eq!(names, ["editor", "editor.general"], "with the page above");
        assert!(page::search(&PAGES, "blame GIT").rows.contains(&"line_blame"), "words in any order and case");
        let deploy = page::search(&PAGES, "deployment");
        assert!(deploy.hits.iter().any(|i| PAGES[*i].id == "build.deployment"), "a page by its name");
        assert!(page::search(&PAGES, "no such thing").pages.is_empty());
        assert!(page::search(&PAGES, "  ").pages.is_empty());
    }
}
