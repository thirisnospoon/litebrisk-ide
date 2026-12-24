//! What releasing a version needs: the last tag, the commits since, a new tag and its push.

use crate::{GitError, Repo, Result};

impl Repo {
    /// The nearest tag before HEAD; `None` when there is none.
    pub fn last_tag(&self) -> Option<String> {
        let out = self.git(&["describe", "--tags", "--abbrev=0"]).ok()?;
        Some(out.trim().to_string()).filter(|t| !t.is_empty())
    }

    /// The subjects of the commits after `tag` (of all when `None`), newest first, at most
    /// `limit`.
    pub fn subjects_since(&self, tag: Option<&str>, limit: usize) -> Result<Vec<String>> {
        let range = tag.map_or_else(|| "HEAD".to_string(), |t| format!("refs/tags/{t}..HEAD"));
        let out = self.git(&["log", "--no-merges", "--format=%s", &format!("-n{limit}"), "--end-of-options", &range])?;
        Ok(out.lines().map(str::to_string).collect())
    }

    /// An annotated tag at HEAD.
    pub fn create_tag(&self, name: &str, message: &str) -> Result<()> {
        // A name git would take for something else is refused by git itself.
        self.git(&["check-ref-format", &format!("refs/tags/{name}")]).map_err(|_| GitError(format!("'{name}' cannot be the name of a tag")))?;
        self.git(&["tag", "-a", "-m", message, "--end-of-options", name]).map(|_| ())
    }

    /// Pushes one tag to the remote of the current branch, else to `origin`.
    pub fn push_tag(&self, name: &str) -> Result<()> {
        let remote = self.status()?.upstream.and_then(|u| u.split_once('/').map(|(r, _)| r.to_string())).unwrap_or_else(|| "origin".into());
        self.git(&["push", "--end-of-options", &remote, &format!("refs/tags/{name}")]).map(|_| ())
    }
}
