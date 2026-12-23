//! `LITEBRISK_IDE_SMOKE_GITFLOW=1|<part>` (empty folder, needs git; everything happens in a
//! repository made there): Git hooks that stop a commit and change a file, the search for keys
//! in a commit, Undo of it, tabs per branch, worktrees, the search for a broken commit by hand
//! and with a command, others' commits in the log and in the card. `=options`, `=hooks`,
//! `=guard`, `=undo`, `=worktrees`, `=bisect`, `=found` or `=news` stop there with the window
//! open. Exits with code 1 on a failed check.

use crate::last_session::Session;
use crate::workspace::git_flow_ui::FlowDialog;
use crate::workspace::{LeftTool, PopupKind, Workspace};
use git::Verdict;
use gpui::{AsyncWindowContext, Context, WeakEntity, Window};
use keymap::Action;
use std::path::Path;
use std::time::{Duration, Instant};

const DAY: u64 = 24 * 60 * 60;
/// Fails the first time as pre-commit does, and changes a file.
const HOOK: &str = "#!/bin/sh\nif [ -f .hooked ]; then exit 0; fi\ntouch .hooked\nprintf 'x = 1\\n' > a.py\necho 'black....................Failed'\necho '- hook id: black'\necho '- files were modified by this hook'\necho 'flake8...................Failed'\necho '- hook id: flake8'\necho '- exit code: 1'\necho\necho 'b é.py:2:5: F401 unused import'\nexit 1\n";

async fn wait(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext, f: impl Fn(&Workspace, &gpui::App) -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(30) {
        // Read after a refresh and between operations only.
        if this.update(cx, |t, cx| t.git(cx).is_some_and(|g| g.loaded && g.busy.is_none() && !g.refreshing) && f(t, cx)).unwrap_or(false) {
            return true;
        }
        cx.background_executor().timer(Duration::from_millis(100)).await;
    }
    false
}

fn git(root: &Path, args: &[&str]) -> Option<String> {
    let mut c = std::process::Command::new("git");
    platform::process::no_window(&mut c);
    c.arg("-C").arg(root).args(["-c", "commit.gpgsign=false"]).args(args);
    let o = c.output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

fn names(t: &Workspace, cx: &gpui::App) -> Vec<String> {
    t.tabs.iter().filter_map(|t| if let crate::workspace::Tab::Editor(e) = t { Some(e.read(cx).title()) } else { None }).collect()
}

impl Workspace {
    fn smoke_commit(&mut self, message: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.git(cx).map(|g| g.message.clone()) else { return };
        m.update(cx, |e, cx| e.replace_all_text(message, cx));
        if let Some(mut g) = self.git_mut(cx) {
            let all = g.status.changes.clone();
            all.iter().for_each(|c| g.set_included(c, true));
        }
        self.do_commit(false, window, cx);
    }

    pub(in crate::workspace) fn gitflow_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let part = std::env::var("LITEBRISK_IDE_SMOKE_GITFLOW").unwrap_or_default();
        let root = self.root.clone();
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-gitflow: {}{what}", if ok { "ok " } else { "FAIL " });
                failed |= !ok;
            };
            pause(800).await;
            let write = |name: &str, text: &str| {
                let _ = std::fs::write(root.join(name), text);
            };
            let run = |args: &[&str]| git(&root, args);
            run(&["init", "-q", "-b", "main"]);
            run(&["config", "user.name", "Me"]);
            run(&["config", "user.email", "me@example.com"]);
            run(&["config", "commit.gpgsign", "false"]);
            write(".gitignore", ".hooked\n");
            write("a.py", "x = 0\n");
            write("b é.py", "one = 1\ntwo = 2\nthree = 3\n");
            run(&["add", "."]);
            check(run(&["commit", "-qm", "Start"]).is_some(), "a repository");
            let _ = this.update_in(cx, |t, window, cx| {
                t.start_git(cx);
                t.left = Some(LeftTool::Commit);
                window.refresh();
            });
            check(wait(&this, cx, |t, cx| t.branch_label(cx) == "main").await, "read");

            // Hooks.
            write(".pre-commit-config.yaml", "repos:\n- repo: local\n  hooks:\n  - id: black\n  - id: flake8\n");
            // With pre-commit on PATH (a stand-in will do) it installs the hook; without, it is offered.
            let _ = std::fs::create_dir_all(root.join(".git/hooks"));
            let tool = platform::process::on_path("pre-commit").is_some();
            let _ = this.update_in(cx, |t, w, cx| t.dispatch(Action::InstallGitHooks, w, cx));
            let hook = root.join(".git/hooks/pre-commit");
            let answered = wait(&this, cx, |t, _| if tool { hook.is_file() } else { t.install_offer.is_some() || t.toast.is_some() }).await;
            check(answered, if tool { "pre-commit installs the hook" } else { "without pre-commit: installing it is offered" });
            let _ = this.update(cx, |t, _| t.install_offer = None);
            let _ = super::write_script(&root.join(".git/hooks/pre-commit"), HOOK);
            write("b é.py", "one = 1\ntwo = 22\nthree = 3\n");
            let _ = this.update(cx, |t, cx| t.refresh_git(cx));
            let changed = wait(&this, cx, |t, cx| t.git(cx).is_some_and(|g| g.status.changes.len() == 2)).await;
            check(changed, "two changes");
            if part == "options" {
                let _ = this.update(cx, |t, cx| t.toggle_commit_options(cx));
                return;
            }
            let _ = this.update_in(cx, |t, w, cx| t.smoke_commit("Twenty two", w, cx));
            check(wait(&this, cx, |t, cx| t.checks_question(cx).is_some()).await, "the hook stops the commit");
            let asked = this.update(cx, |t, cx| t.checks_question(cx)).ok().flatten().unwrap_or_default();
            check(asked.contains("black, flake8") && asked.contains("a.py"), &format!("asked: {asked}"));
            let _ = this.update_in(cx, |t, w, cx| t.checks_review(w, cx));
            pause(300).await;
            let placed = this.update(cx, |t, _| t.problems.project.iter().flatten().flatten().any(|p| p.file.ends_with("b é.py") && p.start.line == 1)).unwrap_or(false);
            check(placed, "the place in a file with a space in its name is in Problems");
            let _ = std::fs::remove_file(root.join(".hooked"));
            let _ = this.update_in(cx, |t, w, cx| t.smoke_commit("Twenty two", w, cx));
            if part == "hooks" {
                return;
            }
            check(wait(&this, cx, |t, cx| t.checks_question(cx).is_some()).await, "stopped again");
            let _ = this.update_in(cx, |t, w, cx| t.checks_commit_again(w, cx));
            check(wait(&this, cx, |t, cx| t.git(cx).is_some_and(|g| g.status.changes.is_empty())).await, "Commit Again takes the changed file too");
            let listed = this.update(cx, |t, _| t.problems.project.is_some()).unwrap_or(true);
            check(run(&["log", "-1", "--format=%s"]).as_deref() == Some("Twenty two") && !listed, "committed, and the problems of the hooks are gone");

            // Keys. Put together here: the repository itself holds none.
            let token = format!("ghp_{}", "aB3dE5gH7jK9mN1pQ3sT5vW7yZ9bC1dE3fG5");
            write("keys.py", &format!("A = 1\nTOKEN = \"{token}\"\n"));
            let _ = this.update(cx, |t, cx| t.refresh_git(cx));
            wait(&this, cx, |t, cx| t.git(cx).is_some_and(|g| g.status.changes.len() == 1)).await;
            let _ = this.update_in(cx, |t, w, cx| t.smoke_commit("Keys", w, cx));
            check(wait(&this, cx, |t, cx| t.checks_question(cx).is_some()).await, "a token stops the commit");
            let asked = this.update(cx, |t, cx| t.checks_question(cx)).ok().flatten().unwrap_or_default();
            check(asked.starts_with("keys.py:2") && !asked.contains(&token[4..10]), &format!("asked: {asked}"));
            if part == "guard" {
                return;
            }
            let _ = this.update_in(cx, |t, w, cx| t.checks_allow(w, cx));
            check(wait(&this, cx, |t, cx| t.git(cx).is_some_and(|g| g.status.changes.is_empty())).await, "allowed for good, committed");

            // Undo.
            check(wait(&this, cx, |t, _| t.toast_undo().is_some()).await, "an Undo link");
            let _ = this.update(cx, |t, cx| t.toast_undo_clicked(cx));
            let back = wait(&this, cx, |t, cx| t.git(cx).is_some_and(|g| g.status.changes.len() == 1 && g.message.read(cx).text_string() == "Keys")).await;
            check(back && root.join("keys.py").is_file(), "the commit is undone, its change and message are back");
            let _ = this.update_in(cx, |t, w, cx| t.smoke_commit("Keys", w, cx));
            check(wait(&this, cx, |t, cx| t.git(cx).is_some_and(|g| g.status.changes.is_empty())).await, "not asked about again");
            let _ = this.update_in(cx, |t, w, cx| t.dispatch(Action::UndoGitAction, w, cx));
            let listed = wait(&this, cx, |t, _| matches!(&t.flow.dialog, Some(FlowDialog::Undo(d)) if d.actions.as_ref().is_some_and(|a| a.len() >= 4))).await;
            check(listed, "the list of actions");
            if part == "undo" {
                return;
            }
            let _ = this.update_in(cx, |t, w, cx| t.close_flow(w, cx));

            // Tabs per branch.
            run(&["branch", "side"]);
            let _ = this.update_in(cx, |t, w, cx| {
                for f in ["a.py", "b é.py"] {
                    t.open_file(&root.join(f), w, cx);
                }
                if let Some(e) = t.active_editor().cloned() {
                    e.update(cx, |e, cx| e.restore_view(2, 3, 0., cx));
                }
                t.reload_git(cx);
            });
            let side = |t: &Workspace, cx: &gpui::App| t.git(cx).and_then(|g| g.branches.iter().find(|b| b.name == "side").cloned());
            check(wait(&this, cx, |t, cx| side(t, cx).is_some()).await, "a second branch");
            let _ = this.update(cx, |t, cx| {
                if let Some(b) = side(t, cx) {
                    t.checkout(b, cx);
                }
            });
            check(wait(&this, cx, |t, cx| t.branch_label(cx) == "side").await, "on side");
            pause(500).await;
            check(this.update(cx, |t, cx| names(t, cx).len() == 2).unwrap_or(false), "a new branch keeps the tabs");
            let _ = this.update_in(cx, |t, w, cx| {
                for _ in 0..2 {
                    t.close_tab(0, w, cx);
                }
                t.open_file(&root.join("keys.py"), w, cx);
            });
            // Outside the IDE.
            run(&["checkout", "-q", "main"]);
            let _ = this.update(cx, |t, cx| t.refresh_git(cx));
            let there = wait(&this, cx, |t, cx| names(t, cx) == ["a.py", "b é.py"]).await;
            let shown = this.update(cx, |t, cx| (names(t, cx), t.active_editor().map(|e| e.read(cx).caret_line_col())));
            check(there && shown.as_ref().is_ok_and(|s| s.1 == Some((2, 3))), &format!("the tabs of main are back: {shown:?}"));
            run(&["checkout", "-q", "side"]);
            let _ = this.update(cx, |t, cx| t.refresh_git(cx));
            check(wait(&this, cx, |t, cx| names(t, cx) == ["keys.py"]).await, "and those of side");
            run(&["checkout", "-q", "main"]);
            let _ = this.update(cx, |t, cx| t.refresh_git(cx));
            wait(&this, cx, |t, cx| t.branch_label(cx) == "main").await;

            // Worktrees.
            let _ = this.update_in(cx, |t, w, cx| {
                let b = side(t, cx);
                t.open_worktrees(b.as_ref(), w, cx);
            });
            let filled = wait(&this, cx, |t, cx| matches!(&t.flow.dialog, Some(FlowDialog::Worktrees(d)) if d.create.as_ref().is_some_and(|c| !c.dir.read(cx).text_string().is_empty()))).await;
            check(filled, "the form proposes a folder");
            let _ = this.update(cx, |t, cx| t.worktree_create(cx));
            check(wait(&this, cx, |t, _| t.popup.as_ref().is_some_and(|p| p.kind == PopupKind::OpenWhere)).await, "created, asks where to open it");
            let side_name = format!("{}-side", root.file_name().unwrap_or_default().to_string_lossy());
            let tree = root.with_file_name(&side_name);
            let inside = git::Repo::find(&tree).and_then(|r| r.head_name());
            check(tree.join("a.py").is_file() && inside.as_deref() == Some("side"), &format!("the worktree, its branch read from its files: {inside:?}"));
            let home = wait(&this, cx, |t, cx| t.git_popup_items(PopupKind::Branches, "side", Some(cx)).iter().any(|i| i.detail.contains(&side_name))).await;
            check(home, "the Branches popup says where side is");
            let _ = std::fs::write(tree.join("new.txt"), "work");
            let _ = this.update_in(cx, |t, w, cx| {
                t.popup = None;
                t.open_worktrees(None, w, cx);
            });
            wait(&this, cx, |t, _| matches!(&t.flow.dialog, Some(FlowDialog::Worktrees(d)) if d.list.as_ref().is_some_and(|l| l.len() == 2))).await;
            if part == "worktrees" {
                return;
            }
            let _ = this.update(cx, |t, cx| {
                let w = match &t.flow.dialog {
                    Some(FlowDialog::Worktrees(d)) => d.list.as_ref().and_then(|l| l.get(1)).cloned(),
                    _ => None,
                };
                if let Some(w) = w {
                    t.worktree_ask_remove(w, cx);
                }
            });
            let asked = wait(&this, cx, |t, _| matches!(&t.flow.dialog, Some(FlowDialog::Worktrees(d)) if d.confirm.as_ref().is_some_and(|c| c.1.untracked == 1))).await;
            check(asked, "asks about the new file in it");
            let _ = this.update(cx, |t, cx| t.worktree_remove_confirmed(cx));
            check(wait(&this, cx, |t, cx| t.git(cx).is_some_and(|g| g.extras.worktrees.is_empty())).await && !tree.exists(), "removed");
            let _ = this.update_in(cx, |t, w, cx| t.close_flow(w, cx));

            // The commit that broke it: number 5 of 8.
            for i in 1..=8 {
                write("n.txt", &format!("{i}\n"));
                if i == 5 {
                    write("broken.txt", "yes\n");
                }
                run(&["add", "."]);
                run(&["commit", "-qm", &format!("Step {i}")]);
            }
            let head = run(&["rev-parse", "HEAD"]);
            write("a.py", "x = 1  # not committed\n");
            let _ = this.update_in(cx, |t, w, cx| t.dispatch(Action::FindBrokenCommit, w, cx));
            check(wait(&this, cx, |t, _| matches!(&t.flow.dialog, Some(FlowDialog::Bisect(d)) if d.uncommitted == Some(1))).await, "one uncommitted file is seen");
            let _ = this.update(cx, |t, cx| {
                if let Some(FlowDialog::Bisect(d)) = &t.flow.dialog {
                    d.good.clone().update(cx, |e, cx| e.replace_all_text("HEAD~8", cx));
                }
            });
            if part == "bisect" {
                return;
            }
            let _ = this.update(cx, |t, cx| t.bisect_start(cx));
            check(wait(&this, cx, |t, cx| t.bisecting(cx).is_some()).await, "a search by hand");
            for _ in 0..8 {
                let v = if root.join("broken.txt").is_file() { Verdict::Bad } else { Verdict::Good };
                let _ = this.update(cx, |t, cx| t.bisect_mark(v, cx));
                pause(100).await;
                wait(&this, cx, |_, _| true).await;
                if this.update(cx, |t, _| t.flow.bisect.found.is_some()).unwrap_or(false) {
                    break;
                }
            }
            let found = |t: &Workspace| t.flow.bisect.found.as_ref().map(|f| f.commits.iter().map(|c| c.subject.clone()).collect::<Vec<_>>());
            let what = this.update(cx, |t, _| found(t)).ok().flatten();
            check(what.as_deref() == Some(&["Step 5".to_string()][..]), &format!("found {what:?}"));
            let at_home = || run(&["rev-parse", "HEAD"]) == head && run(&["branch", "--show-current"]).as_deref() == Some("main");
            let edited = || std::fs::read_to_string(root.join("a.py")).is_ok_and(|t| t.contains("not committed"));
            check(at_home() && edited(), "back on main with the uncommitted change");
            let selected = wait(&this, cx, |t, cx| t.git(cx).is_some_and(|g| g.log_selected.and_then(|i| g.log.get(i)).is_some_and(|c| c.subject == "Step 5"))).await;
            check(selected, "the commit is shown in the log");

            let _ = this.update_in(cx, |t, w, cx| {
                t.flow.bisect.found = None;
                t.open_bisect(None, w, cx);
            });
            wait(&this, cx, |t, _| matches!(&t.flow.dialog, Some(FlowDialog::Bisect(d)) if d.uncommitted == Some(1))).await;
            let _ = this.update(cx, |t, cx| {
                if let Some(FlowDialog::Bisect(d)) = &mut t.flow.dialog {
                    d.auto = true;
                    let (good, command) = (d.good.clone(), d.command.clone());
                    good.update(cx, |e, cx| e.replace_all_text("HEAD~8", cx));
                    command.update(cx, |e, cx| e.replace_all_text("git cat-file -e HEAD:broken.txt && exit 1 || exit 0", cx));
                }
                t.bisect_start(cx);
            });
            check(wait(&this, cx, |t, _| t.flow.bisect.found.is_some()).await, "a search with a command");
            let what = this.update(cx, |t, _| found(t)).ok().flatten();
            check(what.as_deref() == Some(&["Step 5".to_string()][..]) && at_home() && edited(), &format!("found {what:?}, back home"));
            if part == "found" {
                return;
            }

            // Others' commits.
            write("a.py", "x = 2\n");
            run(&["commit", "-qam", "Mine", "--author=Me <me@example.com>"]);
            write("a.py", "x = 3\n");
            run(&["-c", "user.name=Олена", "-c", "user.email=other@example.com", "commit", "-qam", "Touches a.py 🙂"]);
            write("other.py", "y = 1\n");
            run(&["add", "."]);
            run(&["-c", "user.name=Bob", "-c", "user.email=bob@example.com", "commit", "-qm", "Something else"]);
            let _ = Session { at: update::now() - DAY, files: vec![root.join("a.py")], ..Default::default() }.save(&root);
            let _ = this.update_in(cx, |t, w, cx| {
                while !t.tabs.is_empty() {
                    let n = t.tabs.len();
                    t.close_tab(0, w, cx);
                    if t.tabs.len() == n {
                        break;
                    }
                }
                t.welcome_back_on_start(cx);
            });
            check(wait(&this, cx, |t, _| t.welcome_back_card().is_some()).await, "the card");
            let others = this.update(cx, |t, _| t.welcome_back_card()).ok().flatten().unwrap_or_default().others;
            let rows: Vec<_> = others.commits.iter().map(|c| (c.subject.as_str(), c.mine)).collect();
            check(rows == [("Touches a.py 🙂", 1), ("Something else", 0)], &format!("others' commits, those of my files first: {rows:?}"));
            let _ = this.update(cx, |t, cx| t.show_others_commits(cx));
            let listed = wait(&this, cx, |t, cx| t.git(cx).is_some_and(|g| g.log.len() == 2)).await;
            check(listed, "the log shows only them");
            if part == "news" {
                return;
            }
            eprintln!("smoke-gitflow: done");
            std::process::exit(i32::from(failed));
        })
        .detach();
    }
}
