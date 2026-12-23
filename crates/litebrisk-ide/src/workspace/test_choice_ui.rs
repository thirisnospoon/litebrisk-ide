//! Run › Run Tests for Changes…: the tests that the uncommitted changes, or the branch
//! against the one it was made from, can affect (`quality::affected`), with the reason for
//! each; all of them when it cannot be sure. Also for Before Commit.

use super::problems_ui::Intent;
use super::quality_ui::Source;
use super::refactor_ui::plural;
use super::{PopupItem, PopupKind, Target, Workspace};
use git::{FileChange, FileStatus, Repo};
use gpui::{Context, Window};
use i18n::{mark, tr, trf};
use quality::affected::{self, Change, Selection};
use run::{RunConfig, RunKind};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Reasons shown in the list; more is only a number.
const MAX_DOUBTS: usize = 3;

/// The changes to look at.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) enum Against {
    /// The uncommitted ones; without any, the branch.
    #[default]
    Any,
    Uncommitted,
    Branch,
    /// These uncommitted files of the repository: the ones being committed.
    Files(Vec<String>),
}

pub(super) struct Choice {
    pub selection: Selection,
    changed: usize,
    /// The branch the changes are counted from; `None`: the last commit.
    base: Option<String>,
    /// A branch to compare with instead.
    other: Option<String>,
}

/// What a row of the list does.
#[derive(Clone)]
pub(super) enum Pick {
    /// Pytest targets; none is every test.
    Run(Vec<String>),
    Against(Against),
}

/// The files that differ from `rev`, as they were and as they are.
fn changes(s: &Source, repo: &Repo, rev: &str, files: Vec<FileChange>) -> Vec<Change> {
    let mut out = Vec::new();
    for f in files {
        let abs = repo.abs(&f.path);
        let Ok(rel) = abs.strip_prefix(&s.root) else { continue };
        let rel = rel.to_string_lossy().replace('\\', "/");
        let python = quality::project::is_python(&rel);
        // Only the text of code is looked at.
        let old_path = f.old_path.as_deref().unwrap_or(&f.path);
        let old = (python && f.status != FileStatus::Untracked).then(|| repo.file_at(rev, old_path).ok().flatten()).flatten();
        let new = if python { s.text(&rel) } else { abs.is_file().then(String::new) };
        // The file under its old name is gone.
        if let Some(rel) = f.old_path.as_deref().map(|p| repo.abs(p)).and_then(|p| Some(p.strip_prefix(&s.root).ok()?.to_string_lossy().replace('\\', "/"))) {
            out.push(Change { rel, old: old.clone(), new: None });
        }
        out.push(Change { rel, old, new });
    }
    out
}

fn choose(s: &Source, repo: &Repo, against: Against, python: Option<PathBuf>) -> Result<Choice, String> {
    let error = |e: git::GitError| e.to_string();
    let mut uncommitted = repo.status().map_err(error)?.changes;
    if let Against::Files(only) = &against {
        uncommitted.retain(|c| only.contains(&c.path));
    }
    let base = if matches!(against, Against::Files(_)) { None } else { repo.base_branch() };
    let use_base = against == Against::Branch || against == Against::Any && uncommitted.is_empty();
    let (rev, files, base, other) = match base {
        Some((name, commit)) if use_base => {
            let files = repo.changed_since(&commit).map_err(error)?;
            (commit, files, Some(name), None)
        }
        other => ("HEAD".to_string(), uncommitted, None, other.map(|b| b.0)),
    };
    let changes = changes(s, repo, &rev, files);
    let project = s.project()?;
    // The lines a run recorded are of the text it ran, as the last commit has it.
    let ran = match python {
        Some(python) if base.is_none() => {
            let lines: HashMap<String, HashSet<usize>> = changes.iter().filter(|c| c.old.is_some()).map(|c| (c.rel.clone(), affected::changed_lines(c))).collect();
            quality::contexts::tests_of(&python, &s.root, &run::coverage::data_file(&s.root), &lines, &s.cancel)
        }
        _ => HashSet::new(),
    };
    Ok(Choice { changed: changes.len(), selection: affected::select(project, &changes, &ran), base, other })
}

/// Why it is not sure, in one line.
fn doubts(s: &Selection) -> String {
    let mut shown = s.doubts.iter().take(MAX_DOUBTS).cloned().collect::<Vec<_>>().join("; ");
    if s.doubts.len() > MAX_DOUBTS {
        shown += &format!("; {}", trf("{n} more", &[("n", &(s.doubts.len() - MAX_DOUBTS).to_string())]));
    }
    shown
}

fn items(c: &Choice) -> Vec<PopupItem> {
    let s = &c.selection;
    let item = |label: String, detail: String, pick: Pick| PopupItem { label, detail, hint: String::new(), target: Target::Intention(Box::new(Intent::Tests(pick))) };
    let since = match &c.base {
        Some(b) => trf("since {branch}", &[("branch", b)]),
        None => tr("not committed yet").to_string(),
    };
    let changed = format!("{}, {since}", plural(c.changed, mark("{n} changed file"), mark("{n} changed files")));
    let count = [("n", s.count.to_string()), ("total", s.total.to_string())];
    let count = count.each_ref().map(|(k, v)| (*k, v.as_str()));
    let all = item(plural(s.total, mark("Run the only test"), mark("Run all {n} tests")), if s.doubts.is_empty() { String::new() } else { trf("not sure: {why}", &[("why", &doubts(s))]) }, Pick::Run(Vec::new()));
    let mut out = Vec::new();
    // A choice of all tests, or one too long for a command line, is a plain run.
    let targets = affected::targets(&s.tests).filter(|t| !t.is_empty() && s.count < s.total);
    match targets {
        Some(t) => {
            let chosen = item(trf("Run {n} of {total} tests", &count), changed, Pick::Run(t));
            // Not sure: all of them come first.
            if s.doubts.is_empty() {
                out.extend([chosen, all]);
            } else {
                out.extend([all, chosen]);
            }
        }
        None if s.count == 0 => {
            let none = if c.changed == 0 { tr("nothing has changed").to_string() } else { tr("no test uses what changed").into() };
            out.push(PopupItem { detail: if s.doubts.is_empty() { none } else { all.detail.clone() }, ..all });
        }
        None => out.push(all),
    }
    if let Some(b) = &c.other {
        out.push(item(trf("All changes since {branch}", &[("branch", b)]), String::new(), Pick::Against(Against::Branch)));
    }
    if c.base.is_some() {
        out.push(item(tr("Only what is not committed yet").into(), String::new(), Pick::Against(Against::Uncommitted)));
    }
    out.extend(s.tests.iter().map(|t| item(t.node_id(), t.why.clone(), Pick::Run(vec![t.node_id()]))));
    out
}

impl Workspace {
    fn choose_tests(
        &mut self,
        against: Against,
        done: impl FnOnce(&mut Self, Result<Choice, String>, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let repo = self.git(cx).map(|g| g.repo.clone());
        // Reads the coverage data of the last run, which an SSH host does not leave here.
        let local = self.env.read(cx).ssh().is_none() && !platform::trust::restricted();
        let python = local.then(|| self.interpreter(cx).map(|i| i.path)).flatten();
        let work = move |s: &Source| match &repo {
            Some(repo) => choose(s, repo, against, python),
            None => Err(tr("Run Tests for Changes needs a Git repository: nothing else knows what changed").into()),
        };
        self.with_source(Arc::default(), work, done, window, cx);
    }

    /// Run › Run Tests for Changes….
    pub(super) fn tests_for_changes(&mut self, against: Against, window: &mut Window, cx: &mut Context<Self>) {
        // The project's Python reads the coverage data.
        if !self.require_trust(cx) {
            return;
        }
        self.status = tr("Looking for the tests your changes can affect…").into();
        let done = |this: &mut Self, res: Result<Choice, String>, _: &mut Window, cx: &mut Context<Self>| match res {
            Ok(c) if c.selection.total == 0 => this.show_toast(tr("The project has no tests").into(), false, cx),
            Ok(c) => {
                this.status.clear();
                this.problems.intents = items(&c);
                this.problems.intents_title = Some(tr("Tests for the Changes"));
                this.open_popup(PopupKind::Intentions);
            }
            Err(e) => this.show_toast(e, true, cx),
        };
        self.choose_tests(against, done, window, cx);
        cx.notify();
    }

    pub(super) fn pick_tests(&mut self, pick: Pick, window: &mut Window, cx: &mut Context<Self>) {
        match pick {
            Pick::Against(a) => self.tests_for_changes(a, window, cx),
            Pick::Run(targets) => {
                let cfg = self.changes_config(&targets, cx);
                self.run_config(cfg, window, cx);
            }
        }
    }

    /// The configuration that runs `targets` (every test without any) from the project's root.
    fn changes_config(&self, targets: &[String], cx: &gpui::App) -> RunConfig {
        let kind = match self.default_test_kind(cx) {
            RunKind::Unittest => RunKind::Unittest,
            _ => RunKind::Pytest,
        };
        changes_config(&self.root, targets, kind)
    }

    /// Before Commit: the tests of the committed `files`; `None` when nothing needs to run.
    pub(super) fn commit_tests(
        &mut self,
        files: Vec<String>,
        done: impl FnOnce(&mut Self, Result<Option<RunConfig>, String>, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let chosen = |this: &mut Self, res: Result<Choice, String>, window: &mut Window, cx: &mut Context<Self>| {
            let cfg = res.map(|c| {
                let s = &c.selection;
                let sure = s.doubts.is_empty();
                (s.total > 0 && !(sure && s.count == 0)).then(|| {
                    let some = affected::targets(&s.tests).filter(|_| sure && s.count < s.total);
                    this.changes_config(&some.unwrap_or_default(), cx)
                })
            });
            done(this, cfg, window, cx);
        };
        self.choose_tests(Against::Files(files), chosen, window, cx);
    }
}

fn changes_config(root: &Path, targets: &[String], kind: RunKind) -> RunConfig {
    RunConfig {
        name: tr("Tests for Changes").into(),
        kind,
        target: targets.iter().map(|t| format!("\"{t}\"")).collect::<Vec<_>>().join(" "),
        working_directory: root.to_string_lossy().into_owned(),
        temporary: true,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quality::affected::Chosen;

    fn choice(count: usize, total: usize, doubts: &[&str]) -> Choice {
        let tests = (0..count).map(|i| Chosen { rel: "tests/test_a.py".into(), scope: vec![format!("test_{i}")], why: "uses x".into() }).collect();
        let selection = Selection { tests, count, total, doubts: doubts.iter().map(|d| d.to_string()).collect() };
        Choice { selection, changed: 2, base: None, other: Some("main".into()) }
    }

    fn labels(c: &Choice) -> Vec<String> {
        items(c).into_iter().map(|i| i.label).collect()
    }

    #[test]
    fn all_tests_come_first_when_it_is_not_sure() {
        assert_eq!(labels(&choice(1, 9, &[])), ["Run 1 of 9 tests", "Run all 9 tests", "All changes since main", "tests/test_a.py::test_0"]);
        let c = choice(1, 9, &["a", "b", "c", "d"]);
        assert_eq!(labels(&c)[..2], ["Run all 9 tests", "Run 1 of 9 tests"]);
        assert_eq!(items(&c)[0].detail, "not sure: a; b; c; 1 more");
        assert_eq!(labels(&choice(0, 9, &[])), ["Run all 9 tests", "All changes since main"]);
        assert_eq!(items(&choice(0, 9, &[]))[0].detail, "no test uses what changed");
        assert_eq!(labels(&choice(2, 2, &[]))[..2], ["Run all 2 tests", "All changes since main"]);
    }

    #[test]
    fn the_command_of_a_choice() {
        let root = std::env::temp_dir();
        let cfg = changes_config(&root, &["tests/a b.py::test_x".into(), "t.py".into()], RunKind::Pytest);
        let cmd = run::build(&root, &cfg, Path::new("python"));
        assert_eq!(cmd.args, ["-m", "pytest", "tests/a b.py::test_x", "t.py"]);
        assert_eq!(cmd.cwd, root);
        assert_eq!(run::build(&root, &changes_config(&root, &[], RunKind::Pytest), Path::new("python")).args, ["-m", "pytest"]);
    }
}
