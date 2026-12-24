//! pytest fixtures: Ctrl+B on a test's parameter (or a
//! `usefixtures("…")` string) goes to the fixture, in the test file or the nearest
//! `conftest.py` above it; Ctrl+B or Alt+F7 on a fixture shows the tests that ask for it;
//! completion in a test's parameter list offers the fixtures it can ask for. Only the test
//! file and its conftest chain are read, when asked: no index is kept.
//!
//! In the body of a test a fixture has the type of what it returns or yields: ty is asked
//! about a text of its own for the file (`syntax::fixture_types`), which says so.

use super::refactor_ui::{parse, pos_of};
use super::Workspace;
use crate::editor::Editor;
use gpui::{Context, Entity, Window};
use lint::Pos;
use lsp::{CompletionItem, Location, Server as Ty};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use syntax::fixture_types::{self, Source, Typed};
use syntax::fixtures::{self, Fixture};

/// Folders never searched for tests.
const SKIP: &[&str] = &["node_modules", "__pycache__", "site-packages", "venv", "env", "build", "dist"];

/// The most files Find Usages of a fixture reads.
const MAX_FILES: usize = 2000;

/// The largest `conftest.py` whose fixtures have types.
const MAX_CONFTEST: u64 = 1 << 20;

/// The text for ty of an open test file.
struct Doc {
    /// The name ty knows it by; there is no such file.
    path: PathBuf,
    version: u64,
    typed: Typed,
    /// The files of its places: the test's own, then the `conftest.py` ones.
    files: Vec<PathBuf>,
}

#[derive(Default)]
pub(super) struct FixtureTypes {
    /// The `conftest.py` files above each open test file, read in the background.
    above: HashMap<PathBuf, Vec<(PathBuf, Source)>>,
    docs: HashMap<PathBuf, Doc>,
}

/// The package of a file in the project: `tests.api` for `tests/api/conftest.py`.
fn package(root: &Path, file: &Path) -> String {
    let dir = file.parent().and_then(|d| d.strip_prefix(root).ok()).unwrap_or(Path::new(""));
    dir.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>().join(".")
}

fn is_test_or_conftest(p: &Path) -> bool {
    p.file_name().and_then(|n| n.to_str()) == Some("conftest.py") || run::pytest::is_test_file(p)
}

impl Workspace {
    /// Completion in a test file whose `conftest.py` files were not read yet, for it was just
    /// opened: it goes on when they are. False when there is nothing to wait for.
    pub(super) fn complete_after_sources(&mut self, ed: &Entity<Editor>, explicit: bool, cx: &mut Context<Self>) -> bool {
        let Some(path) = ed.read(cx).path.clone() else { return false };
        if self.fixture_types.above.contains_key(&path) || !is_test_or_conftest(&path) || !path.starts_with(&self.root) {
            return false;
        }
        self.nav.completion_gen += 1;
        self.read_fixture_sources(&path, Some((ed.clone(), explicit, self.nav.completion_gen)), cx);
        true
    }

    /// Reads the `conftest.py` files above an open test file, for the types of its fixtures;
    /// `then` is the completion that waits for them, with its generation.
    pub(super) fn read_fixture_sources(&mut self, file: &Path, then: Option<(Entity<Editor>, bool, u64)>, cx: &mut Context<Self>) {
        if !is_test_or_conftest(file) || !file.starts_with(&self.root) {
            return;
        }
        let root = self.root.clone();
        let above: Vec<PathBuf> = file.ancestors().skip(1).take_while(|d| d.starts_with(&root)).map(|d| d.join("conftest.py")).filter(|c| c != file).collect();
        let file = file.to_path_buf();
        let read = cx.background_executor().spawn(async move {
            let text = |p: &Path| std::fs::metadata(p).ok().filter(|m| m.len() <= MAX_CONFTEST).and_then(|_| std::fs::read_to_string(p).ok());
            above.into_iter().filter_map(|p| Some((p.clone(), Source { text: text(&p)?.replace("\r\n", "\n"), package: package(&root, &p) }))).collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let found = read.await;
            let _ = this.update(cx, |this, cx| {
                // Not for a tab closed meanwhile.
                if this.editors().any(|e| e.read(cx).path.as_deref() == Some(&file)) {
                    this.fixture_types.above.insert(file, found);
                    if let Some((ed, explicit, _)) = then.filter(|t| t.2 == this.nav.completion_gen) {
                        this.complete(ed, explicit, cx);
                    }
                }
            });
        })
        .detach();
    }

    /// The language server for a place in a test that asks for fixtures, with the text that
    /// says their types. None elsewhere: the file's own text does.
    pub(super) fn fixture_code_at(&mut self, ed: &Entity<Editor>, at: Option<usize>, cx: &mut Context<Self>) -> Option<(Arc<Ty>, PathBuf, Pos)> {
        let e = ed.read(cx);
        let path = e.path.clone().filter(|p| e.is_python() && !e.is_big() && is_test_or_conftest(p))?;
        let rope = e.buffer.rope();
        let at = at.unwrap_or(e.buffer.primary().head).min(rope.len_chars());
        let (byte, (line, col)) = (rope.char_to_byte(at), e.buffer.pos_to_line_col(at));
        let mut files = vec![path.clone()];
        let mut sources = Vec::new();
        for (p, s) in self.fixture_types.above.get(&path).into_iter().flatten() {
            let open = self.editors().find(|e| e.read(cx).path.as_deref() == Some(p)).map(|e| e.read(cx).text_string());
            sources.push(open.map_or_else(|| s.clone(), |text| Source { text, package: s.package.clone() }));
            files.push(p.clone());
        }
        let typed = fixture_types::typed(&e.text_string(), byte, &sources)?;
        let (line, col) = typed.place(line, col)?;
        self.lsp.ts.last = false;
        self.ensure_ty(cx);
        let old = self.fixture_types.docs.get(&path);
        let version = old.map_or(1, |d| d.version + u64::from(d.typed.text != typed.text));
        let doc = Doc { path: path.with_extension("fixtures.py"), version, typed, files };
        let ty = self.ty_sync(&doc.path, version, &doc.typed.text)?;
        let found = (ty, doc.path.clone(), Pos { line, col });
        self.fixture_types.docs.insert(path, doc);
        Some(found)
    }

    fn fixture_doc(&self, path: &Path) -> Option<&Doc> {
        self.fixture_types.docs.values().find(|d| d.path == path)
    }

    /// Where a place ty named is for people: in the test or the `conftest.py` that a text of
    /// [`Self::fixture_code_at`] took it from. None when that text only added it.
    pub(super) fn real_place(&self, l: Location) -> Option<Location> {
        let Some(d) = self.fixture_doc(&l.path) else { return Some(l) };
        let from = d.typed.origin(l.start.line, l.start.col)?;
        let start = Pos { line: from.line, col: from.col };
        let width = if l.start.line == l.end.line { l.end.col.saturating_sub(l.start.col) } else { 0 };
        Some(Location { path: d.files.get(from.file)?.clone(), start, end: Pos { line: start.line, col: start.col + width } })
    }

    /// Completions for a text of [`Self::fixture_code_at`]: imports go where the file has the
    /// line, and the names of that text alone are left out.
    pub(super) fn fixture_doc_completions(&self, path: &Path, items: &mut Vec<CompletionItem>) {
        let Some(d) = self.fixture_doc(path) else { return };
        items.retain(|i| !i.label.starts_with(fixture_types::PREFIX));
        let line = |p: Pos| d.typed.origin(p.line, p.col).filter(|o| o.file == 0).map(|o| Pos { line: o.line, col: p.col });
        for i in items.iter_mut() {
            i.range = i.range.and_then(|(a, b)| Some((line(a)?, line(b)?)));
            i.extra = std::mem::take(&mut i.extra).into_iter().filter_map(|x| Some(lint::Edit { start: line(x.start)?, end: line(x.end)?, content: x.content })).collect();
        }
    }

    /// A test file closed.
    pub(super) fn close_fixture_types(&mut self, path: &Path) {
        self.fixture_types.above.remove(path);
        if let Some(d) = self.fixture_types.docs.remove(path) {
            self.ty_close(&d.path);
        }
    }

    /// Where fixtures for `file` come from, nearest first: the file, then `conftest.py` in
    /// its folder and each folder above it up to the project root.
    fn fixture_files(&self, file: &Path) -> Vec<PathBuf> {
        let mut out = vec![file.to_path_buf()];
        let mut dir = file.parent();
        while let Some(d) = dir {
            let c = d.join("conftest.py");
            if c != file && c.is_file() {
                out.push(c);
            }
            if d == self.root || !d.starts_with(&self.root) {
                break;
            }
            dir = d.parent();
        }
        out
    }

    /// The fixtures `file` can ask for, nearest first (a nearer one hides a farther one of the
    /// same name), with the file each is in and its text.
    fn visible_fixtures(&self, file: &Path, cx: &gpui::App) -> Vec<(PathBuf, String, Fixture)> {
        let mut out: Vec<(PathBuf, String, Fixture)> = Vec::new();
        for f in self.fixture_files(file) {
            let Some(text) = self.file_text(&f, cx) else { continue };
            let Some(tree) = parse(&text) else { continue };
            for fx in fixtures::fixtures(&tree, &text) {
                if !out.iter().any(|(_, _, o)| o.name == fx.name) {
                    out.push((f.clone(), text.clone(), fx));
                }
            }
        }
        out
    }

    /// The editor's text, tree and the byte at char `at` (else the caret).
    fn fixture_spot(ed: &Entity<Editor>, at: Option<usize>, cx: &gpui::App) -> Option<(PathBuf, String, syntax::Tree, usize)> {
        let e = ed.read(cx);
        let path = e.path.clone().filter(|_| e.is_python())?;
        let text = e.text_string();
        let tree = e.tree_copy().or_else(|| parse(&text))?;
        let rope = e.buffer.rope();
        let byte = rope.char_to_byte(at.unwrap_or(e.buffer.primary().head).min(rope.len_chars()));
        Some((path, text, tree, byte))
    }

    /// Ctrl+B on a fixture's parameter goes to the fixture; on a fixture's name, its usages.
    /// False when the caret is on neither (ty answers then).
    pub(super) fn fixture_goto(&mut self, ed: &Entity<Editor>, at: Option<usize>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((path, text, tree, byte)) = Self::fixture_spot(ed, at, cx) else { return false };
        if let Some(name) = fixtures::requested_at(&tree, &text, byte) {
            let found = self.visible_fixtures(&path, cx).into_iter().find(|(_, _, f)| f.name == name);
            match found {
                Some((file, ftext, f)) => {
                    let p = pos_of(&ftext, f.at.start);
                    self.navigate_to(super::lsp_ui::NavPos { path: file, line: p.line, col: p.col }, window, cx);
                }
                None if fixtures::BUILTIN.contains(&name.as_str()) => self.status = i18n::trf("'{name}' is a pytest built-in fixture", &[("name", &name)]),
                // A plugin's fixture, or a plain parameter after all: ty may know it.
                None => return false,
            }
            return true;
        }
        if let Some(name) = fixtures::fixture_defined_at(&tree, &text, byte) {
            self.show_fixture_usages(&path, &name, window, cx);
            return true;
        }
        false
    }

    /// Alt+F7 on a fixture's name: the tests and fixtures that ask for it.
    pub(super) fn fixture_find_usages(&mut self, ed: &Entity<Editor>, at: Option<Pos>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let at = at.map(|p| ed.read(cx).buffer.line_col_to_pos(p.line, p.col));
        let Some((path, text, tree, byte)) = Self::fixture_spot(ed, at, cx) else { return false };
        let name = fixtures::fixture_defined_at(&tree, &text, byte).or_else(|| fixtures::requested_at(&tree, &text, byte));
        let Some(name) = name else { return false };
        // On a parameter: the usages of the fixture it asks for.
        let def = self.visible_fixtures(&path, cx).into_iter().find(|(_, _, f)| f.name == name).map(|(p, ..)| p);
        let Some(def) = def else { return false };
        self.show_fixture_usages(&def, &name, window, cx);
        true
    }

    /// The usages of fixture `name` defined in `def`: in that file, or under the folder of
    /// the `conftest.py` it is in (files defining their own `name` are left out).
    fn show_fixture_usages(&mut self, def: &Path, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let mut files = vec![def.to_path_buf()];
        if def.file_name().and_then(|n| n.to_str()) == Some("conftest.py") {
            let mut stack: Vec<PathBuf> = def.parent().into_iter().map(Path::to_path_buf).collect();
            while let Some(d) = stack.pop() {
                for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                    let p = e.path();
                    let n = e.file_name().to_string_lossy().to_string();
                    if p.is_dir() {
                        if !n.starts_with('.') && !SKIP.contains(&n.as_str()) && !p.join("pyvenv.cfg").is_file() {
                            stack.push(p);
                        }
                    } else if is_test_or_conftest(&p) && p != def && files.len() < MAX_FILES {
                        files.push(p);
                    }
                }
            }
        }
        let mut usages = Vec::new();
        for f in files {
            let Some(text) = self.file_text(&f, cx) else { continue };
            let Some(tree) = parse(&text) else { continue };
            if f != def && fixtures::fixtures(&tree, &text).iter().any(|x| x.name == name) {
                continue;
            }
            for r in fixtures::requests(&tree, &text, name) {
                let p = pos_of(&text, r.start);
                usages.push((f.clone(), p.line, p.col..p.col + text[r].chars().count()));
            }
        }
        if usages.is_empty() {
            self.status = i18n::trf("No usages of fixture '{name}' found", &[("name", name)]);
            return;
        }
        let n = self.show_usages(i18n::trf("Usages of fixture '{name}'", &[("name", name)]), usages, window, cx);
        self.status = i18n::trf("{n} usage(s) of fixture '{name}'", &[("n", &n.to_string()), ("name", name)]);
    }

    /// Completion in a test's or fixture's parameter list: the fixtures it can ask for, then
    /// pytest's own. `None` elsewhere.
    pub(super) fn fixture_completions(&self, ed: &Entity<Editor>, cx: &gpui::App) -> Option<Vec<lsp::CompletionItem>> {
        let e = ed.read(cx);
        let path = e.path.clone().filter(|_| e.is_python())?;
        let text = e.text_string();
        let rope = e.buffer.rope();
        let byte = rope.char_to_byte(e.buffer.primary().head.min(rope.len_chars()));
        if !fixtures::in_test_params(&text, byte) {
            return None;
        }
        let own_def = text[..byte].rfind("def ").and_then(|i| text[i + 4..byte].split('(').next()).map(str::trim).unwrap_or("").to_string();
        let item = |label: String, detail: String, k: usize| lsp::CompletionItem {
            insert: label.clone(),
            label,
            detail,
            kind: 6,
            sort: format!("{k:04}"),
            range: None,
            extra: Vec::new(),
            doc: String::new(),
            resolve: None,
        };
        let mut items: Vec<lsp::CompletionItem> = Vec::new();
        for (f, _, fx) in self.visible_fixtures(&path, cx) {
            if fx.name != own_def {
                let from = if f == path { i18n::tr("this file").to_string() } else { lsp::module_name(&self.root, &f).unwrap_or_else(|| "conftest".into()) };
                items.push(item(fx.name, from, items.len()));
            }
        }
        for b in fixtures::BUILTIN {
            if !items.iter().any(|i| i.label == *b) {
                items.push(item(b.to_string(), "pytest".into(), items.len()));
            }
        }
        Some(items)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packages() {
        let root = Path::new("/work/my shop");
        assert_eq!((package(root, &root.join("conftest.py")), package(root, &root.join("tests/api/conftest.py"))), (String::new(), "tests.api".into()));
    }
}
