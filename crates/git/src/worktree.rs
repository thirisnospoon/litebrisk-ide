//! Worktrees: several working trees of one repository, each with its own branch.

use crate::locate::remote_from_local;
use crate::{Branch, GitError, Repo, Result};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    /// Empty for a bare repository.
    pub head: String,
    /// `None`: a detached HEAD (or a bare repository).
    pub branch: Option<String>,
    pub bare: bool,
    /// The one the repository was cloned into: git cannot remove it.
    pub main: bool,
    /// The one this window works in.
    pub current: bool,
    /// Locked against removal, with the reason (which may be empty).
    pub locked: Option<String>,
    /// Its folder is gone: Prune removes what git still remembers of it.
    pub gone: bool,
}

/// What a new worktree checks out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorktreeBranch {
    /// A local branch no other worktree has.
    Existing(String),
    /// A new branch that starts at `from`; it tracks `from` if that is a remote branch.
    New { name: String, from: String },
}

/// What would be lost with a worktree.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorktreeWork {
    pub changed: usize,
    pub untracked: usize,
    /// Commits only its detached HEAD holds.
    pub commits: usize,
}

impl WorktreeWork {
    pub fn is_empty(&self) -> bool {
        *self == WorktreeWork::default()
    }
}

/// `git worktree list --porcelain`: records separated by an empty line, the main one first.
fn parse(out: &str) -> Vec<Worktree> {
    let mut all: Vec<Worktree> = Vec::new();
    let mut open = false;
    for line in out.lines() {
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        if key == "worktree" {
            // With the separators of this system: git writes '/'.
            all.push(Worktree { path: Path::new(value).components().collect(), main: all.is_empty(), ..Default::default() });
            open = true;
        } else if line.is_empty() {
            open = false;
        }
        let Some(w) = all.last_mut().filter(|_| open) else { continue };
        match key {
            "HEAD" => w.head = value.to_string(),
            "branch" => w.branch = Some(value.strip_prefix("refs/heads/").unwrap_or(value).to_string()),
            "bare" => w.bare = true,
            "locked" => w.locked = Some(value.to_string()),
            "prunable" => w.gone = true,
            _ => {}
        }
    }
    all
}

impl Repo {
    pub fn worktrees(&self) -> Result<Vec<Worktree>> {
        if self.worktree_on_network() {
            return Err(GitError(i18n::tr("A worktree of this repository is recorded on a network drive: worktrees are not listed").into()));
        }
        let mut all = parse(&self.git(&["worktree", "list", "--porcelain"])?);
        let here = std::fs::canonicalize(self.root()).ok();
        for w in &mut all {
            w.current = here.is_some() && std::fs::canonicalize(&w.path).ok() == here;
        }
        Ok(all)
    }

    /// Whether the repository's own files name a worktree on another machine. git would look at
    /// it, which hands that machine the user's Windows credentials.
    fn worktree_on_network(&self) -> bool {
        let entries = self.common_dir().and_then(|d| std::fs::read_dir(d.join("worktrees")).ok());
        entries.into_iter().flatten().flatten().any(|e| {
            std::fs::read_to_string(e.path().join("gitdir")).is_ok_and(|t| remote_from_local(self.root(), t.trim()))
        })
    }

    /// Whether the repository has more than one working tree. Reads one folder and starts no
    /// process, so that a repository without them pays nothing.
    pub fn has_worktrees(&self) -> bool {
        let Some(common) = self.common_dir() else { return false };
        std::fs::read_dir(common.join("worktrees")).is_ok_and(|mut d| d.next().is_some())
    }

    /// Creates a worktree in `path`, which must not exist yet or be an empty folder.
    pub fn worktree_add(&self, path: &Path, branch: &WorktreeBranch) -> Result<()> {
        if std::fs::read_dir(path).is_ok_and(|mut d| d.next().is_some()) {
            return Err(GitError(i18n::tr("The folder is not empty").into()));
        }
        let dir = path.to_string_lossy();
        match branch {
            WorktreeBranch::Existing(name) => self.git(&["worktree", "add", "--quiet", "--end-of-options", &dir, name]),
            WorktreeBranch::New { name, from } => {
                self.valid_branch_name(name)?;
                self.git(&["worktree", "add", "--quiet", "-b", name, "--end-of-options", &dir, from])
            }
        }
        .map(drop)
    }

    pub fn valid_branch_name(&self, name: &str) -> Result<()> {
        if name.starts_with('-') || self.git(&["check-ref-format", "--branch", name]).is_err() {
            return Err(GitError(i18n::tr("Invalid branch name").into()));
        }
        Ok(())
    }

    /// The uncommitted files of `w`, and its commits that no branch or tag has.
    pub fn worktree_work(&self, w: &Worktree) -> Result<WorktreeWork> {
        if w.gone || !w.path.exists() {
            return Ok(WorktreeWork::default());
        }
        let there = Repo::discover(&w.path).ok_or_else(|| GitError(i18n::tr("Git cannot read this worktree").into()))?;
        let status = there.status()?;
        let untracked = status.untracked().count();
        let commits = match w.branch {
            Some(_) => 0,
            None => there.git(&["rev-list", "--count", "HEAD", "--not", "--branches", "--tags", "--remotes"])?.trim().parse().unwrap_or(0),
        };
        Ok(WorktreeWork { changed: status.changes.len() - untracked, untracked, commits })
    }

    /// Removes the worktree's folder; its branch stays. Without `force` git refuses when there
    /// are changed or untracked files in it.
    pub fn worktree_remove(&self, path: &Path, force: bool) -> Result<()> {
        let dir = path.to_string_lossy();
        let mut args = vec!["worktree", "remove"];
        if force {
            args.push("--force");
        }
        args.extend(["--end-of-options", dir.as_ref()]);
        // The mark of a copy of a pull request goes with its folder.
        let copy = self.review_copies().into_iter().find(|c| platform::fs::same_path(&c.path, path));
        self.git(&args)?;
        copy.map_or(Ok(()), |c| self.review_copy_forget(&c))
    }

    /// Forgets the worktrees whose folders are gone (locked ones stay).
    pub fn worktree_prune(&self) -> Result<()> {
        self.git(&["worktree", "prune"]).map(drop)
    }
}

/// The local name a checkout of `b` gets: `origin/feature/x` becomes `feature/x`.
pub fn local_name(b: &Branch) -> &str {
    match b.name.split_once('/') {
        Some((_, rest)) if b.remote => rest,
        _ => &b.name,
    }
}

/// The folder proposed for a new worktree: beside the main one, `project-branch`, with a number
/// if that is taken.
pub fn worktree_folder(main: &Path, branch: &str) -> PathBuf {
    let project = main.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "worktree".into());
    let safe: String = branch.chars().map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '-' }).collect();
    let name = format!("{project}-{}", safe.trim_matches(['-', '.']));
    let parent = main.parent().unwrap_or(main);
    std::iter::once(name.clone()).chain((2..100).map(|n| format!("{name}-{n}"))).map(|n| parent.join(n)).find(|p| !p.exists()).unwrap_or_else(|| parent.join(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_every_kind_of_record() {
        let out = "worktree C:/p/main é\nHEAD aaa\nbranch refs/heads/main\n\nworktree C:/p/fix\nHEAD bbb\ndetached\nlocked on a usb disk\n\n\
                   worktree C:/p/old\nHEAD ccc\nbranch refs/heads/a/b\nprunable gitdir file points to non-existent location\n\n";
        let v = parse(out);
        assert_eq!(v.len(), 3);
        assert!(v[0].main && !v[1].main && v[0].path == Path::new("C:/p/main é"));
        assert_eq!((v[1].branch.as_deref(), v[1].locked.as_deref()), (None, Some("on a usb disk")));
        assert_eq!((v[2].branch.as_deref(), v[2].gone), (Some("a/b"), true));
        let bare = parse("worktree /srv/p.git\nbare\n");
        assert!(bare[0].bare && bare[0].head.is_empty());
        assert!(parse("").is_empty());
    }

    #[test]
    fn folder_beside_the_main_one() {
        let main = std::env::temp_dir().join("litebrisk-no-such-project");
        assert_eq!(worktree_folder(&main, "feature/новий вигляд").file_name().unwrap().to_string_lossy(), "litebrisk-no-such-project-feature-новий-вигляд");
        assert_eq!(worktree_folder(&main, "../..").parent(), main.parent());
    }
}
