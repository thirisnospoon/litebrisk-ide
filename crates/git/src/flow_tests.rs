//! Worktrees, hooks, the search for a broken commit, undo and others' commits, on real
//! repositories in the temporary folder.

use crate::tests::{sh, temp_repo};
use crate::*;
use std::cell::Cell;
use std::fs;
use std::sync::atomic::AtomicBool;

fn commit(d: &Path, file: &str, text: &str, message: &str) -> String {
    if let Some(p) = d.join(file).parent() {
        fs::create_dir_all(p).unwrap();
    }
    fs::write(d.join(file), text).unwrap();
    sh(d, &["add", "-A"]);
    sh(d, &["commit", "-q", "-m", message]);
    head(d)
}

fn head(d: &Path) -> String {
    let r = Repo::discover(d).unwrap();
    r.git(&["rev-parse", "HEAD"]).unwrap().trim().to_string()
}

fn read(d: &Path, file: &str) -> String {
    fs::read_to_string(d.join(file)).unwrap()
}

/// A hook written as a shell script (git runs it with its own sh on Windows).
fn hook(d: &Path, name: &str, script: &str) {
    let dir = d.join(".git/hooks");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(name), format!("#!/bin/sh\n{script}\n")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.join(name), fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[test]
fn worktrees_from_creation_to_prune() {
    let (d, repo) = temp_repo("worktree");
    commit(&d, "a.py", "x = 1\n", "one");
    sh(&d, &["branch", "topic"]);
    assert!(!repo.has_worktrees());
    let base = d.with_file_name(format!("litebrisk-wt é {}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let (topic, fresh) = (base.join("topic"), base.join("fresh"));
    repo.worktree_add(&topic, &WorktreeBranch::Existing("topic".into())).unwrap();
    repo.worktree_add(&fresh, &WorktreeBranch::New { name: "fresh/x".into(), from: "main".into() }).unwrap();
    assert!(repo.has_worktrees());
    let all = repo.worktrees().unwrap();
    // The main one first; the order of the others is git's.
    let mut branches: Vec<_> = all.iter().map(|w| w.branch.as_deref().unwrap()).collect();
    branches[1..].sort();
    assert_eq!(branches, ["main", "fresh/x", "topic"]);
    assert!(all[0].main && all[0].current && !all[1].current);
    // Refused: a branch that is checked out, a folder in use, a bad name.
    assert!(repo.worktree_add(&base.join("y"), &WorktreeBranch::Existing("topic".into())).is_err());
    assert!(repo.worktree_add(&topic, &WorktreeBranch::New { name: "z".into(), from: "main".into() }).is_err());
    for bad in ["a b", "-D", "a..b", ""] {
        assert!(repo.worktree_add(&base.join("y"), &WorktreeBranch::New { name: bad.into(), from: "main".into() }).is_err(), "{bad:?}");
    }

    // Everything works where `.git` is a file.
    let there = Repo::find(&topic).unwrap();
    let list = there.worktrees().unwrap();
    assert_eq!(list.iter().filter(|w| w.current).map(|w| w.branch.as_deref()).collect::<Vec<_>>(), [Some("topic")]);
    assert_eq!(there.head_name().as_deref(), Some("topic"));
    assert!(there.has_worktrees() && there.refs_stamp().is_some());
    fs::write(topic.join("b.py"), "y\n").unwrap();
    there.commit("in the worktree", &["b.py".into()], false, &["b.py".into()]).unwrap();
    fs::write(topic.join("a.py"), "x = 2\nz\n").unwrap();
    let keys = std::collections::HashSet::new();
    there.commit_partial("in part", &[], &[("a.py".into(), keys)], false).unwrap();
    fs::write(topic.join("a.py"), "x = 3\n").unwrap();
    there.stash_push("", false).unwrap();
    assert_eq!(there.pending_operation(), None);
    assert!(there.actions().iter().any(|a| a.title() == "Commit “in part”"));
    let main = commit(&d, "a.py", "x = 9\n", "on main");
    assert!(there.merge_into_current("main").is_err(), "a conflict");
    assert_eq!(there.pending_operation(), Some("merge"));
    there.git(&["merge", "--abort"]).unwrap();
    assert!(!repo.bisecting() && !main.is_empty());

    // Work in it is counted, and git refuses to throw it away.
    fs::write(topic.join("a.py"), "changed\n").unwrap();
    fs::write(topic.join("new.txt"), "new\n").unwrap();
    let w = |b: &str| repo.worktrees().unwrap().into_iter().find(|w| w.branch.as_deref() == Some(b)).unwrap();
    assert_eq!(repo.worktree_work(&w("topic")).unwrap(), WorktreeWork { changed: 1, untracked: 1, commits: 0 });
    assert!(repo.worktree_remove(&topic, false).is_err() && topic.join("a.py").exists());
    repo.worktree_remove(&topic, true).unwrap();
    assert!(!topic.exists() && repo.branches().unwrap().iter().any(|b| b.name == "topic"), "the branch stays");
    // Commits of a detached worktree that nothing else has.
    sh(&fresh, &["checkout", "-q", "--detach"]);
    commit(&fresh, "c.py", "c\n", "only here");
    let detached = repo.worktrees().unwrap().into_iter().find(|w| w.branch.is_none()).unwrap();
    assert_eq!(repo.worktree_work(&detached).unwrap().commits, 1);
    // A folder deleted by hand.
    fs::remove_dir_all(&fresh).unwrap();
    assert!(repo.worktrees().unwrap()[1].gone);
    // One that is said to be on another machine is not looked at.
    let record = fs::read_dir(d.join(".git/worktrees")).unwrap().flatten().next().unwrap().path().join("gitdir");
    let written = fs::read_to_string(&record).unwrap();
    fs::write(&record, "//192.0.2.1/share/x/.git\n").unwrap();
    assert!(repo.worktrees().is_err());
    fs::write(&record, written).unwrap();
    repo.worktree_prune().unwrap();
    assert_eq!(repo.worktrees().unwrap().len(), 1);
    let _ = fs::remove_dir_all(&base);
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn a_failed_hook_is_told_from_other_errors() {
    let (d, repo) = temp_repo("hooks é");
    commit(&d, "a.py", "x = 1\n", "one");
    assert!(repo.commit_hooks().is_empty());
    let off = AtomicBool::new(false);
    let run = CommitRun { hooks: true, cancel: &off };
    let files = vec!["a.py".to_string()];

    // The hook changes a file of the commit and another one, then fails.
    hook(&d, "pre-commit", "echo 'a.py:2:1: E1 bad'\necho fixed > gen.txt\nprintf 'x = 2\\n# fixed\\n' > a.py\nexit 3");
    assert_eq!(repo.commit_hooks().len(), 1);
    fs::write(d.join("a.py"), "x = 2\n").unwrap();
    fs::write(d.join("other.txt"), "mine\n").unwrap();
    let before = repo.contents().unwrap();
    let was = head(&d);
    match repo.commit_run("two", &files, false, &[], &run) {
        Err(CommitError::Hook(h)) => assert_eq!((h.hook.as_str(), h.code, h.output.as_str()), ("pre-commit", 3, "a.py:2:1: E1 bad")),
        r => panic!("{r:?}"),
    }
    assert_eq!(head(&d), was);
    assert_eq!(repo.written_since(&before).unwrap(), ["a.py", "gen.txt"]);
    // A partial commit runs them too, and says the same.
    let partial = [("a.py".to_string(), std::collections::HashSet::new())];
    assert!(matches!(repo.commit_partial_run("two", &[], &partial, false, &run), Err(CommitError::Hook(_))));
    // Without hooks it goes through; no trace file is left.
    repo.commit_run("two", &files, false, &[], &CommitRun { hooks: false, cancel: &off }).unwrap();
    assert_eq!(repo.commit_message("HEAD").unwrap(), "two");
    assert!(!fs::read_dir(d.join(".git")).unwrap().flatten().any(|e| e.file_name().to_string_lossy().ends_with(".trace")));

    // The message hook, and an error that is not a hook's.
    hook(&d, "pre-commit", "exit 0");
    hook(&d, "commit-msg", "echo 'no ticket in the message' >&2\nexit 1");
    fs::write(d.join("a.py"), "x = 3\n").unwrap();
    assert!(matches!(repo.commit_run("three", &files, false, &[], &run), Err(CommitError::Hook(h)) if h.hook == "commit-msg"));
    let missing = repo.commit_run("x", &["none.py".into()], false, &[], &CommitRun { hooks: false, cancel: &off });
    assert!(matches!(missing, Err(CommitError::Git(_))), "{missing:?}");
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn cancelling_a_slow_hook_leaves_the_repository_usable() {
    let (d, repo) = temp_repo("hook-cancel");
    commit(&d, "a.py", "x = 1\n", "one");
    hook(&d, "pre-commit", "echo started > started.txt\nsleep 60");
    fs::write(d.join("a.py"), "x = 2\n").unwrap();
    let cancel = AtomicBool::new(false);
    let t = std::time::Instant::now();
    std::thread::scope(|s| {
        let job = s.spawn(|| repo.commit_run("two", &["a.py".into()], false, &[], &CommitRun { hooks: true, cancel: &cancel }));
        while !d.join("started.txt").exists() && t.elapsed().as_secs() < 30 {
            std::thread::sleep(Duration::from_millis(20));
        }
        cancel.store(true, Ordering::Relaxed);
        assert!(matches!(job.join().unwrap(), Err(CommitError::Git(_))));
    });
    assert!(t.elapsed().as_secs() < 40);
    let off = AtomicBool::new(false);
    repo.commit_run("two", &["a.py".into()], false, &[], &CommitRun { hooks: false, cancel: &off }).unwrap();
    let _ = fs::remove_dir_all(&d);
}

/// Ten commits, broken since number `bad`.
fn broken_at(d: &Path, bad: usize) -> Vec<String> {
    (0..10).map(|i| commit(d, "a.py", &format!("n = {i}\nok = {}\n", i < bad), &format!("commit {i}"))).collect()
}

fn verdict(d: &Path) -> Verdict {
    if read(d, "a.py").contains("ok = true") {
        Verdict::Good
    } else {
        Verdict::Bad
    }
}

#[test]
fn finds_the_broken_commit_and_returns() {
    let (d, repo) = temp_repo("bisect");
    let all = broken_at(&d, 6);
    fs::write(d.join("a.py"), "mine\n").unwrap();
    fs::write(d.join("untracked.txt"), "stays\n").unwrap();
    // Refused without consent, with the ends swapped, equal or unknown.
    for (bad, good) in [(&all[9], &all[0]), (&all[0], &all[9]), (&all[1], &all[1]), (&"nope".to_string(), &all[0])] {
        assert!(repo.bisect_start(bad, good, false).is_err());
    }
    assert!(!repo.bisecting() && read(&d, "a.py") == "mine\n");

    let mut b = repo.bisect_start(&all[9], &all[0], true).unwrap();
    assert_eq!((b.origin.as_str(), b.left), ("main", 9));
    assert!(repo.bisect_start(&all[9], &all[0], true).is_err(), "one at a time");
    // A new process (after a crash) sees the same search.
    let again = Repo::find(&d).unwrap();
    assert_eq!(again.bisect_state().unwrap().unwrap(), b);
    let mut tested = 0;
    while b.result.is_none() {
        b = again.bisect_mark(verdict(&d)).unwrap();
        tested += 1;
        assert!(tested < 6);
    }
    assert_eq!(b.result, Some(BisectResult::Found(all[6].clone())));
    let end = again.bisect_end().unwrap();
    assert_eq!(end, BisectEnd { origin: "main".into(), stash_left: false, stashed_changes: false });
    assert_eq!((read(&d, "a.py").as_str(), repo.head_name().as_deref()), ("mine\n", Some("main")));
    assert!(repo.stash_list().unwrap().is_empty() && !repo.bisect_stash_waits() && d.join("untracked.txt").exists());
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn a_search_with_a_test_skips_and_edits() {
    let (d, repo) = temp_repo("bisect-run");
    let all = broken_at(&d, 4);
    repo.bisect_start("HEAD", "HEAD~9", false).unwrap();
    let runs = Cell::new(0);
    let b = repo
        .bisect_run(true, |_| {
            runs.set(runs.get() + 1);
            Ok(Some(verdict(&d)))
        })
        .unwrap()
        .unwrap();
    assert_eq!(b.result, Some(BisectResult::Found(all[4].clone())));
    assert!(runs.get() <= 5);
    repo.bisect_end().unwrap();

    // A test that never passes blames nobody.
    repo.bisect_start(&all[9], &all[0], false).unwrap();
    assert!(repo.bisect_run(true, |_| Ok(Some(Verdict::Bad))).is_err());
    // Stopped half-way, it is still there; then only skipped ones are left.
    let b = repo.bisect_run(false, |_| Ok(None)).unwrap().unwrap();
    assert!(b.result.is_none() && repo.bisecting());
    let b = repo.bisect_run(false, |s| Ok(Some(if s.current == all[3] || s.current == all[4] || s.current == all[5] { Verdict::Skip } else { verdict(&d) }))).unwrap().unwrap();
    match b.result {
        Some(BisectResult::OneOf(v)) => assert!(v.contains(&all[4]) && v.len() <= 4, "{v:?}"),
        r => panic!("{r:?}"),
    }
    // A file edited during the search does not keep it from ending, and is not lost.
    fs::write(d.join("a.py"), "edited\n").unwrap();
    assert!(repo.bisect_end().unwrap().stashed_changes);
    assert_eq!((repo.head_name().as_deref(), repo.stash_list().unwrap().len()), (Some("main"), 1));
    // Neighbours: found at once. A search from a detached HEAD returns there.
    sh(&d, &["checkout", "-q", "--detach", &all[7]]);
    let b = repo.bisect_start(&all[4], &all[3], false).unwrap();
    assert_eq!(b.result, Some(BisectResult::Found(all[4].clone())));
    repo.bisect_end().unwrap();
    assert_eq!(head(&d), all[7]);
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn undo_commit_merge_reset_and_a_deleted_branch() {
    let (d, repo) = temp_repo("undo");
    commit(&d, "a.py", "1\n", "first");
    assert_eq!(repo.actions()[0].effect(), None, "the first commit");
    assert!(repo.last_action().is_none());
    let second = commit(&d, "a.py", "2\n", "second");
    let top = || repo.last_action().unwrap();
    // A commit: its changes are local ones again; a file being edited is not touched.
    fs::write(d.join("other.txt"), "mine\n").unwrap();
    assert_eq!(top().title(), "Commit “second”");
    repo.undo(&top()).unwrap();
    assert_eq!((read(&d, "a.py").as_str(), repo.uncommitted().unwrap()), ("2\n", 1));
    // Undoing the undo brings the commit back although its files are changed now.
    assert_eq!(top().kind, ActionKind::Reset);
    repo.undo(&top()).unwrap();
    assert_eq!((head(&d), repo.uncommitted().unwrap()), (second.clone(), 0));

    // A merge, with a local change in another file.
    sh(&d, &["checkout", "-qb", "side"]);
    commit(&d, "b.py", "b\n", "on side");
    sh(&d, &["checkout", "-q", "main"]);
    let third = commit(&d, "c.py", "c\n", "third");
    repo.merge_into_current("side").unwrap();
    fs::write(d.join("a.py"), "local\n").unwrap();
    assert_eq!(top().title(), "Merged side");
    repo.undo(&top()).unwrap();
    assert_eq!((head(&d), read(&d, "a.py").as_str(), d.join("b.py").exists()), (third.clone(), "local\n", false));
    // A local change in the way: refused, nothing moves.
    repo.git(&["stash"]).unwrap();
    repo.reset_to(&second, ResetMode::Hard).unwrap();
    fs::write(d.join("c.py"), "mine\n").unwrap();
    let e = repo.undo(&top()).unwrap_err();
    assert_eq!((head(&d), read(&d, "c.py").as_str()), (second.clone(), "mine\n"), "{e}");
    fs::remove_file(d.join("c.py")).unwrap();
    repo.undo(&top()).unwrap();
    assert_eq!(head(&d), third);

    // An older action takes the newer ones with it; a list that is out of date is refused.
    let old = repo.actions().into_iter().find(|a| a.title() == "Commit “third”").unwrap();
    assert!(old.newer > 0 && old.effect().unwrap().contains("undone too"));
    commit(&d, "z.py", "z\n", "newer");
    assert!(repo.undo(&old).is_err());

    // Branches: a deleted one comes back with its commits, a switch goes back.
    let side = repo.git(&["rev-parse", "side"]).unwrap();
    repo.delete_branch("side", true).unwrap();
    let a = repo.actions().into_iter().find(|a| matches!(a.kind, ActionKind::DeleteBranch { .. })).unwrap();
    assert_eq!(a.title(), "Deleted branch side");
    repo.undo(&a).unwrap();
    assert_eq!(repo.git(&["rev-parse", "side"]).unwrap(), side);
    assert!(!repo.actions().iter().any(|a| matches!(a.kind, ActionKind::DeleteBranch { .. })));
    sh(&d, &["checkout", "-q", "side"]);
    let a = repo.actions().into_iter().find(|a| matches!(a.kind, ActionKind::Switch { .. })).unwrap();
    assert_eq!(a.title(), "Switched from main to side");
    repo.undo(&a).unwrap();
    assert_eq!(repo.head_name().as_deref(), Some("main"));

    // Pushed commits are counted.
    let remote = d.with_file_name(format!("litebrisk-undo-remote-{}", std::process::id()));
    let _ = fs::remove_dir_all(&remote);
    sh(&d, &["init", "-q", "--bare", &remote.to_string_lossy()]);
    sh(&d, &["remote", "add", "origin", &remote.to_string_lossy()]);
    commit(&d, "p.py", "p\n", "pushed");
    sh(&d, &["push", "-q", "origin", "main"]);
    assert_eq!(repo.undo_check(&top()).pushed, 1);
    commit(&d, "q.py", "q\n", "not pushed");
    assert_eq!(repo.undo_check(&top()).pushed, 0);
    let _ = fs::remove_dir_all(&remote);
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn others_commits_with_those_in_my_files_first() {
    let (d, repo) = temp_repo("news");
    commit(&d, "my file é.py", "1\n", "mine");
    commit(&d, "theirs.py", "1\n", "also mine");
    let as_bob = |file: &str, msg: &str| {
        fs::write(d.join(file), msg).unwrap();
        sh(&d, &["add", "-A"]);
        sh(&d, &["-c", "user.name=Bob", "-c", "user.email=bob@example.com", "commit", "-q", "-m", msg]);
    };
    sh(&d, &["checkout", "-qb", "bobs"]);
    as_bob("my file é.py", "touches mine");
    as_bob("new.py", "a new file");
    sh(&d, &["checkout", "-q", "main"]);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    let news = repo.news(now - 3600, &[]).unwrap();
    assert_eq!(news.commits.iter().map(|c| c.commit.subject.as_str()).collect::<Vec<_>>(), ["touches mine", "a new file"]);
    assert_eq!((news.commits[0].mine.as_slice(), news.commits[0].files, news.touching()), (["my file é.py".to_string()].as_slice(), 1, 1));
    assert_eq!(repo.news(now - 3600, &["new.py".into()]).unwrap().touching(), 2);
    assert!(repo.news(now + 3600, &[]).unwrap().commits.is_empty());
    let q = LogQuery { news_since: Some(now - 3600), ..Default::default() };
    assert!(!q.is_empty());
    assert_eq!(repo.log_query(10, &q).unwrap().len(), 2);
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn added_lines_of_a_change_and_of_a_merge() {
    let (d, repo) = temp_repo("added");
    assert!(repo.added_lines().unwrap().is_empty(), "no commit yet");
    commit(&d, "a.py", "one\ntwo\n", "one");
    commit(&d, "moved.py", "old line\nsecond\nthird\nfourth\n", "two");
    sh(&d, &["checkout", "-qb", "side"]);
    commit(&d, "theirs é.py", "their line\n", "side");
    sh(&d, &["checkout", "-q", "main"]);
    commit(&d, "b.py", "b\n", "main goes on");
    fs::write(d.join("a.py"), "one\nTWO\nthree\n").unwrap();
    sh(&d, &["mv", "moved.py", "elsewhere.py"]);
    let added = repo.added_lines().unwrap();
    assert_eq!(added["a.py"], [(2, "TWO".to_string()), (3, "three".into())]);
    assert!(!added.contains_key("elsewhere.py"), "a moved file adds nothing");
    sh(&d, &["reset", "-q", "--hard"]);
    sh(&d, &["merge", "-q", "--no-commit", "--no-ff", "side"]);
    assert!(repo.added_lines().unwrap().get("theirs é.py").is_none_or(|l| l.is_empty()), "came from the other branch");
    let _ = fs::remove_dir_all(&d);
}
