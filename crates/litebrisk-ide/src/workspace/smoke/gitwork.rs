//! `LITEBRISK_IDE_SMOKE_GITWORK=1|<part>` (empty folder, needs git; everything happens in
//! repositories made there): Forgotten Work, Who Knows This, Hot Spots, Split into Commits of
//! local changes and of a commit, Draft Description, and a pull request in a window of its own
//! (the program itself stands in for `gh`, see `fake_gh.rs`; the second window is another
//! process of this smoke). `=leftovers`, `=lost`, `=popup`, `=experts`, `=hot`, `=split`,
//! `=describe`, `=pull` or `=remove` stop there with the window open. Exits with code 1 on a
//! failed check.

use crate::fake_gh;
use crate::workspace::quality_ui::Report;
use crate::workspace::{LeftTool, PopupKind, Workspace};
use gpui::{AsyncWindowContext, Context, WeakEntity, Window};
use keymap::Action;
use std::path::Path;
use std::time::{Duration, Instant};

const DAY: u64 = 24 * 60 * 60;
/// Where the second window says how it was opened.
const SAY: &str = "LITEBRISK_IDE_SMOKE_GITWORK_SAY";
const CODE: &str = "def total(prices):\n    return sum(prices)\n\n\ndef first(prices):\n    if prices:\n        return prices[0]\n    return None\n\n\ndef last(prices):\n    return prices[-1]\n";

async fn wait(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext, f: impl Fn(&Workspace, &gpui::App) -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(40) {
        if this.update(cx, |t, cx| t.git(cx).is_some_and(|g| g.loaded && g.busy.is_none() && !g.refreshing) && f(t, cx)).unwrap_or(false) {
            return true;
        }
        cx.background_executor().timer(Duration::from_millis(100)).await;
    }
    false
}

/// `ago`: days before now, for the commits it makes. `who`: a name and an address.
fn git(dir: &Path, who: (&str, &str), ago: u64, args: &[&str]) -> Option<String> {
    let mut c = std::process::Command::new("git");
    platform::process::no_window(&mut c);
    let date = format!("{} +0000", update::now() - ago * DAY);
    c.env("GIT_AUTHOR_DATE", &date).env("GIT_COMMITTER_DATE", &date);
    c.arg("-C").arg(dir).args(["-c", &format!("user.name={}", who.0), "-c", &format!("user.email={}", who.1), "-c", "commit.gpgsign=false"]).args(args);
    let o = c.output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

const ANN: (&str, &str) = ("Ann", "ann@example.com");
const BO: (&str, &str) = ("Bo", "bo@example.com");

fn put(root: &Path, name: &str, text: &str) {
    let path = root.join(name);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, text);
}

/// The history of the smoke: `main` pushed to a bare repository next to it, two old branches,
/// an old stash, a pull request and a branch for a new one.
fn history(root: &Path, bare: &Path) -> Option<()> {
    let ann = |ago, args: &[&str]| git(root, ANN, ago, args);
    ann(0, &["init", "-q", "-b", "main"])?;
    for (k, v) in [("user.name", "Me"), ("user.email", "me@example.com"), ("commit.gpgsign", "false"), ("core.autocrlf", "false")] {
        ann(0, &["config", k, v])?;
    }
    git(root, ANN, 0, &["init", "-q", "--bare", "-b", "main", &bare.to_string_lossy()])?;
    // The address of a service, read from the folder: nothing goes to the network.
    ann(0, &["config", &format!("url.{}.insteadOf", bare.to_string_lossy().replace('\\', "/")), "https://github.com/example/shop.git"])?;
    ann(0, &["remote", "add", "origin", "https://github.com/example/shop.git"])?;
    put(root, "shop/prices.py", CODE);
    put(root, "звіт план.txt", "one\ntwo\nthree\n");
    put(root, ".mailmap", "Bo <bo@example.com> <bo@old.example.com>\n");
    ann(0, &["add", "-A"])?;
    ann(200, &["commit", "-qm", "Start"])?;
    for (i, who) in [BO, ("bo", "bo@old.example.com"), BO].iter().enumerate() {
        put(root, "shop/prices.py", &format!("{CODE}\n\ndef more_{i}(prices):\n    return prices[{i}:]\n"));
        git(root, *who, 40 - i as u64, &["commit", "-qam", &format!("Fix the prices, part {i}")])?;
    }
    ann(100, &["checkout", "-qb", "old-idea", "HEAD~3"])?;
    put(root, "idea.py", "idea = 1\n");
    ann(0, &["add", "-A"])?;
    ann(100, &["commit", "-qm", "An idea nobody saw"])?;
    ann(0, &["checkout", "-q", "main"])?;
    ann(0, &["branch", "-q", "done-long-ago", "HEAD~1"])?;
    put(root, "звіт план.txt", "one\ntwo\nthree, kept for later\n");
    ann(30, &["stash", "push", "-q", "-m", "kept for later"])?;
    // Somebody's request, and a branch of our own for a new one.
    ann(0, &["checkout", "-qb", "theirs"])?;
    put(root, "theirs.py", "theirs = 1\n");
    ann(0, &["add", "-A"])?;
    git(root, BO, 1, &["commit", "-qm", "Add theirs"])?;
    ann(0, &["push", "-q", "origin", "main", "theirs:refs/pull/7/head"])?;
    ann(0, &["checkout", "-qb", "feature/12-rounding", "main"])?;
    ann(0, &["branch", "-qD", "theirs"])?;
    put(root, "shop/rounding.py", "def rounded(price):\n    return round(price, 2)\n");
    put(root, "tests/test_rounding.py", "from shop.rounding import rounded\n\n\ndef test_rounded():\n    assert rounded(1.005) == 1.0\n");
    put(root, ".github/pull_request_template.md", "## What\n\n## Tests\n");
    ann(0, &["add", "-A"])?;
    ann(0, &["commit", "-qm", "Round the prices\n\nFixes #12"])?;
    ann(0, &["push", "-qu", "origin", "feature/12-rounding"])?;
    ann(0, &["checkout", "-q", "main"]).map(drop)
}

fn pull(state: &str) -> String {
    serde_json::json!([{
        "number": 7, "title": "Add theirs", "body": "Something new.", "author": { "login": "bo" }, "state": state, "isDraft": false,
        "headRefName": "theirs", "baseRefName": "main", "url": "https://github.com/example/shop/pull/7", "createdAt": "2026-12-01T10:00:00Z",
        "updatedAt": "2026-12-02T10:00:00Z", "additions": 1, "deletions": 0, "reviewDecision": "", "headRefOid": "", "mergeable": "MERGEABLE",
        "mergeStateStatus": "CLEAN", "files": [{ "path": "theirs.py", "additions": 1, "deletions": 0 }], "reviews": [], "comments": [], "statusCheckRollup": [],
        "diff": "diff --git a/theirs.py b/theirs.py\nnew file mode 100644\n--- /dev/null\n+++ b/theirs.py\n@@ -0,0 +1 @@\n+theirs = 1\n",
    }])
    .to_string()
}

impl Workspace {
    pub(in crate::workspace) fn gitwork_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let part = std::env::var("LITEBRISK_IDE_SMOKE_GITWORK").unwrap_or_default();
        let root = self.root.clone();
        if part == "second" {
            // A smoke is never restricted itself: this is what a usual start asks.
            let text = format!("{}\n{}", !platform::trust::is_trusted(&root), root.display());
            let said = std::env::var_os(SAY).is_some_and(|f| platform::fs::write_atomic(Path::new(&f), text.as_bytes()).is_ok());
            std::process::exit(i32::from(!said));
        }
        let beside = root.parent().unwrap_or(&root).to_path_buf();
        let (bare, fake, say) = (beside.join("hub.git"), beside.join("gh"), beside.join("second.txt"));
        std::env::set_var("LITEBRISK_IDE_GH", std::env::current_exe().unwrap_or_default());
        std::env::set_var(fake_gh::DIR, &fake);
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-gitwork: {}{what}", if ok { "ok " } else { "FAIL " });
                failed |= !ok;
            };
            let run = |args: &[&str]| git(&root, ANN, 0, args);
            let prs = |state: &str| std::fs::create_dir_all(&fake).and_then(|()| std::fs::write(fake.join("prs.json"), pull(state))).is_ok();
            check(history(&root, &bare).is_some() && prs("OPEN"), "a repository with a history");
            let _ = this.update_in(cx, |t, window, cx| {
                t.start_git(cx);
                t.left = Some(LeftTool::Commit);
                window.refresh();
            });
            check(wait(&this, cx, |t, cx| t.branch_label(cx) == "main").await, "read");

            // Forgotten Work.
            let _ = this.update_in(cx, |t, w, cx| t.dispatch(Action::Branches, w, cx));
            let told = wait(&this, cx, |t, _| t.popup.as_ref().is_some_and(|p| p.kind == PopupKind::Branches && p.items.iter().any(|i| i.detail == "2 old branches, 1 old stash"))).await;
            check(told, &format!("the Branches popup has a row: {:?}", this.update(cx, |t, _| t.flow.leftovers.words.clone()).ok()));
            if part == "popup" {
                return;
            }
            let _ = this.update_in(cx, |t, w, cx| t.dispatch(Action::ForgottenWork, w, cx));
            check(wait(&this, cx, |t, _| t.leftovers_smoke().is_some_and(|f| f.count() == 3)).await, "two old branches and a stash");
            let found = this.update(cx, |t, _| t.leftovers_smoke()).ok().flatten().unwrap_or_default().found;
            let kinds: Vec<_> = found.branches.iter().map(|b| (b.name.as_str(), b.merged, b.only_here)).collect();
            check(kinds == [("old-idea", false, 1), ("done-long-ago", true, 0)], &format!("which of them hold something: {kinds:?}"));
            if part == "leftovers" {
                return;
            }
            let stash = found.stashes.first().map(|s| s.message.clone()).unwrap_or_default();
            for (name, lost) in [("old-idea", "An idea nobody saw"), (stash.as_str(), "звіт план.txt")] {
                let _ = this.update(cx, |t, cx| t.leftovers_smoke_ask(name, cx));
                wait(&this, cx, |t, _| t.leftovers_smoke_asked()).await;
                if part == "lost" {
                    return;
                }
                let said = this.update(cx, |t, cx| t.leftovers_smoke_lost(true, cx)).ok().flatten().unwrap_or_default();
                check(said.len() == 1 && said[0].contains(lost), &format!("says what goes with {name}: {said:?}"));
                check(wait(&this, cx, |t, _| t.leftovers_smoke().is_some_and(|f| !f.found.branches.iter().any(|b| b.name == name) && !f.found.stashes.iter().any(|s| s.message == name))).await, "gone");
            }
            let undone = |repo: &git::Repo, want: fn(&git::ActionKind) -> bool| repo.actions().into_iter().find(|a| want(&a.kind)).is_some_and(|a| repo.undo(&a).is_ok());
            let repo = this.update(cx, |t, cx| t.git(cx).map(|g| g.repo.clone())).ok().flatten();
            let Some(repo) = repo else {
                check(false, "no repository");
                std::process::exit(1);
            };
            check(undone(&repo, |k| matches!(k, git::ActionKind::DeleteBranch { .. })) && run(&["rev-parse", "-q", "--verify", "old-idea"]).is_some(), "Undo brings the branch back");
            check(undone(&repo, |k| matches!(k, git::ActionKind::DropStash { .. })) && run(&["stash", "list"]).is_some_and(|l| l.contains("kept for later")), "and the stash");

            // Who Knows This.
            let prices = root.join("shop/prices.py");
            let people = |t: &Workspace| t.experts_smoke().and_then(Result::ok).map(|x| x.people.iter().map(|p| (p.name.clone(), p.lines, p.recent, p.masked_email())).collect::<Vec<_>>());
            for (path, what) in [(prices.clone(), "file"), (root.join("shop"), "folder"), (root.clone(), "project")] {
                let _ = this.update(cx, |t, cx| t.who_knows(&path, None, cx));
                check(wait(&this, cx, |t, _| t.experts_smoke().is_some()).await, "read");
                let got = this.update(cx, |t, _| people(t)).ok().flatten().unwrap_or_default();
                let bo = got.iter().find(|p| p.0 == "Bo");
                check(got.len() == 2 && bo.is_some_and(|b| b.2 == 3 && b.1 >= 3), &format!("who knows the {what} (one person by .mailmap): {got:?}"));
                check(got.iter().all(|p| !p.3.contains("bo@example.com")), "no address in full");
            }
            let _ = this.update_in(cx, |t, w, cx| {
                t.open_file(&prices, w, cx);
                let ed = t.active_editor().cloned();
                t.who_knows(&prices, ed.map(|e| (e, (1, 2))), cx);
            });
            check(wait(&this, cx, |t, _| t.experts_smoke().is_some()).await, "read");
            let got = this.update(cx, |t, _| people(t)).ok().flatten().unwrap_or_default();
            check(got.iter().any(|p| p.0 == "Ann" && p.1 == 2) && !got.iter().any(|p| p.0 == "Bo" && p.1 > 0), &format!("of two selected lines: {got:?}"));
            if part == "experts" {
                let _ = this.update(cx, |t, cx| t.who_knows(&prices, None, cx));
                return;
            }
            let _ = this.update_in(cx, |t, w, cx| t.close_flow(w, cx));

            // Hot Spots.
            let _ = this.update_in(cx, |t, w, cx| t.dispatch(Action::HotSpots, w, cx));
            check(wait(&this, cx, |t, _| !t.report_running(Report::HotSpots)).await, "Hot Spots");
            let hot = |t: &Workspace| t.hot_smoke();
            let year = this.update(cx, |t, _| hot(t)).unwrap_or_default();
            check(year.first().is_some_and(|h| h.0 == "shop/prices.py" && h.1 == 4 && h.2 == 3 && h.3.is_some()), &format!("the file repaired three times is first: {year:?}"));
            if part == "hot" {
                return;
            }
            let _ = this.update_in(cx, |t, w, cx| t.hot_period(Some(90), w, cx));
            check(wait(&this, cx, |t, _| !t.report_running(Report::HotSpots)).await, "another period");
            let months = this.update(cx, |t, _| hot(t)).unwrap_or_default();
            check(months.len() == 1 && months[0].1 == 3, &format!("the first commit is out of it: {months:?}"));

            // Split into Commits.
            put(&root, "shop/prices.py", &std::fs::read_to_string(&prices).unwrap_or_default().replace("sum(prices)", "round(sum(prices), 2)").replace("return None", "return 0"));
            put(&root, "tests/test_prices.py", "from shop.prices import total\n\n\ndef test_total():\n    assert total([1, 2]) == 3\n");
            put(&root, "README.md", "# Shop\n");
            put(&root, "звіт план.txt", "one\ntwo and a half\nthree\n");
            let _ = this.update(cx, |t, cx| t.refresh_git(cx));
            check(wait(&this, cx, |t, cx| t.git(cx).is_some_and(|g| g.status.changes.len() == 4)).await, "four changed files");
            let all = |t: &mut Workspace, cx: &mut Context<Workspace>| {
                if let Some(mut g) = t.git_mut(cx) {
                    let all = g.status.changes.clone();
                    all.iter().for_each(|c| g.set_included(c, true));
                }
            };
            let split = |cx: &mut AsyncWindowContext| {
                let _ = this.update_in(cx, |t, w, cx| {
                    all(t, cx);
                    t.dispatch(Action::SplitChanges, w, cx);
                });
            };
            split(cx);
            check(wait(&this, cx, |t, _| t.split_smoke_ready()).await, "the parts together are the change");
            let groups = this.update(cx, |t, _| t.split_smoke_groups()).ok().flatten().unwrap_or_default();
            check(groups.len() >= 3 && groups.last().is_some_and(|g| g.1.is_empty()), &format!("proposed: {groups:?}"));
            let with_test = groups.iter().any(|g| g.1.iter().any(|l| l.contains("prices.py")) && g.1.iter().any(|l| l.contains("test_prices.py")));
            check(with_test, "the test is with its code");
            if part == "split" {
                return;
            }
            // One change of the file goes with the readme, which stays a commit of its own.
            let hunk = groups.iter().flat_map(|g| &g.1).find(|l| l.contains("prices.py") && !l.contains("test_")).cloned().unwrap_or_default();
            let to = groups.iter().position(|g| g.1.iter().any(|l| l.contains("README"))).unwrap_or(0);
            let moved = this.update(cx, |t, cx| t.split_smoke_drop(&hunk, to, cx)).unwrap_or(false);
            check(moved && wait(&this, cx, |t, _| t.split_smoke_ready()).await, &format!("moved {hunk} to commit {}", to + 1));
            let count = groups.len() - 1;
            for i in 0..count {
                let _ = this.update(cx, |t, cx| t.split_smoke_message(i, &format!("Частина {}", i + 1), cx));
            }
            let before = run(&["rev-parse", "HEAD"]).unwrap_or_default();
            // A hook that refuses the second commit: all of it is taken back.
            let _ = std::fs::create_dir_all(root.join(".git/hooks"));
            let _ = super::write_script(&root.join(".git/hooks/commit-msg"), "#!/bin/sh\nif grep -q 'Частина 2' \"$1\"; then echo 'not this one'; exit 1; fi\n");
            let status = run(&["status", "--porcelain"]);
            let _ = this.update(cx, |t, cx| t.split_commit(cx));
            check(wait(&this, cx, |t, _| t.split_smoke_error().is_some()).await, "a hook stops the second commit");
            let error = this.update(cx, |t, _| t.split_smoke_error()).ok().flatten().unwrap_or_default();
            check(run(&["rev-parse", "HEAD"]).as_ref() == Some(&before) && run(&["status", "--porcelain"]) == status, &format!("everything is as before: {error}"));
            let _ = std::fs::remove_file(root.join(".git/hooks/commit-msg"));
            check(wait(&this, cx, |t, _| t.split_smoke_ready()).await, "the groups are still there");
            let _ = this.update(cx, |t, cx| t.split_commit(cx));
            check(wait(&this, cx, |t, cx| t.flow.dialog.is_none() && t.git(cx).is_some_and(|g| g.status.changes.is_empty())).await, "committed");
            let log = run(&["log", "--reverse", "--format=%s", &format!("{before}..HEAD")]).unwrap_or_default();
            let want: Vec<String> = (1..=count).map(|i| format!("Частина {i}")).collect();
            check(log.lines().eq(want.iter().map(String::as_str)), &format!("commits: {log:?}"));
            let sum = std::fs::read_to_string(&prices).unwrap_or_default().replace("\r\n", "\n");
            check(run(&["show", "HEAD:shop/prices.py"]).as_deref() == Some(sum.trim()), "their sum is the file");
            check(undone(&repo, |k| matches!(k, git::ActionKind::Split { .. })) && run(&["rev-parse", "HEAD"]).as_ref() == Some(&before) && run(&["status", "--porcelain", "-uall"]).is_some_and(|s| s.lines().count() == 4), "one Undo takes all of it back");

            // A commit that is not pushed.
            run(&["add", "-A"]);
            run(&["commit", "-qm", "Everything at once"]);
            let tree = run(&["rev-parse", "HEAD^{tree}"]);
            let _ = this.update(cx, |t, cx| t.reload_git(cx));
            wait(&this, cx, |t, cx| t.git(cx).is_some_and(|g| g.status.changes.is_empty())).await;
            let head = run(&["rev-parse", "HEAD"]).unwrap_or_default();
            let _ = this.update(cx, |t, cx| t.open_split_commit(head, cx));
            check(wait(&this, cx, |t, _| t.split_smoke_ready()).await, "a commit in parts");
            let _ = this.update(cx, |t, cx| t.split_commit(cx));
            check(wait(&this, cx, |t, _| t.flow.dialog.is_none()).await, "split");
            let made = run(&["rev-list", "--count", &format!("{before}..HEAD")]).and_then(|n| n.parse::<usize>().ok()).unwrap_or(0);
            check(made >= 3 && run(&["rev-parse", "HEAD^{tree}"]) == tree, &format!("{made} commits with the same files at the end"));
            // One that is on the remote says so instead.
            let _ = this.update(cx, |t, cx| t.open_split_commit(before.clone(), cx));
            let refused = wait(&this, cx, |t, _| t.flow.dialog.is_none() || t.split_smoke_error().is_some()).await;
            check(refused && !this.update(cx, |t, _| t.split_smoke_ready()).unwrap_or(true), "a pushed commit is refused");
            let _ = this.update_in(cx, |t, w, cx| t.close_flow(w, cx));

            // Draft Description.
            run(&["checkout", "-q", "feature/12-rounding"]);
            let _ = this.update(cx, |t, cx| t.reload_git(cx));
            wait(&this, cx, |t, cx| t.branch_label(cx) == "feature/12-rounding").await;
            let _ = this.update_in(cx, |t, w, cx| t.dispatch(Action::CreatePullRequest, w, cx));
            check(wait(&this, cx, |t, cx| t.describe_smoke(cx).is_some_and(|d| d.0.contains("Fixes #12"))).await, "the form has the message of the commit");
            let _ = this.update(cx, |t, cx| t.describe_smoke_press(None, cx));
            check(wait(&this, cx, |t, cx| t.describe_smoke(cx).is_some_and(|d| !d.1 && d.0.contains("## Tests"))).await, "drafted by the template");
            let text = this.update(cx, |t, cx| t.describe_smoke(cx)).ok().flatten().unwrap_or_default().0;
            check(text.contains("#12") && text.contains("test_rounding.py"), &format!("with the issue and the test: {text:?}"));
            if part == "describe" {
                return;
            }
            let _ = this.update(cx, |t, cx| t.describe_smoke_press(Some("My own words"), cx));
            pause(1500).await;
            check(this.update(cx, |t, cx| t.describe_smoke(cx)).ok().flatten().is_some_and(|d| d.0 == "My own words"), "typed text stays");
            run(&["checkout", "-q", "main"]);

            // A pull request in a window of its own.
            let _ = this.update(cx, |t, cx| t.reload_git(cx));
            wait(&this, cx, |t, cx| t.branch_label(cx) == "main").await;
            put(&root, "README.md", "# Shop, being changed\n");
            let _ = this.update(cx, |t, cx| t.refresh_git(cx));
            let _ = this.update_in(cx, |t, w, cx| t.pull_smoke_list(w, cx));
            check(wait(&this, cx, |t, cx| t.pull_smoke_state(cx).0 == Some(7)).await, "the pull request is shown");
            if part == "pull" {
                return;
            }
            // The copy lies in a folder the user trusts, and is not trusted with it.
            check(platform::trust::trust(&beside).is_ok() && platform::trust::is_trusted(&root), "the folder around is trusted");
            std::env::set_var("LITEBRISK_IDE_SMOKE_GITWORK", "second");
            std::env::set_var(SAY, &say);
            let _ = this.update(cx, |t, cx| t.pull_smoke_open(cx));
            check(wait(&this, cx, |t, cx| say.is_file() && t.pull_smoke_state(cx).1 == 1).await, "opened in a second window");
            let said = std::fs::read_to_string(&say).unwrap_or_default();
            check(said.starts_with("true\n"), &format!("restricted, folder: {said:?}"));
            let copy = repo.review_copies().into_iter().next();
            check(copy.as_ref().is_some_and(|c| c.path.join("theirs.py").is_file()), "with the files of the request");
            let kept = std::fs::read_to_string(root.join("README.md")).is_ok_and(|t| t.contains("being changed")) && !root.join("theirs.py").exists();
            check(kept && run(&["rev-parse", "--abbrev-ref", "HEAD"]).as_deref() == Some("main"), "this window's branch and changes are untouched");

            // The request is closed: its copy may go, with a word about the work in it.
            if let Some(c) = &copy {
                put(&c.path, "notes.txt", "mine\n");
            }
            check(prs("CLOSED"), "closed");
            let _ = this.update_in(cx, |t, w, cx| t.pull_smoke_list(w, cx));
            check(wait(&this, cx, |t, cx| t.pull_smoke_state(cx).2).await, "the window offers to remove the copy");
            if let Some(c) = copy.clone() {
                let _ = this.update(cx, |t, cx| t.review_copy_ask_remove(c, cx));
            }
            check(wait(&this, cx, |t, _| t.review_copy_smoke_asked().is_some_and(|(n, w)| n == 7 && w.untracked == 1)).await, "asks, naming the file that is only there");
            if part == "remove" {
                return;
            }
            let _ = this.update(cx, |t, cx| t.review_copy_remove(cx));
            check(wait(&this, cx, |t, cx| t.pull_smoke_state(cx).1 == 0).await && copy.is_some_and(|c| !c.path.exists()), "removed");

            // An empty file and a folder outside: words, not a crash.
            put(&root, "empty.py", "");
            for path in [root.join("empty.py"), beside.join("gh")] {
                let _ = this.update_in(cx, |t, w, cx| {
                    t.close_flow(w, cx);
                    t.who_knows(&path, None, cx);
                });
                check(wait(&this, cx, |t, _| t.flow.dialog.is_none() || t.experts_smoke().is_some()).await, &format!("nothing to say about {}", path.display()));
            }
            eprintln!("smoke-gitwork: done");
            std::process::exit(i32::from(failed));
        })
        .detach();
    }
}
