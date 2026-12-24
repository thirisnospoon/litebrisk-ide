//! Navigate → Test (Ctrl+Shift+T): from `shapes.py` to `test_shapes.py` and
//! back, to `test_area` from `area`, and Create Test, which writes one for the function or class
//! at the caret. File names only, from the project's file list: nothing is indexed for it.

use super::problems_ui::Intent;
use super::{PopupItem, PopupKind, Target, Workspace};
use crate::editor::Editor;
use gpui::{Context, Entity, Window};
use i18n::{tr, trf};
use std::ops::Range;
use std::path::{Path, PathBuf};
use syntax::test_case::{self, Style, Subject};
use syntax::OutlineKind;

impl Workspace {
    pub(super) fn goto_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ed) = self.focused_editor(window, cx).or_else(|| self.active_editor().cloned()) else { return };
        let Some(path) = ed.read(cx).path.clone().filter(|p| p.extension().is_some_and(|e| e == "py")) else {
            self.status = tr("Go to Test works in Python files").into();
            return cx.notify();
        };
        // The function or class at the caret (the outermost one: a test class's method maps
        // to the class).
        let sym = {
            let (outline, chain) = ed.update(cx, |e, _| e.caret_scope());
            chain.first().map(|&i| (outline[i].name.clone(), outline[i].kind == OutlineKind::Class))
        };
        let files = self.project_python_files(&self.root.clone());
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        if run::is_test_file(&path) {
            let source = source_stem(&stem);
            let mut found: Vec<PathBuf> = files.into_iter().filter(|f| !run::is_test_file(f) && f.file_stem().is_some_and(|s| s == source.as_str())).collect();
            rank_by_closeness(&mut found, &path);
            let want = sym.and_then(|(n, class)| source_symbol(&n, class));
            match found.len() {
                0 => self.status = trf("No source file found for {file}", &[("file", &format!("{stem}.py"))]),
                1 => self.open_at_symbol(found.remove(0), want.as_deref(), window, cx),
                _ => self.choose_files(tr("Choose Subject for Test"), found, None, cx),
            }
        } else {
            let mut found: Vec<PathBuf> =
                files.into_iter().filter(|f| f.file_stem().is_some_and(|s| *s == *format!("test_{stem}") || *s == *format!("{stem}_test"))).collect();
            rank_by_closeness(&mut found, &path);
            let want = sym.as_ref().map(|(n, class)| test_symbol(n, *class));
            if found.len() == 1 && self.tested_in(&found[0], &ed, cx) {
                return self.open_at_symbol(found.remove(0), want.as_deref(), window, cx);
            }
            let create = subject_at(ed.read(cx)).map(|_| Intent::CreateTest);
            if found.is_empty() && create.is_none() {
                self.status = tr("Put the caret in the function or class to test").into();
                return cx.notify();
            }
            self.choose_files(tr("Choose Test"), found, create, cx);
        }
        cx.notify();
    }

    /// Opens `file`, at `def name` / `class name` when it has one.
    fn open_at_symbol(&mut self, file: PathBuf, name: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let at = name.and_then(|n| self.text_of(&file, cx).and_then(|t| def_line(&t, n)));
        match at {
            Some((line, col)) => self.navigate_to(super::lsp_ui::NavPos { path: file, line, col }, window, cx),
            None => self.open_file(&file, window, cx),
        }
    }

    fn choose_files(&mut self, title: &'static str, files: Vec<PathBuf>, create: Option<Intent>, cx: &mut Context<Self>) {
        let mut items: Vec<PopupItem> = Vec::new();
        if let Some(intent) = create {
            items.push(PopupItem {
                label: tr("Create New Test…").into(),
                detail: String::new(),
                hint: String::new(),
                target: Target::Intention(Box::new(intent)),
            });
        }
        items.extend(files.iter().map(|f| self.file_item(f)));
        self.problems.intents = items;
        self.problems.intents_title = Some(title);
        self.open_popup(PopupKind::Intentions);
        cx.notify();
    }

    /// Whether `file` has a test for the function, method or class at the caret, or there is
    /// none at the caret: then Go to Test has nothing to ask.
    fn tested_in(&self, file: &Path, ed: &Entity<Editor>, cx: &gpui::App) -> bool {
        let Some(subject) = subject_at(ed.read(cx)) else { return true };
        let Some(old) = self.text_of(file, cx) else { return true };
        let style = Style { unittest: uses_unittest(&old).unwrap_or(false), async_mark: None };
        let place = |text: &str, line: &str| index::imports::place(text, line, &|top| self.first_party(top));
        test_case::write(&subject, &stem_of(file), style, &old, &place).is_none_or(|w| w.text == old)
    }

    /// Create Test: a test for the function, method or class at the caret in the module's test
    /// file, which is made where the project keeps its tests when there is none. A test that is
    /// there already is only shown.
    pub(super) fn create_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ed) = self.python_editor(window, cx) else {
            self.status = tr("Create New Test works in Python files").into();
            return cx.notify();
        };
        let Some(src) = ed.read(cx).path.clone().filter(|p| p.extension().is_some_and(|e| e == "py")) else {
            self.status = tr("Save the file first: its test imports it").into();
            return cx.notify();
        };
        if run::is_test_file(&src) {
            self.status = tr("This file is a test already").into();
            return cx.notify();
        }
        let Some(subject) = subject_at(ed.read(cx)) else {
            self.status = tr("Put the caret in the function or class to test").into();
            return cx.notify();
        };
        let files = self.project_python_files(&self.root.clone());
        let (root, runner) = (self.root.clone(), self.runs.file.test_runner);
        let python = self.interpreter(cx).map(|i| i.path);
        let task = cx.background_executor().spawn(async move { test_place(&root, &src, &files, runner, python) });
        cx.spawn_in(window, async move |this, cx| {
            let (file, module, style) = task.await;
            let write = |old: &str, place: Place| test_case::write(&subject, &module, style, old, place);
            let _ = this.update_in(cx, |this, window, cx| this.write_test(&file, &write, window, cx));
        })
        .detach();
    }

    /// Puts what `write` makes of the text of the test module `file` into it, and shows it.
    pub(super) fn write_test(&mut self, file: &Path, write: &dyn Fn(&str, Place) -> Option<test_case::Written>, window: &mut Window, cx: &mut Context<Self>) {
        let failed = |e: String| trf("Cannot create {file}: {e}", &[("file", &file.display().to_string()), ("e", &e)]);
        let place = |text: &str, line: &str| index::imports::place(text, line, &|top| self.first_party(top));
        if !file.exists() {
            let Some(new) = write("", &place) else { return };
            // `create_new`: a file that came to be meanwhile is not overwritten.
            let made = std::fs::OpenOptions::new().write(true).create_new(true).open(file).and_then(|mut f| std::io::Write::write_all(&mut f, new.text.as_bytes()));
            if let Err(e) = made {
                return self.show_toast(failed(e.to_string()), true, cx);
            }
            self.ty_files_rescanned(&[file.to_path_buf()], &[]);
            self.show_test(file, new.select, window, cx);
            self.status = trf("Created {file}", &[("file", &file.strip_prefix(&self.root).unwrap_or(file).display().to_string())]);
            return;
        }
        // Into the editor, with its unsaved text, as one undo step.
        self.navigate_to(super::lsp_ui::NavPos { path: file.to_path_buf(), line: 0, col: 0 }, window, cx);
        let Some(ed) = self.active_editor().filter(|e| e.read(cx).path.as_deref() == Some(file)).cloned() else { return };
        let old = ed.read(cx).text_string();
        let place = |text: &str, line: &str| index::imports::place(text, line, &|top| self.first_party(top));
        let Some(new) = write(&old, &place) else {
            return self.show_toast(tr("The test file could not be read").into(), true, cx);
        };
        let there = new.text == old;
        if !there && ed.read(cx).buffer.read_only {
            return self.show_toast(tr("The file is read-only").into(), true, cx);
        }
        if let Some(edit) = super::refactor_ui::diff_edit(&old, &new.text) {
            let range = |p| super::refactor_ui::byte_of(&old, p);
            if let (Some(a), Some(b)) = (range(edit.start), range(edit.end)) {
                ed.update(cx, |e, cx| e.apply_byte_edits(vec![(a..b, edit.content)], cx));
            }
        }
        self.show_test(file, new.select, window, cx);
        self.status = if there { tr("This test is there already").into() } else { trf("Added a test to {file}", &[("file", &self.rel(file))]) };
    }

    fn show_test(&mut self, file: &Path, select: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_editor().is_none_or(|e| e.read(cx).path.as_deref() != Some(file)) {
            self.navigate_to(super::lsp_ui::NavPos { path: file.to_path_buf(), line: 0, col: 0 }, window, cx);
        }
        if let Some(ed) = self.active_editor().filter(|e| e.read(cx).path.as_deref() == Some(file)).cloned() {
            ed.update(cx, |e, cx| e.select_bytes(select, cx));
        }
        cx.notify();
    }
}

/// Says where an import goes in a text.
pub(super) type Place<'a> = &'a dyn Fn(&str, &str) -> (Range<usize>, String);

/// Where the tests of the module `src` are, what they import it as and how they are written.
pub(super) fn test_place(root: &Path, src: &Path, files: &[PathBuf], runner: Option<run::TestRunner>, python: Option<PathBuf>) -> (PathBuf, String, Style) {
    let file = test_file_for(root, src, files);
    let module = lsp::module_name(root, src).unwrap_or_else(|| stem_of(src));
    let old = search::read_text(&file).map(|t| t.replace("\r\n", "\n"));
    let installed = python.and_then(|p| run::env::installed::installed(&p)).unwrap_or_default();
    let style = Style {
        unittest: match (&old, runner) {
            (Some(t), _) if !t.trim().is_empty() => uses_unittest(t).unwrap_or(runner == Some(run::TestRunner::Unittest)),
            (_, Some(r)) => r == run::TestRunner::Unittest,
            _ => !installed.contains("pytest") && style_of_project(files) == Some(true),
        },
        async_mark: [("pytest-asyncio", "asyncio"), ("anyio", "anyio")].into_iter().find(|(p, _)| installed.contains(*p)).map(|(_, m)| m),
    };
    (file, module, style)
}

/// The function, method or class at the caret.
fn subject_at(e: &Editor) -> Option<Subject> {
    let text = e.text_string();
    let caret = e.buffer.rope().char_to_byte(e.buffer.primary().head);
    let tree = e.tree_copy().or_else(|| super::refactor_ui::parse(&text))?;
    Subject::at(&tree, &text, caret)
}

fn stem_of(p: &Path) -> String {
    let stem = |p: &Path| p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    match stem(p) {
        // A package is called by its folder.
        s if s == "__init__" => p.parent().map(stem).unwrap_or(s),
        s => s,
    }
}

/// Whether a test module is written for unittest; `None`: it does not say.
fn uses_unittest(text: &str) -> Option<bool> {
    if text.contains("TestCase)") {
        return Some(true);
    }
    (text.contains("import pytest") || text.contains("pytest.") || text.lines().any(|l| l.starts_with("def test_") || l.starts_with("async def test_"))).then_some(false)
}

/// How the first tests of the project are written.
fn style_of_project(files: &[PathBuf]) -> Option<bool> {
    files.iter().filter(|f| run::is_test_file(f)).take(8).find_map(|f| uses_unittest(&search::read_text(f)?))
}

/// The test file of the module `src`: the one it has, or the place of a new one. That is the
/// nearest `tests` (`test`) folder on the way up to the project, in the subfolder that mirrors
/// the module's when there is one; without such a folder, next to the module. The name is
/// `test_x.py`, or `x_test.py` where the project's tests are called so.
fn test_file_for(root: &Path, src: &Path, files: &[PathBuf]) -> PathBuf {
    let stem = stem_of(src);
    let (first, last) = (format!("test_{stem}.py"), format!("{stem}_test.py"));
    let mut found: Vec<PathBuf> = files.iter().filter(|f| f.file_name().is_some_and(|n| *n == *first || *n == *last)).cloned().collect();
    rank_by_closeness(&mut found, src);
    if let Some(f) = found.into_iter().next() {
        return f;
    }
    let beside = src.parent().unwrap_or(root);
    let tests = beside.ancestors().take_while(|d| d.starts_with(root)).find_map(|d| ["tests", "test"].iter().map(|t| d.join(t)).find(|t| t.is_dir()));
    let dir = match &tests {
        Some(t) => {
            let from = t.parent().unwrap_or(root);
            let inner = beside.strip_prefix(from).unwrap_or(Path::new(""));
            // `src/pkg/sub` → `tests/src/pkg/sub`, `tests/pkg/sub`, `tests/sub`.
            let parts: Vec<_> = inner.components().collect();
            (0..parts.len()).map(|i| t.join(parts[i..].iter().collect::<PathBuf>())).find(|d| d.is_dir()).unwrap_or_else(|| t.clone())
        }
        None => beside.to_path_buf(),
    };
    let named = |suffix: bool| {
        files.iter().filter_map(|f| f.file_stem()?.to_str()).filter(|s| if suffix { s.ends_with("_test") } else { s.starts_with("test_") }).count()
    };
    dir.join(if named(true) > named(false) { last } else { first })
}

/// `test_shapes` / `shapes_test` → `shapes`.
fn source_stem(test: &str) -> String {
    test.strip_prefix("test_").or_else(|| test.strip_suffix("_test")).unwrap_or(test).to_string()
}

/// The name a test of `name` has: `test_area`, `TestShape`.
fn test_symbol(name: &str, class: bool) -> String {
    if class {
        format!("Test{name}")
    } else {
        format!("test_{}", name.trim_start_matches('_'))
    }
}

/// What a test is about: `test_area` → `area`, `TestShape` → `Shape`.
fn source_symbol(name: &str, class: bool) -> Option<String> {
    let s = if class { name.strip_prefix("Test") } else { name.strip_prefix("test_") }?;
    (!s.is_empty()).then(|| s.to_string())
}

/// Closest first: the most leading path components shared with `to`.
fn rank_by_closeness(files: &mut [PathBuf], to: &Path) {
    let shared = |f: &Path| f.components().zip(to.components()).take_while(|(a, b)| a == b).count();
    files.sort_by(|a, b| shared(b).cmp(&shared(a)).then_with(|| a.cmp(b)));
}

/// The line and column of `def name` or `class name` at any depth.
fn def_line(text: &str, name: &str) -> Option<(usize, usize)> {
    text.lines().enumerate().find_map(|(i, l)| {
        let t = l.trim_start();
        let t = t.strip_prefix("async ").unwrap_or(t);
        let rest = t.strip_prefix("def ").or_else(|| t.strip_prefix("class "))?;
        let after = rest.strip_prefix(name)?;
        after.starts_with(['(', ':', ' ']).then(|| (i, l.len() - rest.len()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_map_both_ways() {
        assert_eq!(source_stem("test_shapes"), "shapes");
        assert_eq!(source_stem("shapes_test"), "shapes");
        assert_eq!(test_symbol("area", false), "test_area");
        assert_eq!(test_symbol("_private", false), "test_private");
        assert_eq!(test_symbol("Shape", true), "TestShape");
        assert_eq!(source_symbol("test_area", false).as_deref(), Some("area"));
        assert_eq!(source_symbol("TestShape", true).as_deref(), Some("Shape"));
        assert_eq!(source_symbol("helper", false), None);
    }

    #[test]
    fn finds_definitions_and_ranks_closest() {
        let t = "import x\n\nclass TestShape:\n    async def test_area(self):\n        pass\n";
        assert_eq!(def_line(t, "TestShape"), Some((2, 6)));
        assert_eq!(def_line(t, "test_area"), Some((3, 14)));
        assert_eq!(def_line(t, "test_are"), None);
        let mut f = vec![PathBuf::from("/p/other/tests/test_a.py"), PathBuf::from("/p/pkg/tests/test_a.py")];
        rank_by_closeness(&mut f, Path::new("/p/pkg/a.py"));
        assert_eq!(f[0], PathBuf::from("/p/pkg/tests/test_a.py"));
    }

    #[test]
    fn where_a_test_goes() {
        let root = std::env::temp_dir().join(format!("litebrisk-create-test-{}", std::process::id()));
        for d in ["pkg/sub", "src/app/core", "lone"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let file = |src: &str, files: &[&str]| {
            let files: Vec<PathBuf> = files.iter().map(|f| root.join(f)).collect();
            let f = test_file_for(&root, &root.join(src), &files);
            f.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/")
        };
        // No folder for tests: next to the module.
        assert_eq!(file("pkg/a.py", &[]), "pkg/test_a.py");
        assert_eq!(file("pkg/a.py", &["pkg/b_test.py", "c_test.py", "test_d.py"]), "pkg/a_test.py");
        std::fs::create_dir_all(root.join("tests/core")).unwrap();
        std::fs::create_dir_all(root.join("tests/pkg/sub")).unwrap();
        assert_eq!(file("lone/a.py", &[]), "tests/test_a.py");
        assert_eq!(file("pkg/sub/a.py", &[]), "tests/pkg/sub/test_a.py");
        assert_eq!(file("src/app/core/a.py", &[]), "tests/core/test_a.py");
        assert_eq!(file("pkg/sub/__init__.py", &[]), "tests/pkg/sub/test_sub.py");
        std::fs::create_dir_all(root.join("lone/tests")).unwrap();
        assert_eq!(file("lone/a.py", &[]), "lone/tests/test_a.py");
        // The one it has.
        assert_eq!(file("lone/a.py", &["tests/other/test_a.py"]), "tests/other/test_a.py");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn which_framework() {
        assert_eq!(uses_unittest("from unittest import TestCase\n\nclass TestA(TestCase):\n    pass\n"), Some(true));
        assert_eq!(uses_unittest("def test_a():\n    pass\n"), Some(false));
        assert_eq!(uses_unittest("\"\"\"Helpers.\"\"\"\n"), None);
    }
}
