//! Which commit broke it: a search between a commit that works and a later one that does not
//! (`git::Repo::bisect_*`). By hand (Good / Bad / Skip in a bar over the Git log) or with a
//! command that fails where it is broken. When the commit is found the project is back where it
//! was, stashed changes included, and the bar shows the commit and its diff. git keeps the
//! search, so after a restart the bar is there again.

use super::git_flow_ui::{field, small_button, FlowDialog};
use super::git_merge_ui::{button, dialog_frame};
use super::git_ui::fmt_time;
use super::{BottomTool, Workspace};
use crate::editor::Editor;
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use crate::ui_kit::OneLine as _;
use git::{Bisect, BisectResult, Commit, GitError, LogQuery, Repo, Verdict};
use gpui::prelude::*;
use gpui::{div, px, Context, Entity, Focusable, Window};
use i18n::{tr, trf};
use run::env::logged::{self, Failure, Log};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Default)]
pub(super) struct BisectUi {
    /// The commit marked as broken in the log, before the search starts.
    bad: Option<String>,
    running: Option<Running>,
    pub found: Option<Found>,
}

/// A search with a command.
#[derive(Clone)]
struct Running {
    cancel: Arc<AtomicBool>,
    now: Arc<Mutex<Bisect>>,
    log: Log,
}

pub(super) struct Found {
    /// The commit that broke it; several when the ones between were skipped.
    pub commits: Vec<Commit>,
}

pub(super) struct BisectDialog {
    pub bad: Entity<Editor>,
    pub good: Entity<Editor>,
    pub command: Entity<Editor>,
    pub auto: bool,
    /// A search is in progress: only the command is asked for.
    going_on: bool,
    /// Changed files, once they are counted.
    pub uncommitted: Option<usize>,
}

impl BisectDialog {
    pub fn fields(&self) -> Vec<Entity<Editor>> {
        let commits = if self.going_on { vec![] } else { vec![self.good.clone(), self.bad.clone()] };
        commits.into_iter().chain(self.auto.then(|| self.command.clone())).collect()
    }
}

/// What the exit code of the command says about a commit. `None`: the command was not found.
/// 125 means "cannot be tested", as in `git bisect run`; pytest ends with 4 or 5 where the test
/// does not exist yet.
fn verdict(code: Option<i32>, pytest: bool) -> Option<Verdict> {
    match code {
        Some(0) => Some(Verdict::Good),
        Some(125) => Some(Verdict::Skip),
        Some(4 | 5) if pytest => Some(Verdict::Skip),
        Some(126 | 127 | 9009) => None,
        _ => Some(Verdict::Bad),
    }
}

/// The command of an automatic search and where it runs.
struct Test {
    line: String,
    root: PathBuf,
    env: HashMap<String, String>,
}

impl Test {
    fn run(&self, state: &Bisect, r: &Running) -> git::Result<Option<Verdict>> {
        if let Ok(mut now) = r.now.lock() {
            *now = state.clone();
        }
        // The project's folder may not be in this commit yet.
        if !self.root.is_dir() {
            return Ok(Some(Verdict::Skip));
        }
        let mut c = run::run_anything::shell_command(&self.root, &self.line, self.env.clone()).to_std();
        // Two commits a second apart: Python would take the bytecode of the other one.
        c.env("PYTHONDONTWRITEBYTECODE", "1");
        match logged::run_code(c, &r.log, &r.cancel) {
            Err(Failure::Cancelled) => Ok(None),
            Err(Failure::Failed(e)) => Err(GitError(e)),
            Ok(code) => match verdict(code, self.line.contains("pytest")) {
                Some(v) => Ok(Some(v)),
                None => Err(GitError(trf("The command was not found: {command}", &[("command", &self.line)]))),
            },
        }
    }
}

fn left(b: &Bisect) -> String {
    trf("{n} commits left, about {k} more to test", &[("n", &b.left.to_string()), ("k", &b.steps.to_string())])
}

/// Ends the search: back to where it started, and what it found.
fn finish(r: &Repo, state: &Bisect) -> (git::Result<String>, Option<Found>) {
    let hashes = match &state.result {
        Some(BisectResult::Found(h)) => vec![h.clone()],
        Some(BisectResult::OneOf(v)) => v.clone(),
        None => Vec::new(),
    };
    let commits = hashes.into_iter().filter_map(|h| r.log_query(1, &LogQuery { text: h, ..Default::default() }).ok()?.pop()).collect::<Vec<_>>();
    let found = (!commits.is_empty()).then_some(Found { commits });
    let res = r.bisect_end().map(|end| {
        let mut text = match &found {
            Some(f) if f.commits.len() == 1 => trf("Found: “{subject}” broke it", &[("subject", &f.commits[0].subject)]),
            _ => tr("The search is over").to_string(),
        };
        let mut say = |s: String| {
            text.push_str(". ");
            text.push_str(&s);
        };
        if !end.origin.is_empty() {
            say(trf("Back on {branch}", &[("branch", &end.origin)]));
        }
        if end.stash_left {
            say(tr("Your changes did not go back in cleanly: they are kept in the stash (Unstash Changes)").into());
        }
        if end.stashed_changes {
            say(tr("What was changed during the search is in the stash (Unstash Changes)").into());
        }
        text
    });
    (res, found)
}

/// After a step: the search goes on, or it is over.
fn step(r: &Repo, state: git::Result<Bisect>) -> (git::Result<String>, Option<Found>) {
    match state {
        Ok(s) if s.result.is_some() => finish(r, &s),
        Ok(s) => (Ok(left(&s)), None),
        Err(e) => (Err(e), None),
    }
}

impl Workspace {
    pub(super) fn bisecting<'a>(&self, cx: &'a gpui::App) -> Option<&'a Bisect> {
        self.git(cx)?.extras.bisect.as_ref()
    }

    fn bisect_dialog(&mut self) -> Option<&mut BisectDialog> {
        match &mut self.flow.dialog {
            Some(FlowDialog::Bisect(d)) => Some(d),
            _ => None,
        }
    }

    /// "It Is Broken Here" in the log.
    pub(super) fn bisect_bad_here(&mut self, c: &Commit, cx: &mut Context<Self>) {
        self.flow.bisect.bad = Some(c.hash.clone());
        self.show_toast(trf("“{subject}” is the broken one. Now right-click an older commit where it still worked", &[("subject", &c.subject)]), false, cx);
    }

    /// Find the Commit That Broke It…: the dialog, `good` filled in when it was chosen in the
    /// log. While a search is going on: its bar.
    pub(super) fn open_bisect(&mut self, good: Option<&Commit>, window: &mut Window, cx: &mut Context<Self>) {
        self.popup = None;
        if self.bisecting(cx).is_some() {
            self.bottom = Some(BottomTool::Git);
            self.refresh_git(cx);
            return cx.notify();
        }
        let short = |h: &str| h.get(..12).unwrap_or(h).to_string();
        let bad = self.flow.bisect.bad.as_deref().map_or_else(|| "HEAD".to_string(), short);
        let good = good.map(|c| short(&c.hash)).unwrap_or_default();
        let (bad, good) = (field(&bad, cx), field(&good, cx));
        self.bisect_form(bad, good, false, window, cx);
        let Some(repo) = self.git(cx).map(|g| g.repo.clone()) else { return };
        self.save_all(cx);
        let task = cx.background_executor().spawn(async move { repo.uncommitted() });
        cx.spawn(async move |this, cx| {
            let n = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(d) = this.bisect_dialog() {
                    d.uncommitted = n.ok();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn bisect_form(&mut self, bad: Entity<Editor>, good: Entity<Editor>, going_on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let command = field(&self.bisect_command(cx), cx);
        let first = if going_on { &command } else { &good };
        window.focus(&first.read(cx).focus_handle(cx));
        self.flow.dialog = Some(FlowDialog::Bisect(BisectDialog { bad, good, command, auto: going_on, going_on, uncommitted: None }));
        cx.notify();
    }

    /// The selected pytest configuration as a command: usually the test that fails.
    fn bisect_command(&self, cx: &gpui::App) -> String {
        let Some(cfg) = self.runs.file.selected_config().filter(|c| c.kind == run::RunKind::Pytest) else { return String::new() };
        let Some(python) = self.interpreter(cx) else { return String::new() };
        format!("\"{}\" -m pytest {}", python.path.display(), cfg.target).trim_end().to_string()
    }

    pub(super) fn bisect_start(&mut self, cx: &mut Context<Self>) {
        let Some(FlowDialog::Bisect(d)) = &self.flow.dialog else { return };
        let text = |e: &Entity<Editor>| e.read(cx).text_string().trim().to_string();
        let (bad, good, line) = (text(&d.bad), text(&d.good), text(&d.command));
        let (auto, going_on) = (d.auto, d.going_on);
        // Agreed to by pressing Stash and Start; with changes made since, git refuses instead.
        let stash = d.uncommitted.is_some_and(|n| n > 0);
        if !going_on && (bad.is_empty() || good.is_empty()) {
            return self.show_toast(tr("Enter a commit where it worked and one where it is broken").into(), true, cx);
        }
        if auto && line.is_empty() {
            return self.show_toast(tr("Enter the command that tells whether it works").into(), true, cx);
        }
        // The command is the user's, what it runs is the project's.
        if auto && !self.require_trust(cx) {
            return;
        }
        self.save_all(cx);
        let test = Test { line, root: self.root.clone(), env: self.terminal_activation(cx).map(|a| a.env).unwrap_or_default() };
        let running = auto.then(|| Running { cancel: Arc::new(AtomicBool::new(false)), now: Default::default(), log: Log::default() });
        let r2 = running.clone();
        let job = move |r: &Repo| {
            if !going_on {
                match r.bisect_start(&bad, &good, stash) {
                    // Two neighbours: nothing to test.
                    Ok(s) if s.result.is_some() => return finish(r, &s),
                    Ok(s) if r2.is_none() => return (Ok(left(&s)), None),
                    Ok(_) => {}
                    Err(e) => return (Err(e), None),
                }
            }
            let Some(run) = &r2 else { return (Ok(String::new()), None) };
            match r.bisect_run(!going_on, |s| test.run(s, run)) {
                Ok(Some(s)) if s.result.is_some() => finish(r, &s),
                Ok(_) => (Ok(tr("Paused: go on by hand or with a command, or stop the search").into()), None),
                Err(e) => (Err(e), None),
            }
        };
        if !self.bisect_op(job, cx) {
            return;
        }
        self.flow.dialog = None;
        self.flow.bisect.bad = None;
        self.flow.bisect.found = None;
        self.flow.bisect.running = running;
        self.bottom = Some(BottomTool::Git);
        if auto {
            self.bisect_watch(cx);
        }
    }

    /// Runs a step of the search and shows what it found. False: another operation is running.
    fn bisect_op(&mut self, job: impl FnOnce(&Repo) -> (git::Result<String>, Option<Found>) + Send + 'static, cx: &mut Context<Self>) -> bool {
        let done = |this: &mut Self, _: bool, found: Option<Found>, cx: &mut Context<Self>| {
            this.flow.bisect.running = None;
            if let Some(f) = found {
                let first = f.commits[0].hash.clone();
                this.flow.bisect.found = Some(f);
                this.reveal_commit(first, cx);
            }
            cx.notify();
        };
        self.git_op_with(tr("Find the Broken Commit"), job, done, cx)
    }

    /// The progress is redrawn while the command runs.
    fn bisect_watch(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(300)).await;
            let going = this.update(cx, |this, cx| {
                cx.notify();
                this.flow.bisect.running.is_some()
            });
            if !going.unwrap_or(false) {
                break;
            }
        })
        .detach();
    }

    pub(super) fn bisect_mark(&mut self, v: Verdict, cx: &mut Context<Self>) {
        self.save_all(cx);
        self.bisect_op(move |r| step(r, r.bisect_mark(v)), cx);
    }

    /// Stop: the command first, then the search.
    pub(super) fn bisect_stop(&mut self, cx: &mut Context<Self>) {
        if let Some(r) = &self.flow.bisect.running {
            r.cancel.store(true, Ordering::Relaxed);
            return cx.notify();
        }
        self.save_all(cx);
        self.bisect_op(
            |r| match r.bisect_state() {
                Ok(s) => finish(r, &s.unwrap_or_default()),
                Err(e) => (Err(e), None),
            },
            cx,
        );
    }

    /// The diff of the commit that was found.
    pub(super) fn bisect_diff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(hash) = self.flow.bisect.found.as_ref().map(|f| f.commits[0].hash.clone()) else { return };
        let Some(repo) = self.git(cx).map(|g| g.repo.clone()) else { return };
        let of = hash.clone();
        let task = cx.background_executor().spawn(async move { repo.commit_files(&of).unwrap_or_default() });
        cx.spawn_in(window, async move |this, cx| {
            let files = task.await;
            let _ = this.update_in(cx, |this, window, cx| match files.first() {
                Some(f) => this.show_commit_diff(&hash, f, window, cx),
                None => this.show_toast(tr("The commit changes no files").into(), false, cx),
            });
        })
        .detach();
    }

    pub(super) fn bisect_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match key {
            "escape" => self.close_flow(window, cx),
            "enter" => self.bisect_start(cx),
            _ => return false,
        }
        true
    }

    /// The bar over the Git log: the search in progress, or its result.
    pub(super) fn render_bisect_bar(&self, cx: &Context<Self>) -> Option<gpui::AnyElement> {
        let g = self.git(cx)?;
        let busy = g.busy.is_some();
        let ui = &self.flow.bisect;
        let bar = || {
            div()
                .flex_shrink_0()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .px(px(10.))
                .py(px(6.))
                .border_b_1()
                .border_color(Theme::divider())
                .bg(Theme::panel())
                .text_size(ui_px(12.5))
        };
        let text = |main: String, more: String| {
            div()
                .flex_1()
                .min_w(px(180.))
                .child(div().one_line().child(main))
                .child(div().one_line().text_size(ui_px(12.)).text_color(Theme::text_muted()).child(more))
        };
        if let Some(r) = &ui.running {
            let now = r.now.lock().map(|b| b.clone()).unwrap_or_default();
            let main = if now.current.is_empty() { tr("Starting the search…").to_string() } else { trf("Testing “{subject}”", &[("subject", &now.subject)]) };
            let last = r.log.last().unwrap_or_default();
            let more = if now.current.is_empty() { String::new() } else { format!("{} · {last}", left(&now)) };
            return Some(
                bar()
                    .child(text(main, more))
                    .child(small_button("bisect-pause", tr("Pause"), false).on_click(cx.listener(|this, _, _, cx| this.bisect_stop(cx))))
                    .into_any_element(),
            );
        }
        if let Some(b) = &g.extras.bisect {
            let main = trf("Does it work in “{subject}”?", &[("subject", &b.subject)]);
            let mark = |id: &'static str, label: &'static str, v: Verdict, cx: &Context<Self>| {
                small_button(id, label, false).on_click(cx.listener(move |this, _, _, cx| this.bisect_mark(v, cx)))
            };
            return Some(
                bar()
                    .child(text(main, format!("{} · {}", b.current.get(..8).unwrap_or_default(), left(b))))
                    .when(!busy && b.result.is_none(), |x| {
                        x.child(mark("bisect-good", tr("Good"), Verdict::Good, cx))
                            .child(mark("bisect-bad", tr("Bad"), Verdict::Bad, cx))
                            .child(mark("bisect-skip", tr("Skip"), Verdict::Skip, cx))
                            .child(small_button("bisect-run", tr("Run a Command…"), false).on_click(cx.listener(|this, _, w, cx| {
                                let (bad, good) = (field("", cx), field("", cx));
                                this.bisect_form(bad, good, true, w, cx)
                            })))
                    })
                    .when(!busy, |x| x.child(small_button("bisect-stop", tr("Stop and Go Back"), false).on_click(cx.listener(|this, _, _, cx| this.bisect_stop(cx)))))
                    .into_any_element(),
            );
        }
        if let Some(f) = &ui.found {
            let first = f.commits.first()?;
            let main = if f.commits.len() == 1 {
                trf("“{subject}” broke it", &[("subject", &first.subject)])
            } else {
                trf("One of these {n} commits broke it (the ones between were skipped)", &[("n", &f.commits.len().to_string())])
            };
            let more = if f.commits.len() == 1 {
                format!("{} · {} · {}", first.short(), first.author, fmt_time(first.time))
            } else {
                f.commits.iter().map(|c| format!("{} {}", c.short(), c.subject)).collect::<Vec<_>>().join(" · ")
            };
            let hash = first.hash.clone();
            return Some(
                bar()
                    .child(crate::icons::ui_icon("circle-check", 16., Theme::file_added()))
                    .child(text(main, more))
                    .child(small_button("bisect-diff", tr("Show Diff"), true).on_click(cx.listener(|this, _, w, cx| this.bisect_diff(w, cx))))
                    .child(small_button("bisect-show", tr("Show in Log"), false).on_click(cx.listener(move |this, _, _, cx| this.reveal_commit(hash.clone(), cx))))
                    .child(small_button("bisect-close", tr("Close"), false).on_click(cx.listener(|this, _, _, cx| {
                        this.flow.bisect.found = None;
                        cx.notify();
                    })))
                    .into_any_element(),
            );
        }
        g.extras.stash_waits.then(|| {
            bar()
                .child(text(tr("The changes stashed before a search are not back yet").into(), String::new()))
                .when(!busy, |x| x.child(small_button("bisect-back", tr("Put Them Back"), true).on_click(cx.listener(|this, _, _, cx| this.bisect_stop(cx)))))
                .into_any_element()
        })
    }

    pub(super) fn render_bisect_dialog(&self, d: &BisectDialog, window: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let label = |t: &'static str| div().w(px(96.)).flex_shrink_0().text_color(Theme::text_muted()).child(t);
        let field_el = |e: &Entity<Editor>, placeholder: &'static str| {
            let focused = e.read(cx).focus_handle(cx).is_focused(window);
            ui_kit::editor_field(e, placeholder, focused, false, ui_kit::CONTROL_H, cx).flex_1().min_w_0()
        };
        // The subject of the commit in a field, when the log knows it.
        let subject = |e: &Entity<Editor>| {
            let typed = e.read(cx).text_string();
            let typed = typed.trim();
            let log = self.git(cx).map(|g| &g.log);
            let c = log.into_iter().flatten().find(|c| (typed.len() >= 4 && c.hash.starts_with(typed)) || (typed == "HEAD" && c.refs.iter().any(|r| r == "HEAD" || r.starts_with("HEAD -> "))));
            c.map(|c| div().pl(px(104.)).one_line().text_size(ui_px(12.)).text_color(Theme::text_dim()).child(c.subject.clone()))
        };
        let row = || div().flex().items_center().gap(px(8.));
        let commits = (!d.going_on).then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(row().child(label(tr("It worked in:"))).child(field_el(&d.good, tr("A commit, tag or branch"))))
                .children(subject(&d.good))
                .child(row().child(label(tr("It is broken in:"))).child(field_el(&d.bad, tr("A commit, tag or branch"))))
                .children(subject(&d.bad))
        });
        let choice = |id: &'static str, text: &'static str, auto: bool, cx: &Context<Self>| {
            ui_kit::chip(id, tr(text).to_string(), d.auto == auto, false).on_click(cx.listener(move |this, _, w, cx| {
                let Some(d) = this.bisect_dialog() else { return };
                d.auto = auto;
                let to = if auto { d.command.clone() } else { d.good.clone() };
                w.focus(&to.read(cx).focus_handle(cx));
                cx.notify();
            }))
        };
        let how = (!d.going_on).then(|| {
            row()
                .pt(px(8.))
                .child(label(tr("Test it:")))
                .child(choice("bisect-by-hand", i18n::mark("By hand"), false, cx))
                .child(choice("bisect-by-command", i18n::mark("With a command"), true, cx))
        });
        let about = if d.auto {
            tr("The command runs in each commit that is checked out: 0 means it works, 125 that this commit can't be tested, anything else that it is broken.")
        } else {
            tr("Each commit to test is checked out here. Try it, then press Good, Bad or Skip in the Git window.")
        };
        let stash = d.uncommitted.is_some_and(|n| n > 0);
        dialog_frame("bisect-dialog", 640., tr("Find the Commit That Broke It"))
            .children(commits)
            .children(how)
            .when(d.auto, |x| x.child(row().pt(px(8.)).child(label(tr("Command:"))).child(field_el(&d.command, "python -m pytest tests/test_app.py"))))
            .child(div().pt(px(8.)).text_size(ui_px(12.)).text_color(Theme::text_muted()).child(about))
            .children(stash.then(|| {
                div()
                    .pt(px(8.))
                    .text_size(ui_px(12.))
                    .text_color(Theme::hues().orange)
                    .child(trf("Uncommitted changes ({n}) will be stashed first and put back at the end.", &[("n", &d.uncommitted.unwrap_or(0).to_string())]))
            }))
            .child(
                div()
                    .pt(px(14.))
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(button("bisect-start", if stash { tr("Stash and Start") } else { tr("Start") }, true).on_click(cx.listener(|this, _, _, cx| this.bisect_start(cx))))
                    .child(button("bisect-cancel", tr("Cancel"), false).on_click(cx.listener(|this, _, w, cx| this.close_flow(w, cx)))),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_codes() {
        assert_eq!(verdict(Some(0), false), Some(Verdict::Good));
        assert_eq!(verdict(Some(1), true), Some(Verdict::Bad));
        assert_eq!(verdict(Some(125), false), Some(Verdict::Skip));
        assert_eq!((verdict(Some(5), true), verdict(Some(5), false)), (Some(Verdict::Skip), Some(Verdict::Bad)));
        assert_eq!(verdict(Some(127), true), None);
        assert_eq!(verdict(None, false), Some(Verdict::Bad), "killed");
    }
}
