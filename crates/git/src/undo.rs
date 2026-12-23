//! Undo of what was done with Git: the last actions on the current branch from its reflog, the
//! last switches between branches, and the branches and stashes deleted from the IDE (git forgets
//! where they were, so those are written down when they are deleted).
//!
//! Undoing moves the current branch back to where it was before the action. Uncommitted changes
//! are never overwritten: `reset --soft` and a mixed reset leave the files alone, `reset --keep`
//! refuses if a file it has to change has local changes. Nothing is pushed.

use crate::{GitError, Repo, Result, StashEntry};
use i18n::{tr, trf};
use std::path::PathBuf;

/// How many actions the list offers.
const SHOWN: usize = 40;
/// How many deleted branches, and dropped stashes, are remembered.
const DELETED: usize = 30;
const DELETED_FILE: &str = "litebrisk-deleted-branches";
const DROPPED_FILE: &str = "litebrisk-dropped-stashes";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActionKind {
    Commit,
    Amend,
    /// The other branch, and whether the current one was only moved forward to it.
    Merge { from: String, fast_forward: bool },
    Pull,
    Rebase,
    Reset,
    CherryPick,
    Revert,
    Switch { from: String, to: String },
    DeleteBranch { name: String, upstream: Option<String> },
    /// The stash's own message.
    DropStash { message: String },
    /// Local changes, or a commit, divided into several commits.
    Split { commits: usize, of_commit: bool },
    /// Something else that moved the branch, in git's words.
    Other(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitAction {
    pub kind: ActionKind,
    /// Seconds since 1970.
    pub time: i64,
    /// The subject of the commit the branch was at afterwards.
    pub subject: String,
    /// The commit before the action (for a deleted branch: its last one). `None`: the first
    /// commit of the branch, which cannot be undone.
    pub old: Option<String>,
    pub new: String,
    /// How many newer actions on the branch are undone with this one.
    pub newer: usize,
}

/// What to know before an undo.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UndoCheck {
    /// Commits that leave the branch and are on a remote already.
    pub pushed: usize,
}

fn short(hash: &str) -> &str {
    hash.get(..8).unwrap_or(hash)
}

impl GitAction {
    /// What was done, in plain words.
    pub fn title(&self) -> String {
        let subject = [("subject", self.subject.as_str())];
        match &self.kind {
            ActionKind::Commit => trf("Commit “{subject}”", &subject),
            ActionKind::Amend => trf("Amended commit “{subject}”", &subject),
            ActionKind::Merge { from, .. } => trf("Merged {branch}", &[("branch", from)]),
            ActionKind::Pull => tr("Pulled from the remote").into(),
            ActionKind::Rebase => tr("Rebased the branch").into(),
            ActionKind::Reset => trf("Reset the branch to “{subject}”", &subject),
            ActionKind::CherryPick => trf("Cherry-picked “{subject}”", &subject),
            ActionKind::Revert => trf("Reverted a commit: “{subject}”", &subject),
            ActionKind::Switch { from, to } => trf("Switched from {from} to {to}", &[("from", from), ("to", to)]),
            ActionKind::DeleteBranch { name, .. } => trf("Deleted branch {branch}", &[("branch", name)]),
            ActionKind::DropStash { message } => trf("Dropped stash “{subject}”", &[("subject", message)]),
            ActionKind::Split { commits, of_commit: false } => trf("Split the changes into {n} commits", &[("n", &commits.to_string())]),
            ActionKind::Split { commits, of_commit: true } => trf("Split a commit into {n}", &[("n", &commits.to_string())]),
            ActionKind::Other(what) => what.clone(),
        }
    }

    /// What undoing it does; `None` when it cannot be undone.
    pub fn effect(&self) -> Option<String> {
        let old = self.old.as_deref()?;
        let to = [("commit", short(old))];
        let mut text = match &self.kind {
            ActionKind::Commit => tr("The commit goes away, its changes become local changes again").to_string(),
            ActionKind::Amend => tr("The commit is again as it was before; what was added to it becomes local changes").to_string(),
            ActionKind::Split { of_commit: false, .. } => tr("The commits go away, their changes become local changes again").to_string(),
            ActionKind::Split { of_commit: true, .. } => tr("The commit is whole again").to_string(),
            ActionKind::Switch { from, .. } => return Some(trf("Switches back to {branch}", &[("branch", from)])),
            ActionKind::DeleteBranch { name, .. } => {
                return Some(trf("Creates branch {branch} again at {commit}", &[("branch", name), ("commit", short(old))]));
            }
            ActionKind::DropStash { .. } => return Some(tr("Puts the stash back").into()),
            _ => trf("The branch goes back to {commit}; local changes stay", &to),
        };
        if self.newer > 0 {
            text = trf("The branch goes back to {commit}; local changes stay", &to);
            text.push_str(". ");
            text.push_str(&if self.newer == 1 {
                tr("The newer action on it is undone too").to_string()
            } else {
                trf("The {n} newer actions on it are undone too", &[("n", &self.newer.to_string())])
            });
        }
        Some(text)
    }

    fn moves_branch(&self) -> bool {
        !matches!(self.kind, ActionKind::Switch { .. } | ActionKind::DeleteBranch { .. } | ActionKind::DropStash { .. })
    }

    /// Whether only commits are taken back and their changes stay as local ones (a commit that
    /// was split ends in the same files, so there are none).
    fn keeps_changes(&self) -> bool {
        self.newer == 0 && matches!(self.kind, ActionKind::Commit | ActionKind::Amend | ActionKind::Split { .. })
    }
}

/// The kind of a reflog message. `None` for one that did not change anything (a new branch).
fn kind_of(message: &str) -> Option<ActionKind> {
    let (what, rest) = message.split_once(": ").unwrap_or((message, ""));
    let mut words = what.split_whitespace();
    Some(match words.next()? {
        "commit" if what.contains("(amend)") => ActionKind::Amend,
        "commit" if what.contains("(cherry-pick)") => ActionKind::CherryPick,
        "commit" => ActionKind::Commit,
        "merge" => ActionKind::Merge { from: words.collect::<Vec<_>>().join(" "), fast_forward: rest.starts_with("Fast-forward") },
        "pull" => ActionKind::Pull,
        "rebase" => ActionKind::Rebase,
        "reset" => ActionKind::Reset,
        "cherry-pick" => ActionKind::CherryPick,
        "revert" => ActionKind::Revert,
        "branch" if rest.starts_with("Created from") => return None,
        // The steps of a split, which the last of its messages stands for.
        "split" if rest.starts_with("joining") || rest.starts_with("stopped") => return None,
        "split" => ActionKind::Split { commits: number(rest)?, of_commit: rest.starts_with("a commit") },
        "checkout" => {
            let (from, to) = rest.strip_prefix("moving from ")?.rsplit_once(" to ")?;
            ActionKind::Switch { from: from.to_string(), to: to.to_string() }
        }
        _ => ActionKind::Other(message.to_string()),
    })
}

/// The number in the reflog message of a split.
fn number(words: &str) -> Option<usize> {
    words.split_whitespace().find_map(|w| w.parse().ok())
}

/// How many entries before a "split: joining 3" or "split: stopped after 3" are commits that the
/// branch does not have any more, or has in a split that is one action.
fn steps_of_split(message: &str) -> usize {
    let rest = message.strip_prefix("split: ").unwrap_or_default();
    if rest.starts_with("joining") || rest.starts_with("stopped") { number(rest).unwrap_or(0) } else { 0 }
}

struct Entry {
    hash: String,
    time: i64,
    message: String,
    subject: String,
}

/// Lines of `git reflog` with `%H %gd %gs %s`, the date in `%gd` as `name@{1700000000}`.
fn parse(out: &str) -> Vec<Entry> {
    out.lines()
        .filter_map(|l| {
            let mut f = l.splitn(4, '\x1f');
            let (hash, at, message, subject) = (f.next()?, f.next()?, f.next()?, f.next()?);
            let time = at.rsplit_once("@{")?.1.trim_end_matches('}').split_whitespace().next()?.parse().ok()?;
            Some(Entry { hash: hash.into(), time, message: message.into(), subject: subject.into() })
        })
        .collect()
}

impl Repo {
    fn reflog(&self, of: &str, n: usize) -> Vec<Entry> {
        let n = format!("-n{n}");
        // No reflog (before the first commit, or switched off) is an empty list.
        self.git(&["reflog", "show", &n, "--date=unix", "--format=%H%x1f%gd%x1f%gs%x1f%s", of, "--"]).map(|o| parse(&o)).unwrap_or_default()
    }

    /// The last actions, newest first.
    pub fn actions(&self) -> Vec<GitAction> {
        let branch = self.git(&["symbolic-ref", "-q", "HEAD"]).ok().map(|b| b.trim().to_string());
        let own = self.reflog(branch.as_deref().unwrap_or("HEAD"), SHOWN + 1);
        let mut all = Vec::new();
        let mut hidden = 0;
        for (i, e) in own.iter().enumerate().take(SHOWN) {
            if hidden > 0 {
                hidden -= 1;
                continue;
            }
            hidden = steps_of_split(&e.message);
            let Some(kind) = kind_of(&e.message) else { continue };
            if matches!(kind, ActionKind::Switch { .. }) {
                continue;
            }
            let old = own.get(i + 1).map(|o| o.hash.clone());
            // A stash resets the working tree: the branch did not move.
            if old.as_ref() == Some(&e.hash) {
                continue;
            }
            all.push(GitAction { kind, time: e.time, subject: e.subject.clone(), old, new: e.hash.clone(), newer: i });
        }
        let head = self.reflog("HEAD", SHOWN);
        for (i, e) in head.iter().enumerate() {
            let Some(kind @ ActionKind::Switch { .. }) = kind_of(&e.message) else { continue };
            let Some(before) = head.get(i + 1) else { continue };
            // From a commit to somewhere: the end of a search for a broken commit, or a look around.
            let detached = matches!(&kind, ActionKind::Switch { from, .. } if from.len() >= 40 && from.bytes().all(|b| b.is_ascii_hexdigit()));
            if !detached {
                all.push(GitAction { kind, time: e.time, subject: e.subject.clone(), old: Some(before.hash.clone()), new: e.hash.clone(), newer: 0 });
            }
            // Going back further is what the Branches popup is for.
            break;
        }
        all.extend(self.deleted_branches());
        all.extend(self.dropped_stashes());
        // Stable: actions of the same second keep their order.
        all.sort_by_key(|a| std::cmp::Reverse(a.time));
        all.truncate(SHOWN);
        all
    }

    /// The newest action that can be undone, if it is of a kind an Undo link is offered for.
    pub fn last_action(&self) -> Option<GitAction> {
        self.actions().into_iter().find(|a| !matches!(a.kind, ActionKind::Switch { .. })).filter(|a| a.old.is_some())
    }

    pub fn undo_check(&self, a: &GitAction) -> UndoCheck {
        let Some(old) = a.old.as_deref().filter(|_| a.moves_branch()) else { return UndoCheck::default() };
        let range = format!("{old}..HEAD");
        let count = |args: &[&str]| self.git(args).ok().and_then(|s| s.trim().parse::<usize>().ok()).unwrap_or(0);
        let all = count(&["rev-list", "--count", &range]);
        UndoCheck { pushed: all.saturating_sub(count(&["rev-list", "--count", &range, "--not", "--remotes"])) }
    }

    /// Undoes `a`; the text says what is now.
    pub fn undo(&self, a: &GitAction) -> Result<String> {
        let old = a.old.as_deref().ok_or_else(|| GitError(tr("The first commit of the repository can't be undone").into()))?;
        match &a.kind {
            ActionKind::Switch { from, .. } => {
                if self.git(&["rev-parse", "-q", "--verify", &format!("refs/heads/{from}")]).is_ok() {
                    self.git(&["switch", "--end-of-options", from])?;
                } else {
                    self.git(&["switch", "--detach", old])?;
                }
                return Ok(trf("Switched back to {branch}", &[("branch", from)]));
            }
            ActionKind::DeleteBranch { name, upstream } => {
                self.git(&["branch", "--end-of-options", name, old])?;
                if let Some(u) = upstream {
                    // The remote branch may be gone by now: the branch itself is back.
                    let _ = self.git(&["branch", &format!("--set-upstream-to={u}"), "--end-of-options", name]);
                }
                self.forget_deleted(DELETED_FILE, |l| l.split('\t').nth(2) == Some(name))?;
                return Ok(trf("Branch {branch} is back", &[("branch", name)]));
            }
            ActionKind::DropStash { message } => {
                self.git(&["stash", "store", "-q", "-m", message, old])?;
                self.forget_deleted(DROPPED_FILE, |l| l.split('\t').nth(1) == Some(old))?;
                return Ok(trf("Stash “{subject}” is back", &[("subject", message)]));
            }
            _ => {}
        }
        if let Some(op) = self.pending_operation() {
            return Err(GitError(trf("Finish or abort the {operation} first", &[("operation", op)])));
        }
        if self.rebase_state().is_some() || self.bisecting() {
            return Err(GitError(tr("Finish or stop what is in progress first (a rebase or a search for a commit)").into()));
        }
        // What the list showed must still be what is there. `newer` counts from the top.
        let branch = self.git(&["symbolic-ref", "-q", "HEAD"]).ok().map(|b| b.trim().to_string());
        let own = self.reflog(branch.as_deref().unwrap_or("HEAD"), a.newer + 2);
        if own.get(a.newer).map(|e| e.hash.as_str()) != Some(a.new.as_str()) || own.get(a.newer + 1).map(|e| e.hash.as_str()) != Some(old) {
            return Err(GitError(tr("Something else happened in the repository since: open the list again").into()));
        }
        if a.keeps_changes() {
            self.git(&["reset", "-q", "--soft", old])?;
            match a.kind {
                ActionKind::Split { of_commit: true, .. } => return Ok(tr("The commit is whole again").into()),
                ActionKind::Split { .. } => return Ok(tr("The commits are undone: their changes are local changes again").into()),
                _ => {}
            }
            return Ok(tr("The commit is undone: its changes are local changes again").into());
        }
        let done = || trf("The branch is back at {commit}", &[("commit", short(old))]);
        let Err(kept) = self.git(&["reset", "-q", "--keep", old]) else { return Ok(done()) };
        // After a soft or mixed reset the files still are those of `old`: only the branch has to
        // move, and a mixed reset touches no file.
        let moved = self.git(&["diff", "--name-only", "-z", "HEAD", old])?;
        let paths: Vec<&str> = moved.split('\0').filter(|p| !p.is_empty()).collect();
        let differs = self.git(&["diff", "--name-only", "-z", old])?;
        if differs.split('\0').any(|p| paths.contains(&p)) {
            let files = differs.split('\0').filter(|p| paths.contains(p)).take(3).collect::<Vec<_>>().join(", ");
            if files.is_empty() {
                return Err(kept);
            }
            return Err(GitError(trf("Local changes are in the way in {files}. Commit or stash them, then undo again", &[("files", &files)])));
        }
        self.git(&["reset", "-q", "--mixed", old])?;
        Ok(done())
    }

    fn deleted_file(&self, name: &str) -> Option<PathBuf> {
        Some(self.common_dir()?.join(name))
    }

    /// Remembers a branch that was just deleted, for [`Repo::undo`].
    pub(crate) fn remember_deleted(&self, name: &str, hash: &str, upstream: Option<&str>) -> Result<()> {
        self.remember(DELETED_FILE, &format!("{hash}\t{name}\t{}", upstream.unwrap_or("")))
    }

    /// Remembers a stash that was just dropped, for [`Repo::undo`].
    pub(crate) fn remember_dropped(&self, stash: &StashEntry) -> Result<()> {
        // One line per stash, whatever its message holds.
        let message = stash.message.replace(['\t', '\n', '\r'], " ");
        self.remember(DROPPED_FILE, &format!("{}\t{message}", stash.hash))
    }

    fn remember(&self, file: &str, what: &str) -> Result<()> {
        let Some(file) = self.deleted_file(file) else { return Ok(()) };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let mut lines = vec![format!("{now}\t{what}")];
        lines.extend(std::fs::read_to_string(&file).unwrap_or_default().lines().take(DELETED - 1).map(str::to_string));
        platform::fs::write_atomic(&file, (lines.join("\n") + "\n").as_bytes())?;
        Ok(())
    }

    fn forget_deleted(&self, file: &str, is: impl Fn(&str) -> bool) -> Result<()> {
        let Some(file) = self.deleted_file(file) else { return Ok(()) };
        let text = std::fs::read_to_string(&file)?;
        let mut found = false;
        // The newest of that name: an older branch of the same name can still come back.
        let left: String = text
            .lines()
            .filter(|l| {
                let gone = !found && is(l);
                found |= gone;
                !gone
            })
            .map(|l| format!("{l}\n"))
            .collect();
        platform::fs::write_atomic(&file, left.as_bytes())?;
        Ok(())
    }

    /// The deleted branches that can come back: there is no branch of that name again, and git
    /// has not cleaned up their commits.
    fn deleted_branches(&self) -> Vec<GitAction> {
        let Some(text) = self.deleted_file(DELETED_FILE).and_then(|f| std::fs::read_to_string(f).ok()) else { return Vec::new() };
        let mut all: Vec<GitAction> = text
            .lines()
            .filter_map(|l| {
                let f: Vec<&str> = l.split('\t').collect();
                let [time, hash, name, upstream] = f[..] else { return None };
                if self.git(&["rev-parse", "-q", "--verify", &format!("refs/heads/{name}")]).is_ok() {
                    return None;
                }
                let subject = self.git(&["show", "-s", "--format=%s", hash, "--"]).ok()?.trim().to_string();
                let upstream = (!upstream.is_empty()).then(|| upstream.to_string());
                let kind = ActionKind::DeleteBranch { name: name.into(), upstream };
                Some(GitAction { kind, time: time.parse().ok()?, subject, old: Some(hash.into()), new: hash.into(), newer: 0 })
            })
            .collect();
        let mut names = std::collections::HashSet::new();
        all.retain(|a| matches!(&a.kind, ActionKind::DeleteBranch { name, .. } if names.insert(name.clone())));
        all
    }

    /// The dropped stashes that can come back: git has not cleaned them up.
    fn dropped_stashes(&self) -> Vec<GitAction> {
        let Some(text) = self.deleted_file(DROPPED_FILE).and_then(|f| std::fs::read_to_string(f).ok()) else { return Vec::new() };
        text.lines()
            .filter_map(|l| {
                let mut f = l.splitn(3, '\t');
                let (time, hash, message) = (f.next()?, f.next()?, f.next()?);
                self.git(&["rev-parse", "-q", "--verify", "--end-of-options", &format!("{hash}^{{commit}}")]).ok()?;
                let kind = ActionKind::DropStash { message: message.into() };
                Some(GitAction { kind, time: time.parse().ok()?, subject: message.into(), old: Some(hash.into()), new: hash.into(), newer: 0 })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reflog_messages() {
        let k = |m: &str| kind_of(m);
        assert_eq!(k("commit: Fix: a colon"), Some(ActionKind::Commit));
        assert_eq!(k("commit (initial): x"), Some(ActionKind::Commit));
        assert_eq!(k("commit (amend): x"), Some(ActionKind::Amend));
        assert_eq!(k("merge feature/a: Fast-forward"), Some(ActionKind::Merge { from: "feature/a".into(), fast_forward: true }));
        assert_eq!(k("merge side: Merge made by the 'ort' strategy."), Some(ActionKind::Merge { from: "side".into(), fast_forward: false }));
        assert_eq!(k("pull --no-rebase --no-edit: Fast-forward"), Some(ActionKind::Pull));
        assert_eq!(k("rebase (finish): refs/heads/x onto abc"), Some(ActionKind::Rebase));
        assert_eq!(k("reset: moving to HEAD~1"), Some(ActionKind::Reset));
        assert_eq!(k("checkout: moving from a to b"), Some(ActionKind::Switch { from: "a".into(), to: "b".into() }));
        assert_eq!(k("branch: Created from HEAD"), None);
        assert_eq!(k("split: into 3 commits"), Some(ActionKind::Split { commits: 3, of_commit: false }));
        assert_eq!(k("split: a commit into 2 commits"), Some(ActionKind::Split { commits: 2, of_commit: true }));
        assert_eq!((k("split: joining 3"), k("split: stopped after 1")), (None, None));
        assert_eq!((steps_of_split("split: joining 3"), steps_of_split("split: into 3 commits"), steps_of_split("commit: x 3")), (3, 0, 0));
        assert_eq!(k("am: patch"), Some(ActionKind::Other("am: patch".into())));
        assert_eq!(k(""), None);
    }

    #[test]
    fn reflog_lines() {
        let v = parse("aaa\x1fmain@{1700000000}\x1fcommit: x\x1fx\nbroken\nbbb\x1fHEAD@{12}\x1f\x1f\n");
        assert_eq!((v.len(), v[0].time, v[1].time), (2, 1700000000, 12));
    }
}
