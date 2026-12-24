//! Code insight in notebook cells. The language server sees a notebook's code cells as one
//! Python file (`notebook::CodeDoc`) that exists only for it, so a cell knows the names,
//! imports and types of the ones above. Completion also asks the running kernel, which knows
//! what the text does not say: the columns of a table, the keys of a dictionary.
//!
//! Problems come from ty by that file and from ruff, which reads notebooks itself.

use super::problems_ui::LINT_DELAY;
use super::Workspace;
use crate::editor::{DiagSource, Editor};
use crate::notebook_view::NotebookView;
use gpui::{Context, Entity, EntityId, Window};
use lint::{Diagnostic, Pos};
use lsp::{CompletionItem, Ty};
use notebook::CodeDoc;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

struct Doc {
    path: PathBuf,
    /// The code cells and their text versions that `code` is of.
    cells: Vec<(u64, u64)>,
    version: u64,
    code: Rc<CodeDoc>,
}

/// What the kernel answered for the completion `generation`.
struct Names {
    generation: u64,
    items: Vec<CompletionItem>,
}

#[derive(Default)]
pub(super) struct CellCode {
    docs: HashMap<EntityId, Doc>,
    /// Counts the checks of a notebook: an older one's answers are dropped.
    checks: HashMap<EntityId, u64>,
    names: Option<Names>,
    /// The completion the language server has answered, and whether it had nothing.
    answered: Option<(u64, bool)>,
}

/// Names IPython puts into the namespace as cells run.
fn is_ipython_name(message: &str) -> bool {
    let name = message.split('`').nth(1).unwrap_or_default();
    let numbered = name.trim_start_matches('_').trim_start_matches('i');
    matches!(name, "_" | "__" | "___" | "_i" | "_ii" | "_iii" | "In" | "Out" | "_dh" | "_ih" | "_oh" | "exit" | "quit")
        || name.starts_with('_') && !numbered.is_empty() && numbered.chars().all(|c| c.is_ascii_digit())
}

/// Whether a problem of the whole text is one in a notebook too.
fn in_notebooks(d: &Diagnostic) -> bool {
    match d.code.as_str() {
        // A cell may `await` at its top level.
        "invalid-syntax" => !(d.message.contains("await") && d.message.contains("outside")),
        "unresolved-reference" => !is_ipython_name(&d.message),
        _ => true,
    }
}

/// The key being typed right before the caret: `df["ci` gives 2, `x` and `"ci` None.
fn key_length(before_caret: &str) -> Option<usize> {
    let quote = before_caret.rfind(['"', '\''])?;
    before_caret[..quote].trim_end().ends_with('[').then(|| before_caret[quote + 1..].chars().count())
}

/// The kernel's `items`, which replace the text from `from`, as completions of the word that
/// starts at `word`, both characters of `code`.
fn kernel_items(items: Vec<(String, String)>, code: &str, from: usize, word: usize) -> Vec<CompletionItem> {
    let head: String = code.chars().skip(from).take(word.saturating_sub(from)).collect();
    let item = |(text, ty): (String, String)| {
        let name = text.strip_prefix(&head)?.to_string();
        let kind = match ty.as_str() {
            "function" => 3,
            "class" => 7,
            "module" => 9,
            "keyword" => 14,
            "dict key" => 5,
            _ => 6,
        };
        // Magics, paths and the like are typed on their own.
        let whole = ty == "dict key" || name.chars().all(|c| c.is_alphanumeric() || c == '_');
        (whole && !name.is_empty()).then(|| CompletionItem {
            label: name.clone(),
            detail: if matches!(ty.as_str(), "" | "<unknown>") { String::new() } else { ty },
            kind,
            sort: String::new(),
            insert: name,
            range: None,
            extra: Vec::new(),
            doc: String::new(),
            resolve: None,
        })
    };
    if from > word {
        return Vec::new();
    }
    items.into_iter().filter_map(item).collect()
}

impl Workspace {
    pub(super) fn notebook_of(&self, ed: &Entity<Editor>, cx: &gpui::App) -> Option<Entity<NotebookView>> {
        // Cells have no file; nothing to look for in most editors.
        ed.read(cx).path.is_none().then(|| self.notebooks().find(|n| n.read(cx).uid_of(ed).is_some()).cloned())?
    }

    /// The notebook's code as the language server sees it: where, its version and the text.
    fn cell_doc(&mut self, nb: &Entity<NotebookView>, cx: &gpui::App) -> (PathBuf, u64, Rc<CodeDoc>) {
        let view = nb.read(cx);
        let path = view.path.with_extension("ipynb.py");
        // Another language is not for a Python server.
        let editors = if view.is_python { view.code_cells() } else { Vec::new() };
        let cells: Vec<(u64, u64)> = editors.iter().map(|(uid, e)| (*uid, e.read(cx).buffer.version())).collect();
        let old = self.cell_code.docs.get(&nb.entity_id());
        if let Some(d) = old.filter(|d| d.cells == cells && d.path == path) {
            return (path, d.version, d.code.clone());
        }
        let version = old.map_or(1, |d| d.version + 1);
        // The notebook was renamed.
        if let Some(gone) = old.filter(|d| d.path != path).map(|d| d.path.clone()) {
            self.ty_close(&gone);
        }
        let texts: Vec<(u64, String)> = editors.iter().map(|(uid, e)| (*uid, e.read(cx).text_string())).collect();
        let code = Rc::new(CodeDoc::of(texts.iter().map(|(uid, t)| (*uid, t.as_str()))));
        self.cell_code.docs.insert(nb.entity_id(), Doc { path: path.clone(), cells, version, code: code.clone() });
        (path, version, code)
    }

    /// The language server for the code at `at` (chars), or at the caret, with its text sent
    /// first: a file, or a notebook's cell. None where there is no Python for it.
    pub(super) fn code_at(&mut self, ed: &Entity<Editor>, at: Option<usize>, cx: &mut Context<Self>) -> Option<(Arc<Ty>, PathBuf, Pos)> {
        let e = ed.read(cx);
        let place = at.map(|c| e.buffer.pos_to_line_col(c));
        let Some(nb) = self.notebook_of(ed, cx) else {
            if let Some(found) = self.fixture_code_at(ed, at, cx) {
                return Some(found);
            }
            let (ty, path, caret) = self.ty_at_caret(ed, cx)?;
            return Some((ty, path, place.map_or(caret, |(line, col)| Pos { line, col })));
        };
        let place = place.unwrap_or_else(|| ed.read(cx).caret_line_col());
        let uid = nb.read(cx).uid_of(ed).filter(|_| ed.read(cx).is_python())?;
        self.lsp.ts.last = false;
        self.ensure_ty(cx);
        let (path, version, code) = self.cell_doc(&nb, cx);
        let (line, col) = code.to_doc(uid, place)?;
        let ty = self.ty_sync(&path, version, code.text())?;
        Some((ty, path, Pos { line, col }))
    }

    /// The notebook whose code the language server knows as `path`.
    fn notebook_at(&self, path: &Path) -> Option<(EntityId, Rc<CodeDoc>)> {
        self.cell_code.docs.iter().find(|(_, d)| d.path == path).map(|(id, d)| (*id, d.code.clone()))
    }

    /// The text at a path the language server names, when it is a notebook's code.
    pub(super) fn cell_text(&self, path: &Path) -> Option<String> {
        self.notebook_at(path).map(|(_, code)| code.text().to_string())
    }

    /// Goes to a place the language server named, when it is in a notebook's code.
    pub(super) fn goto_cell(&mut self, path: &Path, p: Pos, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((id, code)) = self.notebook_at(path) else { return false };
        let nb = self.notebooks().find(|n| n.entity_id() == id).cloned();
        if let (Some(nb), Some((uid, (line, col)))) = (nb, code.to_cell((p.line, p.col))) {
            nb.update(cx, |v, cx| v.goto(uid, line, col, window, cx));
        }
        true
    }

    // --- Completion ------------------------------------------------------------------

    /// Asks the kernel, when it is idle, for the names at the caret of a cell.
    pub(super) fn ask_kernel_names(&mut self, ed: &Entity<Editor>, cx: &mut Context<Self>) {
        self.cell_code.names = None;
        self.cell_code.answered = None;
        let Some(nb) = self.notebook_of(ed, cx) else { return };
        let e = ed.read(cx);
        if e.is_python() {
            let (generation, code, caret) = (self.nav.completion_gen, e.text_string(), e.buffer.primary().head);
            nb.update(cx, |v, _| v.ask_names(generation, &code, caret));
        }
    }

    /// A quote typed after `[`: the kernel may know the keys, and only it does.
    pub(super) fn complete_key(&mut self, ed: &Entity<Editor>, cx: &mut Context<Self>) -> bool {
        let e = ed.read(cx);
        let (line, col) = e.caret_line_col();
        let before: String = e.buffer.line(line).chars().take(col).collect();
        if key_length(&before).is_none() || self.notebook_of(ed, cx).is_none() {
            return false;
        }
        self.nav.completion_gen += 1;
        self.ask_kernel_names(ed, cx);
        true
    }

    /// The kernel's names for the completion `generation`.
    pub(super) fn kernel_names(&mut self, nb: &Entity<NotebookView>, generation: u64, from: usize, items: &[(String, String)], window: &Window, cx: &mut Context<Self>) {
        if generation != self.nav.completion_gen {
            return;
        }
        let Some(ed) = nb.read(cx).focused_editor(window, cx) else { return };
        let e = ed.read(cx);
        let (line, col) = e.caret_line_col();
        let before: String = e.buffer.line(line).chars().take(col).collect();
        let caret = e.buffer.primary().head;
        if let Some(n) = key_length(&before) {
            let start = caret - n;
            let items = kernel_items(items.to_vec(), &e.text_string(), from, start);
            if !items.is_empty() {
                ed.update(cx, |e, cx| e.show_key_completion(items, start, cx));
            }
            return;
        }
        let start = e.word_start_before_caret();
        let items = kernel_items(items.to_vec(), &e.text_string(), from, start);
        if items.is_empty() {
            return;
        }
        match self.cell_code.answered {
            Some((g, nothing)) if g == generation => ed.update(cx, |e, cx| e.add_completions(items, start, nothing, cx)),
            // Together with the language server's.
            _ => self.cell_code.names = Some(Names { generation, items }),
        }
    }

    /// The language server's list for a completion in a cell: its imports go into this cell,
    /// and the kernel's names join it. The items are as they were for other editors.
    pub(super) fn cell_completions(&mut self, ed: &Entity<Editor>, items: &mut Vec<CompletionItem>, cx: &gpui::App) {
        let Some(nb) = self.notebook_of(ed, cx) else { return };
        let Some(uid) = nb.read(cx).uid_of(ed) else { return };
        if let Some(d) = self.cell_code.docs.get(&nb.entity_id()) {
            for i in items.iter_mut().filter(|i| !i.extra.is_empty()) {
                let edit = |x: &lint::Edit| {
                    let (r, content) = d.code.import_edit(uid, (x.start.line, x.start.col)..(x.end.line, x.end.col), &x.content)?;
                    let pos = |(line, col)| Pos { line, col };
                    Some(lint::Edit { start: pos(r.start), end: pos(r.end), content })
                };
                i.extra = i.extra.iter().filter_map(edit).collect();
            }
        }
        let generation = self.nav.completion_gen;
        if let Some(n) = self.cell_code.names.take().filter(|n| n.generation == generation) {
            let known: std::collections::HashSet<&str> = items.iter().map(|i| i.label.as_str()).collect();
            let new: Vec<_> = n.items.into_iter().filter(|i| !known.contains(i.label.as_str())).collect();
            items.extend(new);
        }
        self.cell_code.answered = Some((generation, items.is_empty()));
    }

    // --- Problems ----------------------------------------------------------------------

    /// Checks every open notebook again (a new interpreter, ty is ready, a setting).
    pub(super) fn check_notebooks(&mut self, cx: &mut Context<Self>) {
        for nb in self.notebooks().cloned().collect::<Vec<_>>() {
            self.check_notebook(nb, Duration::ZERO, cx);
        }
    }

    pub(super) fn notebook_edited(&mut self, nb: Entity<NotebookView>, cx: &mut Context<Self>) {
        self.check_notebook(nb, LINT_DELAY, cx);
    }

    /// A notebook opened: check it, and forget its code when it closes.
    pub(super) fn watch_notebook(&mut self, nb: &Entity<NotebookView>, cx: &mut Context<Self>) {
        let id = nb.entity_id();
        cx.observe_release(nb, move |this, _, _| {
            this.cell_code.checks.remove(&id);
            if let Some(d) = this.cell_code.docs.remove(&id) {
                this.ty_close(&d.path);
            }
        })
        .detach();
        self.check_notebook(nb.clone(), Duration::ZERO, cx);
    }

    fn check_notebook(&mut self, nb: Entity<NotebookView>, delay: Duration, cx: &mut Context<Self>) {
        if !nb.read(cx).is_python {
            return;
        }
        let id = nb.entity_id();
        let check = self.cell_code.checks.entry(id).or_default();
        *check += 1;
        let check = *check;
        if !settings::notebook_problems() {
            for (_, ed) in nb.read(cx).code_cells() {
                set_problems(&ed, None, DiagSource::Ruff, Vec::new(), cx);
                set_problems(&ed, None, DiagSource::Ty, Vec::new(), cx);
            }
            return;
        }
        cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            let _ = this.update(cx, |this, cx| {
                if this.cell_code.checks.get(&id) == Some(&check) {
                    this.run_notebook_checks(nb, check, cx);
                }
            });
        })
        .detach();
    }

    fn run_notebook_checks(&mut self, nb: Entity<NotebookView>, check: u64, cx: &mut Context<Self>) {
        let id = nb.entity_id();
        self.ensure_ty(cx);
        let (path, version, code) = self.cell_doc(&nb, cx);
        // The cells as they are checked: answers for a cell edited since are dropped.
        let cells: Vec<(u64, u64, Entity<Editor>)> = nb.read(cx).code_cells().into_iter().map(|(uid, e)| (uid, e.read(cx).buffer.version(), e)).collect();
        let current = move |this: &Self| this.cell_code.checks.get(&id) == Some(&check);
        if let Some(ty) = self.ty_sync(&path, version, code.text()) {
            let answer = ty.diagnostics(&path);
            let cells = cells.clone();
            cx.spawn(async move |this, cx| {
                // An error: ty stopped, and its next start checks again.
                let Ok(found) = answer.await else { return };
                let _ = this.update(cx, |this, cx| {
                    if !current(this) {
                        return;
                    }
                    let mut by_cell: HashMap<u64, Vec<Diagnostic>> = HashMap::new();
                    for mut d in this.ty_shown(found, code.text()).into_iter().filter(in_notebooks) {
                        let Some((uid, r)) = code.range_to_cell((d.start.line, d.start.col)..(d.end.line, d.end.col)) else { continue };
                        (d.start, d.end) = (Pos { line: r.start.0, col: r.start.1 }, Pos { line: r.end.0, col: r.end.1 });
                        (d.fix, d.noqa_line) = (None, None);
                        by_cell.entry(uid).or_default().push(d);
                    }
                    for (uid, version, ed) in &cells {
                        set_problems(ed, Some(*version), DiagSource::Ty, by_cell.remove(uid).unwrap_or_default(), cx);
                    }
                });
            })
            .detach();
        } else {
            for (_, version, ed) in &cells {
                set_problems(ed, Some(*version), DiagSource::Ty, Vec::new(), cx);
            }
        }
        let Some(ruff) = self.ruff(cx) else { return };
        let (json, order) = nb.read(cx).code_only(cx);
        let (root, file) = (self.root.clone(), nb.read(cx).path.clone());
        let profile = super::inspections_ui::profile();
        let answer = cx.background_executor().spawn(async move { lint::check_notebook(&ruff, &root, &file, &json, &profile) });
        cx.spawn(async move |this, cx| {
            let res = answer.await;
            let _ = this.update(cx, |this, cx| {
                if !current(this) {
                    return;
                }
                let found = match res {
                    Ok(found) => found,
                    Err(e) => {
                        this.problems.error = Some(format!("ruff: {e}"));
                        return cx.notify();
                    }
                };
                let mut by_cell: HashMap<u64, Vec<Diagnostic>> = HashMap::new();
                for (cell, d) in found {
                    if let Some(uid) = order.get(cell) {
                        by_cell.entry(*uid).or_default().push(d);
                    }
                }
                for (uid, version, ed) in &cells {
                    set_problems(ed, Some(*version), DiagSource::Ruff, by_cell.remove(uid).unwrap_or_default(), cx);
                }
            });
        })
        .detach();
    }
}

/// `version`: of the text that was checked; None: the current one.
fn set_problems(ed: &Entity<Editor>, version: Option<u64>, source: DiagSource, found: Vec<Diagnostic>, cx: &mut Context<Workspace>) {
    ed.update(cx, |e, cx| {
        let version = version.unwrap_or(e.buffer.version());
        if e.set_diagnostics(source, version, found) {
            cx.notify();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_being_typed() {
        assert_eq!(key_length("df[\"ci"), Some(2));
        assert_eq!(key_length("df[ 'температура м"), Some(13));
        assert_eq!(key_length("df[\""), Some(0));
        for none in ["", "x", "f(\"a", "x = \"[", "df['a']['b'] + 'c"] {
            assert_eq!(key_length(none), None, "{none}");
        }
    }

    #[test]
    fn kernel_names_become_items() {
        let given = |v: &[(&str, &str)]| v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
        let labels = |v: Vec<CompletionItem>| v.into_iter().map(|i| i.label).collect::<Vec<_>>();
        assert_eq!(labels(kernel_items(given(&[("city", "instance"), ("head", "function")]), "x\ndf.", 5, 5)), ["city", "head"]);
        // An older kernel repeats what is before the word.
        assert_eq!(labels(kernel_items(given(&[("df.city", ""), ("%time", "magic")]), "df.ci", 0, 3)), ["city"]);
        assert_eq!(labels(kernel_items(given(&[("temp max", "dict key"), ("a/b.csv", "path"), ("", "")]), "df['", 4, 4)), ["temp max"]);
        assert!(kernel_items(given(&[("x", "")]), "ab", 2, 1).is_empty());
    }

    #[test]
    fn what_notebooks_allow() {
        let d = |code: &str, message: &str| Diagnostic {
            file: Default::default(),
            code: code.into(),
            message: message.into(),
            severity: lint::Severity::Error,
            start: Pos::default(),
            end: Pos::default(),
            fix: None,
            noqa_line: None,
        };
        assert!(!in_notebooks(&d("invalid-syntax", "`await` outside of an asynchronous function")));
        assert!(in_notebooks(&d("invalid-syntax", "Expected an expression")));
        for name in ["_", "___", "_3", "_i12", "In", "Out"] {
            assert!(!in_notebooks(&d("unresolved-reference", &format!("Name `{name}` used when not defined"))), "{name}");
        }
        for name in ["_x", "df", "_i_1x", "____"] {
            assert!(in_notebooks(&d("unresolved-reference", &format!("Name `{name}` used when not defined"))), "{name}");
        }
    }
}
