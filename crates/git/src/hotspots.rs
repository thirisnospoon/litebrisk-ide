//! Which files were changed and repaired most often in a period, from the local history.

use crate::{Repo, Result};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicBool;

/// A commit that changes more files than this (a reformat, a moved folder) says nothing about
/// any of them.
const MAX_FILES: usize = 300;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HotFile {
    /// Where the file is now.
    pub path: String,
    pub changes: usize,
    /// Those of them whose message says that something was fixed.
    pub fixes: usize,
    pub authors: usize,
    /// The last change, Unix seconds.
    pub last: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HotFiles {
    /// Most often changed first; files that are gone are left out.
    pub files: Vec<HotFile>,
    pub commits: usize,
    /// Commits with too many files to count.
    pub skipped: usize,
}

/// Whether a commit's first line says that it repairs something.
pub fn says_fix(subject: &str) -> bool {
    let words = ["fix", "fixes", "fixed", "fixing", "fixup", "bugfix", "bugfixes", "hotfix", "bug", "bugs", "repair", "repairs", "repaired", "regression"];
    subject.split(|c: char| !c.is_alphanumeric()).any(|w| words.contains(&w.to_lowercase().as_str()))
}

impl Repo {
    /// The files changed since `since` (Unix seconds; 0: ever) on the current branch. Merge
    /// commits are left out: what they bring is counted where it was made. A renamed file
    /// keeps its history. Setting `cancel` stops it.
    pub fn hot_files(&self, since: i64, cancel: &AtomicBool) -> Result<HotFiles> {
        let after = format!("--since=@{since}");
        let mut args = vec!["log", "--no-merges", "--no-color", "--no-ext-diff", "-M", "--name-status", "-z", "--format=%x1e%aE%x1f%at%x1f%s%x1f"];
        if since > 0 {
            args.push(&after);
        }
        args.push("HEAD");
        let log = self.git_until(&args, cancel)?;
        let there = self.git_until(&["ls-tree", "-r", "-z", "--name-only", "--full-tree", "HEAD"], cancel)?;
        Ok(count(&log, &there.split('\0').collect()))
    }
}

fn count(log: &str, there: &HashSet<&str>) -> HotFiles {
    let mut out = HotFiles::default();
    // What a file of an older commit is called now.
    let mut now: HashMap<&str, &str> = HashMap::new();
    let mut files: HashMap<&str, (HotFile, HashSet<String>)> = HashMap::new();
    for rec in log.split('\x1e').filter(|r| !r.is_empty()) {
        let mut head = rec.splitn(4, '\x1f');
        let (Some(author), Some(time), Some(subject), Some(names)) = (head.next(), head.next(), head.next(), head.next()) else { continue };
        let time: i64 = time.parse().unwrap_or(0);
        let mut parts = names.split('\0').map(|p| p.trim_start_matches('\n')).filter(|p| !p.is_empty());
        let mut touched = Vec::new();
        let mut renames = Vec::new();
        while let (Some(status), Some(first)) = (parts.next(), parts.next()) {
            if status.starts_with(['R', 'C']) {
                let Some(new) = parts.next() else { break };
                touched.push(new);
                if status.starts_with('R') {
                    renames.push((first, new));
                }
            } else {
                touched.push(first);
            }
        }
        out.commits += 1;
        if touched.len() > MAX_FILES {
            out.skipped += 1;
        } else {
            let fix = says_fix(subject);
            for t in &touched {
                let path = now.get(t).copied().unwrap_or(t);
                if !there.contains(path) {
                    continue;
                }
                let (f, who) = files.entry(path).or_default();
                f.changes += 1;
                f.fixes += usize::from(fix);
                f.last = f.last.max(time);
                who.insert(author.to_lowercase());
            }
        }
        // Newest first: what comes next is older and has the old names.
        let known: Vec<(&str, &str)> = renames.into_iter().map(|(old, new)| (old, now.get(new).copied().unwrap_or(new))).collect();
        now.extend(known);
    }
    out.files = files.into_iter().map(|(path, (f, who))| HotFile { path: path.to_string(), authors: who.len(), ..f }).collect();
    out.files.sort_by(|a, b| b.changes.cmp(&a.changes).then(b.fixes.cmp(&a.fixes)).then_with(|| a.path.cmp(&b.path)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{sh, temp_repo};
    use std::fs;

    #[test]
    fn words_that_say_fix() {
        for s in ["Fix the total", "fix(orders): x", "A bug in totals", "Regression: x", "HOTFIX"] {
            assert!(says_fix(s), "{s}");
        }
        for s in ["Add a prefix", "Debug output", "fixture for tests", "", "Suffix"] {
            assert!(!says_fix(s), "{s}");
        }
    }

    #[test]
    fn changes_fixes_and_renames() {
        let (d, r) = temp_repo("hot");
        let go = AtomicBool::new(false);
        assert!(r.hot_files(0, &go).is_err(), "no commits");
        let mut n = 0;
        let mut commit = |message: &str, who: &str| {
            n += 1;
            sh(&d, &["add", "-A"]);
            let when = format!("{} +0000", 1_000_000_000 + n * 1000);
            sh(&d, &["commit", "-q", "-m", message, "--author", who, "--date", &when]);
        };
        let text = |n: usize| (0..20).map(|i| format!("v{i} = {}\n", if i == 0 { n } else { i })).collect::<String>();
        fs::write(d.join("стара.py"), text(1)).unwrap();
        fs::write(d.join("gone.py"), "x\n").unwrap();
        commit("first", "Ann <a@x>");
        fs::write(d.join("стара.py"), text(2)).unwrap();
        commit("fix: total", "Bob <b@x>");
        sh(&d, &["mv", "стара.py", "new name.py"]);
        commit("move", "Ann <a@x>");
        fs::write(d.join("new name.py"), text(3)).unwrap();
        fs::remove_file(d.join("gone.py")).unwrap();
        fs::write(d.join("b.py"), "").unwrap();
        commit("a bug again", "Ann <A@x>");
        let h = r.hot_files(0, &go).unwrap();
        let got: Vec<_> = h.files.iter().map(|f| (f.path.as_str(), f.changes, f.fixes, f.authors)).collect();
        assert_eq!(got, [("new name.py", 4, 2, 2), ("b.py", 1, 1, 1)]);
        assert_eq!((h.commits, h.skipped, h.files[0].last), (4, 0, 1_000_004_000));
        assert!(r.hot_files(0, &AtomicBool::new(true)).is_err());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn commits_with_too_many_files_are_not_counted() {
        let names: String = (0..=MAX_FILES).map(|i| format!("M\0f{i}\0")).collect();
        let log = format!("\x1ea@x\x1f5\x1freformat\x1f\0\n{names}\x1ea@x\x1f4\x1fone\x1f\0\nM\0f1\0");
        let h = count(&log, &HashSet::from(["f1"]));
        assert_eq!((h.commits, h.skipped, h.files.len(), h.files[0].changes), (2, 1, 1, 1));
    }
}
