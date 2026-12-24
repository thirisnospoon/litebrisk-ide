//! Django's models in the editor: the names of fields in queries (completion, Go to
//! Declaration) and their warnings, and django-stubs offered where its absence shows. What the
//! names are is `web`'s work, done in the background: here is when to ask.

use super::lsp_ui::NavPos;
use super::problems_ui::Intent;
use super::{PopupItem, Target, Workspace};
use crate::editor::Editor;
use gpui::{Context, Entity, Window};
use i18n::{tr, trf};
use lint::{Diagnostic, Severity};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The own inspection of names that no model has.
pub(super) const UNKNOWN_FIELD: &str = "django-unknown-field";
/// How much text before the caret is looked at before anything is parsed, in characters.
const NEAR: usize = 4000;

/// Where a query's name may be: the project's index, the file, its text, the byte asked about.
type Place = (Arc<web::Index>, PathBuf, String, usize);

/// The findings about the use of a value; those about a field's own declaration are others.
const OF_VALUES: &[&str] = &[
    "invalid-argument-type",
    "invalid-assignment",
    "invalid-return-type",
    "missing-attribute",
    "missing-union-attribute",
    "no-matching-overload",
    "not-callable",
    "not-iterable",
    "not-subscriptable",
    "possibly-missing-attribute",
    "unresolved-attribute",
    "unsupported-operator",
];

/// `found` by ty without what is no mistake where Django's stubs are missing: it takes
/// `book.title` for the `CharField` of the class, not for its text, and does not know the names
/// Django gives a model (`objects`, `author_id`, the other sides of relations).
pub(super) fn without_stubs(mut found: Vec<Diagnostic>, idx: &web::Index) -> Vec<Diagnostic> {
    found.retain(|d| !comes_of_missing_stubs(&d.code, &d.message, &idx.django));
    found
}

fn comes_of_missing_stubs(code: &str, message: &str, models: &web::Models) -> bool {
    let quoted: Vec<&str> = message.split('`').skip(1).step_by(2).collect();
    if code == "missing-argument" {
        return quoted.last().is_some_and(|f| f.ends_with("QuerySet.as_manager") || f.ends_with(".as_manager"));
    }
    if !OF_VALUES.contains(&code) {
        return false;
    }
    let words = |t: &&str| t.split(|c: char| !c.is_alphanumeric() && c != '_').map(str::to_string).collect::<Vec<_>>();
    if quoted.iter().flat_map(words).any(|w| models.is_field_class(&w)) {
        return true;
    }
    // "Object of type `Book` has no attribute `x`", "Attribute `x` is not defined on `Book` in…".
    let (name, on) = match quoted.as_slice() {
        [name, on @ ..] if message.starts_with("Attribute ") => (name, on),
        [on @ .., name] => (name, on),
        [] => return false,
    };
    code.ends_with("attribute") && on.iter().flat_map(words).any(|class| models.made_by_django(&class, name))
}

/// What Django gives every model and only its stubs tell a type checker.
fn is_django_made(name: &str) -> bool {
    matches!(name, "objects" | "DoesNotExist" | "MultipleObjectsReturned" | "pk" | "id" | "_meta" | "_default_manager") || name.ends_with("_set") || name.ends_with("_id") || name.starts_with("get_") && name.ends_with("_display")
}

/// Whether Django is installed in these folders and its stubs are not.
pub(super) fn lacks_stubs(site_packages: &[PathBuf]) -> bool {
    let has = |name: &str| site_packages.iter().any(|d| d.join(name).is_dir());
    has("django") && !has("django-stubs")
}

/// The names in a file's queries that its models do not have.
pub(super) fn unknown_fields(idx: &web::Index, file: &Path, tree: &syntax::Tree, text: &str, pos: impl Fn(usize) -> lint::Pos) -> Vec<Diagnostic> {
    let of = |u: web::Unknown| {
        let (start, end) = (pos(u.range.start), pos(u.range.end));
        let message = match &u.model {
            Some(model) => trf("'{model}' has no field '{name}'", &[("model", model), ("name", &u.name)]),
            None => trf("The field has no lookup '{name}'", &[("name", &u.name)]),
        };
        Diagnostic { file: file.to_path_buf(), code: UNKNOWN_FIELD.into(), message, severity: Severity::Weak, start, end, fix: None, noqa_line: Some(start.line) }
    };
    idx.unknown_names(file, text, tree).into_iter().filter(|u| !syntax::inspections::silenced(text, UNKNOWN_FIELD, u.range.clone())).map(of).collect()
}

/// Kinds of completion items in the protocol.
const FIELD: u32 = 5;
const METHOD: u32 = 2;

fn completion(i: web::Item, kind: u32) -> lsp::CompletionItem {
    lsp::CompletionItem { insert: i.label.clone(), label: i.label, detail: i.detail, kind, sort: String::new(), range: None, resolve: None, extra: Vec::new(), doc: String::new() }
}

impl Workspace {
    /// What the model, object or query set before the caret's word has, for a project without
    /// Django's stubs, where ty does not know it. None when there is nothing to look for.
    pub(super) fn names_of_models(&self, ed: &Entity<Editor>, cx: &gpui::App) -> Option<gpui::Task<Vec<lsp::CompletionItem>>> {
        let idx = self.django_without_stubs()?;
        let e = ed.read(cx);
        let path = e.path.clone().filter(|_| e.is_python() && !e.is_big())?;
        let (rope, start) = (e.buffer.rope(), e.word_start_before_caret());
        if start == 0 || rope.char(start - 1) != '.' || e.in_text() {
            return None;
        }
        let (text, dot) = (e.text_string(), rope.char_to_byte(start));
        Some(cx.background_executor().spawn(async move { idx.names_after(&path, &text, dot).into_iter().map(|a| completion(a.item, if a.call { METHOD } else { FIELD })).collect() }))
    }

    /// The place `at` (or the caret) when a field may be named there; None at once in a
    /// project without Django's models.
    fn query_place(&self, ed: &Entity<Editor>, at: Option<usize>, cx: &gpui::App) -> Option<Place> {
        let idx = self.web.index.as_ref().filter(|i| !i.django.is_empty())?;
        let e = ed.read(cx);
        let path = e.path.clone().filter(|_| e.is_python() && !e.is_big())?;
        let rope = e.buffer.rope();
        let at = at.unwrap_or_else(|| e.buffer.primary().head).min(rope.len_chars());
        let near: String = rope.slice(at.saturating_sub(NEAR)..at).to_string();
        web::may_name_field(&near).then(|| (idx.clone(), path, e.text_string(), rope.char_to_byte(at)))
    }

    /// Whether what was just typed begins a name of a field in a string, or the next part of
    /// one: `order_by("`, `author__`.
    pub(super) fn starts_field(&self, ed: &Entity<Editor>, c: char, cx: &gpui::App) -> bool {
        if !self.web.index.as_ref().is_some_and(|i| !i.django.is_empty()) {
            return false;
        }
        let begins = match c {
            '"' | '\'' | '-' => true,
            '_' => {
                let e = ed.read(cx);
                let head = e.buffer.primary().head;
                head > 1 && e.buffer.rope().char(head - 2) == '_'
            }
            _ => false,
        };
        begins && self.query_place(ed, None, cx).is_some()
    }

    /// The fields that fit at the caret; false when it is in no query. When the model of the
    /// query is not known, the usual completion goes on.
    pub(super) fn query_completion(&mut self, ed: &Entity<Editor>, explicit: bool, cx: &mut Context<Self>) -> bool {
        let Some((idx, path, text, at)) = self.query_place(ed, None, cx) else { return false };
        self.nav.completion_gen += 1;
        let my = self.nav.completion_gen;
        let caret = ed.read(cx).buffer.primary().head;
        let ed = ed.clone();
        let task = cx.background_executor().spawn(async move {
            let (start, items) = idx.query_names(&path, &text, at)?;
            Some((text[start..at].chars().count(), items))
        });
        cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.nav.completion_gen != my {
                    return;
                }
                let Some((typed, items)) = found.filter(|(_, items)| !items.is_empty()) else {
                    return this.complete_code(ed, explicit, cx);
                };
                let items = items.into_iter().map(|i| completion(i, FIELD));
                let start = caret - typed;
                let (word, open) = ed.update(cx, |e, cx| {
                    e.show_name_completion(items.collect(), start, cx);
                    (e.word_start_before_caret() == start, e.completion_open())
                });
                if !open {
                    // Nothing of the model fits what is typed: a variable, perhaps.
                    this.complete_code(ed, explicit, cx);
                } else if word {
                    this.add_code_completions(ed, start, cx);
                }
            });
        })
        .detach();
        true
    }

    /// ty's names join the open list: an argument can be any expression.
    fn add_code_completions(&mut self, ed: Entity<Editor>, start: usize, cx: &mut Context<Self>) {
        let my = self.nav.completion_gen;
        let Some((ty, path, p)) = self.code_at(&ed, None, cx) else { return };
        let fut = ty.completion_list(&path, p);
        cx.spawn(async move |this, cx| {
            let Ok((items, _)) = fut.await else { return };
            let _ = this.update(cx, |this, cx| {
                if this.nav.completion_gen == my {
                    ed.update(cx, |e, cx| e.add_completions(items, start, false, cx));
                }
            });
        })
        .detach();
    }

    /// Ctrl+B on a field's name in a query; false when it is in no query. When the name is
    /// no field, the usual Go to Declaration goes on.
    pub(super) fn query_goto(&mut self, ed: &Entity<Editor>, at: Option<usize>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let pos = at.unwrap_or_else(|| ed.read(cx).buffer.primary().head);
        let end = {
            let rope = ed.read(cx).buffer.rope();
            let mut end = pos.min(rope.len_chars());
            while end < rope.len_chars() && (rope.char(end).is_alphanumeric() || rope.char(end) == '_') {
                end += 1;
            }
            end
        };
        let Some((idx, path, text, _)) = self.query_place(ed, Some(end), cx) else { return false };
        let byte = ed.read(cx).buffer.rope().char_to_byte(pos.min(end));
        let task = cx.background_executor().spawn(async move { idx.query_target(&path, &text, byte) });
        let ed = ed.clone();
        cx.spawn_in(window, async move |this, cx| {
            let found = task.await;
            let _ = this.update_in(cx, |this, window, cx| match found {
                Some(l) => this.navigate_to(NavPos { path: l.path, line: l.line, col: l.col }, window, cx),
                None => this.goto_code(ed, at, false, window, cx),
            });
        })
        .detach();
        true
    }

    /// The project's index when it has Django's models and the stubs are not installed.
    pub(super) fn django_without_stubs(&self) -> Option<Arc<web::Index>> {
        self.web.index.clone().filter(|i| !i.django.is_empty() && self.lacks_django_stubs())
    }

    /// Alt+Enter on a name that ty does not know because Django's stubs are missing.
    pub(super) fn stubs_item(&self, ed: &Entity<Editor>, cx: &gpui::App) -> Option<PopupItem> {
        self.django_without_stubs()?;
        let e = ed.read(cx);
        let word = e.buffer.word_range_at(e.buffer.primary().head);
        let rope = e.buffer.rope();
        let after_dot = e.is_python() && word.start > 0 && rope.char(word.start - 1) == '.';
        (after_dot && is_django_made(&rope.slice(word).to_string())).then(|| PopupItem {
            label: trf("Install {package}", &[("package", "django-stubs")]),
            detail: tr("types of Django's models").into(),
            hint: String::new(),
            target: Target::Intention(Box::new(Intent::Install(vec!["django-stubs".into()]))),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_django_makes() {
        assert!(["objects", "DoesNotExist", "comment_set", "author_id", "get_state_display"].iter().all(|n| is_django_made(n)));
        assert!(["title", "get_absolute_url", ""].iter().all(|n| !is_django_made(n)));
    }

    #[test]
    fn findings_that_missing_stubs_make() {
        let root = std::env::temp_dir().join(format!("litebrisk-made-{}", std::process::id()));
        std::fs::create_dir_all(root.join("shop")).unwrap();
        std::fs::write(root.join("manage.py"), "import django\n").unwrap();
        let text = "from django.db import models\n\n\nclass Author(models.Model):\n    name = models.CharField()\n\n\nclass Book(models.Model):\n    author = models.ForeignKey(Author, on_delete=models.CASCADE)\n    found = Found()\n    own = OwnManager()\n";
        std::fs::write(root.join("shop/models.py"), text).unwrap();
        let models = web::Index::scan(&root).django;
        let _ = std::fs::remove_dir_all(&root);
        for (code, message) in [
            ("missing-attribute", "Class `Author` has no attribute `objects`"),
            ("missing-attribute", "Object of type `Author` has no attribute `book_set`"),
            ("missing-attribute", "Object of type `Book` has no attribute `author_id`"),
            ("missing-attribute", "Object of type `Self@text` has no attribute `get_name_display`"),
            ("missing-attribute", "Object of type `CharField` has no attribute `upper`"),
            ("missing-union-attribute", "Attribute `pk` is not defined on `Book` in union `Book | int`"),
            ("unsupported-operator", "Operator `+` is not supported between objects of type `CharField` and `Literal[\"x\"]`"),
            ("missing-argument", "No argument provided for required parameter `cls` of function `QuerySet.as_manager`"),
        ] {
            assert!(comes_of_missing_stubs(code, message, &models), "{message}");
        }
        for (code, message) in [
            ("missing-attribute", "Object of type `Author` has no attribute `nam`"),
            ("missing-attribute", "Object of type `Author` has no attribute `name_id`"),
            // It has a manager of its own, so none of this name.
            ("missing-attribute", "Class `Book` has no attribute `objects`"),
            ("missing-attribute", "Class `Other` has no attribute `objects`"),
            ("unknown-argument", "Argument `max` does not match any known parameter of `CharField.__init__`"),
            ("missing-argument", "No argument provided for required parameter `a` of function `f`"),
            ("missing-attribute", ""),
        ] {
            assert!(!comes_of_missing_stubs(code, message, &models), "{message}");
        }
    }

    #[test]
    fn stubs_are_missed_only_next_to_django() {
        let root = std::env::temp_dir().join(format!("litebrisk-stubs-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let dirs = [root.clone()];
        assert!(!lacks_stubs(&dirs));
        std::fs::create_dir_all(root.join("django")).unwrap();
        assert!(lacks_stubs(&dirs));
        std::fs::create_dir_all(root.join("django-stubs")).unwrap();
        assert!(!lacks_stubs(&dirs));
        let _ = std::fs::remove_dir_all(&root);
    }
}
