//! The lines a commit would add, for the check before it.

use crate::{Repo, Result};
use std::collections::HashMap;

/// Added lines per file: the line number in the new file (from 1) and the text.
pub type AddedLines = HashMap<String, Vec<(usize, String)>>;

/// The path of a `+++ b/…` line; git quotes one with a tab, a quote or a backslash.
fn path_of(line: &str) -> Option<String> {
    let p = line.strip_prefix("+++ ")?;
    let p = match p.strip_prefix('"').and_then(|p| p.trim_end().strip_suffix('"')) {
        Some(q) => q.replace("\\t", "\t").replace("\\\"", "\"").replace("\\\\", "\\"),
        // A path with a space is followed by a tab.
        None => p.trim_end_matches(['\t', '\r']).to_string(),
    };
    p.strip_prefix("b/").map(str::to_string)
}

/// Reads `git diff -U0`.
fn parse(diff: &str) -> AddedLines {
    let mut all = AddedLines::new();
    let mut file: Option<String> = None;
    // How many lines of the current hunk are still to come: a deleted or added line may look
    // like a header (`--- a/x`, `+++ b/x`).
    let (mut old_left, mut new_left, mut line_no) = (0usize, 0usize, 0usize);
    for line in diff.split('\n') {
        if old_left > 0 && line.starts_with('-') {
            old_left -= 1;
        } else if new_left > 0 && line.starts_with('+') {
            if let Some(f) = &file {
                all.entry(f.clone()).or_default().push((line_no, line[1..].trim_end_matches('\r').to_string()));
            }
            line_no += 1;
            new_left -= 1;
        } else if line.starts_with("+++ ") {
            file = path_of(line);
        } else if let Some(h) = line.strip_prefix("@@ -") {
            let mut ranges = h.split(' ').take(2).map(|r| {
                let (start, n) = r.trim_start_matches('+').split_once(',').unwrap_or((r.trim_start_matches('+'), "1"));
                (start.parse::<usize>().unwrap_or(0), n.parse::<usize>().unwrap_or(0))
            });
            old_left = ranges.next().map_or(0, |r| r.1);
            (line_no, new_left) = ranges.next().unwrap_or_default();
        }
    }
    all
}

impl Repo {
    /// Whether Git LFS keeps the file: only a small pointer to it is committed.
    pub fn in_lfs(&self, path: &str) -> bool {
        self.git(&["check-attr", "-z", "filter", "--", path]).is_ok_and(|o| o.split('\0').nth(2) == Some("lfs"))
    }

    /// The lines the working tree has and HEAD has not. In a merge only those that are in
    /// neither side. New (untracked) files are not in it.
    pub fn added_lines(&self) -> Result<AddedLines> {
        let diff = |rev: &str| {
            let args = ["-c", "core.quotePath=false", "diff", rev, "-U0", "-M", "--no-color", "--no-ext-diff", "--no-textconv", "--src-prefix=a/", "--dst-prefix=b/"];
            self.git(&args).map(|d| parse(&d))
        };
        if self.git(&["rev-parse", "-q", "--verify", "HEAD"]).is_err() {
            return Ok(AddedLines::new());
        }
        let mut added = diff("HEAD")?;
        if self.git(&["rev-parse", "-q", "--verify", "MERGE_HEAD"]).is_ok() {
            let theirs = diff("MERGE_HEAD")?;
            for (file, lines) in &mut added {
                let other: std::collections::HashSet<usize> = theirs.get(file).into_iter().flatten().map(|l| l.0).collect();
                lines.retain(|l| other.contains(&l.0));
            }
        }
        Ok(added)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_paths_and_lines_like_headers() {
        let diff = "diff --git a/a b.py b/a b.py\nindex 1..2 100644\n--- a/a b.py\t\n+++ b/a b.py\t\n@@ -3 +3,2 @@ def f():\n--- a/old\n+++ b/new\n+two\r\n@@ -9,0 +11 @@\n+last\n\\ No newline at end of file\n\
                    diff --git a/gone.py b/gone.py\n--- a/gone.py\n+++ /dev/null\n@@ -1 +0,0 @@\n-x\n\
                    diff --git \"a/q\\\"\\t.py\" \"b/q\\\"\\t.py\"\n--- /dev/null\n+++ \"b/q\\\"\\t.py\"\n@@ -0,0 +1 @@\n+привіт\n";
        let all = parse(diff);
        assert_eq!(all["a b.py"], [(3, "++ b/new".to_string()), (4, "two".into()), (11, "last".into())]);
        assert_eq!(all["q\"\t.py"], [(1, "привіт".to_string())]);
        assert_eq!(all.len(), 2);
        assert!(parse("").is_empty());
    }
}
