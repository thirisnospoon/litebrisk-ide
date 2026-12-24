//! Completion after `def ` in a class: the methods of its bases with their signature and the
//! call of the base's own, and the ones Python calls by name.

use super::generate_ui::base_methods;
use super::Workspace;
use crate::editor::Editor;
use gpui::{Context, Entity};
use lint::{Edit, Pos};
use lsp::CompletionItem;
use std::path::PathBuf;
use syntax::{ClassInfo, DefItem};

/// `    async def na` before the caret and nothing after it: the column of the `def`, and
/// whether `async` is there.
fn typed_def(before: &str, after: &str) -> Option<(usize, bool)> {
    let rest = before.trim_start_matches([' ', '\t']);
    let indent = before.len() - rest.len();
    let (is_async, name) = match rest.strip_prefix("async ") {
        Some(r) => (true, r.trim_start().strip_prefix("def ")?),
        None => (false, rest.strip_prefix("def ")?),
    };
    (indent > 0 && after.trim().is_empty() && name.trim_start().chars().all(|c| c.is_alphanumeric() || c == '_')).then_some((indent, is_async))
}

fn completion(i: DefItem, line: usize, indent: &str) -> CompletionItem {
    let at = |col| Pos { line, col };
    let start = indent.chars().count();
    let above: String = i.above.iter().map(|d| format!("{d}\n{indent}")).collect();
    let before = format!("{above}{}", if i.make_async { "async " } else { "" });
    CompletionItem {
        detail: i.base,
        kind: 2,
        sort: String::new(),
        doc: format!("```python\n{before}def {}\n```", i.insert),
        insert: i.insert,
        label: i.name,
        range: None,
        extra: if before.is_empty() { Vec::new() } else { vec![Edit { start: at(start), end: at(start), content: before }] },
        resolve: None,
    }
}

impl Workspace {
    /// Whether the caret is after a `def ` that can begin a method.
    pub(super) fn after_def(&self, ed: &Entity<Editor>, cx: &gpui::App) -> Option<(usize, usize, bool)> {
        let e = ed.read(cx);
        let (line, col) = e.caret_line_col();
        let text = e.buffer.line(line).to_string();
        let byte = text.char_indices().nth(col).map_or(text.len(), |(i, _)| i);
        let (at, is_async) = typed_def(&text[..byte], &text[byte..]).filter(|_| e.is_python() && !e.is_big())?;
        Some((line, at, is_async))
    }

    /// Completes a method's name, signature and body. False when the caret is not after `def `.
    pub(super) fn complete_def(&mut self, ed: &Entity<Editor>, explicit: bool, cx: &mut Context<Self>) -> bool {
        let Some((line, indent, is_async)) = self.after_def(ed, cx) else { return false };
        let Some(path) = ed.read(cx).path.clone() else { return false };
        self.nav.completion_gen += 1;
        let my = self.nav.completion_gen;
        let (text, start) = (ed.read(cx).text_string(), ed.read(cx).word_start_before_caret());
        let ty = self.ty_at_caret(ed, cx).map(|(ty, p, _)| (ty, p));
        self.ensure_symbols(cx);
        let index: Vec<(String, PathBuf)> = self.class_index();
        let root = self.root.clone();
        let bg = cx.background_executor().clone();
        let ed = ed.clone();
        cx.spawn(async move |this, cx| {
            let of_text = {
                let text = text.clone();
                bg.spawn(async move { syntax::class_for_def(&text, line).map(|c| (super::generate_ui::base_places(&c, &text), c)) }).await
            };
            let items: Option<Vec<DefItem>> = match of_text {
                Some((places, c)) => {
                    let mut located = Vec::new();
                    for p in places {
                        let answer = match &ty {
                            Some((ty, path)) => ty.definition(path, p).await.ok(),
                            None => None,
                        };
                        located.push(answer.and_then(|l| l.into_iter().next()).map(|l| (l.path, l.start.line)));
                    }
                    let of = move |c: ClassInfo| syntax::def_items(&c, &base_methods(&c, &path, &root, &text, located, &index), &text, is_async);
                    Some(bg.spawn(async move { of(c) }).await)
                }
                None => None,
            };
            let _ = this.update(cx, |this, cx| {
                if this.nav.completion_gen != my || ed.read(cx).word_start_before_caret() != start {
                    return;
                }
                let indent: String = ed.read(cx).buffer.line(line).to_string().chars().take(indent).collect();
                let items: Vec<_> = items.unwrap_or_default().into_iter().map(|i| completion(i, line, &indent)).collect();
                let shown = !items.is_empty() && {
                    ed.update(cx, |e, cx| e.show_completion_list(items, start, false, cx));
                    ed.read(cx).completion_open()
                };
                if !shown && explicit {
                    this.status = i18n::tr("No suggestions").into();
                    cx.notify();
                }
            });
        })
        .detach();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn after_a_def() {
        assert_eq!((typed_def("    def ", ""), typed_def("\tasync def __in", "\n"), typed_def("  def сум", " ")), (Some((4, false)), Some((1, true)), Some((2, false))));
        for (before, after) in [("def ", ""), ("    def f(", ""), ("    def f", "(self):"), ("    define", ""), ("    x = def ", ""), ("    def a b", "")] {
            assert_eq!(typed_def(before, after), None, "{before}");
        }
    }

    #[test]
    fn before_the_def() {
        let i = DefItem { name: "a".into(), base: "B".into(), insert: "a(self): ...".into(), above: vec!["@x".into()], make_async: true };
        let c = completion(i, 3, "    ");
        assert_eq!((c.extra[0].start, c.extra[0].content.as_str()), (Pos { line: 3, col: 4 }, "@x\n    async "));
    }
}
