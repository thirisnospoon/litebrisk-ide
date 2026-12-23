//! Splitting changes and commits on real repositories in the temporary folder.

use crate::tests::{sh, temp_repo};
use crate::*;
use std::collections::HashSet;
use std::fs;
use std::sync::atomic::AtomicBool;

static GO: AtomicBool = AtomicBool::new(false);

fn write(d: &Path, file: &str, text: impl AsRef<[u8]>) {
    if let Some(p) = d.join(file).parent() {
        fs::create_dir_all(p).unwrap();
    }
    fs::write(d.join(file), text).unwrap();
}

fn commit_all(d: &Path, message: &str) {
    sh(d, &["add", "-A"]);
    sh(d, &["commit", "-q", "-m", message]);
}

fn ask(r: &Repo, args: &[&str]) -> String {
    r.git(args).unwrap().trim().to_string()
}

fn subjects(r: &Repo) -> Vec<String> {
    ask(r, &["log", "--format=%s"]).lines().map(str::to_string).collect()
}

fn as_run(s: &Split) -> Vec<(String, Vec<usize>)> {
    s.groups.iter().map(|g| (g.message.clone(), g.parts.clone())).collect()
}

fn changes(r: &Repo) -> Vec<FileChange> {
    r.status().unwrap().changes
}

const BASE: &str = "import os\n\n\ndef load(name):\n    return name\n\n\ndef total(items):\n    return sum(items)\n\n\nvalue=1\n\n\ndef last():\n    return 0\n";

/// A repository with one commit and changes of every kind the rules know.
fn mixed(name: &str) -> (PathBuf, Repo) {
    let (d, r) = temp_repo(name);
    write(&d, "app/orders.py", BASE);
    write(&d, "app/use it є.py", "from app.orders import load\n\nprint(load('a'))\n");
    write(&d, "tests/test_orders.py", "def test_total():\n    assert True\n");
    write(&d, "README.md", "# Text\n");
    write(&d, "pyproject.toml", "[project]\ndependencies = []\n");
    write(&d, "uv.lock", "v1\n");
    write(&d, "gone.py", "x = 1\n");
    write(&d, "old_name.py", "one = 1\ntwo = 2\nthree = 3\nfour = 4\n");
    commit_all(&d, "first");
    let new = BASE.replace("def load", "def fetch").replace("sum(items)", "sum(i.price for i in items)").replace("value=1", "value = 1");
    write(&d, "app/orders.py", new);
    write(&d, "app/use it є.py", "from app.orders import fetch\n\nprint(fetch('a'))\n");
    write(&d, "tests/test_orders.py", "def test_total():\n    assert total([]) == 0\n");
    write(&d, "README.md", "# Text\n\nMore.\n");
    write(&d, "pyproject.toml", "[project]\ndependencies = ['httpx']\n");
    write(&d, "uv.lock", "v2\n");
    write(&d, "logo.png", b"PNG\0\x01\x02");
    fs::remove_file(d.join("gone.py")).unwrap();
    fs::rename(d.join("old_name.py"), d.join("new_name.py")).unwrap();
    (d, r)
}

#[test]
fn everything_is_proposed_once_and_commits_add_up() {
    let (d, r) = mixed("split-mixed");
    let files = changes(&r);
    let s = r.split_uncommitted(&files, &[], "Count prices", &GO).unwrap();
    let mut all: Vec<usize> = s.groups.iter().flat_map(|g| g.parts.clone()).collect();
    all.sort_unstable();
    assert_eq!(all, (0..s.parts.len()).collect::<Vec<_>>());
    let of = |m: &str| -> Vec<&str> {
        let g = s.groups.iter().find(|g| g.message == m).unwrap_or_else(|| panic!("{m}: {:?}", s.groups));
        g.parts.iter().map(|&p| s.file(p).path.as_str()).collect()
    };
    assert_eq!(of("Reformat code"), ["app/orders.py"]);
    assert_eq!(of("Rename load to fetch"), ["app/orders.py", "app/use it є.py", "app/use it є.py"]);
    assert_eq!(of("Rename old_name to new_name"), ["new_name.py"]);
    assert_eq!(of("Update dependencies"), ["pyproject.toml", "uv.lock"]);
    assert_eq!(of("Update documentation"), ["README.md"]);
    // The code with its test, under the message that was typed.
    assert_eq!(of("Count prices"), ["app/orders.py", "tests/test_orders.py"]);
    assert_eq!(of("Remove gone.py"), ["gone.py"]);
    assert_eq!(of("Add logo.png"), ["logo.png"]);

    let groups = as_run(&s);
    let parts: Vec<Vec<usize>> = groups.iter().map(|g| g.1.clone()).collect();
    assert!(r.split_check(&s, &parts, &GO).unwrap().same);
    let before = ask(&r, &["rev-parse", "HEAD"]);
    r.split_run(&s, &groups, &CommitRun { hooks: true, cancel: &GO }).unwrap();
    assert_eq!(subjects(&r).len(), groups.len() + 1);
    assert!(changes(&r).is_empty(), "{:?}", changes(&r));
    assert!(!d.join(".git").read_dir().unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("litebrisk-split")));
    // The first commit has only its own hunk.
    let first = ask(&r, &["show", "--format=", "--name-only", &format!("HEAD~{}", groups.len() - 1)]);
    assert_eq!(first, "app/orders.py");

    // One undo takes all of them back, and the files are as they were.
    let a = r.last_action().unwrap();
    assert_eq!(a.kind, ActionKind::Split { commits: groups.len(), of_commit: false });
    r.undo(&a).unwrap();
    assert_eq!(ask(&r, &["rev-parse", "HEAD"]), before);
    // Git may name a file moved and changed as one change now.
    let paths = |v: Vec<FileChange>| v.into_iter().flat_map(|c| [Some(c.path), c.old_path]).flatten().collect::<HashSet<_>>();
    assert_eq!(paths(changes(&r)), paths(files));
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn a_failed_hook_brings_the_branch_back() {
    let (d, r) = mixed("split-hook");
    let hooks = d.join(".git/hooks");
    fs::create_dir_all(&hooks).unwrap();
    // Lets two commits pass.
    fs::write(hooks.join("commit-msg"), "#!/bin/sh\nif [ $(git rev-list --count HEAD) -ge 3 ]; then echo 'not this one'; exit 1; fi\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(hooks.join("commit-msg"), fs::Permissions::from_mode(0o755)).unwrap();
    }
    // Something staged by hand stays staged.
    sh(&d, &["add", "README.md"]);
    let status = ask(&r, &["status", "--porcelain"]);
    let s = r.split_uncommitted(&changes(&r), &[], "", &GO).unwrap();
    let before = ask(&r, &["rev-parse", "HEAD"]);
    match r.split_run(&s, &as_run(&s), &CommitRun { hooks: true, cancel: &GO }) {
        Err(CommitError::Hook(h)) => assert!(h.output.contains("not this one"), "{h:?}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(ask(&r, &["rev-parse", "HEAD"]), before);
    assert_eq!(ask(&r, &["symbolic-ref", "HEAD"]), "refs/heads/main");
    assert_eq!(ask(&r, &["status", "--porcelain"]), status);
    // What failed is not in the list of actions.
    assert!(!r.actions().iter().any(|a| matches!(a.kind, ActionKind::Split { .. } | ActionKind::Other(_))), "{:?}", r.actions());

    // Without the hooks, and again from the same plan.
    r.split_run(&s, &as_run(&s), &CommitRun { hooks: false, cancel: &GO }).unwrap();
    assert!(changes(&r).is_empty());
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn a_commit_under_others_is_split() {
    let (d, r) = mixed("split-commit");
    let env = "Someone Else <else@example.com>";
    sh(&d, &["add", "-A"]);
    sh(&d, &["commit", "-q", "-m", "Count prices\n\nWith a body.", "--author", env, "--date", "2001-02-03T04:05:06+0200"]);
    let big = ask(&r, &["rev-parse", "HEAD"]);
    write(&d, "later.py", "x = 1\n");
    commit_all(&d, "later");
    let head = ask(&r, &["rev-parse", "HEAD"]);
    // Local changes are no obstacle, and stay.
    write(&d, "later.py", "x = 2\n");

    let s = r.split_commit(&big, &GO).unwrap();
    assert_eq!(s.later, std::slice::from_ref(&head));
    let groups = as_run(&s);
    assert!(groups.iter().any(|g| g.0 == "Count prices\n\nWith a body."), "{groups:?}");
    // A change left out would be lost with the old commit.
    assert!(r.split_run(&s, &groups[1..], &CommitRun { hooks: true, cancel: &GO }).is_err());
    assert_eq!(ask(&r, &["rev-parse", "HEAD"]), head);
    r.split_run(&s, &groups, &CommitRun { hooks: true, cancel: &GO }).unwrap();
    let log = subjects(&r);
    assert_eq!((log.len(), log[0].as_str(), log.last().unwrap().as_str()), (groups.len() + 2, "later", "first"));
    assert_eq!(ask(&r, &["diff", &head, "HEAD"]), "");
    assert_eq!(ask(&r, &["show", "-s", "--format=%an %ad", "--date=iso", "HEAD~1"]), "Someone Else 2001-02-03 04:05:06 +0200");
    assert_eq!(changes(&r).len(), 1);

    let a = r.last_action().unwrap();
    assert_eq!(a.kind, ActionKind::Split { commits: groups.len(), of_commit: true });
    r.undo(&a).unwrap();
    assert_eq!(ask(&r, &["rev-parse", "HEAD"]), head);
    assert_eq!(fs::read_to_string(d.join("later.py")).unwrap(), "x = 2\n");
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn hunks_moved_by_hand_and_left_out() {
    let (d, r) = temp_repo("split-hand");
    let base = "a\r\nb\r\nc\r\nd\r\ne\r\nf\r\ng";
    write(&d, "x.txt", base);
    commit_all(&d, "first");
    let now = "A\r\nb\r\nc\r\nD\r\ne\r\nf\r\nG";
    write(&d, "x.txt", now);
    let s = r.split_uncommitted(&changes(&r), &[], "", &GO).unwrap();
    assert_eq!(s.parts.len(), 3);
    // Out of order, and the middle one stays a local change.
    let groups = [("last".to_string(), vec![2]), ("first".to_string(), vec![0])];
    r.split_run(&s, &groups, &CommitRun { hooks: true, cancel: &GO }).unwrap();
    assert_eq!(ask(&r, &["show", "HEAD~1:x.txt"]), "a\r\nb\r\nc\r\nd\r\ne\r\nf\r\nG");
    assert_eq!(ask(&r, &["show", "HEAD:x.txt"]), "A\r\nb\r\nc\r\nd\r\ne\r\nf\r\nG");
    assert_eq!(fs::read_to_string(d.join("x.txt")).unwrap(), now);
    assert_eq!(changes(&r).len(), 1);
    // The same change twice, a stale plan and an empty message are refused.
    assert!(r.split_check(&s, &[vec![0], vec![0]], &GO).is_err());
    assert!(r.split_run(&s, &groups, &CommitRun { hooks: true, cancel: &GO }).is_err());
    let s = r.split_uncommitted(&changes(&r), &[], "", &GO).unwrap();
    assert!(r.split_run(&s, &[(" ".into(), vec![0])], &CommitRun { hooks: true, cancel: &GO }).is_err());
    write(&d, "x.txt", "other\n");
    assert!(r.split_run(&s, &[("m".into(), vec![0])], &CommitRun { hooks: true, cancel: &GO }).is_err());
    assert_eq!(subjects(&r).len(), 3);
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn excluded_hunks_start_outside() {
    let (d, r) = temp_repo("split-excluded");
    let base = "a\nb\nc\nd\ne\n";
    write(&d, "x.py", base);
    commit_all(&d, "first");
    let now = "A = 1\nb\nc\nd\nE = 2\n";
    write(&d, "x.py", now);
    let (old, new) = hunks(base, now)[1].clone();
    let key = hunk_key(&old, now.split_inclusive('\n').skip(new.start).take(new.len()));
    let s = r.split_uncommitted(&changes(&r), &[("x.py".into(), HashSet::from([key]))], "", &GO).unwrap();
    assert_eq!((s.left.clone(), s.groups.len()), (vec![1], 1));
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn what_cannot_be_split_is_refused() {
    let (d, r) = temp_repo("split-refused");
    write(&d, "a.py", "x = 1\n");
    assert!(r.split_uncommitted(&changes(&r), &[], "", &GO).is_err(), "no commit yet");
    commit_all(&d, "one");
    assert!(r.split_uncommitted(&[], &[], "", &GO).is_err());
    // The very first commit has no parent, and can be split.
    let root = ask(&r, &["rev-parse", "HEAD"]);
    assert_eq!(r.split_commit(&root, &GO).unwrap().parts.len(), 1);
    assert!(r.split_commit("--help", &GO).is_err());
    // On a remote.
    let bare = d.with_file_name(format!("litebrisk-split-bare-{}", std::process::id()));
    let _ = fs::remove_dir_all(&bare);
    sh(&d, &["init", "-q", "--bare", bare.to_str().unwrap()]);
    sh(&d, &["remote", "add", "origin", bare.to_str().unwrap()]);
    sh(&d, &["push", "-q", "origin", "main"]);
    assert!(r.split_commit(&root, &GO).unwrap_err().0.contains("remote"));
    // A merge after it.
    write(&d, "a.py", "x = 2\n");
    commit_all(&d, "two");
    let two = ask(&r, &["rev-parse", "HEAD"]);
    sh(&d, &["checkout", "-q", "-b", "side"]);
    write(&d, "b.py", "");
    commit_all(&d, "side");
    sh(&d, &["checkout", "-q", "main"]);
    sh(&d, &["merge", "-q", "--no-ff", "side", "-m", "merge"]);
    assert!(r.split_commit(&two, &GO).unwrap_err().0.contains("merge"));
    // Cancelled before it starts.
    write(&d, "a.py", "x = 3\n");
    assert!(r.split_uncommitted(&changes(&r), &[], "", &AtomicBool::new(true)).is_err());
    let _ = fs::remove_dir_all(&d);
    let _ = fs::remove_dir_all(&bare);
}

#[test]
fn many_changes_and_a_file_that_becomes_a_folder() {
    let (d, r) = temp_repo("split-many");
    let line = |i: usize, to: &str| format!("v{i} = {to}\n\n");
    for f in 0..12 {
        write(&d, &format!("m{f}.py"), (0..40).map(|i| line(i, "1")).collect::<String>());
    }
    write(&d, "thing", "a file\n");
    commit_all(&d, "first");
    for f in 0..12 {
        write(&d, &format!("m{f}.py"), (0..40).map(|i| line(i, if i % 3 == 0 { "2" } else { "1" })).collect::<String>());
    }
    fs::remove_file(d.join("thing")).unwrap();
    write(&d, "thing/inside.py", "x = 1\n");
    let s = r.split_uncommitted(&changes(&r), &[], "", &GO).unwrap();
    assert!(s.groups.len() < 12, "{}", s.groups.len());
    assert_eq!(s.parts.len(), 12 * 14 + 2);
    // Each hunk of one file in a commit of its own, the folder before its file is removed.
    let inside = (0..s.parts.len()).find(|&p| s.file(p).path == "thing/inside.py").unwrap();
    let mut groups = vec![vec![inside]];
    groups.extend((0..s.parts.len()).filter(|&p| s.file(p).path == "m1.py").map(|p| vec![p]));
    let c = r.split_check(&s, &groups, &GO).unwrap();
    assert!(c.same);
    let _ = fs::remove_dir_all(&d);
}
