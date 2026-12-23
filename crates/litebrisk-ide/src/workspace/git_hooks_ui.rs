//! Git hooks in the IDE: the commit with its hooks (progress, Cancel, what failed as a list of
//! problems, the files the hooks changed), the run icons of `.pre-commit-config.yaml`, and
//! Install Git Hooks / Run Git Hooks on All Files through the pre-commit program.

use super::git_ui::CommitRequest;
use super::install_offer_ui::{InstallOffer, Then};
use super::menu_ui::Entry;
use super::Workspace;
use crate::theme::{ui_px, Theme};
use git::{CommitError, CommitRun, FileStatus, GitError, HookFailure, Repo};
use gpui::prelude::*;
use gpui::{div, px, Context, Pixels, Point, Window};
use i18n::{mark, tr, trf};
use lint::{Diagnostic, Pos, Severity};
use run::hooks::{self, ConfigMark};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Hooks faster than this do not show that they run.
const QUIET: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HooksHere {
    #[default]
    None,
    Installed,
    /// There is a pre-commit configuration, but nothing runs it.
    NotInstalled,
}

/// A commit whose hooks may be running.
pub struct HooksRun {
    cancel: Arc<AtomicBool>,
    /// The repository has hooks, known once the commit runs.
    on: Arc<AtomicBool>,
    started: Instant,
}

impl HooksRun {
    pub fn shown(&self) -> bool {
        self.on.load(Ordering::Relaxed) && self.started.elapsed() >= QUIET
    }
}

/// What a failed hook left behind.
struct Report {
    text: String,
    problems: Vec<Diagnostic>,
    changed: Vec<String>,
}

fn problem(file: PathBuf, line: usize, col: usize, message: String, code: String, severity: Severity) -> Diagnostic {
    let at = Pos { line, col };
    Diagnostic { file, code, message, severity, start: at, end: at, fix: None, noqa_line: None }
}

/// "a.py, b.py and 3 more".
fn some_of(files: &[String]) -> String {
    let shown = files.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
    if files.len() > 3 {
        trf("{files} and {n} more", &[("files", &shown), ("n", &(files.len() - 3).to_string())])
    } else {
        shown
    }
}

/// The failure as a list of problems: the places the hooks named, else the hook itself (in the
/// configuration, or its script), then the files they changed.
fn report(repo: &Repo, h: &HookFailure, changed: Vec<String>) -> Report {
    let config = repo.abs(hooks::CONFIG);
    let config_text = std::fs::read_to_string(&config).unwrap_or_default();
    let script = repo.commit_hooks().into_iter().find(|p| p.file_name().is_some_and(|n| n == h.hook.as_str()));
    let mut problems = Vec::new();
    let mut names = Vec::new();
    let is_file = |p: &str| !platform::fs::remote_or_device(p) && repo.root().join(p).is_file();
    for f in hooks::failures(&h.output, &is_file) {
        let name = if f.name.is_empty() { h.hook.clone() } else { f.name.clone() };
        let code = if f.id.is_empty() { h.hook.clone() } else { f.id.clone() };
        let mut placed = false;
        for p in &f.places {
            if is_file(&p.path) {
                let file = repo.root().join(&p.path);
                placed = true;
                let text = if p.text.is_empty() { name.clone() } else { p.text.clone() };
                problems.push(problem(file, p.line.saturating_sub(1), p.col.saturating_sub(1), text, code.clone(), Severity::Error));
            }
        }
        if !placed {
            let said = if f.modified { tr("it changed files").to_string() } else { f.first.clone() };
            let text = if said.is_empty() { name.clone() } else { format!("{name}: {said}") };
            let at = hooks::hook_line(&config_text, &f.id).map(|line| (config.clone(), line));
            if let Some((file, line)) = at.or_else(|| script.clone().map(|s| (s, 0))) {
                problems.push(problem(file, line, 0, text, code, Severity::Error));
            }
        }
        names.push(name);
    }
    for path in &changed {
        problems.push(problem(repo.abs(path), 0, 0, tr("Changed by the Git hooks").into(), h.hook.clone(), Severity::Warning));
    }
    // The list groups neighbours of one file.
    problems.sort_by(|a, b| (&a.file, a.start).cmp(&(&b.file, b.start)));
    names.dedup();
    let mut text = trf("Stopped by a Git hook: {hooks}", &[("hooks", &some_of(&names))]);
    if !changed.is_empty() {
        text.push_str(". ");
        text.push_str(&trf("The hooks changed {files}: Commit Again adds that", &[("files", &some_of(&changed))]));
    }
    Report { text, problems, changed }
}

impl Workspace {
    /// Commit what `do_commit` collected (after the Before Commit checks, if any).
    pub(super) fn commit_now(&mut self, req: CommitRequest, cx: &mut Context<Self>) {
        let run_hooks = self.commit_options(cx).run_hooks && !req.no_hooks;
        let (cancel, on) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (push, amend) = (req.push, req.amend);
        let job = {
            let (req, cancel, on) = (req.clone(), cancel.clone(), on.clone());
            move |r: &Repo| {
                on.store(run_hooks && !r.commit_hooks().is_empty(), Ordering::Relaxed);
                let before = if on.load(Ordering::Relaxed) { r.contents().ok() } else { None };
                let res = commit(r, &req, &CommitRun { hooks: run_hooks, cancel: &cancel });
                let changed = before.and_then(|b| r.changed_since(&b).ok()).unwrap_or_default();
                match res {
                    Ok(mut done) => {
                        if !changed.is_empty() {
                            done.push_str(". ");
                            done.push_str(&trf("The hooks also changed {files}: that is not committed", &[("files", &some_of(&changed))]));
                        }
                        (Ok(done), None)
                    }
                    Err(CommitError::Hook(h)) => {
                        let e = GitError(trf("the {hook} hook stopped it", &[("hook", &h.hook)]));
                        (Err(e), Some(report(r, &h, changed)))
                    }
                    Err(CommitError::Git(e)) => (Err(e), None),
                }
            }
        };
        let done = move |this: &mut Self, ok: bool, stopped: Option<Report>, cx: &mut Context<Self>| {
            if let Some(mut g) = this.git_mut(cx) {
                g.checks.hooks = None;
            }
            if let Some(r) = stopped {
                this.ask_after_hooks(req, r.text, r.problems, r.changed, cx);
            }
            if ok {
                if !amend {
                    crate::my_day::committed();
                }
                this.forget_reported(cx);
                this.committed(push, cx);
            }
        };
        if !self.git_op_with(if push { tr("Commit and Push") } else { tr("Commit") }, job, done, cx) {
            return;
        }
        if let Some(mut g) = self.git_mut(cx) {
            g.checks.hooks = Some(HooksRun { cancel, on, started: Instant::now() });
        }
        let timer = cx.background_executor().timer(QUIET + Duration::from_millis(20));
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    pub(super) fn cancel_hooks(&mut self, cx: &mut Context<Self>) {
        if let Some(h) = self.git(cx).and_then(|g| g.checks.hooks.as_ref()) {
            h.cancel.store(true, Ordering::Relaxed);
        }
        cx.notify();
    }

    pub(super) fn render_hooks_running(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        div()
            .flex()
            .flex_col()
            .justify_between()
            .min_h(ui_px(110.))
            .gap(px(6.))
            .p(px(8.))
            .rounded(px(5.))
            .border_1()
            .border_color(Theme::divider())
            .text_size(ui_px(12.5))
            .child(tr("Before commit: running the Git hooks"))
            .child(div().flex().child(
                crate::ui_kit::button("hooks-cancel", tr("Cancel"), true, false).h(ui_px(24.)).px(px(8.)).text_size(ui_px(12.)).on_click(cx.listener(|this, _, _, cx| this.cancel_hooks(cx))),
            ))
            .into_any_element()
    }

    /// For the Before Commit options: whether the repository has hooks.
    pub(super) fn look_for_hooks(&mut self, cx: &mut Context<Self>) {
        let Some(repo) = self.git(cx).map(|g| g.repo.clone()) else { return };
        let task = cx.background_executor().spawn(async move {
            if !repo.commit_hooks().is_empty() {
                HooksHere::Installed
            } else if repo.abs(hooks::CONFIG).is_file() {
                HooksHere::NotInstalled
            } else {
                HooksHere::None
            }
        });
        cx.spawn(async move |this, cx| {
            let here = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(mut g) = this.git_mut(cx) {
                    g.checks.hooks_here = here;
                }
                cx.notify();
            });
        })
        .detach();
    }

    // --- pre-commit ---------------------------------------------------------------------

    /// The menu of a run icon in `.pre-commit-config.yaml`.
    pub(super) fn hooks_mark_menu(&mut self, at_mark: ConfigMark, at: Point<Pixels>, cx: &mut Context<Self>) {
        let label = match &at_mark {
            ConfigMark::All => tr("Run All Hooks on All Files").to_string(),
            ConfigMark::Hook(id) => trf("Run '{hook}' on All Files", &[("hook", id)]),
        };
        let all = at_mark == ConfigMark::All;
        let item = |label: String, run: super::menu_ui::MenuFn| Entry::Item { label, shortcut: String::new(), enabled: true, run };
        let mut entries = vec![item(label, Rc::new(move |this, w, cx| this.run_git_hooks(at_mark.clone(), w, cx)))];
        if all {
            entries.push(item(tr("Install Git Hooks (pre-commit)").into(), Rc::new(|this, w, cx| this.install_git_hooks(w, cx))));
        }
        self.open_menu(at, entries, cx);
    }

    pub(super) fn run_git_hooks(&mut self, what: ConfigMark, window: &mut Window, cx: &mut Context<Self>) {
        self.save_all(cx);
        let name = match &what {
            ConfigMark::All => "pre-commit".to_string(),
            ConfigMark::Hook(id) => format!("pre-commit: {id}"),
        };
        self.pre_commit(name, hooks::run_args(&what), window, cx);
    }

    pub(super) fn install_git_hooks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pre_commit("pre-commit install".into(), vec!["install".into()], window, cx);
    }

    /// Runs pre-commit in a Run tab; offers to install it where it is missing.
    pub(super) fn pre_commit(&mut self, name: String, args: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        // The hooks are programs the project names.
        if !self.require_trust(cx) {
            return;
        }
        let Some(root) = self.git(cx).map(|g| g.repo.root().to_path_buf()) else {
            return self.show_toast(tr("Version control is not enabled for this project").into(), true, cx);
        };
        let python = self.interpreter(cx).map(|i| i.path);
        let env = self.terminal_activation(cx).map(|a| a.env).unwrap_or_default();
        let task = cx.background_executor().spawn(async move {
            let config = root.join(hooks::CONFIG).is_file();
            (config, hooks::find_tool(python.as_deref()), python, root)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (config, tool, python, root) = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if !config {
                    return this.show_toast(trf("This project has no {file}", &[("file", hooks::CONFIG)]), true, cx);
                }
                match (tool, python) {
                    (Some(program), _) => {
                        // Its colors and progress are for a terminal, which a Run tab is.
                        let cmd = run::Command { program, args, cwd: root, env };
                        this.run_command_now(run::RunConfig { name, ..Default::default() }, cmd, None, window, cx);
                    }
                    (None, Some(python)) => this.install_offer = Some(InstallOffer { package: "pre-commit", python, then: Then::PreCommit { name, args } }),
                    (None, None) => this.show_toast(tr("pre-commit was not found: choose a Python interpreter, then install it").into(), true, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// The commit itself; the text for the notification.
fn commit(r: &Repo, req: &CommitRequest, how: &CommitRun) -> Result<String, CommitError> {
    let CommitRequest { msg, files, partial, amend, .. } = req;
    let paths: Vec<String> = files.iter().flat_map(|c| std::iter::once(c.path.clone()).chain(c.old_path.clone())).collect();
    let short = if partial.is_empty() {
        let untracked: Vec<String> = files.iter().filter(|c| c.status == FileStatus::Untracked).map(|c| c.path.clone()).collect();
        r.commit_run(msg, &paths, *amend, &untracked, how)?
    } else {
        let whole: Vec<String> = paths.iter().filter(|p| !partial.iter().any(|x| &x.0 == *p)).cloned().collect();
        r.commit_partial_run(msg, &whole, partial, *amend, how)?
    };
    let count = files.len().to_string();
    let args = [("n", count.as_str()), ("subject", msg.lines().next().unwrap_or("")), ("commit", short.as_str())];
    Ok(trf(if files.len() == 1 { mark("{n} file committed: {subject} ({commit})") } else { mark("{n} files committed: {subject} ({commit})") }, &args))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_becomes_problems() {
        let d = std::env::temp_dir().join(format!("litebrisk-hooks-ui-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let repo = Repo::init(&d).unwrap();
        std::fs::write(d.join(hooks::CONFIG), "repos:\n- repo: local\n  hooks:\n  - id: black\n").unwrap();
        std::fs::write(d.join("a.py"), "x\n").unwrap();
        let output = "black....Failed\n- hook id: black\n- files were modified by this hook\n\nreformatted a.py\nflake8....Failed\n- hook id: flake8\n\na.py:1:2: E1 bad\ngone.py:1:1: E1 x\n//host/share/a.py:1:1: no\n";
        let h = HookFailure { hook: "pre-commit".into(), code: 1, output: output.into() };
        let r = report(&repo, &h, vec!["a.py".into()]);
        assert_eq!(r.text, "Stopped by a Git hook: black, flake8. The hooks changed a.py: Commit Again adds that");
        let shown: Vec<_> = r.problems.iter().map(|p| (p.file.file_name().unwrap().to_str().unwrap(), p.start.line, p.start.col, p.message.as_str())).collect();
        assert_eq!(shown, [(hooks::CONFIG, 3, 0, "black: it changed files"), ("a.py", 0, 0, "Changed by the Git hooks"), ("a.py", 0, 1, "E1 bad")]);
        // A plain script that only says something: the script opens.
        let script = d.join(".git/hooks/pre-commit");
        std::fs::create_dir_all(script.parent().unwrap()).unwrap();
        std::fs::write(&script, "#!/bin/sh\nexit 1\n").unwrap();
        let r = report(&repo, &HookFailure { hook: "pre-commit".into(), code: 1, output: "no way 🙂".into() }, Vec::new());
        assert_eq!((r.problems.len(), r.problems[0].message.as_str()), (1, "pre-commit: no way 🙂"));
        assert!(r.problems[0].file.ends_with("pre-commit"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn names_of_many_files() {
        let f = |n: usize| (0..n).map(|i| format!("{i}.py")).collect::<Vec<_>>();
        assert_eq!((some_of(&f(1)).as_str(), some_of(&f(5)).as_str()), ("0.py", "0.py, 1.py, 2.py and 2 more"));
    }
}
