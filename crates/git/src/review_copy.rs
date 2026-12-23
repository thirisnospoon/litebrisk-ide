//! A pull request in a working tree of its own, to look at it and try it while the current
//! work stays as it is.
//!
//! The code is a stranger's. Making the copy runs nothing: no hooks, no submodules, and no
//! filters, which `.gitattributes` of the request could switch on and which for Git LFS talk
//! to the server a file of the request names (LFS files stay the small pointer files). The
//! copy is written down as not trusted before its window opens ([`platform::trust::deny`]).

use crate::{git_cmd, GitError, Repo, Result, WorktreeWork};
use crate::github::Service;
use i18n::{tr, trf};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::AtomicBool;

/// Marks the copy, in git's own folder of the worktree.
const MARK: &str = "litebrisk-review.json";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewCopy {
    pub path: PathBuf,
    pub number: u64,
    pub title: String,
    pub remote: String,
    /// Its folder is gone; git still remembers it.
    pub gone: bool,
}

/// Where the request's commits are on the server.
fn head_ref(service: Service, number: u64) -> String {
    match service {
        Service::GitHub => format!("refs/pull/{number}/head"),
        Service::GitLab => format!("refs/merge-requests/{number}/head"),
    }
}

fn own_ref(number: u64) -> String {
    format!("refs/litebrisk/review/{number}")
}

impl Repo {
    /// git that starts no hook and no filter, in the folder `at`.
    fn quiet(&self, at: &Path, args: &[&str], cancel: &AtomicBool) -> Result<String> {
        self.allowed(args)?;
        let mut c = git_cmd();
        c.arg("-C").arg(at);
        let none = platform::dirs::config_dir().join("no-hooks");
        for set in ["core.fsmonitor=false", "submodule.recurse=false", "fetch.recurseSubmodules=false"] {
            c.args(["-c", set]);
        }
        c.arg("-c").arg(format!("core.hooksPath={}", none.display()));
        for name in self.filters()? {
            for set in ["smudge=", "clean=", "process=", "required=false"] {
                c.arg("-c").arg(format!("filter.{name}.{set}"));
            }
        }
        let child = c.args(args).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        platform::process::adopt(&child);
        let out = crate::output_until(child, cancel)?;
        if !out.status.success() {
            return Err(GitError(String::from_utf8_lossy(&out.stderr).trim().to_string()));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// The names of the filters the configuration knows (`lfs`).
    fn filters(&self) -> Result<Vec<String>> {
        let out = self.run(&["config", "--name-only", "-z", "--get-regexp", "^filter\\."])?;
        // Exit code 1: there are none.
        let mut names: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .split('\0')
            .filter_map(|k| Some(k.strip_prefix("filter.")?.rsplit_once('.')?.0.to_string()))
            .collect();
        names.sort();
        names.dedup();
        Ok(names)
    }

    /// Fetches request `number` and checks it out in `folder`, which must not exist or be empty.
    pub fn review_copy_make(&self, service: Service, remote: &str, number: u64, title: &str, folder: &Path, cancel: &AtomicBool) -> Result<ReviewCopy> {
        if std::fs::read_dir(folder).is_ok_and(|mut d| d.next().is_some()) {
            return Err(GitError(tr("The folder is not empty").into()));
        }
        self.review_fetch(service, remote, number, cancel)?;
        // Before the files are there: a window opened on them is never a trusted one.
        platform::trust::deny(folder).map_err(|e| GitError(trf("Cannot save the trusted projects list: {e}", &[("e", &e.to_string())])))?;
        let dir = folder.to_string_lossy();
        let made = self.quiet(self.root(), &["worktree", "add", "--quiet", "--detach", "--end-of-options", &dir, &own_ref(number)], cancel).and_then(|_| {
            let own = crate::locate::git_dir_of(folder).ok_or_else(|| GitError(tr("Git cannot read this worktree").into()))?;
            let mark = serde_json::json!({ "number": number, "title": title, "remote": remote });
            Ok(platform::fs::write_atomic(&own.join(MARK), mark.to_string().as_bytes())?)
        });
        if let Err(e) = made {
            // Cancelled or failed half way: nothing of it stays. The folder was empty before.
            let _ = std::fs::remove_dir_all(folder);
            let _ = self.git(&["worktree", "prune"]);
            let _ = self.git(&["update-ref", "-d", &own_ref(number)]);
            let _ = platform::trust::forget(folder);
            return Err(e);
        }
        Ok(ReviewCopy { path: folder.to_path_buf(), number, title: title.into(), remote: remote.into(), gone: false })
    }

    fn review_fetch(&self, service: Service, remote: &str, number: u64, cancel: &AtomicBool) -> Result<()> {
        let refspec = format!("+{}:{}", head_ref(service, number), own_ref(number));
        self.quiet(self.root(), &["fetch", "--quiet", "--no-tags", "--no-recurse-submodules", "--end-of-options", remote, &refspec], cancel).map(drop)
    }

    /// Brings a copy to the request's present commit. `false`: it has work of the user's, or is
    /// at another commit, and stays as it is.
    pub fn review_copy_update(&self, service: Service, copy: &ReviewCopy, cancel: &AtomicBool) -> Result<bool> {
        let at = |rev: &str, dir: &Path| self.quiet(dir, &["rev-parse", "--verify", rev], cancel).map(|s| s.trim().to_string());
        let before = at(&own_ref(copy.number), self.root())?;
        self.review_fetch(service, &copy.remote, copy.number, cancel)?;
        let now = at(&own_ref(copy.number), self.root())?;
        let here = at("HEAD", &copy.path)?;
        if here == now {
            return Ok(true);
        }
        if here != before || !self.review_copy_work(copy, cancel)?.is_empty() {
            return Ok(false);
        }
        self.quiet(&copy.path, &["checkout", "--quiet", "--detach", &now], cancel)?;
        Ok(true)
    }

    /// The copies of requests, from git's own folders: starts no process.
    pub fn review_copies(&self) -> Vec<ReviewCopy> {
        let Some(dir) = self.common_dir().map(|d| d.join("worktrees")) else { return Vec::new() };
        let mut all: Vec<ReviewCopy> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let v: serde_json::Value = serde_json::from_slice(&std::fs::read(e.path().join(MARK)).ok()?).ok()?;
                let git = PathBuf::from(std::fs::read_to_string(e.path().join("gitdir")).ok()?.trim());
                // With the separators of this system: git writes '/'.
                let path: PathBuf = git.parent()?.components().collect();
                let text = |k: &str| v.get(k).and_then(|v| v.as_str()).unwrap_or_default().to_string();
                Some(ReviewCopy { gone: !path.join(".git").exists(), path, number: v.get("number")?.as_u64()?, title: text("title"), remote: text("remote") })
            })
            .collect();
        all.sort_by_key(|c| c.number);
        all
    }

    /// What would be lost with the copy: changed files, and commits made in it.
    pub fn review_copy_work(&self, copy: &ReviewCopy, cancel: &AtomicBool) -> Result<WorktreeWork> {
        if copy.gone {
            return Ok(WorktreeWork::default());
        }
        let out = self.quiet(&copy.path, &["status", "--porcelain", "-z", "--untracked-files=normal", "--no-renames", "--ignore-submodules=all"], cancel)?;
        let (untracked, changed): (Vec<&str>, Vec<&str>) = out.split('\0').filter(|l| !l.is_empty()).partition(|l| l.starts_with("??"));
        let own = own_ref(copy.number);
        let commits = self.quiet(&copy.path, &["rev-list", "--count", "HEAD", "--not", &own, "--branches", "--tags", "--remotes"], cancel)?;
        Ok(WorktreeWork { changed: changed.len(), untracked: untracked.len(), commits: commits.trim().parse().unwrap_or(0) })
    }

    /// Removes the copy, and what was decided about trusting its folder. `force`: with the
    /// changes in it.
    pub fn review_copy_remove(&self, copy: &ReviewCopy, force: bool, cancel: &AtomicBool) -> Result<()> {
        if copy.gone {
            self.worktree_prune()?;
        } else {
            let dir = copy.path.to_string_lossy();
            let mut args = vec!["worktree", "remove"];
            if force {
                args.push("--force");
            }
            args.extend(["--end-of-options", dir.as_ref()]);
            self.quiet(self.root(), &args, cancel)?;
        }
        self.review_copy_forget(copy)
    }

    pub(crate) fn review_copy_forget(&self, copy: &ReviewCopy) -> Result<()> {
        self.git(&["update-ref", "-d", &own_ref(copy.number)])?;
        // The folder is gone either way.
        platform::trust::forget(&copy.path).map_err(|e| GitError(trf("Cannot save the trusted projects list: {e}", &[("e", &e.to_string())])))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{sh, temp_repo};
    use std::fs;

    #[test]
    fn a_copy_runs_nothing_and_goes_without_a_trace() {
        let (d, r) = temp_repo("review");
        // The list of trusted folders is not the user's.
        static CONFIG: std::sync::Once = std::sync::Once::new();
        let config = std::env::temp_dir().join(format!("litebrisk-review-config-{}", std::process::id()));
        CONFIG.call_once(|| std::env::set_var("LITEBRISK_IDE_CONFIG_DIR", &config));
        let go = AtomicBool::new(false);
        let side = |n: &str| d.with_file_name(format!("litebrisk-review-{n}-{}", std::process::id()));
        let (bare, work, ran) = (side("bare"), side("copy ж"), side("ran"));
        for p in [&bare, &work, &ran] {
            let _ = fs::remove_dir_all(p);
        }
        fs::create_dir_all(&ran).unwrap();
        let git = |args: &[&str]| sh(&d, args);
        fs::write(d.join("a.py"), "x = 1\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "one"]);
        git(&["init", "-q", "--bare", bare.to_str().unwrap()]);
        git(&["remote", "add", "origin", bare.to_str().unwrap()]);
        // The request: attributes that switch on a filter, a submodule's file.
        git(&["checkout", "-q", "-b", "theirs"]);
        fs::write(d.join(".gitattributes"), "*.dat filter=loud\n").unwrap();
        fs::write(d.join(".gitmodules"), "[submodule \"s\"]\n\tpath = s\n\turl = ../nowhere\n").unwrap();
        fs::write(d.join("big.dat"), "pointer\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "theirs"]);
        git(&["push", "-q", "origin", "main", "theirs:refs/pull/7/head"]);
        git(&["checkout", "-q", "main"]);
        // Both would leave a file if they ran.
        let trace = ran.join("ran.txt").to_string_lossy().replace('\\', "/");
        for (k, v) in [("filter.loud.smudge", format!("echo ran >> '{trace}'")), ("filter.loud.clean", format!("echo ran >> '{trace}'")), ("filter.loud.required", "true".into())] {
            git(&["config", k, &v]);
        }
        let hooks = d.join(".git/hooks");
        fs::create_dir_all(&hooks).unwrap();
        for h in ["post-checkout", "reference-transaction"] {
            fs::write(hooks.join(h), format!("#!/bin/sh\necho ran >> '{trace}'\n")).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(hooks.join(h), fs::Permissions::from_mode(0o755)).unwrap();
            }
        }

        assert!(r.review_copy_make(Service::GitHub, "origin", 8, "none", &work, &go).is_err(), "no such request");
        assert!(!work.exists() && r.review_copies().is_empty());
        let copy = r.review_copy_make(Service::GitHub, "origin", 7, "Їхня зміна", &work, &go).unwrap();
        assert_eq!(fs::read_to_string(work.join("big.dat")).unwrap().trim_end(), "pointer");
        assert!(!work.join("s").exists());
        assert!(!platform::trust::is_trusted(&work));
        assert_eq!(r.review_copies(), std::slice::from_ref(&copy));
        assert_eq!(r.status().unwrap().branch.as_deref(), Some("main"));
        assert!(r.review_copy_work(&copy, &go).unwrap().is_empty());
        assert!(r.review_copy_make(Service::GitHub, "origin", 7, "", &work, &go).is_err(), "the folder is in use");
        assert!(!ran.join("ran.txt").exists(), "something of the request ran");

        // The request moves on; a copy without changes follows it, one with changes does not.
        fs::remove_dir_all(&hooks).unwrap();
        git(&["config", "--remove-section", "filter.loud"]);
        git(&["checkout", "-q", "theirs"]);
        fs::write(d.join("b.py"), "").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "more"]);
        git(&["push", "-q", "origin", "+theirs:refs/pull/7/head"]);
        git(&["checkout", "-q", "main"]);
        assert!(r.review_copy_update(Service::GitHub, &copy, &go).unwrap());
        assert!(work.join("b.py").exists());
        fs::write(work.join("a.py"), "x = 5\n").unwrap();
        fs::write(work.join("mine.py"), "").unwrap();
        let w = r.review_copy_work(&copy, &go).unwrap();
        assert_eq!((w.changed, w.untracked, w.commits), (1, 1, 0));
        assert!(r.review_copy_remove(&copy, false, &go).is_err());
        assert!(work.join("mine.py").exists());
        r.review_copy_remove(&copy, true, &go).unwrap();
        assert!(!work.exists() && r.review_copies().is_empty());
        assert!(r.git(&["for-each-ref", "refs/litebrisk"]).unwrap().is_empty());
        for p in [&d, &bare, &ran, &config] {
            let _ = fs::remove_dir_all(p);
        }
    }

    #[test]
    fn refs_of_the_services() {
        assert_eq!(head_ref(Service::GitHub, 5), "refs/pull/5/head");
        assert_eq!(head_ref(Service::GitLab, 5), "refs/merge-requests/5/head");
    }
}
