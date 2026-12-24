//! What a branch changed: the branch it was made from, and the files that differ since then.

use crate::{FileChange, FileStatus, Repo, Result};

impl Repo {
    /// The commit that is checked out; none before the first one.
    pub fn head_commit(&self) -> Option<String> {
        self.git(&["rev-parse", "--verify", "--quiet", "HEAD"]).ok().map(|s| s.trim().to_string())
    }

    /// The branch the current one is compared with (the remote's default branch, else a usual
    /// name) and the commit both have in common. None on that branch itself, without commits
    /// of its own.
    pub fn base_branch(&self) -> Option<(String, String)> {
        let head = self.git(&["rev-parse", "--verify", "--quiet", "HEAD"]).ok()?;
        let name = self.main_branch()?;
        let base = self.git(&["merge-base", "--end-of-options", &name, "HEAD"]).ok()?.trim().to_string();
        (base != head.trim()).then_some((name, base))
    }

    /// The branch others are made from and go into: the remote's default one, else a usual name.
    pub(crate) fn main_branch(&self) -> Option<String> {
        let default = self.git(&["symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD"]).ok().map(|s| s.trim().to_string());
        let usual = ["origin/main", "origin/master", "main", "master", "develop"];
        default
            .into_iter()
            .chain(usual.map(str::to_string))
            .find(|b| self.git(&["rev-parse", "--verify", "--quiet", "--end-of-options", &format!("{b}^{{commit}}")]).is_ok())
    }

    /// The files that differ between commit `rev` and the working tree, untracked ones
    /// included. A renamed file is a deleted and an added one.
    pub fn changed_since(&self, rev: &str) -> Result<Vec<FileChange>> {
        let out = self.git(&["diff", "--name-status", "-z", "--no-renames", "--end-of-options", rev])?;
        let mut parts = out.split('\0');
        let mut all = Vec::new();
        while let (Some(code), Some(path)) = (parts.next(), parts.next()) {
            let status = match code.trim() {
                "A" => FileStatus::Added,
                "D" => FileStatus::Deleted,
                "U" => FileStatus::Conflict,
                _ => FileStatus::Modified,
            };
            all.push(FileChange { path: path.to_string(), old_path: None, status });
        }
        all.extend(self.status()?.changes.into_iter().filter(|c| c.status == FileStatus::Untracked));
        Ok(all)
    }
}

#[cfg(test)]
mod tests {
    use crate::tests::{sh, temp_repo};
    use crate::FileStatus;
    use std::fs;

    #[test]
    fn a_branch_against_its_base() {
        let (d, repo) = temp_repo("base");
        assert_eq!(repo.base_branch(), None, "no commits");
        fs::write(d.join("a.py"), "x = 1\n").unwrap();
        fs::write(d.join("old.py"), "y = 1\n").unwrap();
        sh(&d, &["add", "."]);
        sh(&d, &["commit", "-q", "-m", "one"]);
        assert_eq!(repo.base_branch(), None, "the base branch itself");
        sh(&d, &["checkout", "-q", "-b", "work"]);
        fs::write(d.join("a.py"), "x = 2\n").unwrap();
        sh(&d, &["mv", "old.py", "new ж.py"]);
        sh(&d, &["commit", "-qam", "two"]);
        fs::write(d.join("extra.py"), "").unwrap();
        let (name, base) = repo.base_branch().unwrap();
        assert_eq!(name, "main");
        let mut got: Vec<_> = repo.changed_since(&base).unwrap().into_iter().map(|c| (c.path, c.status)).collect();
        got.sort_by(|a, b| a.0.cmp(&b.0));
        let want = [("a.py", FileStatus::Modified), ("extra.py", FileStatus::Untracked), ("new ж.py", FileStatus::Added), ("old.py", FileStatus::Deleted)];
        assert_eq!(got, want.map(|(p, s)| (p.to_string(), s)));
        let _ = fs::remove_dir_all(&d);
    }
}
