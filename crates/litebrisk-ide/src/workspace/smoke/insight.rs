//! `LITEBRISK_IDE_SMOKE_INSIGHT=1` on an empty folder: what the IDE understands while Python is
//! typed. Names where ty has none, functions without annotations, comments of other type
//! checkers, pytest fixtures, methods after `def `, and the fields of Django's models in queries
//! and templates. Without ty only what does not need it is checked. Exits with code 1 on a
//! failed check. `=hold` stops with a list of fields open. `=<file>` instead measures completion
//! on the cases of a file: `=== id title`, `--- name` before each file of a case with several,
//! `¦` at the caret, `@complete name…` for what the list has to have.

use crate::workspace::lsp_ui::TyState;
use crate::workspace::Workspace;
use gpui::{AsyncWindowContext, Context, WeakEntity, Window};
use keymap::Action;
use std::path::Path;
use std::time::Duration;

const FILES: &[(&str, &str)] = &[
    ("guess.py", "def load(raw):\n    raw.first_name = 1\n    raw.last_total = 2\n    wanted = 3\n"),
    ("empty.py", ""),
    ("open.py", "items = [1, 2\nname = 'a'\n"),
    ("infer.py", "from base import Base\n\n\ndef make(n):\n    return Base(n)\n\n\nbox = make(1)\n"),
    ("quiet.py", "a: int = 'x'  # type: ignore[assignment]\nb: int = 'x'  # pyright: ignore[reportAssignmentType]\nc: int = 'x'\nd = {'a': 1}\nbest = max(d, key=d.get)\n"),
    ("base.py", "class Base:\n    def __init__(self, name: str):\n        self.name = name\n\n    def total(self, rate: float, *, tax: int = 0) -> float:\n        return rate\n"),
    ("child.py", "from base import Base\n\n\nclass Child(Base):\n    x = 1\n"),
    ("tests/conftest.py", "import pytest\n\n\nclass Client:\n    def fetch_all(self):\n        return []\n\n\n@pytest.fixture\ndef client():\n    yield Client()\n"),
    ("tests/test_a.py", "def test_a(client):\n    \n    pass\n"),
    ("manage.py", "import django\n"),
    ("shop/__init__.py", ""),
    (
        "shop/models.py",
        "from django.db import models\n\n\nclass Author(models.Model):\n    name = models.CharField(max_length=9)\n\n\nclass Book(models.Model):\n    title = models.CharField(max_length=9)\n    author = models.ForeignKey(Author, on_delete=models.CASCADE, related_name=\"books\")\n    released = models.DateField()\n",
    ),
    ("shop/views.py", "from django.shortcuts import render\n\nfrom .models import Author, Book\n\n\ndef books(request):\n    return render(request, \"shop/books.html\", {\"books\": Book.objects.filter(titel=\"x\", author__name=\"y\")})\n\n\n"),
    ("shop/templates/shop/books.html", "{% for book in books %}\n{% endfor %}\n"),
];

type This = WeakEntity<Workspace>;

async fn wait(this: &This, cx: &mut AsyncWindowContext, f: impl Fn(&Workspace, &gpui::App) -> bool) -> bool {
    for _ in 0..200 {
        if this.update(cx, |t, cx| f(t, cx)).unwrap_or(false) {
            return true;
        }
        cx.background_executor().timer(Duration::from_millis(50)).await;
    }
    false
}

async fn open(this: &This, cx: &mut AsyncWindowContext, path: &Path) {
    let _ = this.update_in(cx, |t, w, cx| t.open_file(path, w, cx));
    wait(this, cx, |t, cx| t.active_editor().is_some_and(|e| e.read(cx).path.as_deref() == Some(path))).await;
}

fn labels(t: &Workspace, cx: &gpui::App) -> Vec<String> {
    t.active_editor().map(|e| e.read(cx).completion_labels_for_smoke()).unwrap_or_default()
}

/// The problems of the open file: line, rule.
fn problems(t: &Workspace, cx: &gpui::App) -> Vec<(usize, String)> {
    t.active_editor().map(|e| e.read(cx).diagnostics.iter().map(|d| (d.start.line + 1, d.code.clone())).collect()).unwrap_or_default()
}

/// Puts the caret behind the last `after`, types `text` and gives the list once it has `want`;
/// without `want`, the list a second later.
async fn typed(this: &This, cx: &mut AsyncWindowContext, after: &str, text: &str, want: &str) -> Vec<String> {
    let _ = this.update(cx, |t, cx| {
        let Some(ed) = t.active_editor().cloned() else { return };
        ed.update(cx, |e, _| {
            while e.close_insight() {}
            let all = e.text_string();
            if let Some(i) = all.rfind(after) {
                e.buffer.set_caret(all[..i + after.len()].chars().count(), false);
            }
        });
    });
    for c in text.chars() {
        let _ = this.update(cx, |t, cx| {
            if let Some(ed) = t.active_editor().cloned() {
                ed.update(cx, |e, cx| e.type_for_smoke(c.encode_utf8(&mut [0; 4]), cx));
            }
        });
        cx.background_executor().timer(Duration::from_millis(30)).await;
    }
    if want.is_empty() {
        cx.background_executor().timer(Duration::from_secs(1)).await;
    } else {
        wait(this, cx, |t, cx| labels(t, cx).iter().any(|l| l == want)).await;
    }
    this.update(cx, |t, cx| labels(t, cx)).unwrap_or_default()
}

/// Accepts the item `label` and gives the text of the file.
fn accept(this: &This, cx: &mut AsyncWindowContext, label: &str) -> String {
    this.update(cx, |t, cx| {
        let Some(ed) = t.active_editor().cloned() else { return String::new() };
        ed.update(cx, |e, cx| {
            if e.select_completion_for_smoke(label) {
                e.accept_completion(false, cx);
            }
            e.text_string()
        })
    })
    .unwrap_or_default()
}

fn codes(t: &Workspace, cx: &gpui::App) -> Vec<(usize, String)> {
    t.active_editor().map(|e| e.read(cx).diagnostics.iter().map(|d| (d.start.line + 1, d.code.clone())).collect()).unwrap_or_default()
}

/// A case of a file: its name, its files, the names wanted.
type Case = (String, Vec<(String, String)>, Vec<String>);

fn cases(text: &str) -> Vec<Case> {
    let mut out: Vec<Case> = Vec::new();
    for line in text.lines() {
        if let Some(id) = line.strip_prefix("=== ") {
            let name = id.split(' ').next().unwrap_or_default().replace('-', "_");
            out.push((id.to_string(), vec![(format!("{name}.py"), String::new())], Vec::new()));
            continue;
        }
        let Some((_, files, want)) = out.last_mut() else { continue };
        if let Some(name) = line.strip_prefix("--- ") {
            files.push((name.trim().to_string(), String::new()));
        } else if let Some(names) = line.strip_prefix("@complete ") {
            want.extend(names.split_whitespace().map(|n| n.trim_end_matches('=').to_string()));
        } else if let Some((_, text)) = files.last_mut().filter(|_| !line.starts_with("@own ")) {
            text.push_str(line);
            text.push('\n');
        }
    }
    out.retain(|c| !c.2.is_empty());
    out
}

impl Workspace {
    fn insight_cases(&mut self, file: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let all = cases(&std::fs::read_to_string(file).unwrap_or_default());
        let root = self.root.clone();
        let folder = move |id: &str| root.join(id.split(' ').next().unwrap_or("case").replace('-', "_"));
        // All of them before ty starts and lists the project.
        for (id, files, _) in &all {
            for (name, text) in files.iter().filter(|f| !f.1.is_empty()) {
                let p = folder(id).join(name);
                let _ = p.parent().map(std::fs::create_dir_all);
                let _ = std::fs::write(&p, text.replace('¦', ""));
            }
        }
        cx.spawn_in(window, async move |this, cx| {
            let mut passed = 0;
            for (id, files, want) in &all {
                let dir = folder(id);
                let Some((name, text)) = files.iter().find(|f| f.1.contains('¦')) else { continue };
                open(&this, cx, &dir.join(name)).await;
                wait(&this, cx, |t, _| !matches!(t.lsp.state, TyState::Unknown | TyState::Starting)).await;
                // Time to read the file's fixtures and check it once.
                cx.background_executor().timer(Duration::from_millis(1500)).await;
                let at = text.chars().position(|c| c == '¦').unwrap_or(0);
                let _ = this.update_in(cx, |t, w, cx| {
                    let Some(ed) = t.active_editor().cloned() else { return };
                    ed.update(cx, |e, _| e.buffer.set_caret(at, false));
                    w.focus(&gpui::Focusable::focus_handle(ed.read(cx), cx));
                    t.dispatch(Action::CodeCompletion, w, cx);
                });
                // As the user sees a name: `width=` and `"width"` are `width`.
                let plain = |l: &String| l.split('(').next().unwrap_or("").trim_matches([' ', '"', '\'', '=']).to_string();
                // ty's first list of what can be imported takes seconds.
                let limit = cx.background_executor().timer(Duration::from_secs(8));
                let asked = std::time::Instant::now();
                let ok = wait(&this, cx, |t, cx| {
                    let l: Vec<String> = labels(t, cx).iter().map(plain).collect();
                    want.iter().all(|w| l.contains(w))
                });
                let ok = matches!(futures::future::select(std::pin::pin!(ok), limit).await, futures::future::Either::Left((true, _)));
                passed += usize::from(ok);
                let took = asked.elapsed().as_millis();
                let shown = this.update(cx, |t, cx| labels(t, cx)).unwrap_or_default();
                let found = this.update(cx, |t, cx| problems(t, cx)).unwrap_or_default();
                eprintln!("smoke-insight: {id}: {} in {took} ms {:?}, problems {found:?}", if ok { "ok" } else { "MISSED" }, shown.iter().take(4).collect::<Vec<_>>());
            }
            eprintln!("smoke-insight: {passed} of {}", all.len());
            std::process::exit(0);
        })
        .detach();
    }

    pub(in crate::workspace) fn insight_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(file) = std::env::var_os("LITEBRISK_IDE_SMOKE_INSIGHT").map(std::path::PathBuf::from).filter(|f| f.is_file()) {
            return self.insight_cases(&file, window, cx);
        }
        let root = self.root.clone();
        for (rel, text) in FILES {
            let p = root.join(rel);
            let _ = p.parent().map(std::fs::create_dir_all);
            if let Err(e) = std::fs::write(&p, text) {
                eprintln!("smoke-insight: cannot write {}: {e}", p.display());
                std::process::exit(1);
            }
        }
        self.web.index = None;
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_INSIGHT").as_deref() == Ok("hold");
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: String| {
                eprintln!("smoke-insight: {what}: {}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            let has = |l: &[String], names: &[&str]| names.iter().all(|n| l.iter().any(|i| i == n));
            let brief = |l: &[String]| format!("{:?}", l.iter().take(6).collect::<Vec<_>>());
            // A scan that began before the files were written does not count.
            wait(&this, cx, |t, _| !t.web.scanning).await;
            let _ = this.update(cx, |t, cx| t.scan_web(None, cx));
            check(wait(&this, cx, |t, _| t.web.index.as_ref().is_some_and(|i| !i.django.is_empty())).await, "the models are read".into());
            open(&this, cx, &root.join("guess.py")).await;
            wait(&this, cx, |t, _| !matches!(t.lsp.state, TyState::Unknown | TyState::Starting)).await;
            let ty = this.update(cx, |t, _| t.lsp.ty().is_some()).unwrap_or(false);
            eprintln!("smoke-insight: ty {}", if ty { "is there" } else { "is missing: only what does not need it" });

            let l = typed(&this, cx, "wanted = 3\n", "    raw.", "first_name").await;
            check(has(&l, &["first_name", "last_total"]) && !has(&l, &["wanted"]) , format!("names used on the same object: {}", brief(&l)));
            let l = typed(&this, cx, "raw.", "la", "last_total").await;
            check(l.first().is_some_and(|f| f == "last_total"), format!("narrowed: {}", brief(&l)));
            let l = typed(&this, cx, "raw.la", "\n    print((raw.fi", "first_name").await;
            check(has(&l, &["first_name"]), format!("in a bracket that is still open: {}", brief(&l)));
            let l = typed(&this, cx, "wanted = 3\n", "    # raw.", "").await;
            check(l.is_empty(), format!("nothing in a comment: {}", brief(&l)));
            let l = typed(&this, cx, "wanted = 3\n", "    wanted = 0x1f", "").await;
            check(l.is_empty(), format!("nothing in a number: {}", brief(&l)));
            let l = typed(&this, cx, "wanted = 3\n", "    wanted > 1.if", "if").await;
            check(l == ["if"], format!("only the postfix template after a number: {}", brief(&l)));
            open(&this, cx, &root.join("empty.py")).await;
            let l = typed(&this, cx, "", "pri", "print").await;
            check(has(&l, &["print"]), format!("in an empty file: {}", brief(&l)));

            open(&this, cx, &root.join("child.py")).await;
            let l = typed(&this, cx, "x = 1\n", "\n    def ", "total").await;
            check(has(&l, &["total", "__init__", "__str__"]), format!("methods after 'def ': {}", brief(&l)));
            let text = accept(&this, cx, "total");
            check(text.contains("def total(self, rate: float, *, tax: int = 0) -> float:\n        return super().total(rate, tax=tax)"), format!("an override with its call: {:?}", text.lines().skip(5).collect::<Vec<_>>()));

            open(&this, cx, &root.join("shop/views.py")).await;
            let found = wait(&this, cx, |t, cx| codes(t, cx).iter().any(|c| c.1 == "django-unknown-field")).await;
            let all = this.update(cx, |t, cx| codes(t, cx)).unwrap_or_default();
            check(found && all.iter().filter(|c| c.1 == "django-unknown-field").count() == 1, format!("one field that does not exist: {all:?}"));
            let _ = this.update_in(cx, |t, w, cx| {
                let Some(ed) = t.active_editor().cloned() else { return };
                ed.update(cx, |e, cx| {
                    let line = e.text_string().lines().position(|l| l.contains("author__name")).unwrap_or(0);
                    let col = e.buffer.line(line).to_string().find("author__name").unwrap_or(0) + 9;
                    e.select_on_line(line, col..col, cx);
                });
                t.dispatch(Action::GotoDeclaration, w, cx);
            });
            let there = |t: &Workspace, cx: &gpui::App| t.active_editor().is_some_and(|e| e.read(cx).path.as_ref().is_some_and(|p| p.ends_with("models.py")) && e.read(cx).caret_line_col() == (4, 4));
            check(wait(&this, cx, there).await, "Ctrl+B on a field in a query".into());
            open(&this, cx, &root.join("shop/views.py")).await;
            let l = typed(&this, cx, "\n\n\n", "Book.objects.filter(", "").await;
            check(l.is_empty(), format!("no list before a letter: {}", brief(&l)));
            let l = typed(&this, cx, "Book.objects.filter(", "a", "author").await;
            check(l.first().is_some_and(|f| f == "author") && has(&l, &["author_id"]), format!("fields: {}", brief(&l)));
            let _ = accept(&this, cx, "author");
            let l = typed(&this, cx, "Book.objects.filter(author", "__", "name").await;
            check(has(&l, &["name", "books"]), format!("through a relation: {}", brief(&l)));
            if hold {
                return;
            }
            let l = typed(&this, cx, "Book.objects.filter(author__", "name__ic", "icontains").await;
            check(has(&l, &["icontains"]), format!("lookups: {}", brief(&l)));
            let l = typed(&this, cx, "Book.objects.filter(author__name__ic", ")\nAuthor.objects.order_by(\"", "name").await;
            check(has(&l, &["name", "books"]), format!("in a string: {}", brief(&l)));
            open(&this, cx, &root.join("shop/templates/shop/books.html")).await;
            let l = typed(&this, cx, "{% for book in books %}", "{{ book.", "title").await;
            check(has(&l, &["title", "author", "released"]), format!("in a template: {}", brief(&l)));

            if ty {
                open(&this, cx, &root.join("open.py")).await;
                let l = typed(&this, cx, "'a'\n", "name.up", "upper").await;
                check(has(&l, &["upper"]), format!("ty's names below an open bracket: {}", brief(&l)));
                open(&this, cx, &root.join("infer.py")).await;
                let l = typed(&this, cx, "make(1)\n", "box.", "total").await;
                check(has(&l, &["total"]), format!("a result without an annotation: {}", brief(&l)));
                open(&this, cx, &root.join("tests/test_a.py")).await;
                let l = typed(&this, cx, "(client):\n    ", "client.", "fetch_all").await;
                check(has(&l, &["fetch_all"]), format!("a fixture's attributes: {}", brief(&l)));
                open(&this, cx, &root.join("quiet.py")).await;
                let of_ty = |t: &Workspace, cx: &gpui::App| t.active_editor().map(|e| e.read(cx).diagnostics.iter().filter(|d| lint::is_ty_code(&d.code)).cloned().collect::<Vec<_>>()).unwrap_or_default();
                wait(&this, cx, |t, cx| of_ty(t, cx).iter().any(|d| d.start.line == 2)).await;
                let lines: Vec<usize> = this.update(cx, |t, cx| of_ty(t, cx).iter().map(|d| d.start.line + 1).collect()).unwrap_or_default();
                check(lines == [3], format!("findings answered by a comment are not shown: lines {lines:?}"));
            }
            eprintln!("smoke-insight: done");
            std::process::exit(i32::from(failed));
        })
        .detach();
    }
}
