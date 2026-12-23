//! What runs say outside their tab: the mark of a commit in the Git log and of HEAD beside
//! the branch, the last result of a workflow in its file's gutter, and one notice when the
//! runs of a push made here have ended. Read only in projects where the Actions tab was used.

use super::actions::{now, run_summary, state_icon, state_look, tip};
use super::{Cmd, HubTab};
use crate::editor::run_marks::WORKFLOW;
use crate::editor::Editor;
use crate::theme::Theme;
use crate::workspace::menu_ui::Entry;
use crate::workspace::Workspace;
use git::github::ago;
use gpui::prelude::*;
use gpui::{div, AnyElement, Context, Entity, Pixels, Point, Window};
use hub::poll::{self, Budget};
use hub::runs::{Run, RunQuery, State};
use i18n::{mark, tr, trf};
use run::TestStatus;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Its presence in the project's state folder: the Actions tab was used here.
const USED: &str = "actions-used";
/// The marks are read again no sooner than this.
const REST: Duration = Duration::from_secs(60);
/// A push is followed at this pace, and not for ever.
const FOLLOW: Duration = Duration::from_secs(15);
const FOLLOW_MAX: Duration = Duration::from_secs(3 * 3600);
/// No run by then: the push started none.
const NO_RUNS: Duration = Duration::from_secs(120);

/// The runs of a commit as one state.
#[derive(Clone, Debug)]
pub(super) struct CommitMark {
    state: State,
    /// The run to open.
    run: u64,
    text: String,
}

#[derive(Default)]
pub(super) struct Marks {
    commits: HashMap<String, CommitMark>,
    /// The newest run of each workflow file on the current branch, else on any.
    workflows: HashMap<String, Run>,
    used: Option<bool>,
    read: Option<Instant>,
    /// Of the push that is followed: a newer push takes over.
    follow: u64,
}

/// The newest run of each workflow, for every commit.
fn by_commit(runs: &[Run]) -> HashMap<String, CommitMark> {
    let mut of: HashMap<&str, HashMap<u64, &Run>> = HashMap::new();
    for r in runs {
        let last = of.entry(&r.sha).or_default().entry(r.workflow).or_insert(r);
        if (r.number, r.attempt) > (last.number, last.attempt) {
            *last = r;
        }
    }
    of.into_iter()
        .map(|(sha, runs)| {
            let state = State::of_all(runs.values().map(|r| r.state));
            let mut runs: Vec<&Run> = runs.into_values().collect();
            runs.sort_by_key(|r| (r.state != state, r.workflow));
            let text = runs.iter().map(|r| format!("{}: {}", r.workflow_name, tr(r.state.label()))).collect::<Vec<_>>().join("\n");
            (sha.to_string(), CommitMark { state, run: runs[0].id, text })
        })
        .collect()
}

fn status(s: State) -> Option<TestStatus> {
    match s {
        State::Success => Some(TestStatus::Passed),
        State::Failure | State::TimedOut => Some(TestStatus::Failed),
        _ => None,
    }
}

impl Workspace {
    /// The Actions tab was opened: from now on the project's marks are read.
    pub(super) fn use_marks(&mut self) {
        if self.hub.marks.used != Some(true) {
            self.hub.marks.used = Some(true);
            let written = project::create_state_dir(&self.root).and_then(|()| std::fs::write(project::state_file(&self.root, USED), ""));
            if let Err(e) = written {
                eprintln!("actions: cannot remember that they are used: {e}");
            }
        }
    }

    fn marks_on(&mut self) -> bool {
        let root = &self.root;
        settings::actions() && self.pulls.on_github() && *self.hub.marks.used.get_or_insert_with(|| project::state_file(root, USED).is_file())
    }

    /// Git was read again, or a workflow's file was opened: the marks too, unless they are fresh.
    pub(in crate::workspace) fn refresh_marks(&mut self, cx: &mut Context<Self>) {
        let branch = self.git(cx).and_then(|g| g.status.branch.clone());
        if let (Some(m), Some(b)) = (self.hub.actions.clone(), branch) {
            m.update(cx, |m, cx| m.set_branch(b, cx));
        }
        if !self.marks_on() || self.hub.marks.read.is_some_and(|t| t.elapsed() < REST) {
            return;
        }
        let Some(service) = self.hub_service() else { return };
        self.hub.marks.read = Some(Instant::now());
        let task = cx.background_executor().spawn(async move { service.runs(&RunQuery::default(), 1, None) });
        cx.spawn(async move |this, cx| {
            // Without an answer there are no marks; the tab says why when it is opened.
            let Ok(runs) = task.await else { return };
            let _ = this.update(cx, |this, cx| this.saw_runs(&runs.value.unwrap_or_default(), cx));
        })
        .detach();
    }

    pub(super) fn saw_runs(&mut self, runs: &[Run], cx: &mut Context<Self>) {
        let branch = self.git(cx).and_then(|g| g.status.branch.clone()).unwrap_or_default();
        let m = &mut self.hub.marks;
        m.commits.extend(by_commit(runs));
        for r in runs.iter().filter(|r| !r.path.is_empty()) {
            let rank = |r: &Run| (r.branch == branch, r.number, r.attempt);
            match m.workflows.get_mut(&r.path) {
                Some(last) if rank(r) < rank(last) => {}
                Some(last) => *last = r.clone(),
                None => {
                    m.workflows.insert(r.path.clone(), r.clone());
                }
            }
        }
        let eds: Vec<_> = self.editors().filter(|e| e.read(cx).is_workflow()).cloned().collect();
        for ed in eds {
            self.push_test_results(&ed, cx);
        }
        cx.notify();
    }

    pub(in crate::workspace) fn push_workflow_mark(&self, ed: &Entity<Editor>, path: &Path, cx: &mut Context<Self>) {
        let Some(last) = hub::workflow::of_path(path).and_then(|rel| self.hub.marks.workflows.get(&rel)) else { return };
        let results = status(last.state).map(|s| (WORKFLOW.to_string(), s)).into_iter().collect();
        ed.update(cx, |e, cx| {
            e.set_test_results(results);
            cx.notify();
        });
    }

    /// The menu of a workflow's mark: its last run, its runs, a new one.
    pub(in crate::workspace) fn workflow_mark_menu(&mut self, path: &Path, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(rel) = hub::workflow::of_path(path) else { return };
        let last = self.hub.marks.workflows.get(&rel).cloned();
        let github = self.pulls.on_github();
        let item = |label: String, enabled: bool, run: super::super::menu_ui::MenuFn| Entry::Item { label, shortcut: String::new(), enabled, run };
        let mut entries = Vec::new();
        if let Some(r) = &last {
            let (id, args) = (r.id, [("state", tr(r.state.label()).to_string()), ("n", r.number.to_string()), ("ago", ago(&r.created, now()))]);
            let args: Vec<(&str, &str)> = args.iter().map(|(k, v)| (*k, v.as_str())).collect();
            entries.push(item(trf("Last Run: {state}, #{n}, {ago}", &args), true, Rc::new(move |this, w, cx| this.open_run(id, w, cx))));
        }
        let show = rel.clone();
        entries.push(item(tr("Show Runs").into(), github, Rc::new(move |this, w, cx| this.with_workflow(&show, w, cx, |id| Cmd::Workflow(Some(id))))));
        entries.push(item(tr("Run Workflow…").into(), github, Rc::new(move |this, w, cx| this.with_workflow(&rel, w, cx, Cmd::OpenForm))));
        self.open_menu(at, entries, cx);
    }

    /// Opens the Actions tab and does `cmd` with the id of the workflow at `rel`, which may
    /// have to be read first.
    fn with_workflow(&mut self, rel: &str, window: &mut Window, cx: &mut Context<Self>, cmd: fn(u64) -> Cmd) {
        self.show_hub(HubTab::Actions, window, cx);
        let (Some(service), rel) = (self.hub_service(), rel.to_string()) else { return };
        let model = self.actions_model(window, cx);
        let task = cx.background_executor().spawn(async move { service.workflows() });
        cx.spawn_in(window, async move |this, cx| {
            let found = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let all = match found {
                    Ok(all) => all,
                    Err(e) => return this.show_toast(e.text, true, cx),
                };
                let Some(id) = all.iter().find(|w| w.path == rel).map(|w| w.id) else {
                    return this.show_toast(tr("GitHub does not know this workflow yet: push its file first").into(), true, cx);
                };
                model.update(cx, |m, cx| {
                    m.workflows = all;
                    m.run_cmd(cmd(id), window, cx);
                });
            });
        })
        .detach();
    }

    pub(in crate::workspace) fn open_run(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.show_hub(HubTab::Actions, window, cx);
        self.actions_model(window, cx).update(cx, |m, cx| m.show_run(id, cx));
    }

    /// The mark of a commit, for a row of the Git log or beside the branch.
    pub(in crate::workspace) fn commit_mark(&self, id: impl Into<gpui::ElementId>, sha: &str, cx: &Context<Self>) -> Option<AnyElement> {
        let m = self.hub.marks.commits.get(sha).filter(|_| settings::actions())?;
        let run = m.run;
        let icon = match m.state {
            // Many rows: only the branch's own mark turns.
            State::Running => crate::icons::ui_icon(state_look(State::Running).0, 13., state_look(State::Running).1).into_any_element(),
            s => state_icon("commit-mark", s, 13.),
        };
        Some(
            div()
                .id(id)
                .flex_none()
                .px(gpui::px(3.))
                .rounded(gpui::px(3.))
                .cursor_pointer()
                .hover(|s| s.bg(Theme::press()))
                .child(icon)
                .tooltip(tip(m.text.clone()))
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.open_run(run, window, cx);
                }))
                .into_any_element(),
        )
    }

    /// The mark of HEAD, beside the branch widget.
    pub(in crate::workspace) fn branch_mark(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let head = self.git(cx)?.status.head.clone()?;
        self.commit_mark("tb-branch-run", &head, cx)
    }

    /// A push made here went through: say once how its runs ended.
    pub(in crate::workspace) fn follow_push(&mut self, sha: Option<String>, cx: &mut Context<Self>) {
        let Some(sha) = sha.filter(|_| self.marks_on()) else { return };
        let Some(service) = self.hub_service() else { return };
        self.hub.marks.follow += 1;
        let gen = self.hub.marks.follow;
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let started = Instant::now();
            let (mut failures, mut budget) = (0, Budget::default());
            while started.elapsed() < FOLLOW_MAX {
                bg.timer(poll::next(true, failures, budget, now()).max(FOLLOW)).await;
                if !this.update(cx, |this, _| this.hub.marks.follow == gen).unwrap_or(false) {
                    return;
                }
                let (service, query) = (service.clone(), RunQuery { sha: Some(sha.clone()), ..RunQuery::default() });
                let runs = match bg.spawn(async move { service.runs(&query, 1, None) }).await {
                    Ok(f) => {
                        (failures, budget) = (0, f.budget);
                        f.value.unwrap_or_default()
                    }
                    Err(e) => {
                        (failures, budget) = (failures + 1, e.budget);
                        continue;
                    }
                };
                if runs.is_empty() && started.elapsed() > NO_RUNS {
                    return;
                }
                let ended = !runs.is_empty() && runs.iter().all(|r| !r.state.active());
                let _ = this.update(cx, |this, cx| {
                    this.saw_runs(&runs, cx);
                    if ended {
                        let (text, failed) = push_result(&runs);
                        this.show_toast(text, failed, cx);
                    }
                });
                if ended {
                    return;
                }
            }
        })
        .detach();
    }
}

/// The one notice about a push: what failed, else that all is well.
fn push_result(runs: &[Run]) -> (String, bool) {
    let failed: Vec<&Run> = runs.iter().filter(|r| r.state.failed()).collect();
    match (failed.as_slice(), runs) {
        ([one], _) => (run_summary(one), true),
        ([], [one]) => (run_summary(one), false),
        ([], _) => (trf("All {n} workflows of the push have ended", &[("n", &runs.len().to_string())]), false),
        (many, _) => (trf(mark("Failed: {names}"), &[("names", &many.iter().map(|r| r.workflow_name.as_str()).collect::<Vec<_>>().join(", "))]), true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(id: u64, workflow: u64, number: u64, state: State) -> Run {
        Run { id, workflow, number, attempt: 1, sha: "abc".into(), workflow_name: format!("w{workflow}"), state, ..Run::default() }
    }

    #[test]
    fn the_newest_run_of_each_workflow_counts() {
        let runs = [run(1, 1, 5, State::Failure), run(2, 1, 6, State::Success), run(3, 2, 1, State::Success)];
        assert_eq!(by_commit(&runs)["abc"].state, State::Success);
        let runs = [run(1, 1, 6, State::Success), run(3, 2, 1, State::Failure)];
        let m = &by_commit(&runs)["abc"];
        assert_eq!((m.state, m.run, m.text.lines().count()), (State::Failure, 3, 2));
        assert!(by_commit(&[]).is_empty());
    }

    #[test]
    fn one_notice_a_push() {
        let ok = [run(1, 1, 5, State::Success), run(2, 2, 6, State::Skipped)];
        assert!(!push_result(&ok).1);
        assert!(push_result(&[run(1, 1, 5, State::Failure), ok[0].clone()]).0.contains("w1"));
        let two = push_result(&[run(1, 1, 5, State::Failure), run(2, 2, 6, State::TimedOut)]);
        assert!(two.1 && two.0.contains("w1, w2"));
    }
}
