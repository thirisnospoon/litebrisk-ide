//! Moving Python code between modules and modules between folders: the imports follow, found
//! by `refactor` in the background before anything is written.

use super::files_ui::FileOp;
use super::problems_ui::Intent;
use super::refactor_ui::{plural, same_file};
use super::safe_refactor_ui::{left_places, Plan, Planned};
use super::{PopupItem, PopupKind, Target, Workspace};
use gpui::{Context, Window};
use i18n::{mark, tr, trf};
use refactor::{Change, Finder, Relocation, Types};
use std::path::{Path, PathBuf};

/// Import updates that wait for the move of the file they are for.
pub(super) struct Moved {
    changes: Vec<Change>,
    note: String,
}

/// A path without a Python extension, relative to the project; a folder as it is.
fn stem(root: &Path, p: &Path) -> Option<String> {
    let rel = p.strip_prefix(root).ok()?;
    let rel = if is_python(p) { rel.with_extension("") } else { rel.to_path_buf() };
    let s = rel.to_string_lossy().replace('\\', "/");
    (!s.is_empty()).then_some(s)
}

fn is_python(p: &Path) -> bool {
    matches!(p.extension().and_then(|e| e.to_str()), Some("py" | "pyi"))
}

fn is_init(p: &Path) -> bool {
    p.file_name().is_some_and(|n| n == "__init__.py")
}

/// What a move means for imports.
fn relocation(root: &Path, src: &Path, target: &Path) -> Option<Relocation> {
    let rel = |p: &Path| p.strip_prefix(root).ok().map(|r| r.to_string_lossy().replace('\\', "/"));
    // `mod.py` to `mod/__init__.py`, or back.
    let same_module = |file: &Path, init: &Path| is_init(init) && init.parent() == Some(file.with_extension("").as_path());
    if is_python(src) && is_python(target) && (same_module(src, target) || same_module(target, src)) {
        let module = stem(root, if is_init(src) { target } else { src })?;
        return Some(Relocation { from: module.clone(), to: module, package: Some((rel(src)?, rel(target)?)) });
    }
    if is_init(src) {
        return None;
    }
    Some(Relocation { from: stem(root, src)?, to: stem(root, target)?, package: None })
}

impl Workspace {
    /// Rename / Move of a Python file or a folder: looks for the imports that name it, then
    /// runs the move again. False when there is nothing to look for, or it was done.
    pub(super) fn will_move_python(&mut self, src: &Path, target: &Path, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let python = src.is_dir() || is_python(src) && is_python(target);
        if self.refactor.moved.is_some() || !python {
            return false;
        }
        let Some(r) = relocation(&self.root, src, target) else { return false };
        // The move saves them: the changes are for the text that saving leaves.
        self.save_all(cx);
        let target = target.to_path_buf();
        self.refactor_job(
            tr("Looking for imports to update…").into(),
            window,
            cx,
            move |project, _| {
                Box::pin(async move {
                    let (edits, left) = refactor::relocate(&project, &r);
                    (refactor::changes(&project, &edits), left.len())
                })
            },
            move |this, (changes, strings), window, cx| {
                let note = match strings {
                    0 => String::new(),
                    n => trf("; {strings} still name it", &[("strings", &plural(n, mark("{n} string"), mark("{n} strings")))]),
                };
                let changes = changes.unwrap_or_else(|file| {
                    this.show_toast(trf("Could not update imports: {files}", &[("files", &file.display().to_string())]), true, cx);
                    Vec::new()
                });
                this.refactor.moved = Some(Moved { changes, note });
                this.run_file_op(target, window, cx);
            },
        );
        true
    }

    /// After the move: writes the import updates (files that moved along are at their new
    /// place now) and tells ty about the rename.
    pub(super) fn after_python_move(&mut self, src: &Path, target: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let Some(moved) = self.refactor.moved.take() else { return };
        // The folder of a package that became a module.
        if is_init(src) && src.parent().is_some_and(|d| d == target.with_extension("")) {
            if let Some(dir) = src.parent() {
                let _ = std::fs::remove_dir_all(dir.join("__pycache__"));
                // Not empty: somebody put a file there, it stays.
                let _ = std::fs::remove_dir(dir);
                self.reload_tree_near(dir.parent().unwrap_or(dir));
            }
        }
        if let Some(ty) = self.lsp.ty() {
            ty.did_rename_files(&[(src.to_path_buf(), target.to_path_buf())]);
            // A moved folder: name every module that left and arrived, as ty does not watch
            // the disk and may not expand a folder rename itself.
            if target.is_dir() {
                let arrived = super::lsp_ui::python_files_under(target);
                let mut left: Vec<PathBuf> = arrived.iter().filter_map(|f| Some(src.join(f.strip_prefix(target).ok()?))).collect();
                // The folder itself too: ty then drops everything it had under it.
                left.push(src.to_path_buf());
                ty.files_created_deleted(&arrived, &left);
            }
        }
        if moved.changes.is_empty() {
            self.status.push_str(&moved.note);
            return;
        }
        let place = |p: PathBuf| match p.strip_prefix(src) {
            Ok(rest) if rest.as_os_str().is_empty() => target.to_path_buf(),
            Ok(rest) => target.join(rest),
            Err(_) => p,
        };
        let changes: Vec<Change> = moved.changes.into_iter().map(|c| Change { path: place(c.path), ..c }).collect();
        let files = plural(changes.len(), mark("{n} file"), mark("{n} files"));
        let done = format!("{}{}{}", self.status, trf("; imports updated in {files}", &[("files", &files)]), moved.note);
        // Undo in an editor would take the imports back and leave the file where it is.
        self.make_changes(Planned { undo: None, changes, created: None, done }, window, cx);
    }

    // --- A module and a package ---------------------------------------------------------

    /// What `path` can become: the file that moves and where to.
    pub(super) fn conversion(path: &Path, to_package: bool) -> Result<(PathBuf, PathBuf), String> {
        if to_package {
            if !is_python(path) || is_init(path) || !path.is_file() {
                return Err(tr("Convert to Python Package: choose a Python file that is not a package").into());
            }
            let dir = path.with_extension("");
            if dir.exists() {
                return Err(trf("{file} already exists", &[("file", &dir.display().to_string())]));
            }
            return Ok((path.to_path_buf(), dir.join("__init__.py")));
        }
        let dir = if is_init(path) { path.parent().unwrap_or(path) } else { path };
        let init = dir.join("__init__.py");
        if !init.is_file() {
            return Err(tr("Convert to Python Module: choose a package").into());
        }
        let others = std::fs::read_dir(dir).map_err(|e| e.to_string())?.flatten().any(|e| e.file_name() != "__init__.py" && e.file_name() != "__pycache__");
        if others {
            return Err(tr("Convert to Python Module: the package has other files than __init__.py").into());
        }
        let file = PathBuf::from(format!("{}.py", dir.display()));
        if file.exists() {
            return Err(trf("{file} already exists", &[("file", &file.display().to_string())]));
        }
        Ok((init, file))
    }

    /// Convert to Python Package / Module: the selected file or folder of the Project view,
    /// or the file in the editor.
    pub(super) fn convert_module(&mut self, to_package: bool, window: &mut Window, cx: &mut Context<Self>) {
        let path = match self.tree_focus.is_focused(window) {
            true => self.selected_path().map(|s| s.1),
            false => self.active_path(cx).map(Path::to_path_buf),
        };
        let Some(path) = path.filter(|p| p.starts_with(&self.root) && *p != self.root) else {
            self.status = tr("Convert: choose a Python file or a package of the project").into();
            return;
        };
        match Self::conversion(&path, to_package) {
            Ok((src, target)) => {
                self.file_op = Some(FileOp::Move(src));
                self.run_file_op(target, window, cx);
            }
            Err(e) => self.status = e,
        }
    }

    // --- A function or a class ----------------------------------------------------------

    pub(super) fn move_items(&self, q: &str) -> Vec<PopupItem> {
        let Some((src, d)) = &self.refactor.mv else { return Vec::new() };
        let note = |label: String| PopupItem { label, detail: String::new(), hint: String::new(), target: Target::Note };
        let q = q.trim().trim_start_matches(['/', '\\']).replace('\\', "/");
        let target = self.root.join(&q);
        if !q.ends_with(".py") {
            return vec![note(tr("The target module: a .py file in the project").into())];
        }
        if same_file(&target, src) {
            return vec![note(trf("'{name}' is already in {path}", &[("name", &d.name), ("path", &q)]))];
        }
        if lsp::module_name(&self.root, &target).is_none() || q.split('/').any(|part| part.is_empty() || part.starts_with('.')) {
            return vec![note(tr("Not a module of the project").into())];
        }
        let detail = if target.exists() { tr("existing module, imports updated") } else { tr("new module, imports updated") };
        let label = if d.class { mark("Move class '{name}' to {path}") } else { mark("Move function '{name}' to {path}") };
        vec![PopupItem {
            label: trf(label, &[("name", &d.name), ("path", &q)]),
            detail: detail.into(),
            hint: "Enter".into(),
            target: Target::Intention(Box::new(Intent::MoveTo(q))),
        }]
    }

    pub(super) fn apply_move(&mut self, q: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some((src, d)) = self.refactor.mv.take() else { return };
        let (at, name, target) = (d.name_range.start, d.name.clone(), q.clone());
        self.refactor_job(
            trf("Moving '{name}'…", &[("name", &d.name)]),
            window,
            cx,
            move |project, types| {
                Box::pin(async move {
                    let finder = Finder { project: &project, types: types.as_ref().map(|t| t as &dyn Types) };
                    let file = project.file(&src).ok_or("the file cannot be read")?;
                    let same = project.module(file).is_some_and(|m| m.text.get(at..at + name.len()) == Some(name.as_str()));
                    if !same {
                        return Err(tr("the file changed; start again").to_string());
                    }
                    let m = finder.move_definition(file, at, &target).await?;
                    let left = left_places(&project, &m.left);
                    Ok((m, left))
                })
            },
            move |this, answer: Result<(refactor::Move, _), String>, window, cx| {
                let (m, left) = match answer {
                    Ok(m) => m,
                    Err(e) => {
                        this.status = trf("Move: {e}", &[("e", &e)]);
                        return;
                    }
                };
                let mut done = trf("Moved '{name}' to {module}", &[("name", &d.name), ("module", &q)]);
                if m.updated > 0 {
                    done.push_str(&trf("; imports updated in {files}", &[("files", &plural(m.updated, mark("{n} file"), mark("{n} files")))]));
                }
                let mut notes = Vec::new();
                if m.circular {
                    let text = tr("The two modules import each other now");
                    done.push_str("; ");
                    done.push_str(text);
                    notes.push(text.to_string());
                }
                let title = trf("Refactoring Preview: these places stay as they are when '{name}' moves", &[("name", &d.name)]);
                let undo = Some(trf("Move of '{name}'", &[("name", &d.name)]));
                this.propose(title, left, notes, Plan::Changes(Planned { undo, changes: m.changes, created: m.created, done }), window, cx);
            },
        );
    }

    pub(super) fn move_symbol(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let here = self.python_editor(window, cx).and_then(|ed| self.definition_here(&ed, cx));
        let Some((path, _, d)) = here.filter(|h| h.2.top_level) else {
            self.status = tr("Move: put the caret on a top-level function or class").into();
            return;
        };
        let rel = self.rel(&path);
        self.refactor.mv = Some((path, d));
        self.open_popup(PopupKind::MoveTo);
        if let Some(pp) = self.popup.as_mut() {
            pp.query = rel;
        }
        self.refresh_popup();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_and_conversions() {
        let root = Path::new("/p");
        let of = |a: &str, b: &str| relocation(root, &root.join(a), &root.join(b)).map(|r| (r.from, r.to, r.package));
        assert_eq!(of("a/b.py", "c/d.py"), Some(("a/b".into(), "c/d".into(), None)));
        assert_eq!(of("a", "x/a"), Some(("a".into(), "x/a".into(), None)));
        assert_eq!(of("a/b.py", "a/b/__init__.py"), Some(("a/b".into(), "a/b".into(), Some(("a/b.py".into(), "a/b/__init__.py".into())))));
        assert_eq!(of("a/b/__init__.py", "a/b.py"), Some(("a/b".into(), "a/b".into(), Some(("a/b/__init__.py".into(), "a/b.py".into())))));
        assert_eq!(of("a/__init__.py", "c/other.py"), None);
        // A folder with a dot in its name keeps it.
        assert_eq!(of("v1.2", "v1.3"), Some(("v1.2".into(), "v1.3".into(), None)));
    }
}
