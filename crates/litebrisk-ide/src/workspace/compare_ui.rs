//! Compare files: two files selected in the Project view (Ctrl+click or
//! Shift+click) and Ctrl+D, or Compare Files in the right-click menu, open the side-by-side
//! diff; two folders open their comparison (`folder_compare_ui.rs`). With one file or folder
//! selected Ctrl+D asks for the other one. Compare with Clipboard
//! (editor menu, Find Action) diffs the clipboard against the selection or the whole file.
//!
//! The right side is the file's editor (the tab's when it is open), so it can be edited in
//! the diff; the left side is read-only.

use super::menu_ui::{Entry, MenuFn};
use super::{PopupItem, PopupKind, Target, Workspace};
use crate::diff_view::DiffView;
use gpui::prelude::*;
use gpui::{Context, Modifiers, Window};
use i18n::{tr, trf};
use keymap::Action;
use project::NodeId;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Files above this size are not compared (the diff aligns whole files in memory).
const MAX_COMPARE: u64 = 20 * 1024 * 1024;

#[derive(Default)]
pub struct Compare {
    /// Extra rows selected with Ctrl / Shift in the Project view (the main selection is
    /// `tree_selected`).
    pub multi: Vec<NodeId>,
    /// Compare With…: the file chosen first.
    base: Option<PathBuf>,
    /// Compare Directories: the folder chosen first.
    pub(super) folder: Option<PathBuf>,
}

fn name_of(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A file's text for a diff, or why it cannot be shown.
fn read_text(p: &Path) -> Result<String, String> {
    let meta = std::fs::metadata(p).map_err(|e| trf("Cannot read {file}: {err}", &[("file", &name_of(p)), ("err", &e.to_string())]))?;
    if meta.len() > MAX_COMPARE {
        return Err(trf("{file} is too large to compare", &[("file", &name_of(p))]));
    }
    let bytes = std::fs::read(p).map_err(|e| trf("Cannot read {file}: {err}", &[("file", &name_of(p)), ("err", &e.to_string())]))?;
    let s = String::from_utf8(bytes).map_err(|_| trf("{file} is a binary file", &[("file", &name_of(p))]))?;
    Ok(s.replace("\r\n", "\n"))
}

impl Workspace {
    /// A click on a row of the Project view: Ctrl adds or removes it, Shift selects the
    /// rows from the selected one to it. Returns true when the click was taken.
    pub(super) fn compare_tree_click(&mut self, id: NodeId, m: &Modifiers, cx: &mut Context<Self>) -> bool {
        if !(m.control || m.shift) || m.alt {
            self.compare.multi.clear();
            return false;
        }
        let Some(cur) = self.tree_selected else {
            self.compare.multi.clear();
            return false;
        };
        if m.shift {
            let rows = self.tree.rows();
            let (Some(a), Some(b)) = (rows.iter().position(|r| r.id == cur), rows.iter().position(|r| r.id == id)) else { return false };
            let (lo, hi) = (a.min(b), a.max(b));
            self.compare.multi = rows[lo..=hi].iter().map(|r| r.id).filter(|r| *r != cur).collect();
        } else if id == cur {
            // Ctrl+click on the main row: the next extra row takes its place.
            match self.compare.multi.pop() {
                Some(next) => self.tree_selected = Some(next),
                None => return true,
            }
        } else if let Some(i) = self.compare.multi.iter().position(|r| *r == id) {
            self.compare.multi.remove(i);
        } else {
            self.compare.multi.push(id);
        }
        cx.notify();
        true
    }

    pub(super) fn tree_row_selected(&self, id: NodeId) -> bool {
        self.tree_selected == Some(id) || self.compare.multi.contains(&id)
    }

    /// What is selected in the Project view, the main selection first, and whether it is a
    /// folder.
    pub(super) fn selected_paths(&self) -> Vec<(PathBuf, bool)> {
        self.tree_selected
            .into_iter()
            .chain(self.compare.multi.iter().copied())
            .filter_map(|id| self.tree.nodes.get(id))
            .map(|n| (n.path.clone(), n.is_dir))
            .collect()
    }

    pub(super) fn compare_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match action {
            Action::CompareFiles => {
                let in_tree = self.tree_focus.is_focused(window);
                match self.selected_paths().as_slice() {
                    [(a, true), (b, true)] => self.compare_folders(a.clone(), b.clone(), window, cx),
                    [(a, true)] if in_tree => self.choose_folders(Some(a.clone()), window, cx),
                    [(a, false), (b, false)] => self.compare_files(a.clone(), b.clone(), window, cx),
                    [(a, false)] => self.compare_with(a.clone()),
                    [] | [_] => match self.active_editor().and_then(|e| e.read(cx).path.clone()) {
                        Some(p) if !in_tree => self.compare_with(p),
                        _ => self.status = tr("Select one or two files to compare").into(),
                    },
                    _ => self.status = tr("Select two files or two folders to compare").into(),
                }
                true
            }
            Action::CompareTables => {
                self.open_compare_tables(window, cx);
                true
            }
            Action::CompareFolders => {
                match self.selected_paths().as_slice() {
                    [(a, true), (b, true)] => self.compare_folders(a.clone(), b.clone(), window, cx),
                    _ => self.choose_folders(None, window, cx),
                }
                true
            }
            Action::CompareWithClipboard => {
                self.compare_with_clipboard(window, cx);
                true
            }
            _ => false,
        }
    }

    /// Compare With…: pick the second file.
    fn compare_with(&mut self, base: PathBuf) {
        self.status = trf("Compare {file} with…", &[("file", &name_of(&base))]);
        self.compare.base = Some(base);
        self.open_popup(PopupKind::CompareWith);
    }

    pub(super) fn compare_with_items(&self, q: &str) -> Vec<PopupItem> {
        let base = self.compare.base.as_deref();
        self.file_items(q, 50)
            .into_iter()
            .filter_map(|mut it| match it.target {
                Target::File(p) if Some(p.as_path()) != base => {
                    it.target = Target::CompareWith(p);
                    Some(it)
                }
                _ => None,
            })
            .collect()
    }

    pub(super) fn compare_pick(&mut self, other: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(base) = self.compare.base.take() {
            self.compare_files(base, other, window, cx);
        }
    }

    /// The diff of `a` (left, read-only) and `b` (right, its editor). Both are read off the UI
    /// thread; an open tab's text is used as it is.
    pub(super) fn compare_files(&mut self, a: PathBuf, b: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let open_text = |p: &Path, cx: &gpui::App| self.editors().find(|e| e.read(cx).path.as_deref() == Some(p)).map(|e| e.read(cx).text_string());
        let (a_open, b_open) = (open_text(&a, cx), open_text(&b, cx));
        let (a2, b2) = (a.clone(), b.clone());
        let task = cx.background_executor().spawn(async move {
            let left = match a_open {
                Some(t) => t,
                None => read_text(&a2)?,
            };
            // The right side's editor reads the file itself; this only checks that it can.
            if b_open.is_none() {
                read_text(&b2)?;
            }
            Ok::<_, String>(left)
        });
        let ra = self.rel(&a);
        cx.spawn_in(window, async move |this, cx| {
            let left = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let left = match left {
                    Ok(l) => l,
                    Err(e) => return this.show_toast(e, true, cx),
                };
                this.compare.multi.clear();
                this.diff_with_file(format!("{} ↔ {}", name_of(&a), name_of(&b)), ra, left, b, window, cx);
            });
        })
        .detach();
    }

    /// A text (left) against the file `right` in its editor: that of its tab, or one of the
    /// diff's own.
    pub(super) fn diff_with_file(&mut self, title: String, label: String, left: String, right: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.editors().find(|e| e.read(cx).path.as_deref() == Some(right.as_path())).cloned();
        let owned = tab.is_none();
        let editor = tab.unwrap_or_else(|| cx.new(|cx| crate::editor::Editor::open(&right, cx)));
        let name = self.rel(&right);
        let view = cx.new(|cx| DiffView::new_live(title, Some(right), label, left, name, editor, owned, cx));
        self.open_diff(view, window, cx);
    }

    /// The clipboard (left) against the selection or the whole file (right).
    fn compare_with_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ed) = self.active_editor().cloned() else {
            self.status = tr("Open a file to compare with the clipboard").into();
            return;
        };
        let Some(clip) = cx.read_from_clipboard().and_then(|c| c.text()) else {
            return self.show_toast(tr("The clipboard has no text").into(), true, cx);
        };
        let clip = clip.replace("\r\n", "\n");
        let (path, sel) = {
            let e = ed.read(cx);
            (e.path.clone(), e.buffer.selected_text())
        };
        let name = path.as_deref().map(name_of).unwrap_or_else(|| tr("Untitled").into());
        let view = if sel.is_empty() {
            let title = format!("{} ↔ {name}", tr("Clipboard"));
            cx.new(|cx| DiffView::new_live(title, path.clone(), tr("Clipboard").into(), clip, name.clone(), ed, false, cx))
        } else {
            let title = trf("Clipboard ↔ selection of {file}", &[("file", &name)]);
            cx.new(|cx| DiffView::new(title, path.clone(), tr("Clipboard").into(), &clip, trf("Selection of {file}", &[("file", &name)]), &sel, cx))
        };
        self.open_diff(view, window, cx);
    }

    /// A right click on a row (before it becomes the selected one): inside the multiple
    /// selection it keeps it, elsewhere it drops it.
    pub(super) fn compare_right_click(&mut self, id: NodeId) {
        match self.compare.multi.iter().position(|r| *r == id) {
            Some(i) => {
                self.compare.multi.remove(i);
                self.compare.multi.extend(self.tree_selected);
            }
            None if self.tree_selected != Some(id) => self.compare.multi.clear(),
            None => {}
        }
    }

    /// Project view right-click entries for files and folders.
    pub(super) fn compare_menu_entries(&self) -> Vec<Entry> {
        let shortcut = self.resolver.keymap().shortcut_label(Action::CompareFiles).unwrap_or_default();
        let run: MenuFn = Rc::new(|this, window, cx| {
            this.compare_action(Action::CompareFiles, window, cx);
        });
        let label = match self.selected_paths().as_slice() {
            [(_, false), (_, false)] => tr("Compare Files"),
            [(_, true), (_, true)] => tr("Compare Directories"),
            [_] => tr("Compare With…"),
            _ => return Vec::new(),
        };
        let mut entries = vec![Entry::Item { label: label.into(), shortcut, enabled: true, run }];
        if let [(a, false), (b, false)] = self.selected_paths().as_slice() {
            if tabular::is_table_path(a) && tabular::is_table_path(b) {
                let shortcut = self.resolver.keymap().shortcut_label(Action::CompareTables).unwrap_or_default();
                entries.push(Entry::Item { label: tr("Compare as Tables").into(), shortcut, enabled: true, run: Rc::new(|this, window, cx| this.open_compare_tables(window, cx)) });
            }
        }
        entries
    }
}
