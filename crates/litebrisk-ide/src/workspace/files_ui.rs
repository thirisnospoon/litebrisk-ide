//! File operations in the Project tool window: New File / Python File / Directory
//! (Alt+Insert), Rename (Shift+F6), Copy (F5), Move (F6), Delete (to the Recycle Bin), plus the
//! tree's context menu. Open tabs follow renames and moves; deleted files' tabs close unsaved.

use super::menu_ui::Entry;
use super::{PopupItem, PopupKind, Tab, Target, Workspace};
use gpui::{Context, Pixels, Point, Window};
use i18n::{tr, trf};
use keymap::Action;
use project::{FileList, Mark, NodeId};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NewKind {
    File,
    Python,
    /// A folder with an empty `__init__.py`.
    Package,
    Dir,
}

#[derive(Clone, Debug)]
pub(super) enum FileOp {
    /// Create in this folder.
    New(PathBuf, NewKind),
    Rename(PathBuf),
    Copy(PathBuf),
    Move(PathBuf),
    Delete(PathBuf),
}

impl FileOp {
    pub(super) fn title(&self) -> &'static str {
        match self {
            FileOp::New(_, NewKind::File) => tr("New File"),
            FileOp::New(_, NewKind::Python) => tr("New Python File"),
            FileOp::New(_, NewKind::Package) => tr("New Python Package"),
            FileOp::New(_, NewKind::Dir) => tr("New Directory"),
            FileOp::Rename(p) if p.is_dir() => tr("Rename Directory"),
            FileOp::Rename(_) => tr("Rename File"),
            FileOp::Copy(_) => tr("Copy"),
            FileOp::Move(_) => tr("Move"),
            FileOp::Delete(_) => tr("Delete"),
        }
    }

    pub(super) fn placeholder(&self) -> &'static str {
        match self {
            FileOp::New(_, NewKind::Dir) => tr("Name (a/b creates nested directories)"),
            FileOp::New(_, NewKind::Package) => tr("Name (a.b or a/b creates nested packages)"),
            FileOp::New(..) => tr("Name (dir/name.ext creates folders too)"),
            FileOp::Rename(_) => tr("New name"),
            FileOp::Copy(_) | FileOp::Move(_) => tr("Target path, relative to the project"),
            FileOp::Delete(_) => "",
        }
    }
}

/// The system's trash and file manager, as the interface language names them.
fn trash_name() -> &'static str {
    if cfg!(windows) {
        tr("Recycle Bin")
    } else {
        tr("Trash")
    }
}

fn file_manager_name() -> &'static str {
    if cfg!(windows) {
        tr("Explorer")
    } else {
        tr("Files")
    }
}

fn name_of(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

pub(super) fn copy_recursive(from: &Path, to: &Path) -> std::io::Result<()> {
    if from.is_dir() {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            copy_recursive(&e.path(), &to.join(e.file_name()))?;
        }
        Ok(())
    } else {
        if let Some(d) = to.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::copy(from, to).map(|_| ())
    }
}

pub(super) fn under(p: &Path, base: &Path) -> bool {
    p == base || p.starts_with(base)
}

impl Workspace {
    pub(super) fn selected_path(&self) -> Option<(NodeId, PathBuf, bool)> {
        let id = self.tree_selected?;
        let n = self.tree.nodes.get(id)?;
        Some((id, n.path.clone(), n.is_dir))
    }

    /// The folder new files go to: the selected folder, or the selected file's folder.
    fn target_dir(&self) -> PathBuf {
        match self.selected_path() {
            Some((_, p, true)) => p,
            Some((_, p, false)) => p.parent().map(Path::to_path_buf).unwrap_or_else(|| self.root.clone()),
            None => self.root.clone(),
        }
    }

    /// Reloads the folder in the tree, or its nearest loaded ancestor (new nested folders are
    /// not loaded yet).
    pub(super) fn reload_tree_near(&mut self, dir: &Path) {
        let mut cur = Some(dir);
        while let Some(c) = cur {
            if let Some(id) = self.tree.find(c) {
                self.tree.reload(id);
                return;
            }
            cur = c.parent();
        }
    }

    /// Expands the tree down to the path, selects it and scrolls it into view.
    pub(super) fn select_in_tree(&mut self, path: &Path) {
        if let Some(id) = self.tree.reveal(path) {
            self.tree_selected = Some(id);
            if let Some(ix) = self.tree.rows().iter().position(|r| r.id == id) {
                self.tree_scroll.scroll_to_item(ix, gpui::ScrollStrategy::Center);
            }
        }
    }

    pub(super) fn rel(&self, p: &Path) -> String {
        p.strip_prefix(&self.root).unwrap_or(p).to_string_lossy().replace('\\', "/")
    }

    pub(super) fn start_file_op(&mut self, op: FileOp, cx: &mut Context<Self>) {
        let prefill = match &op {
            FileOp::Rename(p) => name_of(p),
            FileOp::Copy(p) | FileOp::Move(p) => self.rel(p),
            _ => String::new(),
        };
        let delete = matches!(op, FileOp::Delete(_));
        self.file_op = Some(op);
        self.open_popup(if delete { PopupKind::FileDelete } else { PopupKind::FileName });
        if let Some(p) = self.popup.as_mut() {
            p.query = prefill;
        }
        self.refresh_popup();
        cx.notify();
    }

    /// Where the operation would put things for the typed name, or why it cannot.
    fn file_op_target(&self, q: &str) -> Result<PathBuf, String> {
        let q = q.trim().trim_matches(|c| c == '/' || c == '\\');
        let op = self.file_op.as_ref().ok_or("nothing to do")?;
        if q.is_empty() {
            return Err(String::new());
        }
        if q.contains(['<', '>', ':', '"', '|', '?', '*']) {
            return Err(tr("A name cannot contain < > : \" | ? *").into());
        }
        let t = match op {
            FileOp::New(dir, NewKind::Package) => dir.join(q.replace('.', "/")),
            FileOp::New(dir, kind) => {
                let mut t = dir.join(q);
                if *kind == NewKind::Python && t.extension().is_none() {
                    t.set_extension("py");
                }
                t
            }
            FileOp::Rename(p) => {
                if q.contains(['/', '\\']) {
                    return Err(tr("Use Move (F6) to move to another folder").into());
                }
                p.with_file_name(q)
            }
            FileOp::Copy(_) | FileOp::Move(_) => {
                let t = self.root.join(q);
                let src = match op {
                    FileOp::Copy(p) | FileOp::Move(p) => p,
                    _ => unreachable!(),
                };
                // An existing folder means "into that folder".
                if t.is_dir() && !under(&t, src) {
                    t.join(name_of(src))
                } else {
                    t
                }
            }
            FileOp::Delete(p) => p.clone(),
        };
        // Renaming to the same name: nothing to say yet.
        if let FileOp::Rename(src) = op {
            if *src == t {
                return Err(String::new());
            }
        }
        // Foo.py → foo.py on Windows: the "existing" file is the source itself.
        let same_file = matches!(op, FileOp::Rename(src) if src.to_string_lossy().to_lowercase() == t.to_string_lossy().to_lowercase());
        if !matches!(op, FileOp::Delete(_)) && t.exists() && !same_file {
            return Err(trf("{file} already exists", &[("file", &self.rel(&t))]));
        }
        if let FileOp::Move(src) | FileOp::Copy(src) = op {
            if src.is_dir() && under(&t, src) {
                return Err(tr("Cannot put a folder inside itself").into());
            }
        }
        Ok(t)
    }

    pub(super) fn file_op_items(&self, q: &str) -> Vec<PopupItem> {
        let Some(op) = self.file_op.as_ref() else { return Vec::new() };
        if let FileOp::Delete(p) = op {
            let name = name_of(p);
            let name = [("name", name.as_str())];
            return vec![
                PopupItem {
                    label: if p.is_dir() { trf("Delete directory '{name}'", &name) } else { trf("Delete file '{name}'", &name) },
                    detail: trf("to the {trash}", &[("trash", trash_name())]),
                    hint: String::new(),
                    target: Target::FileDo(p.clone()),
                },
                PopupItem { label: tr("Cancel").into(), detail: String::new(), hint: String::new(), target: Target::Cancel },
            ];
        }
        match self.file_op_target(q) {
            Ok(t) => {
                let rel = self.rel(&t);
                let path = [("path", rel.as_str())];
                let label = match op {
                    FileOp::New(_, NewKind::Dir) => trf("Create directory {path}", &path),
                    FileOp::New(_, NewKind::Package) => trf("Create package {path}", &path),
                    FileOp::New(..) => trf("Create {path}", &path),
                    FileOp::Rename(_) => trf("Rename to {path}", &path),
                    FileOp::Copy(_) => trf("Copy to {path}", &path),
                    FileOp::Move(_) => trf("Move to {path}", &path),
                    FileOp::Delete(_) => trf("Delete {path}", &path),
                };
                vec![PopupItem { label, detail: String::new(), hint: "Enter".into(), target: Target::FileDo(t) }]
            }
            Err(e) if e.is_empty() => Vec::new(),
            Err(e) => vec![PopupItem { label: e, detail: String::new(), hint: String::new(), target: Target::Note }],
        }
    }

    /// Enter in the name / confirmation popup.
    pub(super) fn run_file_op(&mut self, target: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        // Moving a Python module: first ask ty which imports change (comes back here).
        if let Some(FileOp::Rename(src) | FileOp::Move(src)) = self.file_op.clone() {
            if self.will_move_python(&src, &target, window, cx) {
                return;
            }
        }
        let Some(op) = self.file_op.take() else { return };
        let result: std::io::Result<()> = (|| {
            match &op {
                FileOp::New(_, NewKind::Dir) => std::fs::create_dir_all(&target),
                FileOp::New(base, NewKind::Package) => {
                    // Every new folder on the way is a package too (a.b → a/__init__.py, a/b/__init__.py).
                    std::fs::create_dir_all(&target)?;
                    let mut d = target.as_path();
                    while d != base.as_path() && d.starts_with(base) {
                        let init = d.join("__init__.py");
                        if !init.exists() {
                            std::fs::write(&init, "")?;
                        }
                        let Some(up) = d.parent() else { break };
                        d = up;
                    }
                    Ok(())
                }
                FileOp::New(_, kind) => {
                    if let Some(d) = target.parent() {
                        std::fs::create_dir_all(d)?;
                    }
                    use std::io::Write;
                    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&target)?;
                    let text = if *kind == NewKind::Python { self.python_template(&target) } else { String::new() };
                    f.write_all(text.as_bytes())
                }
                FileOp::Rename(src) | FileOp::Move(src) => {
                    if let Some(d) = target.parent() {
                        std::fs::create_dir_all(d)?;
                    }
                    self.save_all(cx);
                    std::fs::rename(src, &target)
                }
                FileOp::Copy(src) => {
                    self.save_all(cx);
                    copy_recursive(src, &target)
                }
                FileOp::Delete(p) => {
                    // Local History keeps what is deleted (unsaved editor text too).
                    history::record_path(p, history::Label::Deleted);
                    for ed in self.editors() {
                        let e = ed.read(cx);
                        if let Some(f) = e.path.as_deref().filter(|f| f.starts_with(p.as_path()) && e.buffer.is_dirty()) {
                            history::record(f, &e.buffer.text(), history::Label::Deleted);
                        }
                    }
                    platform::fs::to_trash(p)
                }
            }
        })();
        if let Err(e) = result {
            self.lsp.moved = None;
            self.status = trf("{action} failed: {error}", &[("action", op.title()), ("error", &e.to_string())]);
            cx.notify();
            return;
        }
        // Tabs follow renames/moves; tabs of deleted files close without saving.
        match &op {
            FileOp::Rename(src) | FileOp::Move(src) => self.retarget_tabs(src, &target, cx),
            FileOp::Delete(p) => self.close_tabs_under(p, window, cx),
            _ => {}
        }
        // Refresh the folders that changed and select the result.
        let mut dirs: Vec<PathBuf> = vec![target.parent().map(Path::to_path_buf).unwrap_or_else(|| self.root.clone())];
        if let FileOp::Rename(src) | FileOp::Move(src) | FileOp::Delete(src) = &op {
            dirs.push(src.parent().map(Path::to_path_buf).unwrap_or_else(|| self.root.clone()));
        }
        for d in dirs {
            self.reload_tree_near(&d);
        }
        if !matches!(op, FileOp::Delete(_)) {
            self.select_in_tree(&target);
        } else {
            self.tree_selected = target.parent().and_then(|p| self.tree.find(p));
        }
        self.status = match &op {
            FileOp::Delete(p) => trf("Moved {file} to the {trash}", &[("file", &self.rel(p)), ("trash", trash_name())]),
            _ => format!("{}: {}", op.title(), self.rel(&target)),
        };
        if let FileOp::Rename(src) | FileOp::Move(src) = &op {
            self.after_python_move(src, &target, cx);
        }
        self.reindex_files(cx);
        self.refresh_git(cx);
        // A new or copied file opens in the editor.
        if matches!(op, FileOp::New(_, NewKind::File | NewKind::Python) | FileOp::Copy(_)) && target.is_file() {
            self.open_file(&target, window, cx);
        } else {
            window.focus(&self.tree_focus);
        }
        cx.notify();
    }

    fn retarget_tabs(&mut self, from: &Path, to: &Path, cx: &mut Context<Self>) {
        let mut moved = Vec::new();
        for t in self.all_tabs() {
            if let Tab::Editor(e) = t {
                let Some(p) = e.read(cx).path.clone() else { continue };
                if under(&p, from) {
                    let np = to.join(p.strip_prefix(from).unwrap_or(Path::new("")));
                    let np = if p == from { to.to_path_buf() } else { np };
                    e.update(cx, |e, cx| {
                        e.path = Some(np.clone());
                        cx.notify();
                    });
                    moved.push(p);
                }
            }
        }
        for p in moved {
            self.ty_close(&p);
        }
        self.retarget_big(from, to, cx);
        self.move_bookmarks(|p| under(p, from).then(|| if p == from { to.to_path_buf() } else { to.join(p.strip_prefix(from).unwrap_or(Path::new(""))) }), cx);
        for p in self.recent.iter_mut() {
            if under(p, from) {
                *p = if *p == from { to.to_path_buf() } else { to.join(p.strip_prefix(from).unwrap_or(Path::new(""))) };
            }
        }
    }

    fn close_tabs_under(&mut self, base: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let doomed: Vec<_> = self.editors().filter(|e| e.read(cx).path.as_deref().is_some_and(|p| under(p, base))).cloned().collect();
        for e in doomed {
            // Nothing to save: the file is gone.
            e.update(cx, |e, _| e.buffer.mark_saved());
            self.close_editor(&e, window, cx);
        }
        self.close_big_under(base, window, cx);
        self.recent.retain(|p| !under(p, base));
    }

    /// Rebuild the file list (Go to File, Find in Files, symbols) after files changed.
    /// Scans may overlap (disk poll, file operations) and finish out of order: only the
    /// newest one is applied.
    pub(super) fn reindex_files(&mut self, cx: &mut Context<Self>) {
        self.reindex(None, cx);
    }

    /// Files were added or removed in these folders (the disk poll): walk only them again,
    /// unless a full scan is still running (its result would be dropped for this one).
    pub(super) fn reindex_dirs(&mut self, dirs: Vec<PathBuf>, cx: &mut Context<Self>) {
        let dirs = (self.reindex_full.is_none() && self.files.is_some()).then_some(dirs);
        self.reindex(dirs, cx);
    }

    fn reindex(&mut self, dirs: Option<Vec<PathBuf>>, cx: &mut Context<Self>) {
        let root = self.root.clone();
        self.reindex_gen += 1;
        let gen = self.reindex_gen;
        if dirs.is_none() {
            self.reindex_full = Some(gen);
        }
        let old = self.files.clone();
        // The scan and the list of Python files that appeared or went away (for ty) run off
        // the UI thread.
        let task = cx.background_executor().spawn(async move {
            let list = match (&old, dirs) {
                (Some(old), Some(dirs)) => old.rescan_dirs(&dirs),
                _ => FileList::scan(&root),
            };
            let py = |f: &&str| f.ends_with(".py") || f.ends_with(".pyi");
            let (created, deleted) = old.as_ref().map(|old| old.changes(&list)).unwrap_or_default();
            let abs = |f: &str| list.root.join(f);
            let created: Vec<PathBuf> = created.into_iter().filter(py).map(abs).collect();
            let deleted: Vec<PathBuf> = deleted.into_iter().filter(py).map(abs).collect();
            (list, old.is_some().then_some((created, deleted)))
        });
        cx.spawn(async move |this, cx| {
            let (list, py_changes) = task.await;
            let _ = this.update(cx, |this, cx| {
                if gen != this.reindex_gen {
                    return;
                }
                this.reindex_full = None;
                crate::stall::note("reindex: apply file list");
                if let Some((created, deleted)) = py_changes {
                    this.ty_files_rescanned(&created, &deleted);
                }
                this.files = Some(Arc::new(list));
                this.tours_changed(cx);
                this.env_recheck_open(cx);
                this.symbols.stale = true;
                this.ensure_symbols(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Rename, Copy, Move and Delete from the keymap (Shift+F6, F5, F6, Delete by default):
    /// on the selected row while the Project view has the focus; Copy and Delete also on the
    /// active file from elsewhere (Copy on a class in the editor copies the class). True if
    /// handled.
    pub(super) fn file_action(&mut self, action: Action, window: &Window, cx: &mut Context<Self>) -> bool {
        let in_tree = self.tree_focus.is_focused(window);
        if !in_tree && !matches!(action, Action::CopyElement | Action::DeleteElement) {
            return false;
        }
        // F5 on a class in the editor copies the class (see refactor_ui).
        if !in_tree && action == Action::CopyElement && self.caret_in_class(window, cx) {
            return false;
        }
        let target = if in_tree {
            self.selected_path().map(|(id, p, _)| (p, self.tree.is_root(id)))
        } else {
            self.active_path(cx).map(|p| (p.to_path_buf(), false))
        };
        let Some((path, root)) = target else {
            return matches!(action, Action::CopyElement | Action::DeleteElement);
        };
        let op = match action {
            Action::Rename => FileOp::Rename(path),
            Action::CopyElement => FileOp::Copy(path),
            Action::Move => FileOp::Move(path),
            Action::DeleteElement => FileOp::Delete(path),
            _ => return false,
        };
        if root {
            self.status = trf("{action}: not for the project root", &[("action", op.title())]);
        } else {
            self.start_file_op(op, cx);
        }
        true
    }

    fn open_new_menu(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        let pos = gpui::point(gpui::px(60.), gpui::px(120.));
        let entries = self.new_entries(dir);
        self.open_menu(pos, entries, cx);
    }

    /// File › New… (and Alt+Insert in the Project view with no row selected): into the
    /// Project view's folder when it has the focus, else next to the active file.
    pub(super) fn new_element_menu(&mut self, window: &Window, cx: &mut Context<Self>) {
        let beside_file = (!self.tree_focus.is_focused(window))
            .then(|| self.active_path(cx)?.parent().map(Path::to_path_buf))
            .flatten();
        let dir = beside_file.filter(|d| d.starts_with(&self.root)).unwrap_or_else(|| self.target_dir());
        self.open_new_menu(dir, cx);
    }

    fn new_entries(&self, dir: PathBuf) -> Vec<Entry> {
        let item = |label: &str, kind: NewKind, shortcut: String| {
            let dir = dir.clone();
            Entry::Item {
                label: label.into(),
                shortcut,
                enabled: true,
                run: Rc::new(move |this: &mut Workspace, _, cx| this.start_file_op(FileOp::New(dir.clone(), kind), cx)),
            }
        };
        // New menu order: File, Scratch File, Directory, Python Package, Python File.
        let scratch = Entry::Item {
            label: tr("Scratch File").into(),
            shortcut: self.resolver.keymap().shortcut_label(Action::NewScratchFile).unwrap_or_default(),
            enabled: true,
            run: Rc::new(|this: &mut Workspace, _, cx| this.start_new_scratch(cx)),
        };
        vec![
            item(tr("New File…"), NewKind::File, self.resolver.keymap().shortcut_label(Action::NewElement).unwrap_or_default()),
            scratch,
            item(tr("New Directory…"), NewKind::Dir, String::new()),
            item(tr("New Python Package…"), NewKind::Package, String::new()),
            item(tr("New Python File…"), NewKind::Python, String::new()),
        ]
    }

    /// Mark Directory as: Sources Root, Test Sources Root, Excluded, or Unmark. For folders
    /// inside the project, not the project root.
    pub(super) fn mark_entries(&self, path: &Path, is_dir: bool, root: bool) -> Option<Entry> {
        let rel = project::rel_path(&self.root, path).filter(|r| is_dir && !root && !r.is_empty())?;
        let current = self.tree.structure.mark_of(&rel);
        let item = |label: &str, mark: Option<Mark>| {
            let p = path.to_path_buf();
            Entry::Item {
                label: label.into(),
                shortcut: String::new(),
                enabled: true,
                run: Rc::new(move |this: &mut Workspace, _, cx| this.mark_dir(&p, mark, cx)),
            }
        };
        let mut entries = Vec::new();
        for (label, mark) in [(tr("Sources Root"), Mark::Sources), (tr("Test Sources Root"), Mark::Tests), (tr("Excluded"), Mark::Excluded)] {
            if current == Some(mark) {
                entries.push(item(&trf("Unmark as {mark}", &[("mark", label)]), None));
            } else {
                entries.push(item(label, Some(mark)));
            }
        }
        Some(Entry::Submenu { label: tr("Mark Directory as").into(), entries })
    }

    /// Marks a folder (or unmarks it) and applies it: the tree, the file index, search, ty
    /// and the next runs.
    pub(super) fn mark_dir(&mut self, path: &Path, mark: Option<Mark>, cx: &mut Context<Self>) {
        let Some(rel) = project::rel_path(&self.root, path).filter(|r| !r.is_empty()) else { return };
        let mut s = self.tree.structure.clone();
        s.set(&rel, mark);
        if let Err(e) = s.save(&self.root) {
            self.show_toast(trf("Cannot save folder marks: {error}", &[("error", &e.to_string())]), true, cx);
            return;
        }
        self.tree.set_structure(s);
        self.reindex_files(cx);
        self.restart_ty(cx);
        let folder = [("folder", rel.as_str())];
        self.status = match mark {
            Some(Mark::Sources) => trf("{folder} is a sources root: on the import path of ty and runs", &folder),
            Some(Mark::Tests) => trf("{folder} is a test sources root: on the import path of ty and runs", &folder),
            Some(Mark::Excluded) => trf("{folder} is excluded from search, the file index and ty", &folder),
            None => trf("{folder} is no longer marked", &folder),
        };
        cx.notify();
    }

    /// Right click on a row of the Project view.
    pub(super) fn tree_menu(&mut self, id: NodeId, pos: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.compare_right_click(id);
        self.tree_selected = Some(id);
        window.focus(&self.tree_focus);
        let Some((_, path, is_dir)) = self.selected_path() else { return };
        let root = self.tree.is_root(id);
        let op = |label: &str, action: Action, enabled: bool, op: FileOp| Entry::Item {
            label: label.into(),
            shortcut: self.resolver.keymap().shortcut_label(action).unwrap_or_default(),
            enabled,
            run: Rc::new(move |this: &mut Workspace, _, cx| this.start_file_op(op.clone(), cx)),
        };
        let mut v = self.new_entries(self.target_dir());
        v.push(Entry::Separator);
        if !is_dir && settings::code_tours() && tours::is_tour(&path) {
            let p = path.clone();
            v.push(Entry::Item { label: tr("Start Tour").into(), shortcut: String::new(), enabled: true, run: Rc::new(move |this: &mut Workspace, window, cx| this.start_tour_file(&p, window, cx)) });
            v.push(Entry::Separator);
        }
        // A folder: search it, or run the tests in it (Ctrl+Shift+F10 on a folder does the same).
        if is_dir {
            let d = path.clone();
            v.push(Entry::Item {
                label: tr("Find in Directory…").into(),
                shortcut: self.resolver.keymap().shortcut_label(Action::FindInFiles).unwrap_or_default(),
                enabled: true,
                run: Rc::new(move |this: &mut Workspace, window, cx| this.find_in_dir(&d, window, cx)),
            });
            let tests = self.tree.mark(id) == Some(project::Mark::Tests) || path.file_name().is_some_and(|n| n.to_string_lossy().starts_with("test"));
            if tests {
                let d = path.clone();
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                v.push(Entry::Item {
                    label: trf("Run Tests in '{folder}'", &[("folder", &name)]),
                    shortcut: self.resolver.keymap().shortcut_label(Action::RunContext).unwrap_or_default(),
                    enabled: true,
                    run: Rc::new(move |this: &mut Workspace, window, cx| {
                        let cfg = run::RunConfig::for_tests_with(&this.root, &d, &[], this.default_test_kind(cx));
                        this.run_config(cfg, window, cx);
                    }),
                });
            }
            v.push(Entry::Separator);
        }
        {
            let p = path.clone();
            v.push(Entry::Item {
                label: tr("Inspect Code…").into(),
                shortcut: self.resolver.keymap().shortcut_label(Action::InspectCode).unwrap_or_default(),
                enabled: true,
                run: Rc::new(move |this: &mut Workspace, window, cx| this.inspect_code_in(Some(p.clone()), window, cx)),
            });
            v.push(Entry::Separator);
        }
        v.push(op(tr("Rename…"), Action::Rename, !root, FileOp::Rename(path.clone())));
        v.push(op(tr("Copy…"), Action::CopyElement, !root, FileOp::Copy(path.clone())));
        v.push(op(tr("Move…"), Action::Move, !root, FileOp::Move(path.clone())));
        v.push(op(tr("Delete…"), Action::DeleteElement, !root, FileOp::Delete(path.clone())));
        v.push(Entry::Separator);
        if !is_dir {
            let p = path.clone();
            v.push(Entry::Item {
                label: tr("Open").into(),
                shortcut: self.resolver.keymap().shortcut_label(Action::OpenSelected).unwrap_or_default(),
                enabled: true,
                run: Rc::new(move |this: &mut Workspace, window, cx| this.open_file(&p, window, cx)),
            });
        }
        v.extend(self.compare_menu_entries());
        if self.deploy_config().is_some() {
            v.push(self.deploy_menu(false));
        }
        v.extend(self.git_menu_entries(&path, None, cx));
        if let Some(m) = self.mark_entries(&path, is_dir, root) {
            v.push(m);
        }
        v.push(Entry::Submenu {
            label: tr("Local History").into(),
            entries: vec![
                Entry::Item {
                    label: tr("Show History").into(),
                    shortcut: String::new(),
                    enabled: true,
                    run: Rc::new({
                        let p = path.clone();
                        move |this: &mut Workspace, _, cx| this.show_path_history(p.clone(), cx)
                    }),
                },
                Entry::Item {
                    label: tr("Show Time Line").into(),
                    shortcut: self.resolver.keymap().shortcut_label(Action::ShowTimeLine).unwrap_or_default(),
                    enabled: !is_dir,
                    run: Rc::new({
                        let p = path.clone();
                        move |this: &mut Workspace, window, cx| this.show_time_line_of(&p, window, cx)
                    }),
                },
                Entry::Item {
                    label: tr("Put Label…").into(),
                    shortcut: String::new(),
                    enabled: true,
                    run: Rc::new(|this: &mut Workspace, _, _| this.start_put_label()),
                },
            ],
        });
        v.extend(self.diagram_entries(&path));
        v.push(self.path_entries(path.clone()));
        // Open in ▸ Explorer / Terminal (Open In).
        let dir = if is_dir { path.clone() } else { path.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| self.root.clone()) };
        v.push(Entry::Submenu {
            label: tr("Open In").into(),
            entries: vec![
                Entry::Item {
                    label: file_manager_name().into(),
                    shortcut: String::new(),
                    enabled: true,
                    run: Rc::new({
                        let p = path.clone();
                        move |_, _, cx| cx.reveal_path(&p)
                    }),
                },
                Entry::Item {
                    label: tr("Terminal").into(),
                    shortcut: String::new(),
                    enabled: true,
                    run: Rc::new(move |this: &mut Workspace, window, cx| this.open_terminal_in(dir.clone(), window, cx)),
                },
            ],
        });
        if root && settings::project_colors() {
            v.push(Entry::Submenu { label: tr("Project Color").into(), entries: self.project_color_entries(&path, false) });
        }
        v.push(Entry::Separator);
        v.push(Entry::Item {
            label: tr("Reload from Disk").into(),
            shortcut: String::new(),
            enabled: true,
            run: Rc::new(move |this: &mut Workspace, _, cx| {
                let node = if is_dir { Some(id) } else { this.tree.nodes[id].parent };
                if let Some(n) = node {
                    this.tree.reload(n);
                }
                this.reindex_files(cx);
                cx.notify();
            }),
        });
        self.open_menu(pos, v, cx);
    }
}
