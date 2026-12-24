//! What is easily forgotten in a repository: old local branches, stashes, commits that are on
//! no remote, worktrees that are left over, and a merge or rebase that was not finished.

use crate::{GitError, Repo, RebaseState, Result, StashEntry, Worktree};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

const DAY: i64 = 24 * 60 * 60;
/// How long something lies untouched before it counts as forgotten.
const MERGED: i64 = 7 * DAY;
const UNMERGED: i64 = 60 * DAY;
const STASHED: i64 = 14 * DAY;
const UNPUSHED: i64 = 3 * DAY;
const COPIES: i64 = 30 * DAY;
/// Branches that git is asked about one by one.
const MAX_BRANCHES: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OldBranch {
    pub name: String,
    pub hash: String,
    pub subject: String,
    /// Of its last commit, Unix seconds.
    pub time: i64,
    /// Everything on it is in the main branch or in the current one.
    pub merged: bool,
    /// Commits that no other branch or tag has: deleting the branch loses them.
    pub only_here: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unpushed {
    pub branch: String,
    pub commits: usize,
    pub time: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Leftovers {
    /// A merge, cherry-pick or revert that waits for its commit.
    pub operation: Option<&'static str>,
    pub rebase: Option<RebaseState>,
    pub branches: Vec<OldBranch>,
    pub stashes: Vec<StashEntry>,
    pub unpushed: Vec<Unpushed>,
    pub worktrees: Vec<Worktree>,
}

impl Leftovers {
    pub fn count(&self) -> usize {
        usize::from(self.operation.is_some()) + usize::from(self.rebase.is_some()) + self.branches.len() + self.stashes.len() + self.unpushed.len() + self.worktrees.len()
    }
}

impl Repo {
    /// What lies around at the time `now` (Unix seconds). Reads only the local repository.
    pub fn leftovers(&self, now: i64, cancel: &AtomicBool) -> Result<Leftovers> {
        let mut out = Leftovers { operation: self.pending_operation(), rebase: self.rebase_state(), ..Default::default() };
        out.stashes = self.stash_list()?.into_iter().filter(|s| now - s.time >= STASHED).collect();
        let worktrees = if self.has_worktrees() { self.worktrees()? } else { Vec::new() };
        let taken: HashSet<&str> = worktrees.iter().filter_map(|w| w.branch.as_deref()).collect();

        let format = "--format=%(refname)%1f%(objectname)%1f%(committerdate:unix)%1f%(upstream)%1f%(upstream:track,nobracket)%1f%(HEAD)%1f%(contents:subject)";
        let refs = self.git_until(&["for-each-ref", "--sort=committerdate", format, "refs/heads"], cancel)?;
        let main = self.main_branch();
        let mut merged: HashSet<String> = HashSet::new();
        // A detached HEAD keeps nothing once it moves.
        let here = self.git(&["symbolic-ref", "-q", "HEAD"]).unwrap_or_default();
        for into in main.as_deref().into_iter().chain(Some(here.trim()).filter(|h| !h.is_empty())) {
            // No commit yet: nothing is merged.
            let list = self.git_until(&["for-each-ref", &format!("--merged={into}"), "--format=%(refname)", "refs/heads"], cancel).unwrap_or_default();
            merged.extend(list.lines().map(str::to_string));
        }
        let remotes = !self.git(&["for-each-ref", "--count=1", "refs/remotes"])?.trim().is_empty();
        let mut asked = 0;
        for line in refs.lines() {
            if cancel.load(Ordering::Relaxed) {
                return Err(GitError(i18n::tr("Cancelled").into()));
            }
            let f: Vec<&str> = line.splitn(7, '\x1f').collect();
            let [refname, hash, time, upstream, track, head, subject] = f[..] else { continue };
            let Some(name) = refname.strip_prefix("refs/heads/") else { continue };
            let time: i64 = time.parse().unwrap_or(now);
            let age = now - time;
            // Without its upstream a branch was on a remote once: most often it was merged there.
            let gone = track == "gone";
            if remotes && age >= UNPUSHED && !gone && asked < MAX_BRANCHES {
                let from = if upstream.is_empty() { "--remotes" } else { upstream };
                asked += 1;
                let commits = self.count(&[refname, "--not", from])?;
                if commits > 0 {
                    out.unpushed.push(Unpushed { branch: name.into(), commits, time });
                }
            }
            let kept = head == "*" || taken.contains(name) || main.as_deref().is_some_and(|m| m == name || m.split_once('/').is_some_and(|(_, m)| m == name));
            let merged = merged.contains(refname);
            if kept || age < if merged { MERGED } else { UNMERGED } || asked >= MAX_BRANCHES {
                continue;
            }
            let only_here = if merged { 0 } else { self.only_on_branch(name)? };
            asked += usize::from(!merged);
            out.branches.push(OldBranch { name: name.into(), hash: hash.into(), subject: subject.into(), time, merged, only_here });
        }
        // Named once: as an old branch it says how many commits it holds.
        out.unpushed.retain(|u| !out.branches.iter().any(|b| b.name == u.branch));
        for w in worktrees.into_iter().filter(|w| !w.main && !w.current && w.locked.is_none()) {
            let time = if w.gone { 0 } else { self.git(&["show", "-s", "--format=%ct", &w.head, "--"])?.trim().parse().unwrap_or(now) };
            if w.gone || now - time >= COPIES {
                out.worktrees.push(w);
            }
        }
        Ok(out)
    }

    fn count(&self, what: &[&str]) -> Result<usize> {
        let args: Vec<&str> = ["rev-list", "--count"].into_iter().chain(what.iter().copied()).collect();
        Ok(self.git(&args)?.trim().parse().unwrap_or(0))
    }

    /// How many commits go with the local branch `name` when it is deleted.
    pub fn only_on_branch(&self, name: &str) -> Result<usize> {
        let (this, not) = (format!("refs/heads/{name}"), format!("--exclude={name}"));
        self.count(&[&this, "--not", &not, "--branches", "--remotes", "--tags"])
    }

    /// The subjects of those commits, newest first.
    pub fn commits_only_on(&self, name: &str, limit: usize) -> Result<Vec<String>> {
        let (this, not, n) = (format!("refs/heads/{name}"), format!("--exclude={name}"), format!("-n{limit}"));
        Ok(self.git(&["log", "--format=%s", &n, &this, "--not", &not, "--branches", "--remotes", "--tags"])?.lines().map(str::to_string).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{sh, temp_repo};
    use crate::{git_cmd, ActionKind, WorktreeBranch};
    use std::fs;
    use std::path::Path;

    const NOW: i64 = 1_700_000_000;

    /// git with the date `days` before `NOW`.
    fn past(d: &Path, days: i64, args: &[&str]) {
        let when = format!("{} +0000", NOW - days * DAY);
        let out = git_cmd().arg("-C").arg(d).args(args).env("GIT_COMMITTER_DATE", &when).env("GIT_AUTHOR_DATE", &when).output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    fn commit(d: &Path, days: i64, file: &str) {
        fs::write(d.join(file), format!("{days}\n")).unwrap();
        sh(d, &["add", file]);
        past(d, days, &["commit", "-q", "-m", &format!("add {file}")]);
    }

    #[test]
    fn what_is_old_and_what_would_be_lost() {
        let (d, r) = temp_repo("leftovers");
        let go = AtomicBool::new(false);
        assert_eq!(r.leftovers(NOW, &go).unwrap().count(), 0, "an empty repository");
        commit(&d, 100, "a.txt");
        sh(&d, &["branch", "old-merged"]);
        sh(&d, &["checkout", "-q", "-b", "стара/гілка"]);
        commit(&d, 90, "b.txt");
        commit(&d, 80, "c.txt");
        sh(&d, &["checkout", "-q", "-b", "young", "main"]);
        commit(&d, 1, "d.txt");
        sh(&d, &["checkout", "-q", "main"]);
        fs::write(d.join("a.txt"), "changed\n").unwrap();
        past(&d, 20, &["stash", "push", "-q", "-m", "old one"]);
        fs::write(d.join("a.txt"), "again\n").unwrap();
        past(&d, 1, &["stash", "push", "-q", "-m", "new one"]);
        let l = r.leftovers(NOW, &go).unwrap();
        let got: Vec<_> = l.branches.iter().map(|b| (b.name.as_str(), b.merged, b.only_here)).collect();
        assert_eq!(got, [("old-merged", true, 0), ("стара/гілка", false, 2)]);
        assert_eq!(l.stashes.iter().map(|s| s.message.as_str()).collect::<Vec<_>>(), ["On main: old one"]);
        assert!(l.unpushed.is_empty(), "without a remote nothing is unpushed");
        assert_eq!(r.commits_only_on("стара/гілка", 5).unwrap(), ["add c.txt", "add b.txt"]);

        // A dropped stash comes back.
        r.stash_drop(&l.stashes[0].hash).unwrap();
        assert_eq!(r.stash_list().unwrap().len(), 1);
        let a = r.actions().into_iter().find(|a| matches!(a.kind, ActionKind::DropStash { .. })).unwrap();
        r.undo(&a).unwrap();
        let back = r.stash_list().unwrap();
        assert_eq!((back.len(), back[0].hash.as_str(), back[0].message.as_str()), (2, l.stashes[0].hash.as_str(), "On main: old one"));
        assert!(!r.actions().iter().any(|a| matches!(a.kind, ActionKind::DropStash { .. })));

        // With a remote: the commits it does not have.
        let bare = d.with_file_name(format!("litebrisk-leftovers-bare-{}", std::process::id()));
        let _ = fs::remove_dir_all(&bare);
        sh(&d, &["init", "-q", "--bare", bare.to_str().unwrap()]);
        sh(&d, &["remote", "add", "origin", bare.to_str().unwrap()]);
        sh(&d, &["push", "-q", "-u", "origin", "main"]);
        commit(&d, 10, "e.txt");
        // A worktree whose folder is gone.
        let copy = d.with_file_name(format!("litebrisk-leftovers-copy-{}", std::process::id()));
        let _ = fs::remove_dir_all(&copy);
        r.worktree_add(&copy, &WorktreeBranch::New { name: "copy".into(), from: "main".into() }).unwrap();
        fs::remove_dir_all(&copy).unwrap();
        fs::write(d.join(".git/MERGE_HEAD"), "x").unwrap();
        let l = r.leftovers(NOW, &go).unwrap();
        assert_eq!(l.operation, Some("merge"));
        assert_eq!(l.unpushed.iter().map(|u| (u.branch.as_str(), u.commits)).collect::<Vec<_>>(), [("copy", 1), ("main", 1)]);
        assert_eq!(l.worktrees.iter().map(|w| w.gone).collect::<Vec<_>>(), [true]);
        assert_eq!(l.count(), 7, "{l:?}");
        assert!(r.leftovers(NOW, &AtomicBool::new(true)).is_err());
        let _ = fs::remove_dir_all(&d);
        let _ = fs::remove_dir_all(&bare);
    }
}
