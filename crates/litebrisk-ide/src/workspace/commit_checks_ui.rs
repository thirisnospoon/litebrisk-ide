//! Before Commit checks in the Commit window, the commit options (the gear by
//! Amend): Reformat code, Optimize imports, the search for keys and other things that should
//! not be committed (`crate::commit_guard`), Analyze code and Run tests, on the files being
//! committed. They run one after another in the background; a problem stops the commit with
//! a question (Review / Commit Anyway / Cancel). The repository's Git hooks run in the commit
//! itself (`git_hooks_ui`); a failed one asks the same way. The options are kept per project in
//! the project's state folder (`commit.json`) and read the first time the Commit window needs them.

use super::git_ui::{checkbox, CommitRequest};
use super::git_hooks_ui::{HooksHere, HooksRun};
use super::problems_ui::ProblemsTab;
use super::{BottomTool, Workspace};
use crate::commit_guard::{self, Finding};
use crate::theme::{ui_px, Theme};
use crate::ui_kit::OneLine as _;
use git::FileStatus;
use gpui::prelude::*;
use gpui::{div, px, Context, SharedString, Window};
use i18n::{mark, tr, trf};
use lint::{Diagnostic, Severity};
use project::CommitChecks;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// The checks' state in the Commit window (one per repository).
#[derive(Default)]
pub struct Checks {
    /// The saved options, once read.
    opts: Option<CommitChecks>,
    /// The options panel is shown.
    open: bool,
    /// The list of run configurations under Run tests is shown.
    picking: bool,
    /// A commit waiting for its checks.
    run: Option<Run>,
    /// Bumped per commit and on Cancel: a check that finishes for an older one is ignored.
    gen: u64,
    /// The options still to be written (the latest wins; writes run one at a time).
    pending_save: Arc<Mutex<Option<CommitChecks>>>,
    /// A commit whose hooks may be running.
    pub(super) hooks: Option<HooksRun>,
    /// The repository's hooks, read when the options are shown.
    pub(super) hooks_here: HooksHere,
    /// How many values and files are allowed for good, read with them.
    allowed: usize,
    /// What the hooks reported, while the Problems window may show it.
    reported: Vec<Diagnostic>,
}

struct Run {
    gen: u64,
    req: CommitRequest,
    stage: Stage,
}

/// What follows a check that is passed or ignored.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Next {
    Analyze,
    Tests,
    Commit,
    /// Again, without the hooks that stopped it.
    CommitWithoutHooks,
}

enum Stage {
    Fixing,
    Guarding,
    Analyzing,
    /// Looking for the tests the committed changes can affect.
    Choosing,
    /// Waiting for this run configuration to finish.
    Tests(String),
    /// A check found a problem; Commit Anyway goes on with `next`.
    Ask {
        text: String,
        review: Option<Review>,
        next: Next,
    },
}

enum Review {
    Problems(Vec<Diagnostic>),
    /// What the commit guard found, which can be allowed for good.
    Dangers(Vec<Finding>),
    /// Failed hooks, and whether they changed files, so that committing again may pass.
    Hooks { problems: Vec<Diagnostic>, changed: Vec<String> },
    RunWindow,
}

/// "2 errors and 1 warning in 2 files".
fn problems_summary(diags: &[Diagnostic]) -> String {
    let errors = diags.iter().filter(|d| d.severity == Severity::Error).count();
    let warnings = diags.len() - errors;
    let files = {
        let mut f: Vec<&Path> = diags.iter().map(|d| d.file.as_path()).collect();
        f.dedup();
        f.len()
    };
    let n = |k: usize, one: &str, many: &str| trf(if k == 1 { one } else { many }, &[("n", &k.to_string())]);
    let what = match (errors, warnings) {
        (0, w) => n(w, mark("{n} warning"), mark("{n} warnings")),
        (e, 0) => n(e, mark("{n} error"), mark("{n} errors")),
        (e, w) => trf(
            "{errors} and {warnings}",
            &[("errors", &n(e, mark("{n} error"), mark("{n} errors"))), ("warnings", &n(w, mark("{n} warning"), mark("{n} warnings")))],
        ),
    };
    trf("Code analysis found {what} in {files}", &[("what", &what), ("files", &n(files, mark("{n} file"), mark("{n} files")))])
}

/// "a.py:12: Looks like a key, token or password" for one, else how many of what where.
fn dangers_summary(found: &[Finding]) -> String {
    if let [f] = found {
        let at = f.line.map(|l| format!(":{}", l + 1)).unwrap_or_default();
        return trf("{file}: {problem}", &[("file", &format!("{}{at}", f.path)), ("problem", &f.message())]);
    }
    let files: std::collections::HashSet<&str> = found.iter().map(|f| f.path.as_str()).collect();
    let (n, k) = (found.len().to_string(), files.len().to_string());
    if files.len() == 1 {
        trf("{n} things in {file} that should not be committed", &[("n", &n), ("file", &found[0].path)])
    } else {
        trf("{n} things in {k} files that should not be committed", &[("n", &n), ("k", &k)])
    }
}

fn is_python(rel: &str) -> bool {
    rel.ends_with(".py") || rel.ends_with(".pyi")
}

impl Workspace {
    fn checks_do<R>(&self, cx: &mut gpui::App, f: impl FnOnce(&mut Checks) -> R) -> Option<R> {
        self.git_mut(cx).map(|mut g| f(&mut g.checks))
    }

    /// The options, read from disk the first time.
    pub(super) fn commit_options(&mut self, cx: &mut gpui::App) -> CommitChecks {
        let root = self.root.clone();
        self.checks_do(cx, |c| c.opts.get_or_insert_with(|| CommitChecks::load(&root)).clone()).unwrap_or_default()
    }

    pub(super) fn set_commit_option(&mut self, f: impl FnOnce(&mut CommitChecks), cx: &mut Context<Self>) {
        let root = self.root.clone();
        let Some((opts, pending)) = self.checks_do(cx, |c| {
            let o = c.opts.get_or_insert_with(|| CommitChecks::load(&root));
            f(o);
            (o.clone(), c.pending_save.clone())
        }) else {
            return;
        };
        *pending.lock().unwrap_or_else(|e| e.into_inner()) = Some(opts);
        let task = cx.background_executor().spawn(async move {
            let mut p = pending.lock().unwrap_or_else(|e| e.into_inner());
            p.take().map_or(Ok(()), |o| o.save(&root))
        });
        cx.spawn(async move |this, cx| {
            if let Err(e) = task.await {
                let _ = this.update(cx, |this, cx| this.show_toast(trf("Cannot save the commit options: {e}", &[("e", &e.to_string())]), true, cx));
            }
        })
        .detach();
        cx.notify();
    }

    pub(super) fn commit_checks_running(&self, cx: &gpui::App) -> bool {
        self.git(cx).is_some_and(|g| g.checks.run.is_some())
    }

    /// Start the enabled checks for `req`; it is handed back when there are none.
    pub(super) fn start_commit_checks(&mut self, req: CommitRequest, window: &mut Window, cx: &mut Context<Self>) -> Option<CommitRequest> {
        if !self.commit_options(cx).any() {
            return Some(req);
        }
        let gen = self.checks_do(cx, move |c| {
            c.gen += 1;
            c.picking = false;
            c.run = Some(Run { gen: c.gen, req, stage: Stage::Fixing });
            c.gen
        })?;
        self.checks_fix(gen, window, cx);
        None
    }

    fn checks_stage(&mut self, gen: u64, stage: Stage, cx: &mut Context<Self>) -> bool {
        let ok = self
            .checks_do(cx, |c| match c.run.as_mut().filter(|r| r.gen == gen) {
                Some(r) => {
                    r.stage = stage;
                    true
                }
                None => false,
            })
            .unwrap_or(false);
        cx.notify();
        ok
    }

    /// The Python files of the commit that exist on disk; `whole`: only the ones committed
    /// whole (reformatting a partly committed file would change what was chosen).
    fn checked_files(&self, gen: u64, whole: bool, cx: &gpui::App) -> Option<Vec<PathBuf>> {
        let g = self.git(cx)?;
        let r = g.checks.run.as_ref().filter(|r| r.gen == gen)?;
        Some(
            r.req
                .files
                .iter()
                .filter(|c| c.status != FileStatus::Deleted && is_python(&c.path))
                .filter(|c| !whole || !r.req.partial.iter().any(|p| p.0 == c.path))
                .map(|c| g.repo.abs(&c.path))
                .collect(),
        )
    }

    /// Optimize imports, then reformat (as Actions on Save does), in the background.
    fn checks_fix(&mut self, gen: u64, window: &mut Window, cx: &mut Context<Self>) {
        let opts = self.commit_options(cx);
        let files = self.checked_files(gen, true, cx).unwrap_or_default();
        if !(opts.reformat || opts.optimize_imports) || files.is_empty() {
            return self.checks_guard(gen, window, cx);
        }
        let Some(ruff) = self.ruff(cx) else {
            self.show_toast(tr("ruff not found: Reformat code and Optimize imports were skipped (pip install ruff)").into(), true, cx);
            return self.checks_guard(gen, window, cx);
        };
        self.status = tr("Before commit: reformatting…").into();
        let open: HashMap<PathBuf, String> = self.editors().filter_map(|e| Some((e.read(cx).path.clone()?, e.read(cx).text_string()))).collect();
        let root = self.root.clone();
        let task = cx.background_executor().spawn(async move {
            files
                .into_iter()
                .filter_map(|f| {
                    let (text, is_open) = match open.get(&f) {
                        Some(t) => (t.clone(), true),
                        None => (std::fs::read_to_string(&f).ok()?, false),
                    };
                    let mut out = text.clone();
                    if opts.optimize_imports {
                        out = lint::optimize_imports(&ruff, &root, &f, &out).ok().filter(|o| !o.is_empty()).unwrap_or(out);
                    }
                    if opts.reformat {
                        out = lint::format_text(&ruff, &root, &f, &out, None).ok().filter(|o| !o.is_empty()).unwrap_or(out);
                    }
                    (out != text).then_some((f, text, out, is_open))
                })
                .collect::<Vec<_>>()
        });
        cx.spawn_in(window, async move |this, cx| {
            let changed = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if !this.checks_stage(gen, Stage::Fixing, cx) {
                    return;
                }
                if !changed.is_empty() {
                    this.apply_ruff_outputs(changed, cx);
                    // The commit reads the files from disk.
                    this.save_all(cx);
                }
                this.checks_guard(gen, window, cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// Keys, private files, conflict markers and big files among what the commit adds.
    fn checks_guard(&mut self, gen: u64, window: &mut Window, cx: &mut Context<Self>) {
        let opts = self.commit_options(cx);
        let job = self.git(cx).and_then(|g| {
            let r = g.checks.run.as_ref().filter(|r| r.gen == gen)?;
            Some((g.repo.clone(), r.req.files.clone(), r.req.partial.clone()))
        });
        let Some((repo, files, partial)) = job.filter(|j| opts.guard && !j.1.is_empty()) else {
            return self.checks_analyze(gen, window, cx);
        };
        if !self.checks_stage(gen, Stage::Guarding, cx) {
            return;
        }
        let root = self.root.clone();
        let task = cx.background_executor().spawn(async move { commit_guard::check(&repo, &files, &partial, opts.max_file_mb, &commit_guard::allowed(&root)) });
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let (text, review) = match res {
                    Ok(f) if f.is_empty() => return this.checks_analyze(gen, window, cx),
                    Ok(f) => (dangers_summary(&f), Some(Review::Dangers(f))),
                    Err(e) => (trf("The commit could not be checked for keys and passwords: {e}", &[("e", &e.to_string())]), None),
                };
                this.checks_stage(gen, Stage::Ask { text, review, next: Next::Analyze }, cx);
            });
        })
        .detach();
    }

    /// Allow for Good: what was found is not asked about again in this project.
    pub(super) fn checks_allow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ids: Vec<String> = match self.git(cx).and_then(|g| g.checks.run.as_ref()) {
            Some(Run { stage: Stage::Ask { review: Some(Review::Dangers(f)), .. }, .. }) => f.iter().map(|f| f.id.clone()).collect(),
            _ => return,
        };
        // A small file, and the commit goes on only if it is written.
        if let Err(e) = commit_guard::allow(&self.root, ids) {
            return self.show_toast(trf("Cannot save what is allowed: {e}", &[("e", &e.to_string())]), true, cx);
        }
        self.count_allowed(cx);
        self.checks_commit_anyway(window, cx);
    }

    /// What the guard found as rows of the Problems window. Never with the secret itself.
    fn danger_problems(&self, found: &[Finding], cx: &gpui::App) -> Vec<Diagnostic> {
        let Some(repo) = self.git(cx).map(|g| &g.repo) else { return Vec::new() };
        found
            .iter()
            .map(|f| {
                let at = lint::Pos { line: f.line.unwrap_or(0), col: 0 };
                Diagnostic { file: repo.abs(&f.path), code: "commit".into(), message: f.message(), severity: Severity::Warning, start: at, end: at, fix: None, noqa_line: None }
            })
            .collect()
    }

    fn count_allowed(&mut self, cx: &mut Context<Self>) {
        let n = commit_guard::allowed(&self.root).len();
        self.checks_do(cx, |c| c.allowed = n);
    }

    fn forget_allowed(&mut self, cx: &mut Context<Self>) {
        if let Err(e) = commit_guard::forget(&self.root) {
            self.show_toast(trf("Cannot save what is allowed: {e}", &[("e", &e.to_string())]), true, cx);
        }
        self.count_allowed(cx);
        cx.notify();
    }

    /// A hook stopped the commit `req`: the same question as after a failed check.
    pub(super) fn ask_after_hooks(&mut self, req: CommitRequest, text: String, problems: Vec<Diagnostic>, changed: Vec<String>, cx: &mut Context<Self>) {
        self.checks_do(cx, |c| {
            c.gen += 1;
            let review = Some(Review::Hooks { problems, changed });
            c.run = Some(Run { gen: c.gen, req, stage: Stage::Ask { text, review, next: Next::CommitWithoutHooks } });
        });
        cx.notify();
    }

    /// What the bar asks.
    #[cfg(feature = "smoke")]
    pub(super) fn checks_question(&self, cx: &gpui::App) -> Option<String> {
        match &self.git(cx)?.checks.run.as_ref()?.stage {
            Stage::Ask { text, .. } => Some(text.clone()),
            _ => None,
        }
    }

    /// Commit Again: with the files the hooks changed, which are now as the hooks want them.
    pub(super) fn checks_commit_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let run = self.checks_do(cx, |c| {
            c.gen += 1;
            c.run.take()
        });
        let Some(Run { req, stage: Stage::Ask { review: Some(Review::Hooks { changed, .. }), .. }, .. }) = run.flatten() else { return };
        self.commit_with_changed(req.push, &changed, window, cx);
    }

    /// ruff check on the committed files as saved.
    fn checks_analyze(&mut self, gen: u64, window: &mut Window, cx: &mut Context<Self>) {
        let files = self.checked_files(gen, false, cx).unwrap_or_default();
        if !self.commit_options(cx).analyze || files.is_empty() {
            return self.checks_tests(gen, window, cx);
        }
        let Some(ruff) = self.ruff(cx) else {
            self.show_toast(tr("ruff not found: Analyze code was skipped (pip install ruff)").into(), true, cx);
            return self.checks_tests(gen, window, cx);
        };
        if !self.checks_stage(gen, Stage::Analyzing, cx) {
            return;
        }
        self.status = tr("Before commit: analyzing code…").into();
        let root = self.root.clone();
        let profile = super::inspections_ui::profile();
        let checker = self.checker(cx);
        let task = cx.background_executor().spawn(async move {
            let mut all = Vec::new();
            for f in files {
                let Ok(text) = std::fs::read_to_string(&f) else { continue };
                all.extend(lint::check_text(&ruff, &root, &f, &text, &profile)?);
                let text = text.replace("\r\n", "\n");
                if let Some(tree) = syntax::parse_full(syntax::Lang::Python, &text, None) {
                    all.extend(checker.check(&f, &tree, &text, &profile));
                }
            }
            // Weak warnings are no reason to stop.
            all.retain(|d| d.severity != Severity::Weak);
            Ok::<_, String>(all)
        });
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let stage = match res {
                    Ok(d) if d.is_empty() => return this.checks_tests(gen, window, cx),
                    Ok(d) => Stage::Ask { text: problems_summary(&d), review: Some(Review::Problems(d)), next: Next::Tests },
                    Err(e) => Stage::Ask { text: trf("Code analysis failed: {e}", &[("e", &e.to_string())]), review: None, next: Next::Tests },
                };
                this.status.clear();
                this.checks_stage(gen, stage, cx);
            });
        })
        .detach();
    }

    /// Run the chosen configuration and wait for it (`commit_checks_run_finished`).
    fn checks_tests(&mut self, gen: u64, window: &mut Window, cx: &mut Context<Self>) {
        let opts = self.commit_options(cx);
        if opts.for_changes() {
            return self.checks_choose_tests(gen, window, cx);
        }
        let Some(name) = opts.tests().map(str::to_string) else {
            return self.checks_commit(gen, cx);
        };
        self.reload_runs(cx);
        let ask = |text: String| Stage::Ask { text, review: None, next: Next::Commit };
        let Some(cfg) = self.runs.file.get(&name).cloned() else {
            self.checks_stage(gen, ask(trf("Run tests: there is no run configuration '{name}'", &[("name", &name)])), cx);
            return;
        };
        self.checks_run(gen, cfg, window, cx);
    }

    /// The tests the committed files can affect; the commit goes on when there are none.
    fn checks_choose_tests(&mut self, gen: u64, window: &mut Window, cx: &mut Context<Self>) {
        let files = self.git(cx).and_then(|g| g.checks.run.as_ref().map(|r| r.req.files.iter().map(|c| c.path.clone()).collect()));
        if !self.checks_stage(gen, Stage::Choosing, cx) {
            return;
        }
        let chosen = move |this: &mut Self, cfg: Result<Option<run::RunConfig>, String>, window: &mut Window, cx: &mut Context<Self>| {
            // Cancelled meanwhile.
            if !this.checks_stage(gen, Stage::Choosing, cx) {
                return;
            }
            match cfg {
                Ok(Some(cfg)) => this.checks_run(gen, cfg, window, cx),
                Ok(None) => this.checks_commit(gen, cx),
                Err(text) => {
                    this.checks_stage(gen, Stage::Ask { text, review: None, next: Next::Commit }, cx);
                }
            }
        };
        self.commit_tests(files.unwrap_or_default(), chosen, window, cx);
    }

    fn checks_run(&mut self, gen: u64, cfg: run::RunConfig, window: &mut Window, cx: &mut Context<Self>) {
        let name = cfg.name.clone();
        let ask = |text: String| Stage::Ask { text, review: None, next: Next::Commit };
        if self.runs.panel.as_ref().is_some_and(|p| p.read(cx).running_named(&name)) {
            self.checks_stage(gen, ask(trf("Run tests: '{name}' is already running", &[("name", &name)])), cx);
            return;
        }
        if !self.checks_stage(gen, Stage::Tests(name.clone()), cx) {
            return;
        }
        self.run_config(cfg, window, cx);
        // A run that did not start (no interpreter, pytest missing…) has said why already.
        let started = self.before.is_some() || self.runs.panel.as_ref().is_some_and(|p| p.read(cx).running_named(&name));
        if !started {
            self.checks_stage(gen, ask(trf("Run tests: '{name}' did not start", &[("name", &name)])), cx);
        } else {
            self.status = trf("Before commit: running '{name}'…", &[("name", &name)]);
        }
    }

    /// A Run tab finished: if it is the commit's tests, commit or ask.
    pub(super) fn commit_checks_run_finished(&mut self, name: &str, code: Option<i32>, tests: Option<(bool, String)>, cx: &mut Context<Self>) {
        let Some(gen) = self.git(cx).and_then(|g| g.checks.run.as_ref().filter(|r| matches!(&r.stage, Stage::Tests(n) if n == name)).map(|r| r.gen)) else {
            return;
        };
        let failed = match (&tests, code) {
            (Some((true, summary)), _) => Some(trf("Tests failed: {summary}", &[("summary", summary)])),
            (_, Some(0)) => None,
            (_, Some(c)) => Some(trf("'{name}' exited with code {code}", &[("name", name), ("code", &c.to_string())])),
            (_, None) => Some(trf("'{name}' was stopped", &[("name", name)])),
        };
        match failed {
            None => self.checks_commit(gen, cx),
            Some(text) => {
                self.checks_stage(gen, Stage::Ask { text, review: Some(Review::RunWindow), next: Next::Commit }, cx);
            }
        }
    }

    fn checks_commit(&mut self, gen: u64, cx: &mut Context<Self>) {
        let Some(req) = self.checks_do(cx, |c| c.run.take_if(|r| r.gen == gen).map(|r| r.req)).flatten() else { return };
        self.status.clear();
        self.commit_now(req, cx);
    }

    pub(super) fn checks_cancel(&mut self, cx: &mut Context<Self>) {
        self.checks_do(cx, |c| {
            c.run = None;
            c.gen += 1;
        });
        self.status = tr("Commit cancelled").into();
        cx.notify();
    }

    pub(super) fn checks_commit_anyway(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((gen, next)) = self.git(cx).and_then(|g| match g.checks.run.as_ref()? {
            Run { gen, stage: Stage::Ask { next, .. }, .. } => Some((*gen, *next)),
            _ => None,
        }) else {
            return;
        };
        match next {
            Next::Analyze => self.checks_analyze(gen, window, cx),
            Next::Tests => self.checks_tests(gen, window, cx),
            Next::Commit => self.checks_commit(gen, cx),
            Next::CommitWithoutHooks => {
                self.checks_do(cx, |c| {
                    if let Some(r) = &mut c.run {
                        r.req.no_hooks = true;
                    }
                });
                self.checks_commit(gen, cx);
            }
        }
    }

    /// Review: the commit is cancelled and the problems (or the test run) are shown.
    pub(super) fn checks_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let review = self
            .checks_do(cx, |c| match c.run.take()?.stage {
                Stage::Ask { review, .. } => review,
                _ => None,
            })
            .flatten();
        self.checks_do(cx, |c| c.gen += 1);
        let review = match review {
            Some(Review::Dangers(f)) => Some(Review::Problems(self.danger_problems(&f, cx))),
            Some(Review::Hooks { problems, .. }) => {
                self.checks_do(cx, |c| c.reported = problems.clone());
                Some(Review::Problems(problems))
            }
            r => r,
        };
        match review {
            Some(Review::Problems(d)) => {
                self.problems.scope = None;
                self.problems.selected = 0;
                self.problems.set_project(Some(Ok(d)));
                self.problems.tab = ProblemsTab::Project;
                self.bottom = Some(BottomTool::Problems);
                window.focus(&self.problems.focus.clone());
            }
            Some(Review::RunWindow) => self.bottom = Some(BottomTool::Run),
            _ => {}
        }
        self.status = tr("Commit cancelled").into();
        cx.notify();
    }

    /// After a commit the hooks let pass: what they had reported is no problem any more.
    pub(super) fn forget_reported(&mut self, cx: &mut Context<Self>) {
        let reported = self.checks_do(cx, |c| std::mem::take(&mut c.reported)).unwrap_or_default();
        if !reported.is_empty() && self.problems.project.as_ref().is_some_and(|p| p.as_ref() == Ok(&reported)) {
            self.problems.set_project(None);
        }
    }

    /// The question a check asked, if one waits (smoke checks).
    #[cfg(feature = "smoke")]
    pub(super) fn commit_checks_question(&self, cx: &gpui::App) -> Option<String> {
        match &self.git(cx)?.checks.run.as_ref()?.stage {
            Stage::Ask { text, .. } => Some(text.clone()),
            _ => None,
        }
    }

    /// What the checks are doing, for the Commit window's status line.
    pub(super) fn commit_checks_status(&self, cx: &gpui::App) -> Option<String> {
        Some(match &self.git(cx)?.checks.run.as_ref()?.stage {
            Stage::Fixing => tr("reformatting").into(),
            Stage::Guarding => tr("looking for keys and passwords").into(),
            Stage::Analyzing => tr("analyzing code").into(),
            Stage::Choosing => tr("choosing tests").into(),
            Stage::Tests(n) => trf("running '{name}'", &[("name", n)]),
            Stage::Ask { .. } => tr("waiting for an answer").into(),
        })
    }

    // --- UI -----------------------------------------------------------------------------

    /// The gear by Amend: shows or hides the Before Commit options.
    pub(super) fn commit_options_button(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let open = self.git(cx).is_some_and(|g| g.checks.open);
        div()
            .id("commit-options")
            .size(ui_px(22.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .cursor_pointer()
            .when(open, |d| d.bg(Theme::selection_row()))
            .when(!open, |d| d.hover(|s| s.bg(Theme::hover_row())))
            .tooltip(|_, cx| cx.new(|_| super::Tip(tr("Commit Options: Before Commit checks").into())).into())
            .child(crate::icons::ui_icon("settings-2", 14., if open { Theme::text() } else { Theme::text_muted() }))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_commit_options(cx)))
            .into_any_element()
    }

    pub(super) fn toggle_commit_options(&mut self, cx: &mut Context<Self>) {
        if self.git(cx).is_some_and(|g| !g.checks.open) {
            self.commit_options(cx);
            self.count_allowed(cx);
            self.look_for_hooks(cx);
        }
        self.checks_do(cx, |c| {
            c.open = !c.open;
            c.picking = false;
        });
        cx.notify();
    }

    /// The Before Commit options, when the gear is on.
    pub(super) fn render_commit_options(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (open, picking, allowed, hooks) = self.git(cx).map(|g| (g.checks.open, g.checks.picking, g.checks.allowed, g.checks.hooks_here))?;
        if !open {
            return None;
        }
        let o = self.commit_options(cx);
        let row = |id: &'static str, label: &'static str, on: bool, set: fn(&mut CommitChecks, bool), cx: &mut Context<Self>| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(6.))
                .h(ui_px(22.))
                .cursor_pointer()
                .child(checkbox(Some(on)))
                .child(tr(label))
                .on_click(cx.listener(move |this, _, _, cx| this.set_commit_option(|o| set(o, !on), cx)))
        };
        let configs: Vec<String> = if picking {
            self.runs.file.configurations.iter().filter(|c| !matches!(c.kind, run::RunKind::Compound | run::RunKind::JsDebug)).map(|c| c.name.clone()).collect()
        } else {
            Vec::new()
        };
        let chosen: SharedString = match &o.test_config {
            _ if o.changed_tests => tr("Tests for the changes").into(),
            Some(name) => name.clone().into(),
            None => tr("Choose configuration").into(),
        };
        let tests_row = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .min_w_0()
            .child(row("opt-tests", mark("Run tests:"), o.run_tests, |o, v| o.run_tests = v, cx).flex_shrink_0())
            .child(
                div()
                    .id("opt-tests-config")
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .px(px(6.))
                    .h(ui_px(22.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(Theme::divider())
                    .cursor_pointer()
                    .hover(|s| s.bg(Theme::hover_row()))
                    .child(div().min_w_0().overflow_hidden().one_line().child(chosen))
                    .child(crate::icons::ui_icon("chevron-down", 12., Theme::text_muted()))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.reload_runs(cx);
                        this.checks_do(cx, |c| c.picking = !c.picking);
                        cx.notify();
                    })),
            );
        let list = picking.then(|| {
            let none = configs.is_empty().then(|| {
                let text = tr("No run configurations: add one in Run › Edit Configurations…");
                div().px(px(6.)).text_color(Theme::text_muted()).child(text).into_any_element()
            });
            // The tests for the changes, then the configurations.
            let items = std::iter::once(None)
                .chain(configs.into_iter().map(Some))
                .enumerate()
                .map(|(i, name)| {
                    let on = if name.is_none() { o.changed_tests } else { !o.changed_tests && o.test_config == name };
                    let label = name.clone().unwrap_or_else(|| tr("Tests for the changes").into());
                    div()
                        .id(("opt-config", i))
                        .h(ui_px(22.))
                        .px(px(6.))
                        .flex()
                        .items_center()
                        .rounded(px(4.))
                        .cursor_pointer()
                        .when(on, |d| d.bg(Theme::selection_row()))
                        .hover(|s| s.bg(Theme::hover_row()))
                        .child(div().min_w_0().overflow_hidden().one_line().child(label))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let name = name.clone();
                            this.set_commit_option(
                                move |o| {
                                    o.changed_tests = name.is_none();
                                    o.test_config = name.or(o.test_config.take());
                                    o.run_tests = true;
                                },
                                cx,
                            );
                            this.checks_do(cx, |c| c.picking = false);
                        }))
                        .into_any_element()
                });
            let items: Vec<gpui::AnyElement> = items.chain(none).collect();
            div()
                .id("opt-config-list")
                .ml(px(20.))
                .max_h(ui_px(112.))
                .overflow_y_scroll()
                .rounded(px(4.))
                .border_1()
                .border_color(Theme::divider())
                .bg(Theme::editor_bg())
                .py(px(2.))
                .children(items)
        });
        let link = |id: &'static str, text: &'static str| {
            div().id(id).flex_shrink_0().cursor_pointer().text_size(ui_px(12.)).text_color(Theme::accent()).hover(|s| s.underline()).child(tr(text))
        };
        let step = |id: &'static str, text: &'static str| {
            div()
                .id(id)
                .size(ui_px(18.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(3.))
                .cursor_pointer()
                .text_color(Theme::text_muted())
                .hover(|s| s.bg(Theme::hover_row()))
                .child(text)
        };
        let guard = row("opt-guard", mark("Stop on keys, conflict markers"), o.guard, |o, v| o.guard = v, cx);
        let guard_more = o.guard.then(|| {
            div()
                .ml(px(20.))
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(px(4.))
                .text_size(ui_px(12.))
                .text_color(Theme::text_muted())
                .child(tr("and files over"))
                .child(step("opt-size-less", "−").on_click(cx.listener(|this, _, _, cx| this.set_commit_option(|o| o.max_file_mb = o.max_file_mb.saturating_sub(1).max(1), cx))))
                .child(trf("{n} MB", &[("n", &o.max_file_mb.to_string())]))
                .child(step("opt-size-more", "+").on_click(cx.listener(|this, _, _, cx| this.set_commit_option(|o| o.max_file_mb = (o.max_file_mb + 1).min(2000), cx))))
                .when(allowed > 0, |d| {
                    d.child(trf("{n} allowed", &[("n", &allowed.to_string())]))
                        .child(link("opt-forget", mark("Forget")).on_click(cx.listener(|this, _, _, cx| this.forget_allowed(cx))))
                })
        });
        // Nothing about hooks where there are none.
        let hooks_row = match hooks {
            HooksHere::None => None,
            HooksHere::Installed => Some(row("opt-hooks", mark("Run Git hooks"), o.run_hooks, |o, v| o.run_hooks = v, cx).into_any_element()),
            HooksHere::NotInstalled => Some(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(px(6.))
                    .text_color(Theme::text_muted())
                    .child(tr("The pre-commit hooks are not installed"))
                    .child(link("opt-hooks-install", mark("Install")).on_click(cx.listener(|this, _, w, cx| this.install_git_hooks(w, cx))))
                    .into_any_element(),
            ),
        };
        Some(
            div()
                .flex()
                .flex_col()
                .text_size(ui_px(13.))
                .child(div().text_size(ui_px(11.)).text_color(Theme::text_dim()).child(tr("BEFORE COMMIT")))
                .child(row("opt-reformat", mark("Reformat code"), o.reformat, |o, v| o.reformat = v, cx))
                .child(row("opt-imports", mark("Optimize imports"), o.optimize_imports, |o, v| o.optimize_imports = v, cx))
                .child(row("opt-analyze", mark("Analyze code"), o.analyze, |o, v| o.analyze = v, cx))
                .child(tests_row)
                .children(list)
                .child(guard)
                .children(guard_more)
                .children(hooks_row)
                .when(settings::debug_code_notice(), |d| {
                    d.child(row("opt-debug-code", mark("Point out debugging code"), !o.ignore_debug_code, |o, v| o.ignore_debug_code = !v, cx))
                })
                .into_any_element(),
        )
    }

    /// The running check with Cancel, or a check's question.
    pub(super) fn render_commit_checks_bar(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if self.git(cx)?.checks.hooks.as_ref().is_some_and(HooksRun::shown) {
            return Some(self.render_hooks_running(cx));
        }
        let (text, ask, review, dangers, again, anyway) = match &self.git(cx)?.checks.run.as_ref()?.stage {
            Stage::Ask { text, review, next } => {
                let dangers = matches!(review, Some(Review::Dangers(_)));
                let again = matches!(review, Some(Review::Hooks { changed, .. }) if !changed.is_empty());
                let anyway = if *next == Next::CommitWithoutHooks { mark("Commit Without Hooks") } else { mark("Commit Anyway") };
                (text.clone(), true, review.is_some(), dangers, again, anyway)
            }
            _ => (trf("Before commit: {what}", &[("what", &self.commit_checks_status(cx)?)]), false, false, false, false, ""),
        };
        // Smaller than dialog buttons: three of them fit the narrow Commit window in two rows.
        let button = |id: &'static str, label: &'static str, primary: bool| {
            crate::ui_kit::button(id, tr(label), true, primary).h(ui_px(24.)).px(px(8.)).text_size(ui_px(12.))
        };
        let buttons = div()
            .flex()
            .flex_wrap()
            .gap(px(4.))
            .when(again, |d| {
                d.child(button("checks-again", mark("Commit Again"), true).on_click(cx.listener(|this, _, window, cx| this.checks_commit_again(window, cx))))
            })
            .when(review, |d| {
                d.child(button("checks-review", mark("Review"), !again).on_click(cx.listener(|this, _, window, cx| this.checks_review(window, cx))))
            })
            .when(ask, |d| {
                d.child(
                    button("checks-anyway", anyway, !review).on_click(cx.listener(|this, _, window, cx| this.checks_commit_anyway(window, cx))),
                )
            })
            .when(dangers, |d| {
                d.child(button("checks-allow", mark("Allow for Good"), false).on_click(cx.listener(|this, _, window, cx| this.checks_allow(window, cx))))
            })
            .child(button("checks-cancel", mark("Cancel"), false).on_click(cx.listener(|this, _, _, cx| this.checks_cancel(cx))));
        Some(
            div()
                .flex()
                .flex_col()
                .justify_between()
                .min_h(ui_px(110.))
                .gap(px(6.))
                .p(px(8.))
                .rounded(px(5.))
                .border_1()
                .border_color(if ask { Theme::warning() } else { Theme::divider() })
                .text_size(ui_px(12.5))
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(6.))
                        .when(ask, |d| d.child(crate::icons::ui_icon("triangle-alert", 14., Theme::warning())))
                        .child(div().min_w_0().child(text)),
                )
                .child(buttons)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diag(file: &str, severity: Severity) -> Diagnostic {
        Diagnostic {
            file: file.into(),
            code: "F401".into(),
            message: "m".into(),
            severity,
            start: Default::default(),
            end: Default::default(),
            fix: None,
            noqa_line: None,
        }
    }

    #[test]
    fn summary_counts_errors_warnings_and_files() {
        let d = vec![diag("a.py", Severity::Error), diag("a.py", Severity::Unused), diag("b.py", Severity::Error)];
        assert_eq!(problems_summary(&d), "Code analysis found 2 errors and 1 warning in 2 files");
        assert_eq!(problems_summary(&d[1..2]), "Code analysis found 1 warning in 1 file");
    }
}
