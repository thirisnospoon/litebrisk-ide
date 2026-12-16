//! Shelve Changes / Unshelve, and patches. A shelf is kept outside the repository (the
//! caller passes the folder, in the IDE's settings for the project): one folder per shelved
//! list, holding the changes as a patch against the commit they were made on, copies of the
//! files as they were (for the diff preview) and copies of unversioned files. Unlike a stash,
//! any set of files can be shelved and the list survives branch switches and `git stash
//! clear`.

use crate::{FileChange, FileStatus, GitError, Repo, Result, StashEntry};
use std::fs;
use std::path::{Path, PathBuf};

const PATCH: &str = "changes.patch";
const MESSAGE: &str = "message.txt";
const BASE: &str = "base.txt";
const FILES: &str = "files.txt";
const TIME: &str = "time.txt";
/// Copies of the shelved files as they were: the right side of the diff preview.
const AFTER: &str = "after";
/// Unversioned files, restored by copying them back.
const UNTRACKED: &str = "untracked";

fn status_code(s: FileStatus) -> char {
    match s {
        FileStatus::Modified => 'M',
        FileStatus::Added => 'A',
        FileStatus::Deleted => 'D',
        FileStatus::Renamed => 'R',
        FileStatus::Untracked => '?',
        FileStatus::Conflict => 'U',
    }
}

fn status_of(c: char) -> FileStatus {
    match c {
        'A' => FileStatus::Added,
        'D' => FileStatus::Deleted,
        'R' => FileStatus::Renamed,
        '?' => FileStatus::Untracked,
        'U' => FileStatus::Conflict,
        _ => FileStatus::Modified,
    }
}

/// A path from the shelf's files list must stay inside the folder it is joined to.
fn safe_rel(p: &str) -> bool {
    !p.is_empty() && !p.starts_with('/') && !p.contains(':') && !p.contains('\\') && p.split('/').all(|s| !s.is_empty() && s != "..")
}

fn copy_to(from: &Path, to: &Path) -> Result<()> {
    if let Some(d) = to.parent() {
        fs::create_dir_all(d)?;
    }
    fs::copy(from, to)?;
    Ok(())
}

impl Repo {
    /// The diff of `changes` against HEAD, unversioned files included, as one patch that
    /// `git apply` takes (`--binary`, so pictures go in too). Empty for no changes.
    pub fn patch_of(&self, changes: &[FileChange]) -> Result<String> {
        let tracked: Vec<&str> = changes
            .iter()
            .filter(|c| c.status != FileStatus::Untracked)
            .flat_map(|c| std::iter::once(c.path.as_str()).chain(c.old_path.as_deref().filter(|_| c.status == FileStatus::Renamed)))
            .collect();
        let mut out = String::new();
        if !tracked.is_empty() {
            // `git diff` takes no paths on stdin: a few hundred per call keeps the command
            // line under Windows' limit. A rename needs both names in the same call.
            for chunk in tracked.chunks(200) {
                let mut args = vec!["--literal-pathspecs", "diff", "HEAD", "--binary", "--find-renames", "--"];
                args.extend_from_slice(chunk);
                out.push_str(&self.git(&args)?);
            }
        }
        for c in changes.iter().filter(|c| c.status == FileStatus::Untracked) {
            // Exits 1 when the files differ, which is always here.
            let o = self.run(&["diff", "--no-index", "--binary", "--", "/dev/null", &c.path])?;
            if o.status.code() != Some(1) {
                return Err(GitError(format!("Could not read {}: {}", c.path, String::from_utf8_lossy(&o.stderr).trim())));
            }
            out.push_str(&String::from_utf8_lossy(&o.stdout));
        }
        Ok(out)
    }

    /// Applies a patch to the working tree. A patch that does not apply cleanly is merged
    /// three-way where git can (`--3way`): conflicts are left in the files for the Conflicts
    /// dialog; Ok then says so. Nothing changes when it cannot apply at all.
    pub fn apply_patch(&self, patch: &str) -> Result<String> {
        if patch.trim().is_empty() {
            return Err(GitError("The patch is empty".into()));
        }
        let data = patch.as_bytes();
        if self.git_with(&["apply", "--check", "--binary", "-"], Some(data), None).is_ok() {
            self.git_with(&["apply", "--binary", "-"], Some(data), None)?;
            return Ok("Patch applied".into());
        }
        // Three-way needs the blobs the patch was made from; it reports what conflicted.
        match self.git_with(&["apply", "--3way", "--binary", "-"], Some(data), None) {
            Ok(_) => Ok("Patch applied (merged with local changes)".into()),
            Err(e) if self.status().is_ok_and(|s| s.changes.iter().any(|c| c.status == FileStatus::Conflict)) => {
                Ok(format!("Patch applied with conflicts: {}", e.0.lines().filter(|l| l.contains("conflict")).collect::<Vec<_>>().join("; ")))
            }
            Err(e) => Err(GitError(format!("The patch does not apply: {}", e.0.lines().next().unwrap_or("")))),
        }
    }

    /// The shelved lists in `dir`, newest first. `name` and `hash` are both the list's folder
    /// name, which stays stable.
    pub fn shelf_list(dir: &Path) -> Vec<StashEntry> {
        let mut v: Vec<StashEntry> = fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().join(FILES).is_file())
            .map(|e| {
                let p = e.path();
                let id = e.file_name().to_string_lossy().to_string();
                let message = fs::read_to_string(p.join(MESSAGE)).unwrap_or_default().trim().to_string();
                let time = fs::read_to_string(p.join(TIME)).ok().and_then(|t| t.trim().parse().ok()).unwrap_or(0);
                StashEntry { name: id.clone(), hash: id, message, time }
            })
            .collect();
        v.sort_by(|a, b| b.time.cmp(&a.time).then(b.name.cmp(&a.name)));
        v
    }

    /// The files of a shelved list.
    pub fn shelf_files(dir: &Path, id: &str) -> Vec<FileChange> {
        let text = fs::read_to_string(dir.join(id).join(FILES)).unwrap_or_default();
        text.lines()
            .filter_map(|l| {
                let mut f = l.split('\t');
                let code = f.next()?.chars().next()?;
                let path = f.next()?.to_string();
                let old_path = f.next().filter(|s| !s.is_empty()).map(str::to_string);
                safe_rel(&path).then_some(FileChange { path, old_path, status: status_of(code) })
            })
            .collect()
    }

    /// (before, after) of a shelved file: the commit it was shelved on vs the copy.
    pub fn shelf_file_versions(&self, dir: &Path, id: &str, c: &FileChange) -> (String, String) {
        let d = dir.join(id);
        let base = fs::read_to_string(d.join(BASE)).unwrap_or_default();
        let old = c.old_path.clone().unwrap_or_else(|| c.path.clone());
        let before = if matches!(c.status, FileStatus::Added | FileStatus::Untracked) {
            String::new()
        } else {
            self.file_at(base.trim(), &old).ok().flatten().unwrap_or_default()
        };
        let after = match c.status {
            FileStatus::Deleted => String::new(),
            FileStatus::Untracked => fs::read(d.join(UNTRACKED).join(&c.path)).map(|b| String::from_utf8_lossy(&b).replace("\r\n", "\n")).unwrap_or_default(),
            _ => fs::read(d.join(AFTER).join(&c.path)).map(|b| String::from_utf8_lossy(&b).replace("\r\n", "\n")).unwrap_or_default(),
        };
        (before, after)
    }

    /// Shelve Changes: `changes` go to a new list in `dir` and are rolled back: tracked
    /// files return to HEAD, added and unversioned ones are deleted. Returns the list's id.
    pub fn shelve(&self, dir: &Path, changes: &[FileChange], message: &str) -> Result<String> {
        if changes.is_empty() {
            return Err(GitError("No changes selected".into()));
        }
        if let Some(c) = changes.iter().find(|c| c.status == FileStatus::Conflict) {
            return Err(GitError(format!("Resolve the conflict in {} first", c.path)));
        }
        let base = self.git(&["rev-parse", "--verify", "-q", "HEAD"]).map_err(|_| GitError("Make the first commit before shelving".into()))?;
        let tracked: Vec<FileChange> = changes.iter().filter(|c| c.status != FileStatus::Untracked).cloned().collect();
        let patch = self.patch_of(&tracked)?;
        let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let mut id = format!("shelf-{time}");
        let mut n = 1;
        while dir.join(&id).exists() {
            n += 1;
            id = format!("shelf-{time}-{n}");
        }
        let d = dir.join(&id);
        let write = || -> Result<()> {
            fs::create_dir_all(&d)?;
            fs::write(d.join(PATCH), &patch)?;
            let message = if message.trim().is_empty() { format!("{} file(s)", changes.len()) } else { message.trim().to_string() };
            fs::write(d.join(MESSAGE), message)?;
            fs::write(d.join(BASE), base.trim())?;
            fs::write(d.join(TIME), time.to_string())?;
            let mut list = String::new();
            for c in changes {
                list.push_str(&format!("{}\t{}\t{}\n", status_code(c.status), c.path, c.old_path.as_deref().unwrap_or("")));
                let src = self.abs(&c.path);
                match c.status {
                    FileStatus::Deleted => {}
                    FileStatus::Untracked => copy_to(&src, &d.join(UNTRACKED).join(&c.path))?,
                    _ => {
                        if src.is_file() {
                            copy_to(&src, &d.join(AFTER).join(&c.path))?;
                        }
                    }
                }
            }
            // The list file last: a folder without it is not a shelved list.
            fs::write(d.join(FILES), list)?;
            Ok(())
        };
        if let Err(e) = write() {
            let _ = fs::remove_dir_all(&d);
            return Err(e);
        }
        // Everything is saved: now the changes go.
        self.rollback(&tracked)?;
        for c in changes.iter().filter(|c| matches!(c.status, FileStatus::Added | FileStatus::Untracked)) {
            let _ = fs::remove_file(self.abs(&c.path));
        }
        Ok(id)
    }

    /// Unshelve: the list's patch is applied (merged three-way when the files changed since)
    /// and its unversioned files are copied back; one that exists already is left alone and
    /// named. Without `keep` the list is deleted when everything went back cleanly.
    pub fn unshelve(&self, dir: &Path, id: &str, keep: bool) -> Result<String> {
        let d = dir.join(id);
        if !d.join(FILES).is_file() {
            return Err(GitError("The shelved changes no longer exist".into()));
        }
        let patch = fs::read_to_string(d.join(PATCH)).unwrap_or_default();
        let untracked: Vec<FileChange> = Self::shelf_files(dir, id).into_iter().filter(|c| c.status == FileStatus::Untracked).collect();
        let mut skipped = Vec::new();
        for c in &untracked {
            if self.abs(&c.path).exists() {
                skipped.push(c.path.clone());
            }
        }
        let mut msg = "Unshelved".to_string();
        if !patch.trim().is_empty() && self.git_with(&["apply", "--check", "--binary", "-"], Some(patch.as_bytes()), None).is_ok() {
            self.git_with(&["apply", "--binary", "-"], Some(patch.as_bytes()), None)?;
        } else if !patch.trim().is_empty() {
            // The files changed since: each one merged three-way against the commit it was
            // shelved on.
            let conflicts = self.merge_shelved(&d, &Self::shelf_files(dir, id))?;
            if !conflicts.is_empty() {
                msg = format!("Unshelved with conflicts in {} (marked in the files)", conflicts.join(", "));
            }
        }
        for c in untracked.iter().filter(|c| !skipped.contains(&c.path)) {
            copy_to(&d.join(UNTRACKED).join(&c.path), &self.abs(&c.path))?;
        }
        if !skipped.is_empty() {
            msg.push_str(&format!("; kept the existing {}", skipped.join(", ")));
        }
        let clean = skipped.is_empty() && !msg.contains("conflict");
        if !keep && clean {
            fs::remove_dir_all(&d)?;
        }
        Ok(msg)
    }

    /// Unshelve when the patch does not apply: per file, the shelved version merged with the
    /// current one against the commit it was shelved on. Conflicting stretches get markers;
    /// a file that cannot be merged (binary, deleted or added on both sides with different
    /// content) is left alone. Returns the files with conflicts.
    fn merge_shelved(&self, d: &Path, files: &[FileChange]) -> Result<Vec<String>> {
        let base_rev = fs::read_to_string(d.join(BASE)).unwrap_or_default();
        let base_rev = base_rev.trim();
        let mut conflicts = Vec::new();
        for c in files.iter().filter(|c| c.status != FileStatus::Untracked) {
            let old = c.old_path.clone().unwrap_or_else(|| c.path.clone());
            let base = self.file_at(base_rev, &old).ok().flatten();
            // The current file: for a rename, the new name, else the old one still there.
            let here = if self.abs(&c.path).is_file() || c.status != FileStatus::Renamed { c.path.clone() } else { old.clone() };
            let ours = fs::read(self.abs(&here)).ok();
            let theirs = fs::read(d.join(AFTER).join(&c.path)).ok();
            let text = |b: &Option<Vec<u8>>| b.as_ref().and_then(|b| String::from_utf8(b.clone()).ok());
            let same_as_base = |o: &Option<Vec<u8>>| match (text(o), &base) {
                (Some(o), Some(b)) => o.replace("\r\n", "\n") == *b,
                (None, None) => o.is_none(),
                _ => false,
            };
            match c.status {
                FileStatus::Deleted => {
                    if same_as_base(&ours) {
                        let _ = fs::remove_file(self.abs(&c.path));
                    } else if ours.is_some() {
                        conflicts.push(c.path.clone());
                    }
                }
                _ if ours.is_none() || same_as_base(&ours) => {
                    // Unchanged here (or gone): the shelved version as it is.
                    if theirs.is_some() {
                        copy_to(&d.join(AFTER).join(&c.path), &self.abs(&c.path))?;
                    }
                    if here != c.path {
                        let _ = fs::remove_file(self.abs(&here));
                    }
                }
                _ => match (text(&ours), text(&theirs)) {
                    (Some(o), Some(t)) if o.replace("\r\n", "\n") == t.replace("\r\n", "\n") => {}
                    (Some(o), Some(t)) => {
                        let crlf = o.contains("\r\n");
                        let mut out = String::new();
                        let mut conflict = false;
                        for ch in crate::merge3(base.as_deref().unwrap_or(""), &o, &t) {
                            match ch {
                                crate::Chunk::Same(v) => v.iter().for_each(|l| out.push_str(&format!("{l}\n"))),
                                crate::Chunk::Change { base, ours, theirs } => {
                                    let pick = if ours == base {
                                        Some(theirs.clone())
                                    } else if theirs == base || ours == theirs {
                                        Some(ours.clone())
                                    } else {
                                        crate::resolve_simple(&base, &ours, &theirs).map(|v| v.concat().lines().map(str::to_string).collect())
                                    };
                                    match pick {
                                        Some(v) => v.iter().for_each(|l| out.push_str(&format!("{l}\n"))),
                                        None => {
                                            conflict = true;
                                            out.push_str("<<<<<<< local\n");
                                            ours.iter().for_each(|l| out.push_str(&format!("{l}\n")));
                                            out.push_str("=======\n");
                                            theirs.iter().for_each(|l| out.push_str(&format!("{l}\n")));
                                            out.push_str(">>>>>>> shelved\n");
                                        }
                                    }
                                }
                            }
                        }
                        if !t.ends_with('\n') && !conflict && out.ends_with('\n') && !o.ends_with('\n') {
                            out.pop();
                        }
                        if crlf {
                            out = out.replace('\n', "\r\n");
                        }
                        fs::write(self.abs(&c.path), out)?;
                        if here != c.path {
                            let _ = fs::remove_file(self.abs(&here));
                        }
                        if conflict {
                            conflicts.push(c.path.clone());
                        }
                    }
                    _ => conflicts.push(c.path.clone()),
                },
            }
        }
        Ok(conflicts)
    }

    /// Deletes a shelved list.
    pub fn shelf_delete(dir: &Path, id: &str) -> Result<()> {
        let d: PathBuf = dir.join(id);
        if !safe_rel(id) || !d.join(FILES).is_file() {
            return Err(GitError("The shelved changes no longer exist".into()));
        }
        fs::remove_dir_all(d)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git_cmd;

    fn sh(dir: &Path, args: &[&str]) {
        let out = git_cmd().arg("-C").arg(dir).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    fn repo(name: &str) -> (PathBuf, Repo) {
        let d = std::env::temp_dir().join(format!("litebrisk-shelf-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        sh(&d, &["init", "-q", "-b", "main"]);
        sh(&d, &["config", "user.name", "Test"]);
        sh(&d, &["config", "user.email", "test@example.com"]);
        sh(&d, &["config", "core.autocrlf", "false"]);
        fs::write(d.join("a.py"), "a = 1\nb = 2\nc = 3\n").unwrap();
        fs::write(d.join("gone.py"), "x = 1\n").unwrap();
        sh(&d, &["add", "."]);
        sh(&d, &["commit", "-q", "-m", "init"]);
        let r = Repo::discover(&d).unwrap();
        (d, r)
    }

    #[test]
    fn shelve_and_unshelve() {
        let (d, r) = repo("round");
        let shelf = d.with_extension("shelf");
        let _ = fs::remove_dir_all(&shelf);
        fs::write(d.join("a.py"), "a = 10\nb = 2\nc = 3\n").unwrap();
        fs::remove_file(d.join("gone.py")).unwrap();
        fs::write(d.join("new.py"), "n = 1\n").unwrap();
        fs::write(d.join("other.py"), "o = 1\n").unwrap();
        let changes = r.status().unwrap().changes;
        let pick: Vec<FileChange> = changes.into_iter().filter(|c| c.path != "other.py").collect();
        let id = r.shelve(&shelf, &pick, "wip").unwrap();
        // Rolled back, the unpicked file untouched.
        assert_eq!(fs::read_to_string(d.join("a.py")).unwrap(), "a = 1\nb = 2\nc = 3\n");
        assert!(d.join("gone.py").exists() && !d.join("new.py").exists() && d.join("other.py").exists());
        let list = Repo::shelf_list(&shelf);
        assert_eq!((list.len(), list[0].message.as_str()), (1, "wip"));
        let files = Repo::shelf_files(&shelf, &id);
        assert_eq!(files.len(), 3);
        let a = files.iter().find(|c| c.path == "a.py").unwrap();
        assert_eq!(r.shelf_file_versions(&shelf, &id, a), ("a = 1\nb = 2\nc = 3\n".into(), "a = 10\nb = 2\nc = 3\n".into()));
        // A change made meanwhile elsewhere in the file merges.
        fs::write(d.join("a.py"), "a = 1\nb = 2\nc = 30\n").unwrap();
        let msg = r.unshelve(&shelf, &id, false).unwrap();
        assert!(msg.starts_with("Unshelved"), "{msg}");
        assert_eq!(fs::read_to_string(d.join("a.py")).unwrap(), "a = 10\nb = 2\nc = 30\n");
        assert!(!d.join("gone.py").exists());
        assert_eq!(fs::read_to_string(d.join("new.py")).unwrap(), "n = 1\n");
        assert!(Repo::shelf_list(&shelf).is_empty());
        let _ = fs::remove_dir_all(&shelf);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn unshelve_marks_conflicts() {
        let (d, r) = repo("conflict");
        let shelf = d.with_extension("shelf");
        let _ = fs::remove_dir_all(&shelf);
        fs::write(d.join("a.py"), "a = 10\nb = 2\nc = 3\n").unwrap();
        let id = r.shelve(&shelf, &r.status().unwrap().changes, "x").unwrap();
        fs::write(d.join("a.py"), "a = 11\nb = 2\nc = 3\n").unwrap();
        let msg = r.unshelve(&shelf, &id, false).unwrap();
        assert!(msg.contains("conflicts in a.py"), "{msg}");
        assert_eq!(fs::read_to_string(d.join("a.py")).unwrap(), "<<<<<<< local\na = 11\n=======\na = 10\n>>>>>>> shelved\nb = 2\nc = 3\n");
        assert_eq!(Repo::shelf_list(&shelf).len(), 1, "kept after a conflict");
        let _ = fs::remove_dir_all(&shelf);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn unshelve_keeps_the_list_and_existing_files() {
        let (d, r) = repo("keep");
        let shelf = d.with_extension("shelf");
        let _ = fs::remove_dir_all(&shelf);
        fs::write(d.join("new.py"), "n = 1\n").unwrap();
        let id = r.shelve(&shelf, &r.status().unwrap().changes, "").unwrap();
        assert_eq!(Repo::shelf_list(&shelf)[0].message, "1 file(s)");
        fs::write(d.join("new.py"), "mine\n").unwrap();
        let msg = r.unshelve(&shelf, &id, false).unwrap();
        assert!(msg.contains("kept the existing new.py"), "{msg}");
        assert_eq!(fs::read_to_string(d.join("new.py")).unwrap(), "mine\n");
        assert_eq!(Repo::shelf_list(&shelf).len(), 1, "not clean: the list stays");
        Repo::shelf_delete(&shelf, &id).unwrap();
        assert!(Repo::shelf_list(&shelf).is_empty());
        let _ = fs::remove_dir_all(&shelf);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn patches_round_trip() {
        let (d, r) = repo("patch");
        fs::write(d.join("a.py"), "a = 1\nb = 20\nc = 3\n").unwrap();
        fs::write(d.join("new.py"), "n = 1\n").unwrap();
        let patch = r.patch_of(&r.status().unwrap().changes).unwrap();
        assert!(patch.contains("+b = 20") && patch.contains("+++ b/new.py"), "{patch}");
        sh(&d, &["checkout", "--", "a.py"]);
        fs::remove_file(d.join("new.py")).unwrap();
        assert_eq!(r.apply_patch(&patch).unwrap(), "Patch applied");
        assert_eq!(fs::read_to_string(d.join("a.py")).unwrap(), "a = 1\nb = 20\nc = 3\n");
        assert!(d.join("new.py").exists());
        // Applied again: the change is there already.
        assert!(r.apply_patch(&patch).is_err());
        assert!(r.apply_patch("  ").is_err());
        let _ = fs::remove_dir_all(&d);
    }
}
