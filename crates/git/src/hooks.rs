//! `git commit` with the repository's hooks: which hook stopped it, what the hooks changed, and
//! a way to cancel hooks that take long.
//!
//! git itself runs the hooks, so they see what they would see in a terminal. Its messages do
//! not say that a hook failed (they are the hook's own output), so git is asked for its
//! structured trace (`GIT_TRACE2_EVENT`), which names every hook and its exit code.

use crate::{git_cmd, FileStatus, GitError, Repo, Result};
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};

/// The hooks that can stop a commit.
const COMMIT_HOOKS: [&str; 4] = ["pre-commit", "prepare-commit-msg", "commit-msg", "pre-merge-commit"];

/// Bigger files are compared by size and time only.
const HASHED: u64 = 8 * 1024 * 1024;

/// How `git commit` is run.
pub struct CommitRun<'a> {
    /// Off: `--no-verify`.
    pub hooks: bool,
    pub cancel: &'a AtomicBool,
}

/// A hook that ended with an error, so that nothing was committed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HookFailure {
    pub hook: String,
    pub code: i64,
    pub output: String,
}

#[derive(Debug)]
pub enum CommitError {
    Hook(HookFailure),
    Git(GitError),
}

impl From<GitError> for CommitError {
    fn from(e: GitError) -> Self {
        CommitError::Git(e)
    }
}

impl From<std::io::Error> for CommitError {
    fn from(e: std::io::Error) -> Self {
        CommitError::Git(e.into())
    }
}

impl From<CommitError> for GitError {
    fn from(e: CommitError) -> Self {
        match e {
            CommitError::Hook(h) if h.output.is_empty() => GitError(format!("The {} hook ended with code {}", h.hook, h.code)),
            CommitError::Hook(h) => GitError(h.output),
            CommitError::Git(e) => e,
        }
    }
}

/// The changed files of the working tree with what identifies their contents.
pub type Contents = HashMap<String, u64>;

fn contents_of(path: &Path) -> u64 {
    let mut h = DefaultHasher::new();
    match std::fs::metadata(path) {
        Ok(m) if m.len() <= HASHED => std::fs::read(path).ok().hash(&mut h),
        Ok(m) => (m.len(), m.modified().ok()).hash(&mut h),
        Err(_) => {}
    }
    h.finish()
}

/// The hook that failed, from git's trace: of git itself, not of a git a hook started (whose
/// session id has a `/`).
fn failed_hook(trace: &str) -> Option<(String, i64)> {
    let mut hooks: HashMap<i64, String> = HashMap::new();
    let mut failed = None;
    for line in trace.lines() {
        let Ok(e) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        if e["sid"].as_str().is_none_or(|s| s.contains('/')) {
            continue;
        }
        let Some(id) = e["child_id"].as_i64() else { continue };
        match e["event"].as_str() {
            Some("child_start") => {
                if let Some(h) = e["hook_name"].as_str().filter(|h| COMMIT_HOOKS.contains(h)) {
                    hooks.insert(id, h.to_string());
                }
            }
            Some("child_exit") => {
                if let (Some(h), Some(code)) = (hooks.get(&id), e["code"].as_i64().filter(|c| *c != 0)) {
                    failed = Some((h.clone(), code));
                }
            }
            _ => {}
        }
    }
    failed
}

impl Repo {
    /// The folder git looks for hooks in (`core.hooksPath`, else shared by all worktrees).
    pub fn hooks_dir(&self) -> Option<PathBuf> {
        let dir = self.git(&["rev-parse", "--git-path", "hooks"]).ok()?;
        Some(self.root().join(dir.trim()))
    }

    /// The hooks a commit runs here, as files.
    pub fn commit_hooks(&self) -> Vec<PathBuf> {
        let Some(dir) = self.hooks_dir() else { return Vec::new() };
        COMMIT_HOOKS.iter().map(|h| dir.join(h)).filter(|p| p.is_file()).collect()
    }

    /// The changed files as they are now, to tell later what the hooks changed.
    pub fn contents(&self) -> Result<Contents> {
        let changes = self.status()?.changes;
        Ok(changes
            .into_iter()
            .filter(|c| c.status != FileStatus::Conflict)
            .map(|c| {
                let contents = contents_of(&self.abs(&c.path));
                (c.path, contents)
            })
            .collect())
    }

    /// The files that changed since `before` was read, sorted.
    pub fn changed_since(&self, before: &Contents) -> Result<Vec<String>> {
        let now = self.contents()?;
        let mut v: Vec<String> = now.iter().filter(|(p, h)| before.get(*p) != Some(h)).map(|(p, _)| p.clone()).collect();
        v.sort();
        Ok(v)
    }

    /// `git commit <args>`: `paths` limit it to these files, `index` is another index file.
    pub(crate) fn run_commit(&self, args: &[&str], paths: &[String], index: Option<&Path>, how: &CommitRun) -> std::result::Result<(), CommitError> {
        self.allowed(args)?;
        let git_dir = self.git_dir().ok_or_else(|| GitError("the .git folder was not found".into()))?;
        let trace = git_dir.join(format!("litebrisk-commit-{}.trace", std::process::id()));
        // git appends to it.
        let _ = std::fs::remove_file(&trace);
        let lock = git_dir.join("index.lock");
        let lock_before = lock.exists();
        let head = || self.git(&["rev-parse", "-q", "--verify", "HEAD"]).ok();
        let head_before = head();

        let mut c = git_cmd();
        c.arg("-C").arg(self.root()).arg("--literal-pathspecs").args(args);
        if !how.hooks {
            c.arg("--no-verify");
        }
        if !paths.is_empty() {
            c.args(["--pathspec-from-file=-", "--pathspec-file-nul"]).stdin(Stdio::piped());
        }
        if let Some(index) = index {
            c.env("GIT_INDEX_FILE", index);
        }
        c.env("GIT_TRACE2_EVENT", &trace).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = c.spawn().map_err(GitError::from)?;
        platform::process::adopt(&child);
        if let Some(pipe) = child.stdin.take() {
            platform::process::feed_stdin(pipe, paths.iter().flat_map(|p| p.bytes().chain([0])).collect());
        }
        let out = crate::output_until(child, how.cancel);
        let log = std::fs::read_to_string(&trace).unwrap_or_default();
        let _ = std::fs::remove_file(&trace);
        let out = match out {
            Ok(o) => o,
            // Cancelled after the commit was made (in a post-commit hook): it is there.
            Err(_) if how.cancel.load(Ordering::Relaxed) && head() != head_before => return Ok(()),
            Err(e) => {
                // A killed git leaves its lock behind, and every later command would refuse.
                if how.cancel.load(Ordering::Relaxed) && !lock_before {
                    let _ = std::fs::remove_file(&lock);
                }
                return Err(e.into());
            }
        };
        if out.status.success() {
            return Ok(());
        }
        let text = |b: &[u8]| String::from_utf8_lossy(b).replace("\r\n", "\n").trim_end().to_string();
        let (err, std) = (text(&out.stderr), text(&out.stdout));
        let output = [err, std].into_iter().filter(|s| !s.trim().is_empty()).collect::<Vec<_>>().join("\n");
        Err(match failed_hook(&log) {
            Some((hook, code)) => CommitError::Hook(HookFailure { hook, code, output }),
            None => CommitError::Git(GitError(output.trim().to_string())),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_failed_hook_of_git_itself_counts() {
        let start = |sid: &str, id: i64, hook: &str| format!(r#"{{"event":"child_start","sid":"{sid}","child_id":{id},"child_class":"hook","hook_name":"{hook}"}}"#);
        let exit = |sid: &str, id: i64, code: i64| format!(r#"{{"event":"child_exit","sid":"{sid}","child_id":{id},"code":{code}}}"#);
        let log = |v: &[String]| v.join("\n");
        assert_eq!(failed_hook(&log(&[start("a", 0, "pre-commit"), exit("a", 0, 1)])), Some(("pre-commit".into(), 1)));
        assert_eq!(failed_hook(&log(&[start("a", 0, "pre-commit"), exit("a", 0, 0), start("a", 1, "commit-msg"), exit("a", 1, 3)])), Some(("commit-msg".into(), 3)));
        assert_eq!(failed_hook(&log(&[start("a/b", 0, "pre-commit"), exit("a/b", 0, 1)])), None, "a commit made by a hook");
        assert_eq!(failed_hook(&log(&[start("a", 0, "post-commit"), exit("a", 0, 1)])), None);
        assert_eq!(failed_hook("not json\n{\"event\":\"child_exit\"}"), None);
    }
}
