//! What others committed since a moment, and which of it touches the user's own files. Only what
//! is in the repository already: nothing is fetched here.

use crate::{parse_log, Commit, Repo, Result, LOG_FORMAT};
use std::collections::HashSet;

/// More commits than this are only counted.
const READ: usize = 500;
/// The user's commits of this many days say which files are theirs.
const MINE_DAYS: u32 = 90;

#[derive(Clone, Debug)]
pub struct NewsCommit {
    pub commit: Commit,
    /// The user's own files it touches.
    pub mine: Vec<String>,
    pub files: usize,
}

#[derive(Clone, Debug, Default)]
pub struct News {
    /// Those that touch the user's files first, each part newest first.
    pub commits: Vec<NewsCommit>,
    /// When the remote was last asked (seconds since 1970).
    pub fetched: Option<i64>,
}

impl News {
    pub fn touching(&self) -> usize {
        self.commits.iter().filter(|c| !c.mine.is_empty()).count()
    }
}

/// `git log --name-only -z` with [`LOG_FORMAT`]: each commit with its files.
fn parse(out: &str) -> Vec<(Commit, Vec<String>)> {
    // The format ends a commit with \x1e; its files follow, up to the next commit's hash.
    let mut all: Vec<(Commit, Vec<String>)> = Vec::new();
    for part in out.split_inclusive('\x1e') {
        let (files, record) = match part.find('\x1f') {
            // The hash stands before the first \x1f, right after the last file's NUL.
            Some(i) => part.split_at(part[..i].rfind(['\0', '\n']).map_or(0, |n| n + 1)),
            None => (part, ""),
        };
        if let Some(last) = all.last_mut() {
            last.1.extend(files.split('\0').map(|f| f.trim_start_matches('\n')).filter(|f| !f.is_empty()).map(str::to_string));
        }
        if let Some(c) = parse_log(record).pop() {
            all.push((c, Vec::new()));
        }
    }
    all
}

/// The user's name as commits get it in a repository that has none of its own.
pub fn global_user_name() -> Option<String> {
    let out = crate::git_cmd().args(["config", "--global", "user.name"]).output().ok()?;
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string()).filter(|n| !n.is_empty())
}

impl Repo {
    /// The user's name as commits get it.
    pub fn user_name(&self) -> Option<String> {
        self.git(&["config", "user.name"]).ok().map(|e| e.trim().to_string()).filter(|e| !e.is_empty())
    }

    /// The user's address as commits get it.
    pub fn user_email(&self) -> Option<String> {
        self.git(&["config", "user.email"]).ok().map(|e| e.trim().to_string()).filter(|e| !e.is_empty())
    }

    /// Others' commits since `since` (seconds since 1970) on every branch. `also_mine` are
    /// repository paths that count as the user's besides those of their own last commits.
    pub fn news(&self, since: i64, also_mine: &[String]) -> Result<News> {
        let fetched = self.common_dir().and_then(|d| std::fs::metadata(d.join("FETCH_HEAD")).ok()?.modified().ok());
        let fetched = fetched.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64);
        // Without the user's address there is no telling whose commits are others'.
        let Some(me) = self.user_email() else { return Ok(News { fetched, ..Default::default() }) };
        let (n, since) = (format!("-n{READ}"), format!("--since=@{since}"));
        let out = self.git(&["log", "--branches", "--remotes", "--no-merges", "--name-only", "-z", &n, &since, LOG_FORMAT])?;
        let others: Vec<_> = parse(&out).into_iter().filter(|(c, _)| !c.email.eq_ignore_ascii_case(&me)).collect();
        if others.is_empty() {
            return Ok(News { fetched, ..Default::default() });
        }
        let (author, days) = (format!("--author=<{me}>"), format!("--since={MINE_DAYS} days ago"));
        let own = self.git(&["log", "HEAD", "--fixed-strings", "-i", &author, &days, "-n300", "--no-merges", "--name-only", "-z", "--format="])?;
        let mut mine: HashSet<&str> = own.split('\0').map(|f| f.trim_start_matches('\n')).filter(|f| !f.is_empty()).collect();
        mine.extend(also_mine.iter().map(String::as_str));
        let mut commits: Vec<NewsCommit> = others
            .into_iter()
            .map(|(commit, files)| NewsCommit { commit, files: files.len(), mine: files.into_iter().filter(|f| mine.contains(f.as_str())).collect() })
            .collect();
        commits.sort_by_key(|c| c.mine.is_empty());
        Ok(News { commits, fetched })
    }
}
