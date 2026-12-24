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

impl Workspace {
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
                let items = items.into_iter().map(|i| lsp::CompletionItem {
                    insert: i.label.clone(),
                    label: i.label,
                    detail: i.detail,
                    kind: 5,
                    sort: String::new(),
                    range: None,
                    resolve: None,
                    extra: Vec::new(),
                    doc: String::new(),
                });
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

    /// Alt+Enter on what ty does not know of a model because Django's stubs are missing.
    pub(super) fn stubs_item(&self, ed: &Entity<Editor>, probs: &[Diagnostic], cx: &gpui::App) -> Option<PopupItem> {
        if !self.web.index.as_ref().is_some_and(|i| !i.django.is_empty()) || !self.lacks_django_stubs() {
            return None;
        }
        let e = ed.read(cx);
        let made = |d: &Diagnostic| {
            let line = e.buffer.line(d.end.line.min(e.buffer.len_lines().saturating_sub(1))).to_string();
            let before: String = line.chars().take(d.end.col).collect();
            is_django_made(before.rsplit(|c: char| !c.is_alphanumeric() && c != '_').next().unwrap_or(""))
        };
        probs.iter().any(|d| matches!(d.code.as_str(), "unresolved-attribute" | "missing-attribute" | "missing-union-attribute") && made(d)).then(|| PopupItem {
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
