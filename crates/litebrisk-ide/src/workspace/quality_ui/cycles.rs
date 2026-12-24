//! Inspect Code › Import Cycles: Python files that import each other in a circle, the lines that
//! make it, and the import that is the cheapest to put off, with a preview and Apply.

use super::{Goal, Quality, Report, Row, Source};
use crate::workspace::refactor_ui::plural;
use crate::workspace::report_list::Line;
use crate::workspace::Workspace;
use gpui::{Context, Window};
use i18n::{mark, tr, trf};
use quality::cycles::{self, Cycle, Move, Step};

pub(super) fn find(s: &Source) -> Result<Vec<Cycle>, String> {
    Ok(cycles::find(&s.project()?, |rel| s.text(rel), &s.cancel))
}

pub(super) fn summary(q: &Quality) -> String {
    let files: usize = q.cycles.iter().map(|c| c.files.len()).sum();
    format!("{}  ·  {}", plural(q.cycles.len(), mark("{n} cycle"), mark("{n} cycles")), plural(files, mark("{n} file"), mark("{n} files")))
}

/// "a.py → b.py → a.py".
fn title(c: &Cycle) -> String {
    let mut names: Vec<&str> = c.round.iter().filter_map(|i| c.steps.get(*i)).map(|s| s.from.as_str()).collect();
    names.extend(names.first().copied());
    names.join(" → ")
}

fn how(m: Move) -> &'static str {
    match m {
        Move::Typing => tr("only in annotations"),
        Move::Functions => tr("only in functions"),
    }
}

fn step_line(s: &Step, best: Option<bool>) -> Line {
    let (line, code) = s.lines.first().cloned().unwrap_or_default();
    let mut notes = Vec::new();
    match best {
        Some(true) => notes.push(tr("cheapest to move").to_string()),
        // The circles it leaves are shown after it is gone.
        Some(false) => notes.push(tr("cheapest to move; other circles remain").to_string()),
        None => {}
    }
    notes.extend(s.how.map(|m| how(m).to_string()));
    let more = s.lines.len().saturating_sub(1);
    if more > 0 {
        notes.push(trf("and {n} more imports of it", &[("n", &more.to_string())]));
    }
    let buttons = if s.how.is_some() { vec![tr("Preview"), tr("Move Import")] } else { Vec::new() };
    Line { depth: 1, dim: best.is_none(), text: format!("{}:{}  {code}", s.from, line + 1).into(), note: notes.join("  ·  ").into(), buttons, ..Default::default() }
}

pub(super) fn rows(q: &Quality) -> Vec<(Line, Row)> {
    let mut out = Vec::new();
    for (i, c) in q.cycles.iter().enumerate() {
        let title = title(c);
        let open = q.open(Report::Cycles, &title, true);
        let note = if c.files.len() > c.round.len() { trf("one of the circles between {n} files", &[("n", &c.files.len().to_string())]) } else { String::new() };
        out.push((Line { open: Some(open), heading: true, text: title.clone().into(), note: note.into(), ..Default::default() }, Row::Group));
        if !open {
            continue;
        }
        let best = |s: usize| c.best.filter(|b| b.0 == s).map(|b| b.1);
        let mut order: Vec<usize> = c.round.clone();
        // Its way out may lie outside the circle that is shown.
        if let Some((b, _)) = c.best.filter(|b| !order.contains(&b.0)) {
            order.push(b);
        }
        out.extend(order.iter().filter_map(|&s| Some((step_line(c.steps.get(s)?, best(s)), Row::Import(i, s)))));
        if c.best.is_none() {
            let text = tr("No import here can wait: each is needed while its file is imported. Move what the files share to a third one.");
            out.push((Line { depth: 1, dim: true, text: text.into(), ..Default::default() }, Row::Note));
        }
        let rest: Vec<usize> = (0..c.steps.len()).filter(|s| !order.contains(s)).collect();
        if rest.is_empty() {
            continue;
        }
        let key = format!("{title} rest");
        let open = q.open(Report::Cycles, &key, false);
        out.push((Line { depth: 1, open: Some(open), text: tr("Other imports between these files").into(), note: rest.len().to_string().into(), ..Default::default() }, Row::Fold(key)));
        if open {
            out.extend(rest.into_iter().map(|s| (Line { depth: 2, ..step_line(&c.steps[s], None) }, Row::Import(i, s))));
        }
    }
    out
}

impl Workspace {
    pub(super) fn cycle_step(&self, c: usize, s: usize) -> Option<&Step> {
        self.quality.cycles.get(c)?.steps.get(s)
    }

    /// Preview or Move Import of a row.
    pub(super) fn move_import(&mut self, c: usize, s: usize, preview: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(step) = self.cycle_step(c, s).cloned() else { return };
        let goal = if preview { Goal::Preview } else { Goal::Write(None) };
        let work = move |_: &str, text: &str, project: &dyn Fn(&str) -> bool| cycles::postpone(text, &step.bound, project).map(|r| r.0);
        self.rewrite_files(vec![step.from], Report::Cycles, goal, work, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cycle_as_rows() {
        let step = |from: &str, to: &str, how| Step { from: from.into(), to: to.into(), lines: vec![(3, format!("import {to}"))], bound: vec![to.into()], how };
        let mut q = Quality::default();
        q.cycles = vec![Cycle {
                files: vec!["a.py".into(), "b.py".into(), "c.py".into()],
                steps: vec![step("a.py", "b", None), step("b.py", "a", None), step("b.py", "c", Some(Move::Typing)), step("c.py", "a", None)],
                round: vec![0, 1],
                best: Some((2, false)),
            }];
        let shown = |q: &Quality| rows(q).iter().map(|r| r.0.text.to_string()).collect::<Vec<_>>();
        assert_eq!(shown(&q), ["a.py → b.py → a.py", "a.py:4  import b", "b.py:4  import a", "b.py:4  import c", "Other imports between these files"]);
        assert!(rows(&q)[3].0.note.starts_with("cheapest to move; other circles remain"));
        q.toggled.insert((Report::Cycles, "a.py → b.py → a.py rest".into()));
        assert_eq!(shown(&q).last().unwrap(), "c.py:4  import a");
        q.cycles[0].best = None;
        assert!(rows(&q).iter().any(|r| matches!(r.1, Row::Note)));
    }
}
