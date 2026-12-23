//! Stop before a dangerous commit: looks at what a commit would add (never at what is in the
//! repository already) for keys, tokens and passwords, private key files, `.env` files, conflict
//! markers and big files. What counts as a secret is what Hide Secrets blurs in the editor.
//!
//! A finding never holds the secret, only where it is and a hash, by which the user can allow it
//! for good (a test value, say). The hashes are kept in the project's state folder.

use crate::editor::secrets;
use git::{FileChange, FileStatus, Repo};
use i18n::{tr, trf};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::path::Path;

const ALLOWED_FILE: &str = "commit-allowed.json";
/// Findings of one commit: a list longer than this helps nobody.
const MAX_FOUND: usize = 200;
/// New files bigger than this are not read for secrets.
const MAX_READ: u64 = 20 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Danger {
    Secret,
    PrivateKey,
    EnvFile,
    Conflict,
    /// The file's size in bytes.
    TooLarge(u64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    /// Relative to the repository, with '/'.
    pub path: String,
    /// The line in the file, from 0; `None`: the whole file.
    pub line: Option<usize>,
    pub what: Danger,
    /// What Allow for Good remembers.
    pub id: String,
}

impl Finding {
    pub fn message(&self) -> String {
        match self.what {
            Danger::Secret => tr("Looks like a key, token or password").into(),
            Danger::PrivateKey => tr("A private key").into(),
            Danger::EnvFile => tr("An .env file: it usually holds passwords and keys").into(),
            Danger::Conflict => tr("A conflict marker of a merge").into(),
            Danger::TooLarge(n) => trf("A big file: {size} MB", &[("size", &format!("{:.1}", n as f64 / (1024. * 1024.)))]),
        }
    }
}

fn id(kind: &str, value: &str) -> String {
    let mut h = Sha256::new();
    h.update(kind.as_bytes());
    h.update([0]);
    h.update(value.as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// `.env`, `.env.local`, `prod.env`; not the examples that are meant to be shared.
fn is_env_file(name: &str) -> bool {
    let name = name.to_lowercase();
    let shared = ["example", "sample", "template", "dist", "defaults", "default"].iter().any(|s| name.contains(s));
    !shared && (name == ".env" || name.starts_with(".env.") || (name.ends_with(".env") && name.len() > 4))
}

/// A store of private keys that is not text.
fn is_key_store(name: &str) -> bool {
    let name = name.to_lowercase();
    [".p12", ".pfx", ".ppk", ".jks", ".keystore", ".kdbx"].iter().any(|e| name.ends_with(e))
}

fn is_key_header(line: &str) -> bool {
    line.contains("-----BEGIN") && line.contains("PRIVATE KEY")
}

/// What is dangerous in the added `lines` (numbers from 1) of the file `path`.
fn scan_lines(path: &str, lines: &[(usize, String)]) -> Vec<Finding> {
    let env = secrets::env_like(Some(Path::new(path)));
    let mut out = Vec::new();
    // `=======` alone underlines a heading: only the outer markers count, and only together.
    let marker = |c: char| lines.iter().any(|l| l.1.starts_with(&c.to_string().repeat(7)) && matches!(l.1[7..].chars().next(), None | Some(' ')));
    let conflict = marker('<') && marker('>');
    for (n, line) in lines {
        let mut add = |what, id| out.push(Finding { path: path.to_string(), line: Some(n.saturating_sub(1)), what, id });
        if is_key_header(line) {
            add(Danger::PrivateKey, id("key", &format!("{path}\0{}", line.trim())));
        } else if conflict && (line.starts_with("<<<<<<<") || line.starts_with(">>>>>>>")) {
            add(Danger::Conflict, id("conflict", path));
        } else {
            for r in secrets::scan_part(line, env, false) {
                let value: String = line.chars().skip(r.start).take(r.len()).collect();
                add(Danger::Secret, id("secret", &value));
            }
        }
    }
    out
}

/// What is dangerous in a commit of `files`, `partial` ones without the changes left out (as
/// `git::Repo::commit_partial` takes them). Blocks: call it in the background.
pub fn check(repo: &Repo, files: &[FileChange], partial: &[(String, HashSet<String>)], max_mb: u32, allowed: &HashSet<String>) -> git::Result<Vec<Finding>> {
    let mut added = repo.added_lines()?;
    let numbered = |text: &str| -> Vec<(usize, String)> { text.lines().enumerate().map(|(i, l)| (i + 1, l.to_string())).collect() };
    let mut out = Vec::new();
    for f in files.iter().filter(|f| f.status != FileStatus::Deleted) {
        let file = repo.abs(&f.path);
        let Ok(meta) = std::fs::symlink_metadata(&file) else { continue };
        if !meta.is_file() {
            continue;
        }
        let name = f.path.rsplit('/').next().unwrap_or(&f.path);
        let new = matches!(f.status, FileStatus::Untracked | FileStatus::Added);
        let whole = |what, kind: &str| Finding { path: f.path.clone(), line: None, what, id: id(kind, &f.path) };
        if new && is_env_file(name) {
            out.push(whole(Danger::EnvFile, "env"));
        }
        if new && is_key_store(name) {
            out.push(whole(Danger::PrivateKey, "store"));
        }
        if meta.len() > u64::from(max_mb) * 1024 * 1024 && !repo.in_lfs(&f.path) {
            out.push(whole(Danger::TooLarge(meta.len()), "size"));
        }
        let lines = match (partial.iter().find(|p| p.0 == f.path), added.remove(&f.path)) {
            (Some((_, left_out)), _) if !left_out.is_empty() => {
                let base = if new { String::new() } else { repo.file_at("HEAD", &f.path)?.unwrap_or_default() };
                let now = String::from_utf8_lossy(&std::fs::read(&file)?).replace("\r\n", "\n");
                let commit = git::compose(&base, &now, left_out);
                let changes = git::line_changes(&base, &commit);
                // Numbered as in the file on disk, which is what opens.
                let shown: Vec<&str> = now.lines().collect();
                let mut from = 0;
                let of = commit.lines().map(|l| match shown[from..].iter().position(|s| *s == l) {
                    Some(i) => {
                        from += i + 1;
                        from
                    }
                    None => from.max(1),
                });
                let of: Vec<usize> = of.collect();
                numbered(&commit).into_iter().filter(|(n, _)| changes.iter().any(|c| c.lines.contains(&(n - 1)))).map(|(n, l)| (of[n - 1], l)).collect()
            }
            (_, Some(lines)) => lines,
            // Not known to Git yet, or there is no commit to compare with.
            _ if new && meta.len() <= MAX_READ => {
                let bytes = std::fs::read(&file)?;
                if bytes.iter().take(8000).any(|b| *b == 0) {
                    continue;
                }
                numbered(&String::from_utf8_lossy(&bytes))
            }
            _ => continue,
        };
        out.extend(scan_lines(&f.path, &lines));
    }
    out.retain(|f| !allowed.contains(&f.id));
    out.truncate(MAX_FOUND);
    Ok(out)
}

/// What the user allowed for good in the project at `root`.
pub fn allowed(root: &Path) -> HashSet<String> {
    let text = std::fs::read_to_string(project::state_file(root, ALLOWED_FILE)).unwrap_or_default();
    serde_json::from_str::<Vec<String>>(&text).unwrap_or_default().into_iter().collect()
}

pub fn allow(root: &Path, ids: impl IntoIterator<Item = String>) -> std::io::Result<()> {
    let mut all: Vec<String> = allowed(root).into_iter().chain(ids).collect();
    all.sort();
    all.dedup();
    write(root, &all)
}

/// Everything is asked about again.
pub fn forget(root: &Path) -> std::io::Result<()> {
    write(root, &[])
}

fn write(root: &Path, ids: &[String]) -> std::io::Result<()> {
    project::create_state_dir(root)?;
    platform::fs::write_atomic(&project::state_file(root, ALLOWED_FILE), serde_json::json!(ids).to_string().as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Put together here, so that no file of the repository looks like it holds a key.
    fn token() -> String {
        format!("ghp_{}", "aB3dE5gH7jK9mN1pQ3sT5vW7yZ9bC1dE3fG5")
    }

    fn lines(text: &str) -> Vec<(usize, String)> {
        text.lines().enumerate().map(|(i, l)| (i + 10, l.to_string())).collect()
    }

    #[test]
    fn lines_that_are_dangerous() {
        let t = token();
        let text = format!("x = 1\nTOKEN = \"{t}\"\n# привіт 🙂\n{}BEGIN RSA PRIVATE KEY-----\nTitle\n=======\n", "-----");
        let f = scan_lines("src/a.py", &lines(&text));
        assert_eq!(f.iter().map(|f| (f.line, f.what)).collect::<Vec<_>>(), [(Some(10), Danger::Secret), (Some(12), Danger::PrivateKey)]);
        let shown = format!("{f:?} {}", f.iter().map(Finding::message).collect::<String>());
        assert!(!shown.contains(&t) && !shown.contains(&t[4..12]), "{shown}");
        // The same value elsewhere has the same id: it is allowed everywhere.
        assert_eq!(scan_lines("b.py", &lines(&format!("k = '{t}'")))[0].id, f[0].id);
    }

    #[test]
    fn a_key_in_a_minified_file() {
        let text = format!("{{{}\"key\":\"{}\"}}", "\"a\":1,".repeat(5000), token());
        assert_eq!(scan_lines("a.min.json", &lines(&text)).iter().map(|f| f.what).collect::<Vec<_>>(), [Danger::Secret]);
    }

    #[test]
    fn conflict_markers_come_in_pairs() {
        let text = "<<<<<<< HEAD\na\n=======\nb\n>>>>>>> side\n";
        let f = scan_lines("a.py", &lines(text));
        assert_eq!(f.iter().map(|f| f.line).collect::<Vec<_>>(), [Some(9), Some(13)]);
        assert!(scan_lines("a.rst", &lines("Heading\n=======\n>>>>>>>>>> quoted\n")).is_empty());
        assert!(scan_lines("a.py", &[]).is_empty());
    }

    #[test]
    fn names_of_files() {
        for n in [".env", ".ENV", ".env.local", "prod.env"] {
            assert!(is_env_file(n), "{n}");
        }
        for n in [".env.example", ".env.sample", "env.py", ".envrc.template", "environment"] {
            assert!(!is_env_file(n), "{n}");
        }
        assert!(is_key_store("Release.JKS") && !is_key_store("a.pem"), "a .pem may be a public certificate: its text tells");
    }

    #[test]
    fn a_whole_commit() {
        platform::dirs::use_test_config_dir();
        let d = std::env::temp_dir().join(format!("litebrisk-guard é-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let repo = Repo::init(&d).unwrap();
        let write = |f: &str, t: &str| std::fs::write(d.join(f), t).unwrap();
        let change = |f: &str, status| FileChange { path: f.into(), old_path: None, status };
        let t = token();
        // Before the first commit every file is new.
        write("ключ.py", &format!("a = 1\r\nk = '{t}'\r\n"));
        write(".env", "DEBUG=1\n");
        let files = [change("ключ.py", FileStatus::Untracked), change(".env", FileStatus::Untracked), change("gone.py", FileStatus::Deleted)];
        let none = HashSet::new();
        let f = check(&repo, &files, &[], 5, &none).unwrap();
        assert_eq!(f.iter().map(|f| (f.path.as_str(), f.line, f.what)).collect::<Vec<_>>(), [("ключ.py", Some(1), Danger::Secret), (".env", None, Danger::EnvFile)]);
        // Allowed for good, then asked again.
        allow(&d, f.iter().map(|f| f.id.clone())).unwrap();
        assert!(check(&repo, &files, &[], 5, &allowed(&d)).unwrap().is_empty());
        assert!(!std::fs::read_to_string(project::state_file(&d, ALLOWED_FILE)).unwrap().contains(&t));
        forget(&d).unwrap();
        assert!(allowed(&d).is_empty());

        // What is in the repository already is not asked about, only what is added.
        let git = |args: &[&str]| {
            let mut c = std::process::Command::new("git");
            platform::process::no_window(&mut c);
            c.arg("-C").arg(&d).args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"]).args(args);
            assert!(c.output().unwrap().status.success(), "{args:?}");
        };
        git(&["add", "-A"]);
        git(&["commit", "-qm", "one"]);
        write("ключ.py", &format!("a = 2\r\nk = '{t}'\r\nb = 3\r\nTOKEN = '{t}'\r\n"));
        let files = [change("ключ.py", FileStatus::Modified)];
        let f = check(&repo, &files, &[], 5, &none).unwrap();
        assert_eq!(f.iter().map(|f| f.line).collect::<Vec<_>>(), [Some(3)]);
        // The dangerous change is left out of the commit.
        let base = repo.file_at("HEAD", "ключ.py").unwrap().unwrap();
        let now = std::fs::read_to_string(d.join("ключ.py")).unwrap().replace("\r\n", "\n");
        let (old, new) = git::hunks(&base, &now)[1].clone();
        let all: Vec<&str> = now.split_inclusive('\n').collect();
        let left_out = HashSet::from([git::hunk_key(&old, all[new].iter().copied())]);
        assert!(check(&repo, &files, &[("ключ.py".into(), left_out)], 5, &none).unwrap().is_empty());
        // Too big.
        write("big.bin", &"0".repeat(1024 * 1024 + 1));
        let f = check(&repo, &[change("big.bin", FileStatus::Untracked)], &[], 1, &none).unwrap();
        assert_eq!(f[0].message(), "A big file: 1.0 MB");
        let _ = std::fs::remove_dir_all(&d);
    }
}
