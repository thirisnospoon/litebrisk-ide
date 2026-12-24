//! Inspect Code › Typed Code: the share of functions with type annotations by folder and
//! file, the ones that help most first, how it changed over time, and annotations worked out
//! for one function from what a run saw, else from its defaults, its calls and ty.

use super::{Quality, Report, Row, Source};
use crate::workspace::problems_ui::hint_type;
use crate::workspace::refactor_ui::plural;
use crate::workspace::report_list::Line;
use crate::workspace::Workspace;
use gpui::{Context, Window};
use i18n::{mark, tr, trf};
use quality::typed::{self, Snapshot};
use std::collections::HashSet;
use std::time::Duration;

/// Files read for the calls of one function at most.
const MAX_CALLERS: usize = 300;

#[derive(Default)]
pub(super) struct Found {
    pub report: typed::Report,
    history: Vec<Snapshot>,
    /// Annotations from the types runs saw.
    pub offers: super::seen::Offers,
}

pub(super) fn find(s: &Source, minor: u32, flipped: HashSet<(String, String)>) -> Result<Found, String> {
    let project = s.project()?;
    let report = typed::measure(&project);
    let (typed, total) = report.total();
    let now = Snapshot { day: typed::today(), typed, total };
    // Without its history the report is still right.
    let history = if total == 0 { Vec::new() } else { typed::record(&s.root, now).unwrap_or_else(|_| vec![now]) };
    Ok(Found { report, history, offers: super::seen::find(s, &project, minor, flipped) })
}

fn percent(typed: usize, total: usize) -> usize {
    (typed * 100).checked_div(total).unwrap_or(0)
}

/// How the share changed over the last month: "+3% in 12 days".
fn change(history: &[Snapshot]) -> Option<String> {
    let last = history.last()?;
    let first = history.iter().find(|s| s.day + 30 >= last.day && s.day < last.day)?;
    let by = percent(last.typed, last.total) as i64 - percent(first.typed, first.total) as i64;
    let days = (last.day - first.day).to_string();
    Some(if by == 0 { trf("the same as {n} days ago", &[("n", &days)]) } else { trf("{change}% in {n} days", &[("change", &format!("{by:+}")), ("n", &days)]) })
}

pub(super) fn summary(q: &Quality) -> String {
    let (typed, total) = q.typed.report.total();
    let now = trf(
        "{percent}% typed: {typed} of {total} functions, tests left out",
        &[("percent", &percent(typed, total).to_string()), ("typed", &typed.to_string()), ("total", &total.to_string())],
    );
    match change(&q.typed.history) {
        Some(c) => format!("{now}  ·  {c}"),
        None => now,
    }
}

pub(super) fn rows(q: &Quality) -> Vec<(Line, Row)> {
    let r = &q.typed.report;
    let mut out = Vec::new();
    super::seen::rows(q, &mut out);
    // Entries deeper than this are under a closed folder.
    let mut hidden = usize::MAX;
    for e in &r.entries {
        if e.depth > hidden {
            continue;
        }
        hidden = usize::MAX;
        let open = q.open(Report::Typed, &e.rel, !e.is_file);
        if !open {
            hidden = e.depth;
        }
        let text = if e.rel.is_empty() { tr("Project").to_string() } else { e.rel.rsplit('/').next().unwrap_or(&e.rel).to_string() };
        let cells = vec![format!("{}%", percent(e.typed, e.total)).into(), format!("{} / {}", e.typed, e.total).into()];
        out.push((Line { depth: e.depth, open: Some(open), heading: !e.is_file, text: text.into(), cells, ..Default::default() }, Row::Path(e.rel.clone())));
        for (i, f) in r.functions.get(&e.rel).into_iter().flatten().enumerate().filter(|_| open && e.is_file) {
            let note = if f.typed { tr("typed").to_string() } else { plural(f.uses, mark("used once"), mark("used {n} times")) };
            let buttons = if f.typed { Vec::new() } else { vec![tr("Infer and Add Annotations")] };
            let line = Line { depth: e.depth + 1, dim: f.typed, text: f.name.clone().into(), note: note.into(), buttons, ..Default::default() };
            out.push((line, Row::Func(e.rel.clone(), i)));
        }
    }
    out
}

impl Workspace {
    pub(super) fn infer_types(&mut self, rel: String, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.quality.typed.report.functions.get(&rel).and_then(|v| v.get(i)).cloned() else { return };
        let Some(ed) = self.open_finding(&rel, &f.name, f.line, f.col, window, cx) else { return };
        if self.infer_from_runs(&rel, &f.name, window, cx) {
            return;
        }
        let (line, text) = (ed.read(cx).caret_line_col().0, ed.read(cx).text_string());
        // `X | None` needs Python 3.10, or annotations that are never worked out.
        let minor = self.python_minor(cx);
        let unions = minor >= 10 || text.contains("from __future__ import annotations");
        // What ty says the function returns.
        let hint = ed.update(cx, |e, _| e.intentions_at_caret()).2;
        let hint = hint.filter(|h| matches!(h, syntax::HintTarget::Return { .. }));
        let returns = hint.and_then(|h| {
            let (ty, path, _) = self.ty_at_caret(&ed, cx)?;
            let syntax::HintTarget::Return { insert, .. } = &h else { return None };
            Some((*insert, hint_type(&ty, &path, &h, ed.read(cx))))
        });
        self.status = trf("Looking at how '{name}' is used…", &[("name", &f.name)]);
        let short = f.name.rsplit('.').next().unwrap_or(&f.name).to_string();
        // A class is called by its own name.
        let called = if short == "__init__" { f.name.rsplit('.').nth(1).unwrap_or(&short).to_string() } else { short };
        let cancel = std::sync::Arc::default();
        let own = text.clone();
        let work = move |s: &Source| {
            let texts = s.files.iter().filter(|f| quality::project::is_python(f)).filter_map(|f| s.text(f)).filter(|t| t.contains(&called));
            let callers: Vec<String> = texts.take(MAX_CALLERS).collect();
            Ok(typed::infer_params(&own, line, &callers, unions))
        };
        let done = move |_: &mut Self, params: Result<Vec<_>, String>, window: &mut Window, cx: &mut Context<Self>| {
            let mut edits = params.unwrap_or_default();
            let timer = cx.background_executor().timer(Duration::from_secs(3));
            cx.spawn_in(window, async move |this, cx| {
                if let Some((at, asked)) = returns {
                    let answer = futures::future::select(asked, Box::pin(timer)).await;
                    if let futures::future::Either::Left((Some(t), _)) = answer {
                        if unions || !t.contains('|') {
                            edits.push((at..at, format!(" -> {t}")));
                        }
                    }
                }
                let _ = this.update(cx, |this, cx| {
                    let name = [("name", f.name.as_str())];
                    this.status = if edits.is_empty() {
                        trf("Nothing tells the types of '{name}'", &name)
                    } else if ed.read(cx).text_string() != text {
                        tr("The file changed meanwhile; try again").into()
                    } else {
                        ed.update(cx, |e, cx| e.apply_byte_edits(edits, cx));
                        trf("Annotations added to '{name}': check them", &name)
                    };
                    cx.notify();
                });
            })
            .detach();
        };
        self.with_source(cancel, work, done, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_change_of_the_last_month() {
        let s = |day, typed| Snapshot { day, typed, total: 200 };
        assert_eq!(change(&[]), None);
        assert_eq!(change(&[s(100, 20)]), None);
        assert_eq!(change(&[s(100, 20), s(110, 26)]).unwrap(), "+3% in 10 days");
        assert_eq!(change(&[s(10, 90), s(100, 20), s(104, 20)]).unwrap(), "the same as 4 days ago");
        assert_eq!(change(&[s(10, 90), s(100, 20)]), None, "too long ago");
        assert_eq!(percent(0, 0), 0);
    }
}
