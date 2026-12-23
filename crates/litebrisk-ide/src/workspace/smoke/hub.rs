//! LITEBRISK_IDE_SMOKE_HUB=1 on an empty folder: GitHub Actions and Issues against a made-up
//! repository (`fake_gh.rs`, this program itself in place of `gh`; nothing leaves the
//! computer). A run that goes on until it ends, a failed one with its log, error, search,
//! annotations and artifacts, a workflow run by hand, marks in the log and the gutter; an
//! issue read, answered, made from a TODO and worked on, and the way back from it. Exits with
//! 1 on a failure. `=live`, `=failed`, `=matrix`, `=log`, `=notes`, `=artifacts`, `=trend`,
//! `=form`, `=code`, `=issue`, `=new-issue`, `=tasks` and `=git` stay open there (for ui-shot).

use crate::fake_gh;
use crate::workspace::{Tab, Workspace};
use gpui::{AsyncWindowContext, Context, WeakEntity, Window};
use keymap::Action;
use std::path::Path;
use std::time::Duration;

type This = WeakEntity<Workspace>;

const PRICES: &str = "\"\"\"Prices of the shop.\"\"\"\n\n\ndef total(prices):\n    result = None\n    for p in prices:\n        result = result + p\n    return result\n\n\n# TODO(ann): round to cents\ndef discount(price, percent):\n    return price * (100 - percent) / 100\n";
const SETTINGS: &str = "import json\n\nSETTINGS = json.load(open(\"settings.json\"))\n";
const CI: &str = "name: CI\non: push\njobs:\n  lint:\n    runs-on: ubuntu-latest\n    steps:\n      - run: ruff check .\n  test:\n    needs: lint\n    strategy:\n      matrix:\n        os: [ubuntu-latest, windows-latest]\n        python: ['3.11', '3.12', '3.13']\n    runs-on: ${{ matrix.os }}\n    steps:\n      - run: pytest\n  docs:\n    needs: lint\n    runs-on: ubuntu-latest\n    steps:\n      - run: mkdocs build\n  package:\n    needs: [test, docs]\n    runs-on: ubuntu-latest\n    steps:\n      - run: python -m build\n";

fn run_git(dir: &Path, args: &[&str]) -> Option<String> {
    let mut c = std::process::Command::new("git");
    platform::process::no_window(&mut c);
    c.arg("-C").arg(dir).args(["-c", "user.name=Ann Example", "-c", "user.email=ann@example.com", "-c", "core.autocrlf=false"]).args(args);
    c.output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

fn project(root: &Path) -> Option<String> {
    run_git(root, &["init", "-q", "-b", "main"])?;
    run_git(root, &["remote", "add", "origin", "https://github.com/example/shop.git"])?;
    for (path, text) in [("shop/prices.py", PRICES), ("shop/settings.py", SETTINGS), (".github/workflows/ci.yml", CI)] {
        let file = root.join(path);
        std::fs::create_dir_all(file.parent()?).ok()?;
        std::fs::write(file, text).ok()?;
        run_git(root, &["add", path])?;
        run_git(root, &["commit", "-q", "-m", &format!("Add {path}")])?;
    }
    run_git(root, &["rev-parse", "HEAD"])
}

impl Workspace {
    pub(in crate::workspace) fn hub_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let which = std::env::var("LITEBRISK_IDE_SMOKE_HUB").unwrap_or_default();
        let all = which == "1";
        let root = self.root.clone();
        let fake = root.parent().unwrap_or(&root).join("gh");
        // The real `gh` is never started: this program answers in its place.
        std::env::set_var("LITEBRISK_IDE_GH", std::env::current_exe().unwrap_or_default());
        std::env::set_var(fake_gh::DIR, &fake);
        let head = std::fs::create_dir_all(&fake).ok().and_then(|()| project(&root));
        let ready = head.as_ref().is_some_and(|h| std::fs::write(fake.join("head"), h).is_ok());
        self.pulls.service = Some(git::github::Service::GitHub);
        let calls = move || std::fs::read_to_string(fake.join("calls.log")).unwrap_or_default();
        cx.spawn_in(window, async move |this, cx| {
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            let failed = std::cell::Cell::new(false);
            let check = |ok: bool, what: String| {
                eprintln!("smoke-hub: {} {what}", if ok { "ok" } else { "FAIL" });
                failed.set(failed.get() || !ok);
            };
            let until = async |this: &This, cx: &mut AsyncWindowContext, seconds: u32, done: &dyn Fn(&Workspace, &gpui::App) -> bool| {
                for _ in 0..seconds * 20 {
                    if this.update(cx, |t, cx| done(t, cx)).unwrap_or(false) {
                        return true;
                    }
                    pause(50).await;
                }
                false
            };
            let run = |cx: &mut AsyncWindowContext, a: Action| {
                let _ = this.update_in(cx, |t, window, cx| t.dispatch(a, window, cx));
            };
            let act = |cx: &mut AsyncWindowContext, what: &str| {
                let _ = this.update_in(cx, |t, window, cx| t.actions_do(what, window, cx));
            };
            let press = |cx: &mut AsyncWindowContext, keys: &str| {
                let _ = this.update_in(cx, |t, window, cx| t.smoke_press(keys, window, cx));
            };
            let seen = |cx: &mut AsyncWindowContext| this.update(cx, |t, cx| t.actions_seen(cx)).unwrap_or_default();
            check(ready, "a repository with a workflow".into());
            let file = root.join("shop/prices.py");
            let _ = this.update_in(cx, |t, window, cx| {
                t.set_git(git::Repo::discover(&t.root).map(|repo| crate::workspace::git_ui::Git::new(repo, cx)), cx);
                t.refresh_git_now(cx);
                t.open_file(&file, window, cx);
            });
            until(&this, cx, 10, &|t, cx| t.git(cx).is_some_and(|g| g.loaded)).await;
            pause(700).await;
            check(calls().is_empty(), format!("nothing asked before the tab is opened: {:?}", calls()));

            // Actions: the run that goes on.
            run(cx, Action::ViewActions);
            let up = until(&this, cx, 10, &|t, cx| {
                let s = t.actions_seen(cx);
                s.runs > 10 && s.jobs == 9 && s.nodes == 4
            })
            .await;
            let s = seen(cx);
            check(up && s.state == "Running", format!("the runs of main, the newest with its graph: {s:?}"));
            if which == "live" {
                return;
            }
            if all {
                let ended = until(&this, cx, 40, &|t, cx| t.actions_seen(cx).state == "Passed").await;
                check(ended, format!("it is followed until its end: {:?}", seen(cx).state));
            }
            // The failed one below it.
            press(cx, "down");
            let up = until(&this, cx, 10, &|t, cx| {
                let s = t.actions_seen(cx);
                s.state == "Failed" && s.nodes == 4 && s.notes == 2
            })
            .await;
            check(up, format!("the failed run with its annotations: {:?}", seen(cx)));
            match which.as_str() {
                "failed" => return,
                "matrix" => return act(cx, "open matrix"),
                "notes" => return act(cx, "notes"),
                "artifacts" => return act(cx, "artifacts"),
                "trend" => return act(cx, "trend"),
                _ => {}
            }
            act(cx, "log");
            let at_error = until(&this, cx, 10, &|t, cx| t.actions_seen(cx).log_at.contains("##[error]") || t.actions_seen(cx).log_at.contains("Process completed")).await;
            check(at_error, format!("the log opens at the error: {:?}", seen(cx)));
            press(cx, "ctrl-f");
            let _ = this.update_in(cx, |t, window, cx| t.smoke_type("prices.py", window, cx));
            let found = until(&this, cx, 5, &|t, cx| t.actions_seen(cx).hits >= 2).await;
            check(found, format!("the search finds the file: {} places", seen(cx).hits));
            press(cx, "enter");
            if which == "log" {
                press(cx, "escape f2");
                return act(cx, "times");
            }
            press(cx, "escape");
            act(cx, "error place");
            let place = |t: &Workspace, cx: &gpui::App| t.active_editor().map(|e| (e.read(cx).path.clone(), e.read(cx).caret_line_col().0));
            let want = Some((Some(root.join("shop/prices.py")), 6));
            let there = until(&this, cx, 10, &|t, cx| place(t, cx) == want).await;
            check(there, format!("the path in the log opens the file at the line: {:?}", this.update(cx, |t, cx| place(t, cx))));
            let noted = this.update(cx, |t, cx| t.active_editor().is_some_and(|e| e.read(cx).run_note_at(6).is_some())).unwrap_or(false);
            check(noted, "the annotation stands at its line".into());
            if which == "code" {
                return;
            }
            if all {
                act(cx, "artifacts");
                check(until(&this, cx, 5, &|t, cx| t.actions_seen(cx).artifacts == 3).await, "three artifacts".into());
                act(cx, "trend");
                check(until(&this, cx, 5, &|t, cx| t.actions_seen(cx).trend > 10).await, "the trend of the workflow".into());
                act(cx, "rerun failed");
                let asked = seen(cx).question;
                check(!asked.is_empty() && !calls().contains("rerun"), format!("a question first: {asked}"));
                act(cx, "send");
                until(&this, cx, 5, &|t, cx| t.actions_seen(cx).question.is_empty()).await;
                check(calls().contains("rerun-failed-jobs --input - {\"enable_debug_logging\":true}"), "then the failed jobs run again with debug logging".into());
            }
            if all || which == "form" {
                act(cx, "form");
                let up = until(&this, cx, 5, &|t, cx| t.actions_seen(cx).inputs == 2).await;
                check(up, format!("the form of the workflow's inputs: {}", seen(cx).inputs));
                if which == "form" {
                    return;
                }
                act(cx, "submit");
                act(cx, "send");
                until(&this, cx, 5, &|t, cx| t.actions_seen(cx).question.is_empty()).await;
                let sent = calls().lines().find(|l| l.contains("dispatches")).unwrap_or_default().to_string();
                check(sent.contains("\"coverage\":\"true\"") && sent.contains("\"python\":\"3.12\"") && sent.contains("\"ref\":\"main\""), format!("run by hand: {sent}"));
            }
            if all || which == "git" {
                let marks = this.update_in(cx, |t, _, cx| (t.branch_mark(cx).is_some(), t.git(cx).and_then(|g| g.status.head.clone()))).ok();
                check(marks.as_ref().is_some_and(|m| m.0), format!("the branch has a mark: {marks:?}"));
                let ci = root.join(".github/workflows/ci.yml");
                let _ = this.update_in(cx, |t, window, cx| t.open_file(&ci, window, cx));
                pause(400).await;
                let marked = this.update(cx, |t, cx| t.active_editor().cloned().map(|e| e.update(cx, |e, _| e.workflow_result()))).ok().flatten();
                check(marked == Some(Some(run::TestStatus::Passed)), format!("the workflow's last result in its gutter: {marked:?}"));
                if which == "git" {
                    return run(cx, Action::ToggleGitWindow);
                }
            }
            if all {
                let fake = root.parent().unwrap_or(&root).join("gh");
                let _ = std::fs::write(fake.join("limit"), "0");
                run(cx, Action::ViewActions);
                act(cx, "refresh");
                let told = until(&this, cx, 5, &|t, cx| t.actions_seen(cx).error.contains("limit")).await;
                check(told && seen(cx).runs > 10, format!("out of calls: said, and the list stays: {:?}", seen(cx).error));
                let _ = std::fs::remove_file(fake.join("limit"));
                let _ = this.update(cx, |t, cx| {
                    t.bottom = None;
                    cx.notify();
                });
                pause(11_000).await;
                let before = calls().len();
                pause(12_000).await;
                check(calls().len() == before, "a hidden tab asks nothing".into());
            }

            // Issues.
            run(cx, Action::ViewIssues);
            let up = until(&this, cx, 10, &|t, cx| t.issues_seen(cx).0 == 5 && t.issues_seen(cx).1 == 2).await;
            check(up, format!("the open issues, the first one read: {:?}", this.update(cx, |t, cx| t.issues_seen(cx))));
            if which == "issue" {
                return;
            }
            let issue = |cx: &mut AsyncWindowContext, what: &str| {
                let _ = this.update_in(cx, |t, window, cx| t.issues_do(what, window, cx));
            };
            if all {
                issue(cx, "comment");
                press(cx, "ctrl-enter");
                let asked = this.update(cx, |t, cx| t.issues_seen(cx).2).unwrap_or_default();
                check(asked.contains("#57") && !calls().contains("Fixed in the"), format!("a comment asks first: {asked}"));
                press(cx, "escape");
                check(!calls().contains("Fixed in the"), "Escape sends nothing".into());
            }
            if all || which == "new-issue" {
                let _ = this.update_in(cx, |t, window, cx| {
                    t.open_file(&file, window, cx);
                    if let Some(e) = t.active_editor().cloned() {
                        e.update(cx, |e, cx| e.move_to_line(10, cx));
                    }
                    t.dispatch(Action::CreateIssue, window, cx);
                });
                let made = until(&this, cx, 5, &|t, cx| t.issues_seen(cx).3 == "Round to cents").await;
                let s = this.update(cx, |t, cx| t.issues_seen(cx)).unwrap_or_default();
                // The commit is not pushed: no link that opens nothing.
                check(made && s.4.contains("shop/prices.py:11") && s.4.contains("```py"), format!("an issue from the TODO: {:?} {:?}", s.3, s.4));
                if which == "new-issue" {
                    return;
                }
                press(cx, "escape");
            }
            issue(cx, "start");
            press(cx, "enter");
            let branch = |t: &Workspace, cx: &gpui::App| t.git(cx).and_then(|g| g.status.branch.clone()).unwrap_or_default();
            let on = until(&this, cx, 10, &|t, cx| branch(t, cx) == "57-total-of-an-empty-cart-is-an-error").await;
            let message = this.update(cx, |t, cx| t.git(cx).map(|g| g.message.read(cx).text_string())).ok().flatten().unwrap_or_default();
            check(on, format!("work starts on a branch: {:?}", this.update(cx, |t, cx| branch(t, cx))));
            check(message.ends_with("(#57)"), format!("the commit message names the issue: {message}"));
            let settings = root.join("shop/settings.py");
            let _ = this.update_in(cx, |t, window, cx| t.open_file(&settings, window, cx));
            run(cx, Action::OpenTask);
            until(&this, cx, 5, &|t, _| t.structure.len() == 7).await;
            let rows = this.update(cx, |t, _| t.structure.len()).unwrap_or(0);
            check(rows == 7, format!("Open Task lists the task, the work without one, four other issues: {rows}"));
            if which == "tasks" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| t.pick_task(crate::workspace::hub::tasks::TaskPick::Open(None), window, cx));
            let open = |t: &Workspace, cx: &gpui::App| -> Vec<String> {
                t.tabs.iter().filter_map(|t| match t { Tab::Editor(e) => Some(e.read(cx).title()), _ => None }).collect()
            };
            let back = until(&this, cx, 10, &|t, cx| branch(t, cx) == "main" && !open(t, cx).iter().any(|t| t == "settings.py")).await;
            check(back, format!("back on main with its files: {:?}", this.update(cx, |t, cx| open(t, cx))));
            let _ = this.update_in(cx, |t, window, cx| t.pick_task(crate::workspace::hub::tasks::TaskPick::Open(Some(57)), window, cx));
            let again = until(&this, cx, 10, &|t, cx| open(t, cx).iter().any(|t| t == "settings.py")).await;
            check(again, format!("the task's files come back with it: {:?}", this.update(cx, |t, cx| open(t, cx))));

            let sent = calls().lines().filter(|l| l.contains("--method")).count();
            check(sent == 2, format!("only the two confirmed requests were sent: {sent}"));
            std::process::exit(i32::from(failed.get()));
        })
        .detach();
    }
}
