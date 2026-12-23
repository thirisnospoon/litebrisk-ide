//! The committed versions of one file, for the history slider: which commits changed it (under
//! its earlier names too), and their contents, many from one git process.

use crate::{Commit, GitError, Repo, Result};
use std::io::{BufRead, BufReader, Read};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};

/// A commit that changed the file.
#[derive(Clone, Debug)]
pub struct FileVersion {
    pub commit: Commit,
    /// The file's path then.
    pub path: String,
    /// The object with the file's contents.
    pub blob: String,
}

impl Repo {
    /// The versions of `rel`, newest first, at most `limit`. Commits that deleted it have no
    /// contents and are left out. Setting `cancel` stops git.
    pub fn file_versions(&self, rel: &str, limit: usize, cancel: &AtomicBool) -> Result<Vec<FileVersion>> {
        let n = format!("-n{limit}");
        // Each record: \x1e, the fields of `LOG_FORMAT`, then the raw entries (object names)
        // with NUL-terminated paths.
        let format = format!("--format=%x1e{}", crate::LOG_FORMAT.trim_start_matches("--format=").trim_end_matches("%x1e"));
        let args = ["--literal-pathspecs", "log", "--follow", "--no-color", "--raw", "--no-abbrev", "-z", &n, format.as_str(), "HEAD", "--", rel];
        Ok(parse(&self.git_until(&args, cancel)?))
    }

    /// The contents of `blobs`, each handed to `each` with its place as git writes them; None
    /// for one that is missing or larger than `max` bytes. Setting `cancel` stops git.
    pub fn blobs(&self, blobs: &[&str], max: u64, cancel: &AtomicBool, each: &mut dyn FnMut(usize, Option<Vec<u8>>)) -> Result<()> {
        let args = ["cat-file", "--batch"];
        self.allowed(&args)?;
        // A partial clone would ask its server for a missing object.
        let mut c = crate::git_cmd();
        c.env("GIT_NO_LAZY_FETCH", "1").arg("-C").arg(&self.root).args(args);
        let mut child = c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        platform::process::adopt(&child);
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            platform::process::kill_tree(&mut child);
            return Err(GitError("cannot talk to git".into()));
        };
        platform::process::feed_stdin(stdin, blobs.iter().flat_map(|b| [b.as_bytes(), b"\n"].concat()).collect());
        let read = read_batch(&mut BufReader::new(stdout), blobs.len(), max, cancel, each);
        // Read to the end git has ended; else it is waiting to write more.
        platform::process::kill_tree(&mut child);
        let _ = child.wait();
        read
    }
}

fn parse(out: &str) -> Vec<FileVersion> {
    out.split('\x1e')
        .filter_map(|rec| {
            // The subject is the last field; the raw entry begins with a colon.
            let at = rec.find("\0\n:").map(|i| i + 2).or_else(|| rec.find("\0:").map(|i| i + 1)).or_else(|| rec.find("\n:").map(|i| i + 1))?;
            let (head, raw) = rec.split_at(at);
            let head = head.trim_end_matches(['\n', '\0']);
            let commit = crate::parse_log(&format!("{head}\x1e")).pop()?;
            let mut parts = raw.split('\0');
            // ":<mode> <mode> <object> <object> <status>"
            let entry: Vec<&str> = parts.next()?.split(' ').collect();
            let (blob, status) = (entry.get(3)?, entry.get(4)?);
            let first = parts.next()?;
            // A rename or a copy names the old path first.
            let path = if status.starts_with(['R', 'C']) { parts.next()? } else { first };
            (!blob.bytes().all(|b| b == b'0')).then(|| FileVersion { commit, path: path.to_string(), blob: blob.to_string() })
        })
        .collect()
}

/// Reads the answers of `git cat-file --batch`: "<object> blob <size>\n<contents>\n", or
/// "<object> missing\n".
fn read_batch(out: &mut impl BufRead, n: usize, max: u64, cancel: &AtomicBool, each: &mut dyn FnMut(usize, Option<Vec<u8>>)) -> Result<()> {
    for i in 0..n {
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        let mut head = String::new();
        if out.read_line(&mut head)? == 0 {
            return Err(GitError("git ended early".into()));
        }
        let mut words = head.split_whitespace().skip(1);
        let (kind, size) = (words.next(), words.next().and_then(|s| s.parse::<u64>().ok()));
        let Some(size) = size else {
            each(i, None);
            continue;
        };
        if kind == Some("blob") && size <= max {
            let mut bytes = vec![0; size as usize];
            out.read_exact(&mut bytes)?;
            each(i, Some(bytes));
        } else {
            std::io::copy(&mut out.by_ref().take(size), &mut std::io::sink())?;
            each(i, None);
        }
        out.read_exact(&mut [0])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{sh, temp_repo};
    use std::fs;

    #[test]
    fn versions_follow_renames_and_skip_deletions() {
        let (d, repo) = temp_repo("versions");
        let go = AtomicBool::new(false);
        let body = "one = 1\ntwo = 2\nthree = 3\nfour = 4\n";
        let old = "стара назва.py";
        let commit = |msg: &str| {
            sh(&d, &["add", "-A"]);
            sh(&d, &["commit", "-q", "-m", msg]);
        };
        fs::write(d.join(old), body).unwrap();
        commit("add: \"first\"");
        fs::write(d.join(old), format!("{body}five = 5\n")).unwrap();
        commit("more");
        fs::rename(d.join(old), d.join("new [1].py")).unwrap();
        commit("rename");
        fs::write(d.join("other.py"), "x\n").unwrap();
        commit("not this file");
        fs::remove_file(d.join("new [1].py")).unwrap();
        commit("delete");
        fs::write(d.join("new [1].py"), b"back\0again").unwrap();
        commit("binary");

        let v = repo.file_versions("new [1].py", 100, &go).unwrap();
        let shown: Vec<(&str, &str)> = v.iter().map(|v| (v.commit.subject.as_str(), v.path.as_str())).collect();
        assert_eq!(shown[0], ("binary", "new [1].py"));
        assert!(!shown.iter().any(|s| s.0 == "delete" || s.0 == "not this file"), "{shown:?}");
        assert_eq!(repo.file_versions("new [1].py", 1, &go).unwrap().len(), 1);

        // Before the deletion the name leads on to the old one.
        sh(&d, &["reset", "-q", "--hard", "HEAD~2"]);
        let v = repo.file_versions("new [1].py", 100, &go).unwrap();
        let shown: Vec<(&str, &str)> = v.iter().map(|v| (v.commit.subject.as_str(), v.path.as_str())).collect();
        assert_eq!(shown, [("rename", "new [1].py"), ("more", old), ("add: \"first\"", old)]);

        let missing = "1".repeat(40);
        let blobs: Vec<&str> = [v[2].blob.as_str(), missing.as_str(), v[0].blob.as_str(), v[2].blob.as_str()].to_vec();
        let mut got = Vec::new();
        repo.blobs(&blobs, 40, &go, &mut |i, b| got.push((i, b.map(|b| String::from_utf8(b).unwrap())))).unwrap();
        // The longer one is over the limit; what follows it is still read right.
        assert_eq!(got, [(0, Some(body.to_string())), (1, None), (2, None), (3, Some(body.to_string()))]);

        go.store(true, Ordering::Relaxed);
        let mut n = 0;
        repo.blobs(&blobs, 100, &go, &mut |_, _| n += 1).unwrap();
        assert_eq!(n, 0);
        assert!(repo.file_versions("new [1].py", 100, &go).is_err());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_file_git_does_not_know_has_no_versions() {
        let (d, repo) = temp_repo("versions-none");
        let go = AtomicBool::new(false);
        fs::write(d.join("a.py"), "x\n").unwrap();
        assert!(repo.file_versions("a.py", 10, &go).is_err(), "no commit yet");
        sh(&d, &["add", "a.py"]);
        sh(&d, &["commit", "-q", "-m", "a"]);
        assert!(repo.file_versions("b.py", 10, &go).unwrap().is_empty());
        let _ = fs::remove_dir_all(&d);
    }
}
