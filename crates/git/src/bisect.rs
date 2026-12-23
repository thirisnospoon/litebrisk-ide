//! Which commit broke it: `git bisect` between a commit where something works and a later one
//! where it does not.
//!
//! The search checks commits out in the working tree, so uncommitted changes are stashed first
//! (only if the user agreed) and come back at the end. git keeps the search in its own files, and
//! the stash is written down beside them: after a crash or a restart the search goes on, or is
//! stopped, as if nothing had happened.

use crate::{FileStatus, GitError, Repo, Result};
use i18n::{tr, trf};
use std::path::PathBuf;

const STASH_FILE: &str = "litebrisk-bisect-stash";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Good,
    Bad,
    /// Cannot be tested (it does not build, say).
    Skip,
}

impl Verdict {
    fn word(self) -> &'static str {
        match self {
            Verdict::Good => "good",
            Verdict::Bad => "bad",
            Verdict::Skip => "skip",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BisectResult {
    /// This commit broke it.
    Found(String),
    /// One of these did: the others in between were skipped.
    OneOf(Vec<String>),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bisect {
    /// The branch (or commit) the search was started from and returns to.
    pub origin: String,
    /// The commit checked out now, and its subject.
    pub current: String,
    pub subject: String,
    /// Commits that may still be the one.
    pub left: usize,
    /// About how many more have to be tested.
    pub steps: usize,
    pub result: Option<BisectResult>,
}

/// How a search ended.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BisectEnd {
    /// A branch, or the start of a commit's hash.
    pub origin: String,
    /// The changes stashed at the start did not go back in cleanly and stay in the stash.
    pub stash_left: bool,
    /// Files changed during the search went to a stash.
    pub stashed_changes: bool,
}

impl Repo {
    /// Whether a search is going on (also one started in a terminal).
    pub fn bisecting(&self) -> bool {
        self.own_git_dir().is_some_and(|d| d.join("BISECT_LOG").is_file())
    }

    /// Where the search is; `None` when there is none.
    pub fn bisect_state(&self) -> Result<Option<Bisect>> {
        if !self.bisecting() {
            return Ok(None);
        }
        let origin = self.own_git_dir().and_then(|d| std::fs::read_to_string(d.join("BISECT_START")).ok()).unwrap_or_default().trim().to_string();
        let head = self.git(&["log", "-n1", "--format=%H%x1f%s"])?;
        let (current, subject) = head.trim_end().split_once('\x1f').unwrap_or((head.trim_end(), ""));
        let mut state = Bisect { origin, current: current.into(), subject: subject.into(), ..Default::default() };
        let refs = self.git(&["for-each-ref", "--format=%(refname)%1f%(objectname)", "refs/bisect"])?;
        let marked = |prefix: &str| -> Vec<&str> { refs.lines().filter_map(|l| l.split_once('\x1f')).filter(|(n, _)| n.starts_with(prefix)).map(|(_, h)| h).collect() };
        let (bad, good, skipped) = (marked("refs/bisect/bad"), marked("refs/bisect/good-"), marked("refs/bisect/skip-"));
        let Some(bad) = bad.first().filter(|_| !good.is_empty()) else { return Ok(Some(state)) };
        let mut args = vec!["rev-list", bad, "--not"];
        args.extend(&good);
        let out = self.git(&args)?;
        let candidates: Vec<&str> = out.lines().collect();
        // The bad commit is one of them; it never has to be tested again.
        let untested = candidates.iter().filter(|c| *c != bad && !skipped.contains(c)).count();
        state.left = candidates.len();
        state.steps = if untested == 0 { 0 } else { untested.ilog2() as usize + 1 };
        state.result = match (untested, candidates.len()) {
            (0, 0 | 1) => Some(BisectResult::Found(bad.to_string())),
            (0, _) => Some(BisectResult::OneOf(candidates.iter().map(|c| c.to_string()).collect())),
            _ => None,
        };
        Ok(Some(state))
    }

    /// Starts a search. With uncommitted changes it does so only if they may be stashed.
    pub fn bisect_start(&self, bad: &str, good: &str, stash: bool) -> Result<Bisect> {
        if self.bisecting() {
            return Err(GitError(tr("A search is in progress already").into()));
        }
        if self.pending_operation().is_some() || self.rebase_state().is_some() {
            return Err(GitError(tr("A merge or rebase is in progress: finish it first").into()));
        }
        let hash = |rev: &str| self.git(&["rev-parse", "-q", "--verify", "--end-of-options", &format!("{rev}^{{commit}}")]).map(|h| h.trim().to_string());
        let unknown = |rev: &str| GitError(trf("There is no commit “{commit}”", &[("commit", rev)]));
        let (bad, good) = (hash(bad).map_err(|_| unknown(bad))?, hash(good).map_err(|_| unknown(good))?);
        if bad == good {
            return Err(GitError(tr("Choose two different commits").into()));
        }
        let ancestor = |a: &str, b: &str| self.git(&["merge-base", "--is-ancestor", a, b]).is_ok();
        if !ancestor(&good, &bad) {
            return Err(GitError(
                if ancestor(&bad, &good) { tr("The good commit is newer than the bad one: swap them") } else { tr("The good commit is not in the history of the bad one") }
                    .into(),
            ));
        }
        if self.uncommitted()? > 0 {
            if !stash {
                return Err(GitError(tr("There are uncommitted changes: commit or stash them first").into()));
            }
            self.stash_push("Before the search for a broken commit", false)?;
            let hash = self.git(&["rev-parse", "refs/stash"])?;
            if let Err(e) = self.stash_file().map_or(Ok(()), |f| platform::fs::write_atomic(&f, hash.as_bytes())) {
                self.stash_apply(hash.trim(), true)?;
                return Err(e.into());
            }
        }
        match self.git(&["bisect", "start", &bad, &good]).and_then(|_| self.bisect_state()) {
            Ok(Some(b)) => Ok(b),
            Ok(None) => Err(GitError(tr("git did not start the search").into())),
            Err(e) => {
                self.bisect_end()?;
                Err(e)
            }
        }
    }

    /// Changed tracked files. New files stay where they are during a search.
    pub fn uncommitted(&self) -> Result<usize> {
        Ok(self.status()?.changes.iter().filter(|c| c.status != FileStatus::Untracked).count())
    }

    /// Marks the commit checked out now and goes to the next one.
    pub fn bisect_mark(&self, v: Verdict) -> Result<Bisect> {
        let state = || self.bisect_state()?.ok_or_else(|| GitError(tr("The search is over").into()));
        let before = state()?;
        if before.result.is_some() {
            return Ok(before);
        }
        let res = self.git(&["bisect", v.word()]);
        let after = state()?;
        match res {
            // git ends with an error when only skipped commits are left: that is a result.
            Err(e) if after.result.is_none() => Err(e),
            _ => Ok(after),
        }
    }

    /// Ends the search: back to where it started, with the stashed changes.
    pub fn bisect_end(&self) -> Result<BisectEnd> {
        let mut end = BisectEnd::default();
        if self.bisecting() {
            end.origin = self.bisect_state()?.map(|b| b.origin).unwrap_or_default();
            if end.origin.len() >= 40 && end.origin.bytes().all(|b| b.is_ascii_hexdigit()) {
                end.origin.truncate(8);
            }
            if self.uncommitted()? > 0 {
                self.stash_push("Changes made during the search for a broken commit", false)?;
                end.stashed_changes = true;
            }
            self.git(&["bisect", "reset"])?;
        }
        let Some(file) = self.stash_file().filter(|f| f.is_file()) else { return Ok(end) };
        let hash = std::fs::read_to_string(&file)?;
        let hash = hash.trim();
        if self.stash_list()?.iter().any(|s| s.hash == hash) {
            // With what was staged, if that still fits.
            let name = self.stash_list()?.into_iter().find(|s| s.hash == hash).map(|s| s.name).unwrap_or_default();
            end.stash_left = self.git(&["stash", "pop", "--index", &name]).is_err() && self.stash_apply(hash, true).is_err();
        }
        std::fs::remove_file(&file)?;
        Ok(end)
    }

    /// Runs `test` on commit after commit until the one that broke it is found. It gets the
    /// state; `None` stops the search where it is.
    ///
    /// `check_good`, for a search that just started: it runs on the good commit first. A test that
    /// fails there too (a wrong command, say) would blame a random commit.
    pub fn bisect_run(&self, check_good: bool, mut test: impl FnMut(&Bisect) -> Result<Option<Verdict>>) -> Result<Option<Bisect>> {
        let Some(mut state) = self.bisect_state()? else { return Ok(None) };
        if check_good {
            let next = state.current.clone();
            // As git resolved it at the start: what the user typed may be relative to HEAD.
            let good = self.git(&["for-each-ref", "--count=1", "--format=%(objectname)", "refs/bisect/good-*"])?;
            self.git(&["checkout", "-q", "--detach", good.trim()])?;
            let on_good = self.bisect_state()?.map_or(Ok(None), |s| test(&s));
            self.git(&["checkout", "-q", "--detach", &next])?;
            match on_good? {
                None => return Ok(Some(state)),
                Some(Verdict::Good) => {}
                Some(_) => return Err(GitError(tr("The test does not pass on the good commit either, so it cannot tell which commit broke it").into())),
            }
        }
        while state.result.is_none() {
            let Some(v) = test(&state)? else { break };
            state = self.bisect_mark(v)?;
        }
        Ok(Some(state))
    }

    fn stash_file(&self) -> Option<PathBuf> {
        Some(self.own_git_dir()?.join(STASH_FILE))
    }

    /// Whether changes stashed by a search wait to be put back (the search was ended elsewhere).
    pub fn bisect_stash_waits(&self) -> bool {
        !self.bisecting() && self.stash_file().is_some_and(|f| f.is_file())
    }
}
