//! Inspect Code › Newer Python: what moving the project to a chosen Python version changes.
//! ruff's `UP` rules rewrite old syntax, each kind on its own switch and with a preview of
//! every file as a diff; what the version has no more, or will lose, is listed for the hand.

use super::{Quality, Report, Row, Source, State};
use crate::diff_view::DiffView;
use crate::ui_kit;
use crate::workspace::refactor_ui::plural;
use crate::workspace::report_list::Line;
use crate::workspace::Workspace;
use gpui::prelude::*;
use gpui::{AnyElement, Context, Window};
use i18n::{mark, tr, trf};
use lint::Diagnostic;
use quality::upgrade::{self, Loss, Lost, Minor};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// What a rewrite does to the program.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Effect {
    Same,
    MayChange,
    /// ruff has no fix for it.
    ByHand,
}

impl Effect {
    const ALL: [Effect; 3] = [Effect::Same, Effect::MayChange, Effect::ByHand];

    fn title(self) -> &'static str {
        match self {
            Effect::Same => mark("Newer ways to write the same"),
            Effect::MayChange => mark("Rewrites that may change what the code does"),
            Effect::ByHand => mark("To rewrite by hand"),
        }
    }
}

/// All places one rule rewrites.
pub(super) struct Group {
    code: String,
    effect: Effect,
    message: String,
    /// File, line and column.
    places: Vec<(String, usize, usize)>,
    on: bool,
}

impl Group {
    pub(super) fn key(&self) -> String {
        format!("{} {:?}", self.code, self.effect)
    }

    fn files(&self) -> BTreeSet<&str> {
        self.places.iter().map(|p| p.0.as_str()).collect()
    }
}

/// What the user chose, kept when the report is worked out again.
#[derive(Clone, Default)]
pub(super) struct Choice {
    target: Option<Minor>,
    /// Also raise `requires-python`.
    raise: bool,
    /// The groups that are not as they start: a rewrite that keeps the behavior is on.
    flipped: HashSet<String>,
}

#[derive(Default)]
pub(super) struct Found {
    choice: Choice,
    /// The oldest version `pyproject.toml` allows.
    needs: Option<Minor>,
    pub groups: Vec<Group>,
    lost: Vec<Lost>,
}

impl Found {
    pub(super) fn choice(&self) -> Choice {
        self.choice.clone()
    }

    pub(super) fn toggle(&mut self, i: usize) {
        let Some(g) = self.groups.get_mut(i) else { return };
        g.on = !g.on;
        let key = g.key();
        if !self.choice.flipped.remove(&key) {
            self.choice.flipped.insert(key);
        }
    }

    fn files(&self) -> BTreeSet<&str> {
        self.groups.iter().filter(|g| g.on).flat_map(Group::files).collect()
    }

    fn plan(&self) -> Option<Plan> {
        let codes = |e: Effect| self.groups.iter().filter(|g| g.on && g.effect == e).map(|g| g.code.clone()).collect();
        Some(Plan { target: self.choice.target?, same: codes(Effect::Same), may_change: codes(Effect::MayChange) })
    }
}

/// The chosen rules, for ruff.
struct Plan {
    target: Minor,
    same: Vec<String>,
    may_change: Vec<String>,
}

impl Plan {
    /// The file's text with the chosen rewrites, and without the imports they left unused.
    fn rewrite(&self, ruff: &Path, root: &Path, file: &Path, text: &str) -> Result<String, String> {
        let mut out = text.to_string();
        for (codes, may_change) in [(&self.same, false), (&self.may_change, true)] {
            if !codes.is_empty() {
                let codes: Vec<&str> = codes.iter().map(String::as_str).collect();
                out = lint::fix_upgrade(ruff, root, file, &out, self.target, &codes, may_change)?;
            }
        }
        // An import that was unused before is not this command's to remove.
        if out != text && lint::fix_all(ruff, root, file, text, Some("F401"), &Default::default())? == text {
            out = lint::fix_all(ruff, root, file, &out, Some("F401"), &Default::default())?;
        }
        Ok(out)
    }
}

fn group(root: &Path, diags: Vec<Diagnostic>, flipped: &HashSet<String>) -> Vec<Group> {
    let mut groups: BTreeMap<(Effect, String), Group> = BTreeMap::new();
    for d in diags {
        let effect = match &d.fix {
            Some(f) if f.safe => Effect::Same,
            Some(_) => Effect::MayChange,
            None => Effect::ByHand,
        };
        let g = groups.entry((effect, d.code.clone())).or_insert_with(|| {
            let mut g = Group { code: d.code.clone(), effect, message: d.message.clone(), places: Vec::new(), on: false };
            g.on = effect != Effect::ByHand && (effect == Effect::Same) != flipped.contains(&g.key());
            g
        });
        g.places.push((run::relativize(root, &d.file), d.start.line, d.start.col));
    }
    groups.into_values().collect()
}

pub(super) fn find(s: &Source, ruff: Option<PathBuf>, choice: Choice) -> Result<Found, String> {
    let target = choice.target.unwrap_or(*upgrade::TARGETS.end());
    let project = s.project()?;
    let lost = upgrade::lost(&project, target, |rel| s.text(rel));
    let needs = std::fs::read_to_string(s.root.join("pyproject.toml")).ok().and_then(|t| upgrade::needs(&t));
    // Without ruff the rest of the report still helps.
    let mut diags = match &ruff {
        Some(r) => lint::check_upgrade(r, &s.root, target).map_err(|e| format!("ruff: {e}"))?,
        None => Vec::new(),
    };
    let known: HashSet<&str> = s.files.iter().map(String::as_str).collect();
    diags.retain(|d| known.contains(run::relativize(&s.root, &d.file).as_str()));
    let groups = group(&s.root, diags, &choice.flipped);
    Ok(Found { needs, groups, lost, choice: Choice { target: Some(target), ..choice } })
}

pub(super) fn summary(q: &Quality) -> String {
    let f = &q.upgrade;
    if !matches!(q.states.get(&Report::Upgrade), Some(State::Ready)) {
        return String::new();
    }
    let files = plural(f.files().len(), mark("{n} file will change"), mark("{n} files will change"));
    match f.needs {
        Some(n) => format!("{files}  ·  {}", trf("the project allows Python 3.{n}", &[("n", &n.to_string())])),
        None => files,
    }
}

pub(super) fn rows(q: &Quality) -> Vec<(Line, Row)> {
    let f = &q.upgrade;
    let mut out = Vec::new();
    let heading = |out: &mut Vec<(Line, Row)>, title: String, n: usize| {
        let open = q.open(Report::Upgrade, &title, true);
        out.push((Line { open: Some(open), heading: true, text: title.into(), note: n.to_string().into(), ..Default::default() }, Row::Group));
        open
    };
    let version = f.choice.target.unwrap_or_default().to_string();
    let lost = [
        (Loss::Module, trf("Modules Python 3.{n} does not have", &[("n", &version)])),
        (Loss::Name, trf("Names Python 3.{n} does not have", &[("n", &version)])),
        (Loss::Deprecated, tr("Deprecated: they work, but will go").to_string()),
    ];
    for (loss, title) in lost {
        let items: Vec<&Lost> = f.lost.iter().filter(|l| l.loss == loss).collect();
        if items.is_empty() || !heading(&mut out, title, items.len()) {
            continue;
        }
        for l in items {
            let place = format!("{}:{}", l.rel, l.line + 1);
            let note = if l.guarded { format!("{place}  ·  {}", tr("in a try or an if: may be ready for it")) } else { place };
            out.push((Line { depth: 1, dim: l.guarded, text: l.message.clone().into(), note: note.into(), ..Default::default() }, Row::Place { rel: l.rel.clone(), line: l.line, col: l.col }));
        }
    }
    for effect in Effect::ALL {
        let items: Vec<usize> = (0..f.groups.len()).filter(|&i| f.groups[i].effect == effect).collect();
        if items.is_empty() || !heading(&mut out, tr(effect.title()).to_string(), items.len()) {
            continue;
        }
        for i in items {
            let g = &f.groups[i];
            let open = q.open(Report::Upgrade, &g.key(), false);
            let places = plural(g.places.len(), mark("{n} place"), mark("{n} places"));
            let note = format!("{}  ·  {places}, {}", g.code, plural(g.files().len(), mark("{n} file"), mark("{n} files")));
            let checked = (effect != Effect::ByHand).then_some(g.on);
            out.push((Line { depth: 1, open: Some(open), checked, text: g.message.clone().into(), note: note.into(), ..Default::default() }, Row::Rewrites(i)));
            for (rel, line, col) in g.places.iter().filter(|_| open) {
                out.push((Line { depth: 2, dim: true, text: format!("{rel}:{}", line + 1).into(), ..Default::default() }, Row::Place { rel: rel.clone(), line: *line, col: *col }));
            }
        }
    }
    let files = f.files();
    if !files.is_empty() && heading(&mut out, tr("Files that will change").into(), files.len()) {
        for rel in files {
            out.push((Line { depth: 1, text: rel.to_string().into(), buttons: vec![tr("Preview")], ..Default::default() }, Row::Rewritten(rel.to_string())));
        }
    }
    out
}

impl Workspace {
    pub(super) fn upgrade_controls(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let f = &self.quality.upgrade;
        let ready = matches!(self.quality.states.get(&Report::Upgrade), Some(State::Ready));
        let mut out: Vec<AnyElement> = upgrade::TARGETS
            .map(|v| {
                let pick = cx.listener(move |this, _, window, cx| {
                    this.quality.upgrade.choice.target = Some(v);
                    this.run_report(Report::Upgrade, window, cx);
                });
                ui_kit::chip(("upgrade-to", v as usize), format!("3.{v}"), f.choice.target == Some(v), false).on_click(pick).into_any_element()
            })
            .collect();
        // Raising the floor is only offered when it is below the version.
        if f.needs.zip(f.choice.target).is_some_and(|(n, t)| n < t) {
            let flip = cx.listener(|this, _, _, cx| {
                this.quality.upgrade.choice.raise = !this.quality.upgrade.choice.raise;
                cx.notify();
            });
            out.push(ui_kit::checkbox("upgrade-raise", f.choice.raise, false, tr("Raise requires-python"), "").on_click(flip).into_any_element());
        }
        let any = ready && (!f.files().is_empty() || f.choice.raise);
        let apply = ui_kit::button("upgrade-apply", tr("Apply"), any, true).when(any, |b| b.on_click(cx.listener(|this, _, window, cx| this.apply_upgrade(window, cx))));
        out.push(apply.into_any_element());
        out
    }

    /// The file as it is, and whether that is an open editor's text.
    fn raw_text(&self, path: &Path, cx: &gpui::App) -> Option<(String, bool)> {
        match self.editors().find(|e| e.read(cx).path.as_deref() == Some(path)) {
            Some(e) => Some((e.read(cx).text_string(), true)),
            None => Some((std::fs::read_to_string(path).ok()?, false)),
        }
    }

    pub(super) fn preview_upgrade(&mut self, rel: String, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(ruff), Some(plan)) = (self.ruff(cx), self.quality.upgrade.plan()) else { return };
        let (root, path) = (self.root.clone(), self.root.join(&rel));
        let Some((text, _)) = self.raw_text(&path, cx) else {
            return self.show_toast(trf("Cannot open {file}", &[("file", &rel)]), true, cx);
        };
        let file = path.clone();
        let task = cx.background_executor().spawn(async move {
            let before = text.replace("\r\n", "\n");
            plan.rewrite(&ruff, &root, &file, &before).map(|after| (plan.target, before, after))
        });
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| match res {
                Ok((target, before, after)) => {
                    let label = trf("For Python 3.{n}", &[("n", &target.to_string())]);
                    let title = format!("{} ({label})", rel.rsplit('/').next().unwrap_or(&rel));
                    let view = cx.new(|cx| DiffView::new(title, Some(path), tr("Now").into(), &before, label, &after, cx));
                    this.open_diff(view, window, cx);
                }
                Err(e) => this.show_toast(format!("ruff: {e}"), true, cx),
            });
        })
        .detach();
    }

    pub(in crate::workspace) fn apply_upgrade(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let f = &self.quality.upgrade;
        let Some(plan) = f.plan() else { return };
        let (target, raise) = (plan.target, f.choice.raise);
        let mut files: Vec<(PathBuf, String, bool)> = Vec::new();
        let mut unread = Vec::new();
        for rel in f.files() {
            let path = self.root.join(rel);
            match self.raw_text(&path, cx) {
                Some((text, open)) => files.push((path, text, open)),
                None => unread.push(rel.to_string()),
            }
        }
        let project = self.root.join("pyproject.toml");
        let project = raise.then(|| self.raw_text(&project, cx).map(|(t, open)| (project, t, open))).flatten();
        let ruff = self.ruff(cx);
        let root = self.root.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        if let Some(State::Running(old)) = self.quality.states.insert(Report::Upgrade, State::Running(cancel.clone())) {
            old.store(true, Ordering::Relaxed);
        }
        let stop = cancel.clone();
        let task = cx.background_executor().spawn(async move {
            let mut out: Vec<(PathBuf, String, String, bool)> = Vec::new();
            for (path, text, open) in files {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let Some(ruff) = &ruff else { break };
                match plan.rewrite(ruff, &root, &path, &text) {
                    Ok(new) if new != text => out.push((path, text, new, open)),
                    Ok(_) => {}
                    Err(e) => unread.push(format!("{}: {e}", run::relativize(&root, &path))),
                }
            }
            if let Some((path, text, open)) = project {
                match upgrade::raise(&text, target) {
                    Some(new) => out.push((path, text, new, open)),
                    None => unread.push(tr("requires-python was not found").into()),
                }
            }
            (out, unread)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (out, failed) = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // Cancelled: nothing was written.
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let wanted = out.len();
                let done = this.apply_ruff_outputs(out, cx);
                let mut msg = trf("Rewritten for Python 3.{version}: {files}", &[("version", &target.to_string()), ("files", &plural(done, mark("{n} file"), mark("{n} files")))]);
                if done < wanted {
                    msg = format!("{msg}. {}", plural(wanted - done, mark("{n} file changed meanwhile and was left alone"), mark("{n} files changed meanwhile and were left alone")));
                }
                if !failed.is_empty() {
                    msg = format!("{msg}. {}", trf("Not changed: {files}", &[("files", &failed.join("; "))]));
                }
                this.show_toast(msg, done < wanted || !failed.is_empty(), cx);
                this.run_report(Report::Upgrade, window, cx);
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lint::{Fix, Pos, Severity};

    #[test]
    fn rules_group_by_what_they_do() {
        let root = Path::new("proj");
        let diag = |file: &str, code: &str, safe: Option<bool>| Diagnostic {
            file: root.join(file),
            code: code.into(),
            message: format!("about {code}"),
            severity: Severity::Warning,
            start: Pos { line: 3, col: 1 },
            end: Pos { line: 3, col: 5 },
            fix: safe.map(|safe| Fix { message: String::new(), safe, edits: Vec::new() }),
            noqa_line: None,
        };
        let diags = vec![diag("b.py", "UP006", Some(true)), diag("a.py", "UP006", Some(false)), diag("a.py", "UP006", Some(true)), diag("a.py", "UP031", None), diag("c.py", "UP007", Some(true))];
        let flipped = HashSet::from(["UP007 Same".to_string(), "UP006 MayChange".to_string(), "UP031 ByHand".to_string()]);
        let mut f = Found { groups: group(root, diags, &flipped), choice: Choice { target: Some(13), flipped, ..Default::default() }, ..Default::default() };
        let seen: Vec<_> = f.groups.iter().map(|g| (g.key(), g.places.len(), g.on)).collect();
        assert_eq!(seen, [("UP006 Same".into(), 2, true), ("UP007 Same".into(), 1, false), ("UP006 MayChange".into(), 1, true), ("UP031 ByHand".into(), 1, false)]);
        assert_eq!(f.files().into_iter().collect::<Vec<_>>(), ["a.py", "b.py"]);
        f.toggle(1);
        f.toggle(2);
        let plan = f.plan().unwrap();
        assert_eq!((plan.same, plan.may_change), (vec!["UP006".to_string(), "UP007".into()], Vec::new()));
        assert!(f.choice.flipped.contains("UP031 ByHand") && f.choice.flipped.len() == 1);
    }
}
