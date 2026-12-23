//! Inspect Code › Unused Code: functions, classes, methods, variables and files nobody uses,
//! the surest first. Safe Delete checks a definition once more through ty before it goes;
//! "This Is Used" keeps one out of the report for good.

use super::{Quality, Report, Row, Source, Watch};
use crate::workspace::files_ui::FileOp;
use crate::workspace::refactor_ui::{parse, plural};
use crate::workspace::report_list::Line;
use crate::workspace::Workspace;
use gpui::{Context, Entity, Window};
use i18n::{mark, tr, trf};
use keymap::Action;
use quality::facts::{Facts, Kind};
use quality::unused::{self, Certainty, Unused, What};
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct Found {
    pub items: Vec<Unused>,
    /// What the user said is used.
    used: HashSet<String>,
}

pub(super) fn find(s: &Source) -> Result<Found, String> {
    let project = s.project()?;
    let words = unused::text_words(&s.root, &s.files, &s.cancel);
    let used = unused::load_baseline(&s.root);
    Ok(Found { items: unused::find(&project, &words, unused::is_library(&s.root, &s.files), &used), used })
}

pub(super) fn summary(q: &Quality) -> String {
    let sure = q.unused.items.iter().filter(|u| u.certainty != Certainty::Outside).count();
    plural(sure, mark("{n} definition can probably go"), mark("{n} definitions can probably go"))
}

fn what(w: What) -> &'static str {
    tr(match w {
        What::Function => mark("function"),
        What::Method => mark("method"),
        What::Class => mark("class"),
        What::Variable => mark("variable"),
        What::File => mark("file"),
    })
}

/// Safe Delete is offered where nothing else would break.
fn deletable(u: &Unused) -> bool {
    match u.what {
        What::Function | What::Method | What::Class => true,
        What::Variable | What::File => u.certainty == Certainty::Unused,
    }
}

pub(super) fn rows(q: &Quality) -> Vec<(Line, Row)> {
    let mut out = Vec::new();
    for c in Certainty::ALL {
        let items: Vec<usize> = (0..q.unused.items.len()).filter(|&i| q.unused.items[i].certainty == c).collect();
        if items.is_empty() {
            continue;
        }
        let open = q.open(Report::Unused, tr(c.title()), c != Certainty::Outside);
        out.push((Line { open: Some(open), heading: true, text: tr(c.title()).into(), note: items.len().to_string().into(), ..Default::default() }, Row::Group));
        for i in items.into_iter().filter(|_| open) {
            let u = &q.unused.items[i];
            let place = if u.what == What::File { u.rel.clone() } else { format!("{}:{}", u.rel, u.line + 1) };
            let note = if u.note.is_empty() { place } else { format!("{place}  ·  {}", u.note) };
            let buttons = [deletable(u).then_some(tr("Safe Delete…")), Some(tr("This Is Used"))].into_iter().flatten().collect();
            let text = format!("{} {}", what(u.what), u.name).into();
            out.push((Line { depth: 1, text, note: note.into(), buttons, ..Default::default() }, Row::Unused(i)));
        }
    }
    if !q.unused.used.is_empty() {
        let text = plural(q.unused.used.len(), mark("{n} definition is marked as used"), mark("{n} definitions are marked as used"));
        out.push((Line { dim: true, text: text.into(), buttons: vec![tr("Forget the Marks")], ..Default::default() }, Row::ForgetUsed));
    }
    out
}

/// The definition `name` in `text`: its range, when the text still has it.
fn definition(text: &str, u: &Unused) -> Option<std::ops::Range<usize>> {
    let facts = Facts::read(text)?;
    let i = (0..facts.defs.len()).filter(|&i| facts.qualified(i) == u.name).min_by_key(|&i| facts.defs[i].line.abs_diff(u.line))?;
    Some(facts.defs[i].range.clone())
}

/// Whether the assignment `name = value` can go without a trace: it names one thing and its
/// value calls nothing.
fn plain_assignment(text: &str, u: &Unused) -> Option<std::ops::Range<usize>> {
    let tree = parse(text)?;
    let facts = Facts::of(&tree, text);
    let d = facts.defs.iter().enumerate().filter(|(i, d)| matches!(d.kind, Kind::Variable | Kind::Attribute) && facts.qualified(*i) == u.name);
    let range = d.min_by_key(|(_, d)| d.line.abs_diff(u.line))?.1.range.clone();
    let mut node = tree.root_node().descendant_for_byte_range(range.start, range.end)?;
    while node.kind() != "expression_statement" {
        node = node.parent()?;
    }
    let assignment = node.named_child(0).filter(|n| n.kind() == "assignment" && node.named_child_count() == 1)?;
    let one = assignment.child_by_field_name("left").is_some_and(|l| l.kind() == "identifier");
    let mut stack = vec![assignment];
    while let Some(n) = stack.pop() {
        // `a = b = 1`, a call, `await`, `x := 1`.
        if matches!(n.kind(), "call" | "await" | "yield" | "named_expression") || n.kind() == "assignment" && n != assignment {
            return None;
        }
        stack.extend((0..n.child_count()).filter_map(|i| n.child(i as _)));
    }
    // The only statement of a class or a function must stay.
    let alone = node.parent().is_some_and(|p| p.kind() == "block" && p.named_child_count() == 1);
    (one && !alone).then(|| node.byte_range())
}

impl Workspace {
    /// Button 0 of a row: Safe Delete, or for one without it the only button it has.
    pub(super) fn delete_unused(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(u) = self.quality.unused.items.get(i).cloned() else { return };
        if !deletable(&u) {
            return self.mark_used(i, cx);
        }
        if u.what == What::File {
            return self.start_file_op(FileOp::Delete(self.root.join(&u.rel)), cx);
        }
        let Some(ed) = self.open_finding(&u.rel, &u.name, u.line, u.col, window, cx) else { return };
        let text = ed.read(cx).text_string();
        if definition(&text, &u).is_none() {
            self.drop_unused(&u, cx);
            self.status = trf("'{name}' is not in {file} any more", &[("name", &u.name), ("file", &u.rel)]);
            return;
        }
        self.watch_deletion(&ed, u.clone(), cx);
        if u.what != What::Variable {
            window.focus(&gpui::Focusable::focus_handle(ed.read(cx), cx));
            return self.dispatch(Action::SafeDelete, window, cx);
        }
        match plain_assignment(&text, &u) {
            Some(range) => {
                let cut = syntax::signature::removal_range(&text, range);
                ed.update(cx, |e, cx| e.apply_byte_edits(vec![(cut, String::new())], cx));
                self.status = trf("Deleted variable '{name}': no usages", &[("name", &u.name)]);
            }
            None => self.show_toast(trf("'{name}': working its value out may do something, so delete the line by hand", &[("name", &u.name)]), false, cx),
        }
    }

    /// The row goes when the definition does. Safe Delete is one edit: the first change tells.
    fn watch_deletion(&mut self, ed: &Entity<crate::editor::Editor>, u: Unused, cx: &mut Context<Self>) {
        let version = ed.read(cx).buffer.version();
        let sub = cx.observe(ed, move |this: &mut Self, ed, cx| {
            let Some(w) = &this.quality.watch else { return };
            if ed.read(cx).buffer.version() == w.version {
                return;
            }
            this.quality.watch = None;
            if definition(&ed.read(cx).text_string(), &u).is_none() {
                this.drop_unused(&u, cx);
            }
        });
        self.quality.watch = Some(Watch { version, _sub: sub });
    }

    fn drop_unused(&mut self, u: &Unused, cx: &mut Context<Self>) {
        self.quality.unused.items.retain(|x| x != u);
        if self.quality.shown == Some(Report::Unused) {
            self.quality_rows(Report::Unused, cx);
        }
    }

    pub(super) fn mark_used(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(u) = self.quality.unused.items.get(i).cloned() else { return };
        self.quality.unused.used.insert(u.key());
        if let Err(e) = unused::save_baseline(&self.root, &self.quality.unused.used) {
            self.quality.unused.used.remove(&u.key());
            return self.show_toast(trf("Cannot save the mark: {error}", &[("error", &e.to_string())]), true, cx);
        }
        self.drop_unused(&u, cx);
    }

    pub(super) fn forget_used(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(e) = unused::save_baseline(&self.root, &HashSet::new()) {
            return self.show_toast(trf("Cannot save the mark: {error}", &[("error", &e.to_string())]), true, cx);
        }
        self.run_report(Report::Unused, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn variable(name: &str) -> Unused {
        Unused { rel: "a.py".into(), name: name.into(), what: What::Variable, line: 0, col: 0, range: 0..0, certainty: Certainty::Unused, note: String::new() }
    }

    #[test]
    fn only_plain_assignments_go() {
        let text = "A = 1\nB = make()\nC = D = 2\nE, F = 1, 2\nG: int = 3  # ж\nH = [x for x in range(3)]\nclass K:\n    only = 1\n";
        let gone = |n: &str| plain_assignment(text, &variable(n)).map(|r| &text[r]);
        assert_eq!(gone("A"), Some("A = 1"));
        assert_eq!(gone("G"), Some("G: int = 3"));
        for keep in ["B", "C", "D", "E", "F", "H", "K.only", "missing"] {
            assert_eq!(gone(keep), None, "{keep}");
        }
    }
}
