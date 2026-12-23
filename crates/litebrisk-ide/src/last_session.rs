//! What the last work in a project was about, for the card shown after a break
//! (`workspace/welcome_back_ui.rs`): files edited last, uncommitted changes, a Git operation
//! left half-way, tests that failed, TODOs in the lines not committed yet. All of it is read
//! from what is there already; the project's state folder only keeps when the window was last
//! used and which files were open last.

use crate::workspace::git_leftovers_ui::Forgotten;
use search::todo::Item;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// A break is at least this long.
const BREAK_SECS: u64 = 4 * 60 * 60;
/// Rows of each kind.
const MAX_FILES: usize = 5;
const MAX_TODOS: usize = 4;
const MAX_OTHERS: usize = 4;
/// A fetch older than this may have missed something.
const STALE_SECS: i64 = 60 * 60;
/// Changed files looked at for TODOs: a branch switch gone wrong can list thousands.
const MAX_SCANNED: usize = 200;

const FILE: &str = "last-session.json";

/// When the window was last used, and the files last used in it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Session {
    /// Seconds since 1970.
    pub at: u64,
    pub files: Vec<PathBuf>,
    /// When the work stopped before the break before that: "since my last work" means this
    /// until the next break.
    pub break_at: Option<u64>,
}

impl Session {
    pub fn load(root: &Path) -> Option<Session> {
        let text = std::fs::read_to_string(project::state_file(root, FILE)).ok()?;
        let v: serde_json::Value = serde_json::from_str(&text).ok()?;
        let files = v["files"].as_array().into_iter().flatten().filter_map(|f| f.as_str()).map(PathBuf::from).collect();
        Some(Session { at: v["at"].as_u64()?, files, break_at: v["break_at"].as_u64() })
    }

    pub fn save(&self, root: &Path) -> std::io::Result<()> {
        project::create_state_dir(root)?;
        let files: Vec<String> = self.files.iter().map(|f| f.to_string_lossy().into_owned()).collect();
        std::fs::write(project::state_file(root, FILE), serde_json::json!({ "at": self.at, "files": files, "break_at": self.break_at }).to_string())
    }

    /// Whether so much time went by that the user may have lost the thread.
    pub fn after_break(&self, now: u64) -> bool {
        now.saturating_sub(self.at) >= BREAK_SECS
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FailedTests {
    pub entry: run::pytest::history::Entry,
    pub count: usize,
    pub first: String,
}

/// A commit of somebody else.
#[derive(Clone, Debug, PartialEq)]
pub struct OtherCommit {
    pub hash: String,
    pub subject: String,
    pub author: String,
    /// How many of the user's own files it touches.
    pub mine: usize,
}

/// What others did since the last work.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Others {
    /// The ones that touch the user's files first.
    pub commits: Vec<OtherCommit>,
    pub total: usize,
    /// When the remote was asked last, if that is so long ago that there may be more.
    pub fetched: Option<i64>,
}

/// What the card shows. Empty lists and `None` have no row.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    /// When the project was last worked on, seconds since 1970.
    pub at: u64,
    pub files: Vec<PathBuf>,
    pub changes: usize,
    pub branch: Option<String>,
    /// "rebase", "merge", "cherry-pick", "revert".
    pub operation: Option<&'static str>,
    pub failed: Option<FailedTests>,
    pub todos: Vec<Item>,
    pub others: Others,
    /// "3 old branches, 1 stash"; empty when nothing is.
    pub forgotten: String,
}

impl Summary {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.changes == 0 && self.operation.is_none() && self.failed.is_none() && self.todos.is_empty() && self.others.commits.is_empty()
    }
}

/// Reads the project's traces. Blocks (Git, Local History): call it in the background.
pub fn summary(root: &Path, last: &Session) -> Summary {
    let mut s = Summary { at: last.at, files: edited(root, last), failed: failed_tests(root), ..Default::default() };
    let Some(repo) = git::Repo::discover(root) else { return s };
    let Ok(status) = repo.status() else { return s };
    s.changes = status.changes.len();
    s.branch = status.branch.clone();
    s.operation = if status.rebase.is_some() { Some("rebase") } else { repo.pending_operation() };
    s.todos = todos(&repo, &status, root);
    // The operation has a line of its own.
    s.forgotten = Forgotten::read(&repo, &AtomicBool::new(false))
        .map(|mut f| {
            (f.found.operation, f.found.rebase) = (None, None);
            f.words()
        })
        .unwrap_or_default();
    s
}

/// Others' commits since the last work, from what was fetched already. Blocks.
pub fn others(root: &Path, last: &Session) -> Others {
    let Some(repo) = git::Repo::discover(root) else { return Others::default() };
    let own: Vec<String> = edited(root, last).iter().filter_map(|p| repo.rel(p)).collect();
    let Ok(news) = repo.news(last.at as i64, &own) else { return Others::default() };
    let row = |c: &git::NewsCommit| OtherCommit { hash: c.commit.hash.clone(), subject: c.commit.subject.clone(), author: c.commit.author.clone(), mine: c.mine.len() };
    Others {
        total: news.commits.len(),
        commits: news.commits.iter().take(MAX_OTHERS).map(row).collect(),
        fetched: news.fetched.filter(|t| update::now() as i64 - t >= STALE_SECS),
    }
}

/// The files edited last, newest first: from Local History, which keeps a few days, else the
/// ones that were open.
fn edited(root: &Path, last: &Session) -> Vec<PathBuf> {
    let saved = history::history_under(root, 2000).into_iter().filter(|c| c.rev.label == history::Label::Saved).map(|c| c.path);
    let mut out: Vec<PathBuf> = Vec::new();
    for p in saved.chain(last.files.iter().filter(|p| p.starts_with(root)).cloned()) {
        if !out.iter().any(|o| platform::fs::same_path(o, &p)) && p.is_file() {
            out.push(p);
        }
        if out.len() == MAX_FILES {
            break;
        }
    }
    out
}

/// The latest test run, if tests failed in it.
fn failed_tests(root: &Path) -> Option<FailedTests> {
    let entry = run::pytest::history::list(root).into_iter().next()?;
    let failed = run::pytest::history::load(&entry)?.failed_ids();
    let first = failed.first()?.clone();
    Some(FailedTests { entry, count: failed.len(), first })
}

/// TODOs in the lines that are not committed yet: the user's own.
fn todos(repo: &git::Repo, status: &git::Status, root: &Path) -> Vec<Item> {
    let mut out = Vec::new();
    for c in status.changes.iter().filter(|c| c.status != git::FileStatus::Deleted).take(MAX_SCANNED) {
        let path = repo.abs(&c.path);
        // The values of an .env file stay in it.
        let secret = path.file_name().is_some_and(|n| n.to_string_lossy().starts_with(".env"));
        if secret || !path.starts_with(root) {
            continue;
        }
        let mut items = search::todo::scan_file(&path);
        if items.is_empty() {
            continue;
        }
        if c.status != git::FileStatus::Untracked {
            let old = c.old_path.as_deref().unwrap_or(&c.path);
            let base = repo.file_at("HEAD", old).ok().flatten().unwrap_or_default();
            let text = std::fs::read(&path).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
            keep_new(&mut items, &base, &text);
        }
        out.extend(items);
        if out.len() >= MAX_TODOS {
            out.truncate(MAX_TODOS);
            break;
        }
    }
    out
}

/// Keeps the items in lines of `text` that `base` does not have.
fn keep_new(items: &mut Vec<Item>, base: &str, text: &str) {
    // Git may hold LF for a file that has CRLF here.
    let changes = git::line_changes(&base.replace("\r\n", "\n"), &text.replace("\r\n", "\n"));
    items.retain(|i| changes.iter().any(|c| c.lines.contains(&i.line)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_break() {
        let s = Session { at: 1_000_000, ..Default::default() };
        assert!(!s.after_break(1_000_000 + BREAK_SECS - 1) && s.after_break(1_000_000 + BREAK_SECS));
        // A clock set back is no break.
        assert!(!s.after_break(10));
    }

    #[test]
    fn only_new_lines_count() {
        let base = "# TODO: old\nx = 1\n";
        let text = "# TODO: old\r\nx = 1\r\n# TODO: нове 🙂\r\n";
        let mut items = search::todo::scan_text(Path::new("a.py"), text);
        assert_eq!(items.len(), 2);
        keep_new(&mut items, base, text);
        assert_eq!(items.iter().map(|i| i.line).collect::<Vec<_>>(), [2]);
        let mut items = search::todo::scan_text(Path::new("a.py"), text);
        keep_new(&mut items, "", text);
        assert_eq!(items.len(), 2);
    }

    #[test]
    fn nothing_to_say() {
        assert!(Summary { at: 5, branch: Some("main".into()), ..Default::default() }.is_empty());
        assert!(!Summary { changes: 1, ..Default::default() }.is_empty());
    }
}
