//! Inspect Code › Complexity: every function by how hard it is to follow, with the lines
//! that make it so; and the inspection of the same (off by default): a warning on the name
//! and a note above the function when it is over the limit.

use super::{Quality, Report, Row, Source};
use crate::editor::{DiagSource, Editor};
use crate::theme::Theme;
use crate::ui_kit;
use crate::workspace::refactor_ui::plural;
use crate::workspace::report_list::Line;
use crate::workspace::Workspace;
use gpui::prelude::*;
use gpui::{div, AnyElement, Context, Entity};
use i18n::{mark, tr, trf};
use lint::{Diagnostic, Pos, Severity};
use quality::complexity::{self, Part, Score};
use std::cmp::Reverse;
use std::path::Path;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Sort {
    #[default]
    Cognitive,
    Cyclomatic,
    Name,
}

#[derive(Default)]
pub(super) struct Found {
    /// With the file each is in.
    pub scores: Vec<(String, Score)>,
    pub sort: Sort,
}

fn sort(scores: &mut [(String, Score)], by: Sort) {
    match by {
        Sort::Cognitive => scores.sort_by_key(|(_, s)| Reverse((s.cognitive, s.cyclomatic))),
        Sort::Cyclomatic => scores.sort_by_key(|(_, s)| Reverse((s.cyclomatic, s.cognitive))),
        Sort::Name => scores.sort_by_cached_key(|(_, s)| s.name.rsplit('.').next().unwrap_or("").to_lowercase()),
    }
}

pub(super) fn find(s: &Source, by: Sort) -> Result<Found, String> {
    let of_file = |rel: &str, text: &str| {
        let tree = syntax::parse_full(syntax::Lang::Python, text, None)?;
        Some(complexity::of(&tree, text).into_iter().map(|x| (rel.to_string(), x)).collect::<Vec<_>>())
    };
    let files = quality::project::each_python(&s.root, &s.files, &s.texts, &s.cancel, of_file).ok_or(tr("Cancelled"))?;
    let mut scores: Vec<(String, Score)> = files.into_iter().flatten().collect();
    // The threads finish in any order, and equal scores keep the order they come in.
    scores.sort_by(|a, b| (&a.0, a.1.line).cmp(&(&b.0, b.1.line)));
    sort(&mut scores, by);
    Ok(Found { scores, sort: by })
}

pub(super) fn key((rel, s): &(String, Score)) -> String {
    format!("{rel}::{}::{}", s.name, s.line)
}

/// The limit of the inspection, also while it is off.
fn limit() -> u32 {
    settings::complexity_limit().unwrap_or(settings::DEFAULT_COMPLEXITY_LIMIT)
}

pub(super) fn summary(q: &Quality) -> String {
    let over = q.complexity.scores.iter().filter(|(_, s)| s.cognitive > limit()).count();
    let all = plural(q.complexity.scores.len(), mark("{n} function"), mark("{n} functions"));
    trf("{functions}, {over} with a cognitive complexity over {limit}", &[("functions", &all), ("over", &over.to_string()), ("limit", &limit().to_string())])
}

/// "a condition, 2 levels deep".
fn what(p: &Part) -> String {
    match p.nesting {
        0 => tr(p.what).to_string(),
        n => trf("{what}, {n} deep", &[("what", tr(p.what)), ("n", &n.to_string())]),
    }
}

pub(super) fn rows(q: &Quality) -> Vec<(Line, Row)> {
    let mut out = Vec::new();
    if !q.complexity.scores.is_empty() {
        let cells = vec![tr("Cognitive").into(), tr("Cyclomatic").into()];
        out.push((Line { heading: true, text: tr("Function").into(), cells, ..Default::default() }, Row::Group));
    }
    for (i, x) in q.complexity.scores.iter().enumerate() {
        let (rel, s) = x;
        let open = (!s.parts.is_empty()).then(|| q.open(Report::Complexity, &key(x), false));
        out.push((
            Line {
                open,
                text: s.name.clone().into(),
                note: format!("{rel}:{}", s.line + 1).into(),
                cells: vec![s.cognitive.to_string().into(), s.cyclomatic.to_string().into()],
                ..Default::default()
            },
            Row::Score(i),
        ));
        for p in s.parts.iter().filter(|_| open == Some(true)) {
            let text = format!("{}: {}", trf("line {n}", &[("n", &(p.line + 1).to_string())]), what(p)).into();
            let share = |n: u32| if n == 0 { "".into() } else { format!("+{n}").into() };
            out.push((Line { depth: 1, dim: true, text, cells: vec![share(p.cognitive), share(p.cyclomatic)], ..Default::default() }, Row::Place { rel: rel.clone(), line: p.line, col: 0 }));
        }
    }
    out
}

/// The lines that add the most, for the warning.
fn worst(s: &Score) -> String {
    let mut parts: Vec<&Part> = s.parts.iter().filter(|p| p.cognitive > 0).collect();
    parts.sort_by_key(|p| (Reverse(p.cognitive), p.line));
    parts.iter().take(3).map(|p| format!("{} (+{})", trf("line {n}", &[("n", &(p.line + 1).to_string())]), p.cognitive)).collect::<Vec<_>>().join(", ")
}

/// The warning and the note above each function over the limit. Notes keep their order in the
/// text; one under the limit has an empty note, so that a property and its setter stay apart.
fn found(scores: &[Score], limit: u32, file: &Path) -> (Vec<Diagnostic>, Vec<(String, String)>) {
    let over = |s: &&Score| s.cognitive > limit;
    let diags = scores.iter().filter(over).map(|s| Diagnostic {
        file: file.to_path_buf(),
        code: "complexity".into(),
        message: trf("'{name}' is hard to follow: cognitive complexity {n}. Most of it: {lines}", &[("name", &s.name), ("n", &s.cognitive.to_string()), ("lines", &worst(s))]),
        severity: Severity::Warning,
        start: Pos { line: s.line, col: s.col },
        end: Pos { line: s.line, col: s.col + s.len },
        fix: None,
        noqa_line: None,
    });
    let notes = if scores.iter().any(|s| over(&s)) {
        scores.iter().map(|s| (s.name.clone(), if over(&s) { trf("complexity {n}", &[("n", &s.cognitive.to_string())]) } else { String::new() })).collect()
    } else {
        Vec::new()
    };
    (diags.collect(), notes)
}

impl Workspace {
    pub(super) fn complexity_controls(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let sort_by = self.quality.complexity.sort;
        let all = [(Sort::Cognitive, "cx-cognitive", mark("Cognitive")), (Sort::Cyclomatic, "cx-cyclomatic", mark("Cyclomatic")), (Sort::Name, "cx-name", mark("Name"))];
        let label = div().text_color(Theme::text_dim()).child(tr("Sort by")).into_any_element();
        let chips = all.map(|(by, id, label)| {
            let pick = cx.listener(move |this, _, _, cx| {
                this.quality.complexity.sort = by;
                sort(&mut this.quality.complexity.scores, by);
                this.quality.shown = None;
                this.quality_rows(Report::Complexity, cx);
            });
            ui_kit::chip(id, tr(label).to_string(), sort_by == by, false).on_click(pick).into_any_element()
        });
        std::iter::once(label).chain(chips).collect()
    }

    /// The inspection of an open file, after each pause in typing.
    pub(in crate::workspace) fn complexity_check(&mut self, ed: Entity<Editor>, version: u64, cx: &mut Context<Self>) {
        let e = ed.read(cx);
        let Some(limit) = settings::complexity_limit().filter(|_| e.is_python()) else {
            return ed.update(cx, |e, cx| {
                e.set_vision_notes(Vec::new(), cx);
                if e.diagnostics.iter().any(|d| d.code == "complexity") && e.set_diagnostics(DiagSource::Complexity, version, Vec::new()) {
                    cx.notify();
                }
            });
        };
        let Some(path) = e.path.clone() else { return };
        let text = e.text_string();
        let tree = e.tree_copy();
        let task = cx.background_executor().spawn(async move {
            let tree = tree.or_else(|| syntax::parse_full(syntax::Lang::Python, &text, None));
            found(&tree.map(|t| complexity::of(&t, &text)).unwrap_or_default(), limit, &path)
        });
        cx.spawn(async move |_, cx| {
            let (diags, notes) = task.await;
            let _ = ed.update(cx, |e, cx| {
                // An older answer is of another text.
                if e.buffer.version() == version {
                    e.set_vision_notes(notes, cx);
                    if e.set_diagnostics(DiagSource::Complexity, version, diags) {
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_functions_over_the_limit_are_marked() {
        let text = "class A:\n    @property\n    def p(self):\n        return 1\n    @p.setter\n    def p(self, v):\n        if v:\n            for x in v:\n                if x:\n                    pass\n\ndef easy():\n    pass\n";
        let tree = syntax::parse_full(syntax::Lang::Python, text, None).unwrap();
        let scores = complexity::of(&tree, text);
        let (diags, notes) = found(&scores, 5, Path::new("a.py"));
        assert_eq!(diags.len(), 1);
        assert_eq!((diags[0].start, diags[0].end), (Pos { line: 5, col: 8 }, Pos { line: 5, col: 9 }));
        assert!(diags[0].message.contains("line 9 (+3), line 8 (+2), line 7 (+1)"), "{}", diags[0].message);
        assert_eq!(notes.iter().map(|n| (n.0.as_str(), n.1.is_empty())).collect::<Vec<_>>(), [("A.p", true), ("A.p", false), ("easy", true)]);
        let (diags, notes) = found(&scores, 6, Path::new("a.py"));
        assert!(diags.is_empty() && notes.is_empty(), "nothing over the limit");
    }

    #[test]
    fn the_order_of_the_list() {
        let score = |name: &str, cognitive, cyclomatic| {
            ("a.py".to_string(), Score { name: name.into(), line: 0, col: 0, len: 1, end_line: 0, cyclomatic, cognitive, parts: Vec::new() })
        };
        let mut v = vec![score("B.x", 1, 9), score("a", 3, 2), score("Cc", 3, 4)];
        let mut names = |by| {
            sort(&mut v, by);
            v.iter().map(|(_, s)| s.name.clone()).collect::<Vec<_>>().join(" ")
        };
        assert_eq!(names(Sort::Cognitive), "Cc a B.x");
        assert_eq!(names(Sort::Cyclomatic), "B.x Cc a");
        assert_eq!(names(Sort::Name), "a Cc B.x");
    }
}
