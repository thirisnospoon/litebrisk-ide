//! Documentation strings (syntax::docstring): Enter after the opening quotes and Alt+Enter ›
//! Insert documentation string stub fill in what the code says, Update documentation string
//! brings one up to date, and an inspection marks documented parameters that do not match.

use super::problems_ui::{return_type, Intent};
use super::refactor_ui::pos_of;
use super::{PopupItem, Target, Workspace};
use crate::editor::{DiagSource, Editor};
use futures::FutureExt;
use gpui::{Context, Entity};
use i18n::{tr, trf};
use lint::{Diagnostic, Severity};
use settings::DocstringFormat;
use std::path::{Path, PathBuf};
use std::time::Duration;
use syntax::{DocStyle, Lang, Tree};

/// The code of the inspection. Upper case: ty's codes are lower case.
const PARAMS: &str = "DOCSTRING";
/// How long the type of the result and the project's style may take; the text is written
/// without them then.
const PATIENCE: Duration = Duration::from_millis(700);
/// Enough documentation strings to know the project's style.
const ENOUGH: usize = 40;
const MAX_FILES: usize = 300;
const MAX_FILE: u64 = 512 * 1024;

/// The style most documentation strings of the project have, looked up when first needed:
/// the project, and `None` when no string shows one.
#[derive(Default)]
pub(super) struct ProjectStyle(Option<(PathBuf, Option<DocStyle>)>);

impl ProjectStyle {
    fn of(&self, root: &Path) -> Option<Option<DocStyle>> {
        self.0.as_ref().filter(|(r, _)| r == root).map(|(_, s)| *s)
    }
}

fn chosen() -> Option<DocStyle> {
    match settings::docstring_format() {
        DocstringFormat::Auto => None,
        DocstringFormat::Google => Some(DocStyle::Google),
        DocstringFormat::Numpy => Some(DocStyle::Numpy),
        DocstringFormat::Rest => Some(DocStyle::Rest),
        DocstringFormat::Epytext => Some(DocStyle::Epytext),
        DocstringFormat::Plain => Some(DocStyle::Plain),
    }
}

fn scan(files: &[PathBuf]) -> Option<DocStyle> {
    let mut counts = [0; 4];
    for f in files.iter().take(MAX_FILES) {
        if std::fs::metadata(f).map_or(true, |m| m.len() > MAX_FILE) {
            continue;
        }
        let Some(text) = std::fs::read_to_string(f).ok().filter(|t| t.contains("\"\"\"") || t.contains("'''")) else { continue };
        let Some(tree) = syntax::parse_full(Lang::Python, &text, None) else { continue };
        for (all, n) in counts.iter_mut().zip(syntax::style_counts(&tree, &text)) {
            *all += n;
        }
        if counts.iter().sum::<usize>() >= ENOUGH {
            break;
        }
    }
    DocStyle::of_counts(counts)
}

impl Workspace {
    /// The style for a new documentation string, unless the project has to be searched first.
    fn known_style(&self, tree: &Tree, text: &str) -> Option<DocStyle> {
        chosen()
            .or_else(|| DocStyle::of_counts(syntax::style_counts(tree, text)))
            .or_else(|| self.doc_style.of(&self.root).map(|s| s.unwrap_or(DocStyle::Google)))
    }

    /// Enter opened a documentation string: fill it in when it belongs to a function or class.
    pub(super) fn docstring_opened(&mut self, ed: Entity<Editor>, cx: &mut Context<Self>) {
        let found = {
            let e = ed.read(cx);
            if e.is_big() {
                return;
            }
            let text = e.text_string();
            let byte = e.buffer.rope().char_to_byte(e.buffer.primary().head);
            // The tree is of the text before Enter.
            super::refactor_ui::parse(&text).and_then(|t| syntax::doc_target(&t, &text, byte)).filter(|t| !t.documented)
        };
        if let Some(t) = found {
            self.write_docstring(ed, t.at, true, cx);
        }
    }

    /// Alt+Enter on a header or in a documentation string.
    pub(super) fn docstring_items(&self, ed: &Entity<Editor>, cx: &gpui::App) -> Vec<PopupItem> {
        let e = ed.read(cx);
        let (Some(tree), false) = (e.tree_copy(), e.buffer.read_only) else { return Vec::new() };
        let text = e.text_string();
        let byte = e.buffer.rope().char_to_byte(e.buffer.primary().head);
        let item = |label: String, intent| PopupItem { label, detail: String::new(), hint: String::new(), target: Target::Intention(Box::new(intent)) };
        let mut out = Vec::new();
        if let Some((name, edits)) = syntax::remove_unknown_param(&tree, &text, byte) {
            out.push(item(trf("Remove '{name}' from documentation string", &[("name", &name)]), Intent::Edits(edits)));
        }
        if let Some(t) = syntax::doc_target(&tree, &text, byte) {
            if !t.documented {
                out.push(item(tr("Insert documentation string stub").into(), Intent::Docstring(t.at)));
            } else if syntax::doc_edits(&tree, &text, t.at, self.known_style(&tree, &text).unwrap_or(DocStyle::Google), None).is_some() {
                out.push(item(tr("Update documentation string").into(), Intent::Docstring(t.at)));
            }
        }
        out
    }

    /// Write or update the documentation string of the function or class whose name is at byte
    /// `at`. `typed`: somebody is typing in it, so the caret stays where it is.
    pub(super) fn write_docstring(&mut self, ed: Entity<Editor>, at: usize, typed: bool, cx: &mut Context<Self>) {
        let e = ed.read(cx);
        let text = e.text_string();
        let pos = pos_of(&text, at);
        let Some(tree) = super::refactor_ui::parse(&text) else { return };
        let Some(target) = syntax::doc_target(&tree, &text, at) else { return };
        let style = self.known_style(&tree, &text);
        if style.is_some_and(|s| s == DocStyle::Plain || !target.ask) {
            return self.put_docstring(&ed, &target.name, pos, style.unwrap_or(DocStyle::Google), None, typed, cx);
        }
        let hover = target.ask.then(|| self.ty_at_caret(&ed, cx)).flatten().map(|(ty, path, _)| ty.hover(&path, pos));
        let files = style.is_none().then(|| self.project_python_files(&self.root));
        let root = self.root.clone();
        let bg = cx.background_executor().clone();
        let found = style.is_none().then(|| bg.spawn(async move { scan(&files.unwrap_or_default()) }));
        cx.spawn(async move |this, cx| {
            let late = bg.timer(PATIENCE).shared();
            let result = match hover {
                Some(h) => match futures::future::select(h.boxed(), late.clone()).await {
                    futures::future::Either::Left((r, _)) => {
                        r.ok().flatten().and_then(|h| return_type(&h)).filter(|t| !t.contains("Unknown") && !t.contains("@Todo"))
                    }
                    futures::future::Either::Right(_) => None,
                },
                None => None,
            };
            let mut scanning = found;
            let project = match scanning.take() {
                Some(task) => match futures::future::select(task, late).await {
                    futures::future::Either::Left((s, _)) => Some(s),
                    futures::future::Either::Right((_, task)) => {
                        scanning = Some(task);
                        None
                    }
                },
                None => None,
            };
            let style = style.or(project.flatten()).unwrap_or(DocStyle::Google);
            let _ = this.update(cx, |this, cx| {
                if let Some(s) = project {
                    this.doc_style.0 = Some((root.clone(), s));
                }
                this.put_docstring(&ed, &target.name, pos, style, result.as_deref(), typed, cx);
            });
            // Too late for this one, but the next will know.
            if let Some(task) = scanning {
                let s = task.await;
                let _ = this.update(cx, |this, _| this.doc_style.0 = Some((root, s)));
            }
        })
        .detach();
    }

    /// `pos` is where the name was: it still has to be there.
    #[allow(clippy::too_many_arguments)]
    fn put_docstring(&mut self, ed: &Entity<Editor>, name: &str, pos: lint::Pos, style: DocStyle, result: Option<&str>, typed: bool, cx: &mut Context<Self>) {
        ed.update(cx, |e, cx| {
            if pos.line >= e.buffer.len_lines() || e.buffer.read_only {
                return;
            }
            let text = e.text_string();
            let at = e.buffer.rope().char_to_byte(e.buffer.line_col_to_pos(pos.line, pos.col));
            let Some(tree) = super::refactor_ui::parse(&text).filter(|_| text[at..].starts_with(name)) else { return };
            let Some(mut doc) = syntax::doc_edits(&tree, &text, at, style, result) else { return };
            // Nothing but the summary's empty line is no news while somebody types there.
            if typed && doc.edits.iter().all(|(_, s)| s.trim().is_empty()) {
                return;
            }
            let before = e.buffer.primary().head;
            let caret = e.buffer.rope().char_to_byte(before);
            for (r, _) in doc.edits.iter_mut().filter(|(r, s)| typed && r.start < caret && s.starts_with('\n')) {
                // A space typed after the last word stays before the caret.
                if text[r.start..caret].chars().all(|c| c == ' ') {
                    *r = caret..r.end.max(caret);
                }
            }
            e.apply_byte_edits(doc.edits, cx);
            let caret = match doc.caret {
                Some(b) => e.buffer.rope().byte_to_char(b),
                None if typed => before,
                None => return,
            };
            e.buffer.set_caret(caret.min(e.buffer.len_chars()), false);
            e.ensure_caret_visible();
            cx.notify();
        });
    }

    /// Part of the as-you-type check: parameters that do not match (off by default).
    pub(super) fn docstring_check(&mut self, ed: Entity<Editor>, version: u64, text: &str, cx: &mut Context<Self>) {
        let e = ed.read(cx);
        if !e.is_python() {
            return;
        }
        if !settings::docstring_params() {
            if e.diagnostics.iter().any(|d| d.code == PARAMS) {
                ed.update(cx, |e, cx| {
                    if e.set_diagnostics(DiagSource::Docstring, version, Vec::new()) {
                        cx.notify();
                    }
                });
            }
            return;
        }
        let (Some(file), text) = (e.path.clone(), text.to_string()) else { return };
        let task = cx.background_executor().spawn(async move {
            let Some(tree) = syntax::parse_full(Lang::Python, &text, None) else { return Vec::new() };
            let found = syntax::doc_problems(&tree, &text).into_iter().map(|p| Diagnostic {
                file: file.clone(),
                code: PARAMS.into(),
                message: match p.unknown {
                    true => trf("'{name}' is documented, but it is not a parameter", &[("name", &p.name)]),
                    false => trf("Parameter '{name}' is not documented", &[("name", &p.name)]),
                },
                severity: Severity::Weak,
                start: pos_of(&text, p.range.start),
                end: pos_of(&text, p.range.end),
                fix: None,
                noqa_line: None,
            });
            found.collect::<Vec<_>>()
        });
        cx.spawn(async move |_, cx| {
            let found = task.await;
            let _ = ed.update(cx, |e, cx| {
                if e.set_diagnostics(DiagSource::Docstring, version, found) {
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
