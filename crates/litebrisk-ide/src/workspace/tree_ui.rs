//! The tree and table view of JSON, XML, YAML and TOML files (`tree_view.rs`) and the project:
//! which files get one, its context menu, the path under the caret, comparing with another file.
//! Docs: docs/design/data-viewer.md.

use super::companion_ui::{Companion, ViewPrefs};
use super::menu_ui::Entry;
use super::{PopupItem, PopupKind, Tab, Target, Workspace};
use crate::editor::Editor;
use crate::theme::Theme;
use crate::tree_view::{Do, Mode, TreeEvent, TreeView};
use crate::ui_kit::OneLine as _;
use datatree::path::{self, Step, Style};
use datatree::Format;
use gpui::prelude::*;
use gpui::{div, px, App, Context, Entity, KeyDownEvent, PathPromptOptions, Pixels, Point, Window};
use i18n::{tr, trf};
use keymap::Action;
use std::path::Path;
use std::rc::Rc;

impl Workspace {
    pub(super) fn tree_prefs(&mut self) -> &mut ViewPrefs {
        let file = project::state_file(&self.root, "data-view.json");
        self.companions.trees.get_or_insert_with(|| ViewPrefs::load(file))
    }

    /// Wraps the editor of a JSON, XML, YAML or TOML file.
    pub(super) fn attach_tree(&mut self, ed: &Entity<Editor>, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let Some(format) = Format::of(path).filter(|_| ed.read(cx).read_error.is_none()) else { return };
        let rel = self.rel(path);
        // Unlike the other views, only a file it was chosen for opens as a tree: most of these
        // are settings that are read and changed as text.
        let mode = self.tree_prefs().chosen(&rel).and_then(Mode::from_key).unwrap_or(Mode::Text);
        let view = cx.new(|cx| TreeView::for_editor(ed, format, Mode::Text, cx));
        cx.subscribe_in(&view, window, move |t: &mut Self, v, ev: &TreeEvent, window, cx| t.on_tree_event(v, ev, Some(&rel), window, cx)).detach();
        if mode != Mode::Text {
            view.update(cx, |v, cx| v.set_mode(mode, window, cx));
        }
        self.companions.map.insert(ed.entity_id(), Companion::Tree(view));
    }

    /// The view of a large file was made.
    pub(super) fn tree_of_big(&mut self, v: &Entity<TreeView>, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let rel = self.rel(path);
        cx.subscribe_in(v, window, move |t: &mut Self, v, ev: &TreeEvent, window, cx| t.on_tree_event(v, ev, Some(&rel), window, cx)).detach();
    }

    /// Whether a large file was last looked at as a tree.
    pub(super) fn opens_as_tree(&mut self, path: &Path) -> bool {
        if !Format::of(path).is_some_and(Format::any_size) {
            return false;
        }
        let rel = self.rel(path);
        self.tree_prefs().chosen(&rel).and_then(Mode::from_key).is_some_and(|m| m != Mode::Text)
    }

    fn on_tree_event(&mut self, v: &Entity<TreeView>, ev: &TreeEvent, rel: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            TreeEvent::Mode(m) => {
                if let Some(Err(e)) = rel.map(|r| self.tree_prefs().choose(r, m.key())) {
                    self.status = trf("Cannot save the preview mode: {error}", &[("error", &e.to_string())]);
                }
                if let Some(b) = self.active_big().filter(|b| *m == Mode::Text && b.read(cx).tree() == Some(v)) {
                    b.update(cx, |b, cx| b.set_mode(crate::big_view::Mode::Text, cx));
                    self.focus_editor(window, cx);
                }
            }
            TreeEvent::Status(s) => self.status = s.clone(),
            TreeEvent::Menu(at) => self.open_tree_menu(v, *at, window, cx),
            // The large file's view does these.
            TreeEvent::Edit(_) | TreeEvent::Show(_) => {}
        }
        cx.notify();
    }

    pub(super) fn tree_view(&self, e: &Entity<Editor>) -> Option<Entity<TreeView>> {
        match self.companions.map.get(&e.entity_id()) {
            Some(Companion::Tree(v)) => Some(v.clone()),
            _ => None,
        }
    }

    /// The tree of the active tab, on screen or not.
    pub(super) fn active_tree(&self, cx: &App) -> Option<Entity<TreeView>> {
        match self.active.and_then(|i| self.tabs.get(i))? {
            Tab::Editor(e) => self.tree_view(e),
            Tab::Big(v) => v.read(cx).tree().cloned(),
            Tab::Tree(v) => Some(v.clone()),
            _ => None,
        }
    }

    /// The active tab when it shows a tree or a table made from one.
    pub(super) fn shown_tree(&self, cx: &App) -> Option<Entity<TreeView>> {
        self.active_tree(cx).filter(|v| v.read(cx).mode() != Mode::Text)
    }

    pub(super) fn toggle_tree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(v) = self.active_big().filter(|v| v.read(cx).has_tree()) {
            let other = if v.read(cx).mode() == crate::big_view::Mode::Tree { crate::big_view::Mode::Text } else { crate::big_view::Mode::Tree };
            self.big_event(&v, &crate::big_view::BigEvent::Mode(other), window, cx);
            return;
        }
        // In a table: the text of the selected cell.
        let grid = match self.active.and_then(|i| self.tabs.get(i)) {
            Some(Tab::Grid(g)) => Some(g.clone()),
            _ => self.active_table(cx).filter(|_| self.active_tree(cx).is_none()).map(|v| v.read(cx).grid().clone()),
        };
        if let Some(text) = grid.and_then(|g| g.read(cx).selected_text()) {
            return self.open_value_tree(tr("Value of a cell").into(), &text, window, cx);
        }
        let Some(v) = self.active_tree(cx) else {
            self.status = tr("Open a JSON, XML, YAML or TOML file to see it as a tree").into();
            return;
        };
        v.update(cx, |v, cx| {
            let other = if v.mode() == Mode::Text { Mode::Tree } else { Mode::Text };
            v.set_mode(other, window, cx);
        });
    }

    pub(super) fn data_tree_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.shown_tree(cx).is_some_and(|v| v.update(cx, |v, cx| v.key(&e.keystroke, window, cx)))
    }

    /// The editor's actions that mean something in the tree; false: not in it.
    pub(super) fn tree_action(&mut self, a: Action, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if a == Action::CopyDataPath {
            match self.active_tree(cx) {
                Some(v) => v.update(cx, |v, cx| v.copy_path(v.own_style(), cx)),
                None => self.status = tr("Open a JSON, XML, YAML or TOML file to copy the path of a value").into(),
            }
            return true;
        }
        let Some(v) = self.shown_tree(cx) else { return false };
        let table = v.read(cx).table().cloned();
        let in_table = table.is_some_and(|t| gpui::Focusable::focus_handle(t.read(cx).grid().read(cx), cx).is_focused(window));
        if !in_table && !v.read(cx).has_keys(window) {
            return false;
        }
        match a {
            Action::Find => v.update(cx, |v, cx| v.find(window, cx)),
            Action::FindNext => v.update(cx, |v, cx| v.go_found(true, cx)),
            Action::FindPrevious => v.update(cx, |v, cx| v.go_found(false, cx)),
            Action::Undo | Action::Redo => match (v.read(cx).editor(), self.active_big()) {
                (Some(ed), _) => {
                    ed.update(cx, |e, cx| e.perform(a, window, cx));
                }
                (_, Some(b)) => b.update(cx, |b, cx| b.undo_in_tree(a == Action::Undo, cx)),
                _ => {}
            },
            Action::Copy if !in_table => v.update(cx, |v, cx| v.run(Do::CopyValue, window, cx)),
            Action::DuplicateLine if !in_table => v.update(cx, |v, cx| v.run(Do::Duplicate, window, cx)),
            // What changes the text at a caret that is not in view.
            Action::Cut | Action::Paste | Action::CommentLine | Action::DeleteLine | Action::EditorDelete | Action::EditorBackspace | Action::EditorTab | Action::EditorUnindent | Action::EditorNewline => {
                self.status = tr("Enter edits a value here; everything else is in the text").into();
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    fn open_tree_menu(&mut self, v: &Entity<TreeView>, at: Point<Pixels>, _: &mut Window, cx: &mut Context<Self>) {
        let item = |label: &str, shortcut: &str, what: Do| {
            let (v, can) = (v.clone(), v.read(cx).can(what));
            Entry::Item { label: label.into(), shortcut: shortcut.into(), enabled: can, run: Rc::new(move |_, window, cx| v.update(cx, |v, cx| v.run(what, window, cx))) }
        };
        let copy = |label: &str, style: Style| item(label, "", Do::Copy(style));
        let xml = v.read(cx).format == Format::Xml;
        let paths = match xml {
            true => vec![copy("XPath", Style::XPath)],
            false => vec![copy(tr("Path"), Style::Path), copy(tr("JSON Pointer"), Style::Pointer), copy(tr("Python Expression"), Style::Python)],
        };
        let mut entries = vec![
            item(tr("Edit Value"), "Enter", Do::Edit),
            item(if xml { tr("Rename") } else { tr("Rename Key") }, "F2", Do::Rename),
            item(tr("Duplicate"), "Ctrl+D", Do::Duplicate),
            item(tr("Delete"), "Delete", Do::Remove),
            Entry::Separator,
            item(tr("Copy Value"), "Ctrl+C", Do::CopyValue),
            Entry::Submenu { label: tr("Copy Path As").into(), entries: paths },
            Entry::Separator,
            item(tr("Expand All Inside"), "*", Do::OpenAll),
            item(tr("Collapse All"), "1", Do::FoldAll),
            item(tr("Show as Table"), "", Do::AsTable),
            item(tr("Value Panel"), "Space", Do::Panel),
            item(tr("Show in the Text"), "Ctrl+Enter", Do::ShowInText),
            Entry::Separator,
        ];
        let v = v.clone();
        entries.push(Entry::Item {
            label: tr("Compare Values With File…").into(),
            shortcut: String::new(),
            enabled: true,
            run: Rc::new(move |this, window, cx| this.compare_tree_with(&v, window, cx)),
        });
        self.open_menu(at, entries, cx);
    }

    fn compare_tree_with(&mut self, v: &Entity<TreeView>, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some(tr("Compare").into()) });
        let v = v.downgrade();
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update(cx, |t, cx| {
                if let Some(v) = v.upgrade() {
                    t.compare_tree(&v, &path, cx);
                }
            });
        })
        .detach();
    }

    /// Compares a tree with a file, as it is in its editor or on the disk.
    pub(super) fn compare_tree(&mut self, v: &Entity<TreeView>, path: &Path, cx: &mut Context<Self>) {
        let Some(format) = Format::of(path) else {
            self.status = tr("Choose a JSON, XML, YAML or TOML file").into();
            return;
        };
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if let Some(ed) = self.editor_of(path, cx) {
            let source = datatree::Source::Text(ed.read(cx).buffer.rope().clone());
            v.update(cx, |v, cx| v.compare_with(Some((name, source, format)), cx));
            return;
        }
        let file = path.to_path_buf();
        let read = cx.background_executor().spawn(async move { read_source(&file) });
        let v = v.downgrade();
        cx.spawn(async move |this, cx| {
            let source = read.await;
            let _ = this.update(cx, |t, cx| match (source, v.upgrade()) {
                (Ok(s), Some(v)) => v.update(cx, |v, cx| v.compare_with(Some((name, s, format)), cx)),
                (Err(e), _) => {
                    t.status = trf("Cannot read {name}: {error}", &[("name", &name), ("error", &e)]);
                    cx.notify();
                }
                _ => {}
            });
        })
        .detach();
    }

    // --- The path under the caret ---------------------------------------------------------------

    /// The steps to the value at the caret of a file, for the breadcrumbs.
    /// None while the view is open: it shows the path itself.
    pub(super) fn data_crumbs(&self, e: &Entity<Editor>, cx: &App) -> Vec<Step> {
        self.tree_view(e).filter(|v| v.read(cx).mode() == Mode::Text).map(|v| v.read(cx).path_at_caret(cx)).unwrap_or_default()
    }

    /// Classic has its breadcrumbs in the status bar: the value's path follows the file's.
    pub(super) fn classic_data_path(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let steps = self.data_crumbs(self.active_editor()?, cx);
        let skip = steps.len().saturating_sub(4);
        let text = steps[skip..].iter().map(path::label).collect::<Vec<_>>().join(" › ");
        (!steps.is_empty()).then(|| {
            div()
                .id("sb-data-path")
                .min_w_0()
                .max_w(px(360.))
                .one_line()
                .ml(px(4.))
                .px(px(4.))
                .rounded(px(4.))
                .cursor_pointer()
                .text_color(Theme::text())
                .hover(|s| s.bg(Theme::hover_row()))
                .child(if skip > 0 { format!("› … {text}") } else { format!("› {text}") })
                .on_click(cx.listener(|this, e: &gpui::ClickEvent, _, cx| this.open_path_menu(e.position(), cx)))
        })
    }

    pub(super) fn open_path_menu(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(v) = self.active_tree(cx) else { return };
        let copy = |label: &str, style: Style, shortcut: String| {
            let v = v.clone();
            Entry::Item { label: label.into(), shortcut, enabled: true, run: Rc::new(move |_, _, cx| v.update(cx, |v, cx| v.copy_path(style, cx))) }
        };
        let keys = self.resolver.keymap().shortcut_label(Action::CopyDataPath).unwrap_or_default();
        let mut entries = match v.read(cx).format {
            Format::Xml => vec![copy(tr("Copy XPath"), Style::XPath, keys)],
            _ => vec![
                copy(tr("Copy Path"), Style::Path, keys),
                copy(tr("Copy JSON Pointer"), Style::Pointer, String::new()),
                copy(tr("Copy Python Expression"), Style::Python, String::new()),
            ],
        };
        entries.push(Entry::Separator);
        entries.push(self.action_entry(tr("Go to Path…"), Action::GotoLine, true, false));
        self.open_menu(at, entries, cx);
    }

    /// Go to Line takes a path in these files: `$.a[3]`, `/a/3`, `data["a"][3]`, `/a/b[2]/@id`.
    pub(super) fn open_goto_line(&mut self, cx: &App) {
        self.path_format = self.active_tree(cx).map(|v| v.read(cx).format);
        self.open_popup(PopupKind::GotoLine);
    }

    pub(super) fn path_items(&self, q: &str) -> Vec<PopupItem> {
        let Some(steps) = self.path_format.and_then(|f| path::read(q, f)) else { return Vec::new() };
        let label = trf("Go to {path}", &[("path", q)]);
        vec![PopupItem { label, detail: String::new(), hint: String::new(), target: Target::DataPath(steps) }]
    }

    pub(super) fn go_to_data_path(&mut self, steps: &[Step], window: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = self.active_tree(cx) else { return };
        if v.read(cx).mode() != Mode::Text {
            v.update(cx, |v, cx| v.go_to_path(steps, cx));
            return;
        }
        let Some(tree) = v.read(cx).tree().cloned() else { return };
        let (at, lost) = match path::follow(&tree, steps) {
            Ok(chain) => (chain.last().map(|n| n.extent().start), None),
            Err(n) => (path::follow(&tree, &steps[..n]).ok().and_then(|c| c.last().map(|n| n.extent().start)), Some(path::label(&steps[n]))),
        };
        if let (Some(at), Some(ed)) = (at, v.read(cx).editor()) {
            ed.update(cx, |e, cx| e.go_to_byte(at, cx));
            self.focus_editor(window, cx);
        }
        if let Some(name) = lost {
            self.status = trf("There is no {name} here", &[("name", &name)]);
        }
    }

    // --- Values from elsewhere ------------------------------------------------------------------

    /// Shows a JSON or XML text of an answer, a cell or a variable in a tab of its own.
    pub(super) fn open_value_tree(&mut self, title: String, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(format) = guess(text) else {
            self.status = tr("This is neither JSON nor XML").into();
            return;
        };
        let view = cx.new(|cx| TreeView::for_source(Some(datatree::Source::Text(text.into())), format, false, cx));
        cx.subscribe_in(&view, window, |t: &mut Self, v, ev: &TreeEvent, window, cx| t.on_tree_event(v, ev, None, window, cx)).detach();
        view.update(cx, |v, _| v.title = title);
        view.read(cx).focus(window, cx);
        self.add_tab(Tab::Tree(view));
        self.enforce_tab_limit(window, cx);
        cx.notify();
    }
}

/// What a text without a file name is, by its first character.
pub(super) fn guess(text: &str) -> Option<Format> {
    match text.trim_start().trim_start_matches('\u{feff}').as_bytes().first()? {
        b'{' | b'[' => Some(Format::Json),
        b'<' => Some(Format::Xml),
        _ => None,
    }
}

fn read_source(path: &Path) -> Result<datatree::Source, String> {
    let (text, _, error) = crate::editor::disk::load_up_to(path, crate::big_view::LOAD_LIMIT);
    error.map_or_else(|| Ok(datatree::Source::Text(text.into())), Err)
}

