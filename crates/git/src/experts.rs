//! Who knows a file, a folder or some lines: whose the present text is (`git blame`), and who
//! worked on it lately (`git log`). Only the local history is read. Names and addresses go
//! through `.mailmap`, so that one person with two addresses is one row.

use crate::{parse_blame, GitError, Repo, Result};
use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;

/// Files of a folder whose text is looked at; the rest count by their history only.
const MAX_FILES: usize = 400;
const WORKERS: usize = 4;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Expert {
    pub name: String,
    pub email: String,
    /// Lines of the present text.
    pub lines: usize,
    /// Commits in the recent time, and all of them.
    pub recent: usize,
    pub commits: usize,
    /// The last commit, Unix seconds.
    pub last: i64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Experts {
    /// Who knows most first.
    pub people: Vec<Expert>,
    pub lines: usize,
    pub recent: usize,
    /// Lines that are in no commit yet.
    pub uncommitted: usize,
    /// How many files' text was read, of how many.
    pub read: usize,
    pub files: usize,
}

impl Expert {
    /// An address that tells two people of one name apart without giving it away.
    pub fn masked_email(&self) -> String {
        match self.email.split_once('@') {
            Some((name, host)) => format!("{}…@{host}", name.chars().next().map(String::from).unwrap_or_default()),
            None => String::new(),
        }
    }
}

impl Experts {
    /// The part of the text and of the recent commits that is `e`'s, 0 to 100.
    pub fn shares(&self, e: &Expert) -> (u32, u32) {
        let of = |n: usize, all: usize| (n * 100 + all / 2).checked_div(all).unwrap_or(0) as u32;
        (of(e.lines, self.lines), of(e.recent, self.recent))
    }

    fn weight(&self, e: &Expert) -> u64 {
        let of = |n: usize, all: usize| (n as u64 * 1_000_000).checked_div(all as u64).unwrap_or(0);
        of(e.lines, self.lines) + of(e.recent, self.recent)
    }
}

/// What is asked about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Subject {
    File(String),
    /// Empty: the whole repository.
    Folder(String),
    /// Lines counted from 1, of the text in the editor.
    Lines { path: String, range: RangeInclusive<usize>, text: String },
}

#[derive(Default)]
struct People(HashMap<String, Expert>);

impl People {
    fn of(&mut self, name: &str, email: &str, time: i64) -> &mut Expert {
        let key = if email.is_empty() { name.to_lowercase() } else { email.to_lowercase() };
        let e = self.0.entry(key).or_default();
        // The name of the newest commit.
        if e.name.is_empty() || time >= e.last {
            e.name = name.to_string();
            e.email = email.to_string();
        }
        e.last = e.last.max(time);
        e
    }
}

impl Repo {
    /// `since`: what is recent, Unix seconds. Setting `cancel` stops it.
    pub fn experts(&self, subject: &Subject, since: i64, cancel: &AtomicBool) -> Result<Experts> {
        let mut people = People::default();
        let mut out = Experts::default();
        match subject {
            Subject::File(path) => {
                out.files = 1;
                let text = self.git_until(&["blame", "--porcelain", "-w", "--", path], cancel)?;
                out.read = 1;
                count_lines(&text, &mut people, &mut out);
                let log = self.git_until(&["--literal-pathspecs", "log", "--follow", "--no-merges", LOG, "HEAD", "--", path], cancel)?;
                count_commits(&log, since, &mut people, &mut out);
            }
            Subject::Lines { path, range, text } => {
                (out.files, out.read) = (1, 1);
                let lines = format!("-L{},{}", range.start(), range.end());
                let args = ["blame", "--porcelain", "-w", &lines, "--contents", "-", "--", path];
                let blamed = self.git_input_until(&args, Some(text.as_bytes()), cancel)?;
                count_lines(&blamed, &mut people, &mut out);
                // The history of the lines as the last commit has them.
                if let Some((a, b)) = self.lines_in_head(path, text, range)? {
                    let lines = format!("-L{a},{b}:{path}");
                    let log = self.git_until(&["log", "--no-merges", "--no-patch", LOG, &lines], cancel)?;
                    count_commits(&log, since, &mut people, &mut out);
                }
            }
            Subject::Folder(folder) => {
                self.folder_lines(folder, cancel, &mut people, &mut out)?;
                let at = if folder.is_empty() { "." } else { folder.as_str() };
                let log = self.git_until(&["--literal-pathspecs", "log", "--no-merges", LOG, "HEAD", "--", at], cancel)?;
                count_commits(&log, since, &mut people, &mut out);
            }
        }
        let mut all: Vec<Expert> = std::mem::take(&mut people.0).into_values().collect();
        all.sort_by(|a, b| out.weight(b).cmp(&out.weight(a)).then(b.last.cmp(&a.last)).then_with(|| a.name.cmp(&b.name)));
        out.people = all;
        Ok(out)
    }

    /// The text of the files in `folder`, several at a time.
    fn folder_lines(&self, folder: &str, cancel: &AtomicBool, people: &mut People, out: &mut Experts) -> Result<()> {
        let at = if folder.is_empty() { "." } else { folder };
        // Files git calls binary have no lines: "-\t-\t<path>" against the empty tree.
        let empty = self.git_with(&["mktree"], Some(b""), None)?;
        let args = ["--literal-pathspecs", "diff", "--numstat", "-z", "--no-renames", "--no-ext-diff", empty.trim(), "HEAD", "--", at];
        let stat = self.git_until(&args, cancel)?;
        let mut files: Vec<(usize, &str)> = stat
            .split('\0')
            .filter_map(|l| {
                let mut f = l.splitn(3, '\t');
                let (n, _, path) = (f.next()?.trim().parse().ok()?, f.next()?, f.next()?);
                (n > 0).then_some((n, path))
            })
            .collect();
        out.files = files.len();
        // The longest say the most.
        files.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
        files.truncate(MAX_FILES);
        let next = AtomicUsize::new(0);
        let done = Mutex::new(Vec::new());
        std::thread::scope(|s| {
            for _ in 0..WORKERS.min(files.len()) {
                s.spawn(|| {
                    while let Some((_, path)) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let res = self.git_until(&["blame", "--porcelain", "-w", "HEAD", "--", path], cancel);
                        let stop = cancel.load(Ordering::Relaxed);
                        done.lock().unwrap_or_else(|e| e.into_inner()).push(res);
                        if stop {
                            break;
                        }
                    }
                });
            }
        });
        if cancel.load(Ordering::Relaxed) {
            return Err(GitError(i18n::tr("Cancelled").into()));
        }
        // One file git cannot blame (a submodule) says nothing about the others.
        for text in done.into_inner().unwrap_or_else(|e| e.into_inner()).into_iter().flatten() {
            out.read += 1;
            count_lines(&text, people, out);
        }
        Ok(())
    }

    /// Where the lines of the editor's `text` are in the committed file; `None` for new ones.
    fn lines_in_head(&self, path: &str, text: &str, range: &RangeInclusive<usize>) -> Result<Option<(usize, usize)>> {
        let Some(base) = self.file_at("HEAD", path)? else { return Ok(None) };
        let text = text.replace("\r\n", "\n");
        // Per kept or changed stretch: where both sides are, 0-based.
        let (mut b, mut c) = (0, 0);
        let mut found: Option<(usize, usize)> = None;
        let (from, to) = (range.start().saturating_sub(1), *range.end());
        let mut add = |a: usize, z: usize| {
            if a < z {
                found = Some(found.map_or((a, z), |f| (f.0.min(a), f.1.max(z))));
            }
        };
        let total = base.lines().count();
        for (old, new) in crate::hunks(&base, &text).into_iter().chain([(total..total, text.lines().count()..usize::MAX)]) {
            // The same lines before the change.
            let (s, e) = (from.max(c), to.min(new.start));
            if s < e {
                add(b + s - c, (b + e - c).min(total));
            }
            if from < new.end && new.start < to {
                add(old.start, old.end);
            }
            (b, c) = (old.end, new.end);
        }
        Ok(found.map(|(a, z)| (a + 1, z)))
    }
}

const LOG: &str = "--format=%x1e%aN%x1f%aE%x1f%at";

fn count_lines(porcelain: &str, people: &mut People, out: &mut Experts) {
    for l in parse_blame(porcelain) {
        if l.is_uncommitted() {
            out.uncommitted += 1;
            continue;
        }
        out.lines += 1;
        people.of(&l.author, &l.email, l.time).lines += 1;
    }
}

fn count_commits(log: &str, since: i64, people: &mut People, out: &mut Experts) {
    for rec in log.split('\x1e') {
        let f: Vec<&str> = rec.trim().split('\x1f').collect();
        let [name, email, time] = f[..] else { continue };
        let time = time.trim().parse().unwrap_or(0);
        let e = people.of(name, email, time);
        e.commits += 1;
        if time >= since {
            e.recent += 1;
            out.recent += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{sh, temp_repo};
    use std::fs;
    use std::path::Path;

    fn commit(d: &Path, who: &str, date: &str, message: &str) {
        sh(d, &["add", "-A"]);
        sh(d, &["commit", "-q", "-m", message, "--author", who, "--date", date]);
    }

    #[test]
    fn people_by_text_and_recent_work() {
        let (d, r) = temp_repo("experts");
        let go = AtomicBool::new(false);
        fs::create_dir_all(d.join("пакет a")).unwrap();
        let file = "пакет a/m.py";
        fs::write(d.join(file), "one = 1\ntwo = 2\nthree = 3\nfour = 4\n").unwrap();
        commit(&d, "Ann <ann@example.com>", "1000000000 +0000", "first");
        fs::write(d.join(file), "one = 1\ntwo = 2\nthree = 30\nfour = 4\n").unwrap();
        fs::write(d.join("пакет a/pic.bin"), b"\0\x01\n\n").unwrap();
        commit(&d, "Bob <bob@example.com>", "1500000000 +0000", "second");
        fs::write(d.join(file), "one = 1\ntwo = 2\nthree = 30\nfour = 40\n").unwrap();
        commit(&d, "bobby <B@old.example>", "1600000000 +0000", "third");

        let whole = r.experts(&Subject::File(file.into()), 1_550_000_000, &go).unwrap();
        let got: Vec<_> = whole.people.iter().map(|p| (p.name.as_str(), p.lines, p.recent, p.commits, p.last)).collect();
        assert_eq!(got, [("bobby", 1, 1, 1, 1_600_000_000), ("Ann", 2, 0, 1, 1_000_000_000), ("Bob", 1, 0, 1, 1_500_000_000)]);
        assert_eq!(whole.shares(&whole.people[1]), (50, 0));
        assert_eq!(whole.people[0].masked_email(), "B…@old.example");

        // One person with two addresses.
        fs::write(d.join(".mailmap"), "Bob Brown <bob@example.com>\nBob Brown <bob@example.com> <b@old.example>\n").unwrap();
        let folder = r.experts(&Subject::Folder("пакет a".into()), 0, &go).unwrap();
        let got: Vec<_> = folder.people.iter().map(|p| (p.name.as_str(), p.lines, p.recent)).collect();
        assert_eq!(got, [("Bob Brown", 2, 2), ("Ann", 2, 1)]);
        assert_eq!((folder.files, folder.read), (1, 1), "a binary file has no lines");
        assert_eq!(r.experts(&Subject::Folder(String::new()), 0, &go).unwrap().lines, 4);

        // Lines of the editor: one more above, one not saved.
        let text = "zero = 0\r\none = 1\r\ntwo = 2\r\nthree = 3000\r\nfour = 40\r\n";
        let some = |a: usize, b: usize| r.experts(&Subject::Lines { path: file.into(), range: a..=b, text: text.into() }, 0, &go).unwrap();
        assert_eq!(r.lines_in_head(file, text, &(2..=3)).unwrap(), Some((1, 2)));
        assert_eq!(r.lines_in_head(file, text, &(5..=5)).unwrap(), Some((4, 4)));
        assert_eq!(r.lines_in_head(file, text, &(1..=1)).unwrap(), None);
        let ann = some(2, 3);
        assert_eq!(ann.people.iter().map(|p| (p.name.as_str(), p.lines, p.commits)).collect::<Vec<_>>(), [("Ann", 2, 1)]);
        assert_eq!(some(4, 4).uncommitted, 1);
        assert_eq!(some(5, 5).people[0].name, "Bob Brown");

        assert!(r.experts(&Subject::Folder(String::new()), 0, &AtomicBool::new(true)).is_err());
        assert!(r.experts(&Subject::File("no such.py".into()), 0, &go).is_err());
        let _ = fs::remove_dir_all(&d);
    }
}
