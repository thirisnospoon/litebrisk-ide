//! Tabs of files that the editor does not take: large ones and logs (`big_view.rs`), and
//! binary ones (`hex_view.rs`). Which view a file gets, saving in the background with closing
//! and quitting after it, and the actions of these tabs.

use super::companion_ui::ViewPrefs;
use super::{PopupItem, Tab, Target, Workspace};
use crate::big_view::{is_log_path, mode_buttons, BigEvent, BigView, Mode};
use crate::editor::Editor;
use crate::hex_view::HexView;
use bigfile::load::is_big;
use bigfile::reformat::What;
use format::json::Style;
use gpui::prelude::*;
use gpui::{div, px, AnyElement, App, Context, Entity, EntityId, Focusable as _, KeyDownEvent, Window};
use i18n::{tr, trf};
use keymap::Action;
use std::path::Path;

#[derive(Default)]
pub(super) struct BigTabs {
    modes: Option<ViewPrefs>,
    /// Tabs to close when their files are written.
    closing: Vec<EntityId>,
    /// Tabs whose files open as tables when they are written.
    to_table: Vec<EntityId>,
    /// The window closes when all files are written.
    quitting: bool,
}

impl Workspace {
    /// Opens `path` in the large file, log or hex view. False: it is for the editor.
    pub(super) fn open_big(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Ok(meta) = std::fs::metadata(path) else { return false };
        if !meta.is_file() {
            return false;
        }
        // Eight kilobytes: whether it is text at all.
        if matches!(bigfile::load::looks(path), Ok(bigfile::load::Looks::Binary)) {
            let v = cx.new(|cx| HexView::new(path.to_path_buf(), cx));
            self.add_tab(Tab::Hex(v));
            self.enforce_tab_limit(window, cx);
            return true;
        }
        let big = is_big(path);
        if big && self.opens_as_table(path) {
            return false;
        }
        let mode = self.view_mode(path, big);
        if !big && mode == Mode::Text {
            return false;
        }
        self.add_big(path, mode, window, cx);
        self.enforce_tab_limit(window, cx);
        true
    }

    fn view_mode(&mut self, path: &Path, big: bool) -> Mode {
        if !is_log_path(path) || !settings::log_view() {
            return Mode::Text;
        }
        let rel = self.rel(path);
        let prefs = self.big.modes.get_or_insert_with(|| ViewPrefs::load(project::state_file(&self.root, "log-view.json")));
        prefs.mode(&rel, Mode::from_key).unwrap_or(if big { Mode::Log } else { Mode::Text })
    }

    fn add_big(&mut self, path: &Path, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        let v = cx.new(|cx| BigView::open(path.to_path_buf(), mode, cx));
        cx.subscribe_in(&v, window, Self::big_event).detach();
        self.add_tab(Tab::Big(v.clone()));
        if self.opens_as_tree(path) {
            v.update(cx, |v, cx| v.set_mode(Mode::Tree, cx));
        }
    }

    pub(super) fn big_event(&mut self, v: &Entity<BigView>, e: &BigEvent, window: &mut Window, cx: &mut Context<Self>) {
        match e {
            BigEvent::Mode(m) => {
                let path = v.read(cx).path.clone();
                if v.read(cx).has_tree() {
                    let rel = self.rel(&path);
                    if let Err(e) = self.tree_prefs().choose(&rel, m.key()) {
                        self.status = trf("Cannot save the preview mode: {error}", &[("error", &e.to_string())]);
                    }
                    v.update(cx, |v, cx| v.set_mode(*m, cx));
                    self.focus_editor(window, cx);
                    return cx.notify();
                }
                self.choose_mode(&path, *m);
                if !is_big(&path) && *m == Mode::Text {
                    // A file of a usual size has the editor for its text.
                    self.swap_tab(v.entity_id(), &path, window, cx);
                } else {
                    v.update(cx, |v, cx| v.set_mode(*m, cx));
                }
            }
            BigEvent::Menu(at) => self.open_big_menu(v, *at, cx),
            BigEvent::Table => self.show_table(v, window, cx),
            BigEvent::Tree(t) => {
                let path = v.read(cx).path.clone();
                self.tree_of_big(t, &path, window, cx);
            }
            BigEvent::Status(s, error) => {
                self.status = s.clone();
                if *error {
                    self.show_toast(s.clone(), true, cx);
                }
            }
            BigEvent::Saved(path) => {
                self.status = trf("Saved {n} file(s)", &[("n", "1")]);
                self.disk_files_saved(std::slice::from_ref(path), cx);
                self.refresh_git(cx);
                if let Some(n) = self.big.to_table.iter().position(|t| *t == v.entity_id()) {
                    self.big.to_table.remove(n);
                    self.show_table(v, window, cx);
                }
                self.big_saved(v.entity_id(), window, cx);
            }
            BigEvent::NotSaved => {
                self.big.closing.clear();
                self.big.to_table.clear();
                self.big.quitting = false;
            }
        }
        cx.notify();
    }

    fn show_table(&mut self, v: &Entity<BigView>, window: &mut Window, cx: &mut Context<Self>) {
        if v.read(cx).dirty() || v.read(cx).saving() {
            // The table is read from the disk.
            if !self.big.to_table.contains(&v.entity_id()) {
                self.big.to_table.push(v.entity_id());
            }
            if !v.read(cx).saving() {
                v.update(cx, |v, cx| v.save(cx));
            }
            return;
        }
        let path = v.read(cx).path.clone();
        self.choose_table(&path);
        self.swap_tab(v.entity_id(), &path, window, cx);
    }

    /// A table went back to its text: a large file's is not in the editor.
    pub(super) fn table_to_text(&mut self, id: EntityId, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if is_big(path) {
            self.swap_tab(id, path, window, cx);
        }
    }

    fn choose_mode(&mut self, path: &Path, mode: Mode) {
        let rel = self.rel(path);
        let prefs = self.big.modes.get_or_insert_with(|| ViewPrefs::load(project::state_file(&self.root, "log-view.json")));
        if let Err(e) = prefs.choose(&rel, mode.key()) {
            self.status = trf("Cannot save the preview mode: {error}", &[("error", &e.to_string())]);
        }
    }

    /// The tab closes and its file opens in its place, in the view now chosen for it.
    fn swap_tab(&mut self, id: EntityId, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.tabs.iter().position(|t| t.entity_id() == id) else { return };
        // The only tab of a split takes its group with it: the file then opens in the other one.
        let n = self.tabs.len();
        self.close_tab(i, window, cx);
        if self.tabs.iter().any(|t| t.entity_id() == id) {
            // Its unsaved text could not be written.
            return;
        }
        self.closed.pop();
        self.open_file(path, window, cx);
        if let Some(now) = self.active.filter(|now| *now < self.tabs.len() && self.tabs.len() == n) {
            let t = self.tabs.remove(now);
            if self.pinned.remove(&id) {
                self.pinned.insert(t.entity_id());
            }
            self.tabs.insert(i, t);
            self.active = Some(i);
        }
    }

    /// A log file in the editor, with the switch to the Log view in its corner.
    pub(super) fn log_frame(&self, e: &Entity<Editor>, cx: &mut Context<Self>) -> Option<AnyElement> {
        let path = e.read(cx).path.clone().filter(|p| is_log_path(p) && settings::log_view())?;
        let id = e.entity_id();
        let set = cx.listener(move |this, m: &Mode, window, cx| {
            if *m == Mode::Log {
                this.choose_mode(&path, *m);
                this.swap_tab(id, &path, window, cx);
            }
        });
        let switch = div().absolute().top(px(6.)).right(px(18.)).child(mode_buttons(Mode::Text, set));
        Some(div().relative().size_full().child(e.clone()).child(switch).into_any_element())
    }

    // --- Tabs ---------------------------------------------------------------------------------

    fn big_views(&self) -> Vec<Entity<BigView>> {
        self.all_tabs().filter_map(|t| if let Tab::Big(v) = t { Some(v.clone()) } else { None }).collect()
    }

    pub(super) fn active_big(&self) -> Option<Entity<BigView>> {
        match self.active.and_then(|i| self.tabs.get(i)) {
            Some(Tab::Big(v)) => Some(v.clone()),
            _ => None,
        }
    }

    fn active_hex(&self) -> Option<Entity<HexView>> {
        match self.active.and_then(|i| self.tabs.get(i)) {
            Some(Tab::Hex(v)) => Some(v.clone()),
            _ => None,
        }
    }

    /// Whether the active tab is one of these views and has the keyboard.
    pub(super) fn big_focused(&self, window: &Window, cx: &App) -> bool {
        self.active_big().is_some_and(|v| v.focus_handle(cx).is_focused(window)) || self.active_hex().is_some_and(|v| v.focus_handle(cx).is_focused(window))
    }

    /// The search or filter field of the active view, when it has the keyboard.
    pub(super) fn big_field(&self, window: &Window, cx: &App) -> Option<Entity<Editor>> {
        let big = self.active_big().and_then(|v| v.read(cx).focused_field(window, cx));
        big.or_else(|| self.active_hex().and_then(|v| v.read(cx).focused_field(window, cx)))
    }

    /// Keys typed in those fields.
    pub(super) fn big_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(v) = self.active_big() {
            return v.update(cx, |v, cx| v.field_key(&e.keystroke, window, cx));
        }
        self.active_hex().is_some_and(|v| v.update(cx, |v, cx| v.field_key(&e.keystroke, window, cx)))
    }

    /// Goes to a place in the active large file. False: the active tab is something else.
    pub(super) fn big_go_to(&mut self, line: Option<usize>, column: usize, cx: &mut Context<Self>) -> bool {
        let Some(v) = self.active_big() else { return false };
        v.update(cx, |v, cx| v.go_to_line(line, column, cx));
        true
    }

    /// A file or folder was renamed or moved: its tabs go with it.
    pub(super) fn retarget_big(&mut self, from: &Path, to: &Path, cx: &mut Context<Self>) {
        let new = |p: &Path| match p.strip_prefix(from) {
            Ok(rest) if rest.as_os_str().is_empty() => Some(to.to_path_buf()),
            Ok(rest) => Some(to.join(rest)),
            Err(_) => None,
        };
        for t in self.all_tabs().cloned().collect::<Vec<_>>() {
            match (Self::tab_path(&t, cx).and_then(|p| new(&p)), t) {
                (Some(p), Tab::Big(v)) => v.update(cx, |v, cx| v.set_path(p, cx)),
                (Some(p), Tab::Hex(v)) => v.update(cx, |v, cx| v.set_path(p, cx)),
                _ => {}
            }
        }
    }

    /// The file or folder was deleted in the IDE: nothing of its tabs is kept.
    pub(super) fn close_big_under(&mut self, base: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let gone = |t: &Tab, cx: &App| matches!(t, Tab::Big(_) | Tab::Hex(_)) && Self::tab_path(t, cx).is_some_and(|p| super::files_ui::under(&p, base));
        while let Some(i) = self.tabs.iter().position(|t| gone(t, cx)) {
            if let Tab::Big(v) = &self.tabs[i] {
                v.clone().update(cx, |v, _| v.discard());
            }
            let n = self.tabs.len();
            self.close_tab(i, window, cx);
            if self.tabs.len() >= n {
                break;
            }
        }
    }

    /// Files changed on disk, from the disk poll.
    pub(super) fn poll_big(&mut self, cx: &mut Context<Self>) {
        for t in self.all_tabs().cloned().collect::<Vec<_>>() {
            match t {
                Tab::Big(v) => v.update(cx, |v, cx| v.check_disk(cx)),
                Tab::Hex(v) => v.update(cx, |v, cx| v.check_disk(cx)),
                _ => {}
            }
        }
    }

    // --- Saving -------------------------------------------------------------------------------

    /// Save All, for the large files: they are written in the background.
    pub(super) fn save_big(&mut self, cx: &mut Context<Self>) {
        for v in self.big_views() {
            v.update(cx, |v, cx| {
                if !v.saving() {
                    v.save(cx);
                }
            });
        }
    }

    /// Closing tab `i`: false while its text is being saved; it closes when that is done.
    pub(super) fn big_may_close(&mut self, i: usize, cx: &mut Context<Self>) -> bool {
        let Some(Tab::Big(v)) = self.tabs.get(i).cloned() else { return true };
        if !v.read(cx).dirty() && !v.read(cx).saving() {
            return true;
        }
        self.active = Some(i);
        if !self.big.closing.contains(&v.entity_id()) {
            self.big.closing.push(v.entity_id());
        }
        if !v.read(cx).saving() {
            v.update(cx, |v, cx| v.save(cx));
        }
        cx.notify();
        false
    }

    /// Before quitting: false while large files are being saved. The window closes after that.
    pub(super) fn big_may_quit(&mut self, cx: &mut Context<Self>) -> bool {
        let unsaved = self.big_views().into_iter().any(|v| v.read(cx).dirty() || v.read(cx).saving());
        if unsaved {
            self.show_toast(tr("Saving the large files first").into(), false, cx);
            self.save_big(cx);
        }
        !unsaved
    }

    /// The window was asked to close and stays only to save the large files.
    pub(super) fn close_after_saving(&mut self, cx: &mut Context<Self>) {
        self.big.quitting = self.big_views().into_iter().any(|v| v.read(cx).saving());
    }

    fn big_saved(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(n) = self.big.closing.iter().position(|c| *c == id) {
            self.big.closing.remove(n);
            if let Some(i) = self.tabs.iter().position(|t| t.entity_id() == id) {
                self.close_tab(i, window, cx);
            }
        }
        if self.big.quitting && !self.big_views().iter().any(|v| v.read(cx).saving()) {
            self.big.quitting = false;
            if self.save_all_for_quit(cx) {
                window.remove_window();
            }
        }
    }

    // --- Actions ------------------------------------------------------------------------------

    /// Actions of the active tab when it is one of these views. False: not for them.
    pub(super) fn big_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if matches!(action, Action::MinifyJson | Action::SortJsonKeys) {
            self.json_action(action, window, cx);
            return true;
        }
        if action == Action::ToggleCsvTable {
            let Some(v) = self.active_big().filter(|v| tabular::is_table_path(&v.read(cx).path)) else { return false };
            self.show_table(&v, window, cx);
            return true;
        }
        if action == Action::ToggleLogView {
            self.toggle_log_view(window, cx);
            return true;
        }
        // The lines of the file are meant in its search field too, where Keep / Delete Lines
        // Matching Find gets its query.
        let lines = crate::editor::lines::line_op(action).is_some() && self.active_big().is_some_and(|v| v.read(cx).focused_field(window, cx).is_some());
        if !lines && !self.big_focused(window, cx) {
            return false;
        }
        if let Some(v) = self.active_hex() {
            return v.update(cx, |v, cx| v.perform(action, window, cx)) || self.not_here(action);
        }
        let Some(v) = self.active_big() else { return false };
        match action {
            Action::ReformatCode => {
                match v.read(cx).formatter() {
                    Some(what) => v.update(cx, |v, cx| v.reformat(what, cx)),
                    None => {
                        let ext = v.read(cx).path.extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_default();
                        self.status = trf("Reformat Code: no formatter for .{ext} files", &[("ext", &ext)]);
                    }
                }
                true
            }
            Action::ShowIntentionActions => {
                match json_items(&v.read(cx).path) {
                    items if items.is_empty() => self.status = tr("No context actions available here").into(),
                    items => self.open_intentions(&[], Vec::new(), items, Vec::new()),
                }
                true
            }
            _ => v.update(cx, |v, cx| v.perform(action, window, cx)) || self.not_here(action),
        }
    }

    /// Editing actions these views do not have say so. False: an action of the window.
    fn not_here(&mut self, action: Action) -> bool {
        let editing = matches!(action.info().group, "Edit" | "Lines" | "Code" | "Caret" | "Refactor") && action != Action::CopyPath;
        if editing {
            self.status = trf("{action} is not available in this view", &[("action", tr(action.info().title))]);
        }
        editing
    }

    fn json_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let what = |indent: String| if action == Action::MinifyJson { What::Json(Style::Minify) } else { What::SortKeys(indent) };
        let is_json = |p: &Path| format::Kind::of(p) == Some(format::Kind::Json);
        if let Some(v) = self.active_big().filter(|v| is_json(&v.read(cx).path)) {
            return v.update(cx, |v, cx| v.reformat(what("  ".into()), cx));
        }
        let ed = self.focused_editor(window, cx).or_else(|| self.active_editor().cloned());
        match ed.and_then(|e| Some((e.read(cx).path.clone().filter(|p| is_json(p))?, e))) {
            Some((path, ed)) => {
                let what = what(ed.read(cx).buffer.indent_unit.clone());
                self.reformat_json(ed, path, what, cx);
            }
            None => self.status = trf("{action} works in a JSON file", &[("action", tr(action.info().title))]),
        }
    }

    fn toggle_log_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editor = self.active_editor().and_then(|e| Some((e.entity_id(), e.read(cx).path.clone()?)));
        if let Some(v) = self.active_big().filter(|v| is_log_path(&v.read(cx).path)) {
            let other = if v.read(cx).mode() == Mode::Log { Mode::Text } else { Mode::Log };
            self.big_event(&v, &BigEvent::Mode(other), window, cx);
        } else if let Some((id, path)) = editor.filter(|(_, p)| is_log_path(p) && settings::log_view()) {
            self.choose_mode(&path, Mode::Log);
            self.swap_tab(id, &path, window, cx);
        } else {
            self.status = tr("Open a log file to see it in the Log view").into();
        }
    }

    /// A quiet offer to format JSON that came as one long line.
    pub(super) fn offer_json(&mut self, ed: &Entity<Editor>, cx: &mut Context<Self>) {
        let e = ed.read(cx);
        if !settings::format_offer() || e.read_error.is_some() || e.path.as_deref().and_then(format::Kind::of) != Some(format::Kind::Json) {
            return;
        }
        let head: String = e.buffer.rope().chars().take(4096).collect();
        if bigfile::reformat::one_line_json(&head) {
            let keys = self.resolver.keymap().shortcut_label(Action::ReformatCode).map(|s| format!(" ({s})")).unwrap_or_default();
            self.show_toast(trf("This JSON is on one line. Reformat Code{keys} makes it readable.", &[("keys", &keys)]), false, cx);
        }
    }
}

/// `Alt+Enter` in a JSON file.
pub(super) fn json_items(path: &Path) -> Vec<PopupItem> {
    if format::Kind::of(path) != Some(format::Kind::Json) {
        return Vec::new();
    }
    [Action::ReformatCode, Action::MinifyJson, Action::SortJsonKeys]
        .into_iter()
        .map(|a| PopupItem { label: tr(a.info().title).into(), detail: "JSON".into(), hint: String::new(), target: Target::Action(a) })
        .collect()
}
