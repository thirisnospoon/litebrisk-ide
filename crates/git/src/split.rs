//! Splitting a large change into several commits: the uncommitted one, or one commit that is
//! not on a remote yet.
//!
//! The change is two trees, before and after. Its parts are the hunks of the changed files;
//! what has no hunks to choose from (a new, deleted, renamed or binary file) is one part.
//! Every commit's tree is the first tree with the parts chosen so far, and a file whose parts
//! are all in is taken from the second tree as it is, so the last commit equals the original
//! exactly. [`Repo::split_check`] proves that before anything is committed.
//!
//! The working tree is never written to. Uncommitted changes are committed with `git commit`,
//! so the repository's hooks see them, from an index file of their own; if one fails, the
//! branch goes back. The commits in place of an existing one, and the later ones on top of
//! them, are written as objects first and the branch moves to them once, at the end.

use crate::split_rules::{propose, SplitGroup};
use crate::{hunk_key, hunks, is_binary, CommitError, CommitRun, FileChange, FileStatus, GitError, Repo, Result};
use i18n::{tr, trf};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// Files over this size are not divided into hunks.
const MAX_DIVIDED: u64 = 1024 * 1024;
/// With more hunks than this the files that are left are taken whole.
const MAX_PARTS: usize = 3000;
/// More commits than this after the one to split would all be written again.
const MAX_LATER: usize = 500;
const INDEX: &str = "litebrisk-split-index";

/// A file on both sides of the change.
#[derive(Clone, Debug, Default)]
pub struct SplitFile {
    pub path: String,
    pub old_path: Option<String>,
    pub status: Option<FileStatus>,
    /// Mode and object on each side; `None`: the file is not there.
    old: Option<(String, String)>,
    new: Option<(String, String)>,
    /// The text of both sides when it is divided into hunks or can be shown.
    pub base: String,
    pub current: String,
    pub binary: bool,
}

/// What can be moved between the commits: a hunk, or a whole file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SplitPart {
    pub file: usize,
    /// The hunk's key ([`hunk_key`]); `None`: the whole file.
    pub hunk: Option<String>,
    /// Its lines, counted from 0.
    pub old: Range<usize>,
    pub new: Range<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SplitSource {
    Uncommitted,
    Commit(String),
}

/// A change prepared for splitting.
#[derive(Clone, Debug)]
pub struct Split {
    pub source: SplitSource,
    /// What was read: nothing is committed if the repository moved on since.
    head: String,
    branch: Option<String>,
    before: String,
    after: String,
    pub files: Vec<SplitFile>,
    pub parts: Vec<SplitPart>,
    /// The first proposal, and the parts that stay out of all commits.
    pub groups: Vec<SplitGroup>,
    pub left: Vec<usize>,
    /// The commits after the one that is split, oldest first.
    pub later: Vec<String>,
    /// A signature on a commit that is written again is lost.
    pub signed: bool,
}

/// The result of adding the groups up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SplitCheck {
    /// The tree of each commit.
    trees: Vec<String>,
    /// Everything together is the original, byte for byte.
    pub same: bool,
}

/// `:<mode> <mode> <object> <object> <status>` records of `git diff-tree --raw -z`.
fn parse_raw(out: &str) -> Vec<SplitFile> {
    let mut parts = out.split('\0');
    let mut all = Vec::new();
    while let Some(head) = parts.next().and_then(|h| h.strip_prefix(':')) {
        let f: Vec<&str> = head.split(' ').collect();
        let [old_mode, new_mode, old, new, status] = f[..] else { break };
        let Some(first) = parts.next() else { break };
        let side = |mode: &str, hash: &str| (mode != "000000").then(|| (mode.to_string(), hash.to_string()));
        let renamed = status.starts_with('R');
        let path = if renamed { parts.next().unwrap_or_default() } else { first };
        let kind = match status.as_bytes().first() {
            Some(b'A') => FileStatus::Added,
            Some(b'D') => FileStatus::Deleted,
            Some(b'R') => FileStatus::Renamed,
            _ => FileStatus::Modified,
        };
        all.push(SplitFile {
            path: path.to_string(),
            old_path: renamed.then(|| first.to_string()),
            status: Some(kind),
            old: side(old_mode, old),
            new: side(new_mode, new),
            ..Default::default()
        });
    }
    all
}

impl SplitFile {
    /// Hunks are chosen from the text of an ordinary file that stays what it is.
    fn divisible(&self) -> bool {
        match (&self.old, &self.new) {
            (Some(a), Some(b)) => self.status == Some(FileStatus::Modified) && a.0 == b.0 && a.0.starts_with("100") && !self.binary,
            _ => false,
        }
    }
}

impl Split {
    pub fn file(&self, part: usize) -> &SplitFile {
        &self.files[self.parts[part].file]
    }

    /// The removed and added lines of a part.
    pub fn lines(&self, part: usize) -> (Vec<&str>, Vec<&str>) {
        let p = &self.parts[part];
        let f = &self.files[p.file];
        let pick = |text: &'_ str, r: &Range<usize>| -> Range<usize> {
            // Byte bounds of the lines, so that a big file is walked once.
            let mut at = text.split_inclusive('\n').scan(0, |a, l| {
                let s = *a;
                *a += l.len();
                Some(s..*a)
            });
            let first = at.nth(r.start).map_or(text.len(), |r| r.start);
            let end = if r.is_empty() { first } else { text[first..].split_inclusive('\n').take(r.len()).map(str::len).sum::<usize>() + first };
            first..end
        };
        let (o, n) = (pick(&f.base, &p.old), pick(&f.current, &p.new));
        (f.base[o].lines().collect(), f.current[n].lines().collect())
    }

    /// Divides the files into parts.
    fn divide(files: &[SplitFile]) -> Vec<SplitPart> {
        let mut parts = Vec::new();
        for (i, f) in files.iter().enumerate() {
            let whole = SplitPart { file: i, hunk: None, old: 0..f.base.lines().count(), new: 0..f.current.lines().count() };
            if !f.divisible() || parts.len() > MAX_PARTS {
                parts.push(whole);
                continue;
            }
            let (b, c) = (f.base.replace("\r\n", "\n"), f.current.replace("\r\n", "\n"));
            let lines: Vec<&str> = c.split_inclusive('\n').collect();
            let found = hunks(&b, &c);
            // Only the line endings differ: nothing to choose from.
            if found.is_empty() {
                parts.push(whole);
                continue;
            }
            parts.extend(found.into_iter().map(|(old, new)| {
                let key = hunk_key(&old, lines.get(new.clone()).unwrap_or(&[]).iter().copied());
                SplitPart { file: i, hunk: Some(key), old, new }
            }));
        }
        parts
    }
}

impl Repo {
    /// Refuses while something else is half done in the repository.
    fn split_allowed(&self) -> Result<(String, Option<String>)> {
        if let Some(op) = self.pending_operation() {
            return Err(GitError(trf("Finish or abort the {operation} first", &[("operation", op)])));
        }
        if self.rebase_state().is_some() || self.bisecting() {
            return Err(GitError(tr("Finish or stop what is in progress first (a rebase or a search for a commit)").into()));
        }
        let head = self.git(&["rev-parse", "-q", "--verify", "HEAD"]).map_err(|_| GitError(tr("The repository has no commit yet").into()))?;
        let branch = self.git(&["symbolic-ref", "-q", "HEAD"]).ok().map(|b| b.trim().to_string()).filter(|b| !b.is_empty());
        Ok((head.trim().to_string(), branch))
    }

    fn with_split_index<T>(&self, work: impl FnOnce(&Path) -> std::result::Result<T, CommitError>) -> std::result::Result<T, CommitError> {
        let dir = self.git_dir().ok_or_else(|| GitError("the .git folder was not found".into()))?;
        let index = dir.join(format!("{INDEX}-{}", std::process::id()));
        let res = work(&index);
        let _ = std::fs::remove_file(&index);
        let _ = std::fs::remove_file(index.with_extension("lock"));
        res
    }

    /// `HEAD` with `paths` as they are on the disk now, as a tree.
    fn snapshot<'a>(&self, paths: impl IntoIterator<Item = &'a str>) -> Result<String> {
        let tree = self.with_split_index(|index| {
            self.git_with(&["read-tree", "HEAD"], None, Some(index))?;
            self.git_paths(&["add", "-A"], paths, Some(index))?;
            Ok(self.git_with(&["write-tree"], None, Some(index))?)
        });
        Ok(tree?.trim().to_string())
    }

    /// The changed `files` for splitting. The hunks in `excluded` (as in a partial commit) stay
    /// out of the proposal; `message` goes to its main commit.
    pub fn split_uncommitted(&self, files: &[FileChange], excluded: &[(String, HashSet<String>)], message: &str, cancel: &AtomicBool) -> Result<Split> {
        let (head, branch) = self.split_allowed()?;
        if files.iter().any(|f| f.status == FileStatus::Conflict) {
            return Err(GitError(tr("Resolve the conflicts first").into()));
        }
        if files.is_empty() {
            return Err(GitError(tr("There are no changes to split").into()));
        }
        let after = self.snapshot(paths_of(files))?;
        let mut split = self.split_trees(SplitSource::Uncommitted, head, branch, "HEAD", after, cancel)?;
        split.left = (0..split.parts.len())
            .filter(|&i| {
                let keys = excluded.iter().find(|(p, _)| *p == split.file(i).path).map(|(_, k)| k);
                keys.zip(split.parts[i].hunk.as_ref()).is_some_and(|(k, h)| k.iter().any(|k| k == h || k.strip_prefix(h.as_str()).is_some_and(|r| r.starts_with('/'))))
            })
            .collect();
        split.groups = propose(&split, message);
        Ok(split)
    }

    /// The commit `hash` of the current branch for splitting.
    pub fn split_commit(&self, hash: &str, cancel: &AtomicBool) -> Result<Split> {
        let (head, branch) = self.split_allowed()?;
        let hash = self.git(&["rev-parse", "-q", "--verify", "--end-of-options", &format!("{hash}^{{commit}}")])?.trim().to_string();
        if !self.run(&["merge-base", "--is-ancestor", &hash, &head])?.status.success() {
            return Err(GitError(tr("The commit is not in the history of the current branch").into()));
        }
        if self.git(&["rev-list", "-n1", &hash, "--not", "--remotes"])?.trim().is_empty() {
            return Err(GitError(tr("The commit is on a remote already: splitting it would change history others may have").into()));
        }
        let chain = self.git(&["rev-list", "--reverse", "--parents", &format!("{hash}..{head}")])?;
        let own = self.git(&["rev-list", "--parents", "-n1", &hash])?;
        if chain.lines().chain(own.lines()).any(|l| l.split_whitespace().count() > 2) {
            return Err(GitError(tr("There is a merge commit at or after this commit: it cannot be split").into()));
        }
        let later: Vec<String> = chain.lines().filter_map(|l| l.split_whitespace().next()).map(str::to_string).collect();
        if later.len() > MAX_LATER {
            return Err(GitError(trf("{n} commits come after this one: too many to write again", &[("n", &later.len().to_string())])));
        }
        let before = match own.split_whitespace().nth(1) {
            Some(parent) => parent.to_string(),
            None => self.git_with(&["mktree"], Some(b""), None)?.trim().to_string(),
        };
        let after = self.git(&["rev-parse", &format!("{hash}^{{tree}}")])?.trim().to_string();
        let mut split = self.split_trees(SplitSource::Commit(hash.clone()), head, branch, &before, after, cancel)?;
        if split.files.is_empty() {
            return Err(GitError(tr("There are no changes to split").into()));
        }
        split.later = later;
        for h in std::iter::once(&hash).chain(&split.later) {
            split.signed |= RawCommit::parse(&self.run(&["cat-file", "commit", h])?.stdout)?.signed;
        }
        split.groups = propose(&split, &self.commit_message(&hash)?);
        Ok(split)
    }

    fn split_trees(&self, source: SplitSource, head: String, branch: Option<String>, before: &str, after: String, cancel: &AtomicBool) -> Result<Split> {
        let before = self.git(&["rev-parse", "--verify", &format!("{before}^{{tree}}")])?.trim().to_string();
        let mut files = parse_raw(&self.git_until(&["diff-tree", "-r", "-z", "--raw", "--no-abbrev", "-M", "--no-ext-diff", &before, &after], cancel)?);
        // Texts of both sides. A submodule's entry names a commit, which is not read.
        let wanted: Vec<(usize, bool, String)> = files
            .iter()
            .enumerate()
            .flat_map(|(i, f)| [(i, false, &f.old), (i, true, &f.new)])
            .filter_map(|(i, new, side)| side.as_ref().filter(|s| s.0.starts_with("100")).map(|s| (i, new, s.1.clone())))
            .collect();
        let names: Vec<&str> = wanted.iter().map(|w| w.2.as_str()).collect();
        if !names.is_empty() {
            self.blobs(&names, MAX_DIVIDED, cancel, &mut |k, bytes| {
                let (i, new, _) = &wanted[k];
                let f = &mut files[*i];
                match bytes.filter(|b| !is_binary(b)).and_then(|b| String::from_utf8(b).ok()) {
                    Some(text) if *new => f.current = text,
                    Some(text) => f.base = text,
                    None => f.binary = true,
                }
            })?;
        }
        if cancel.load(Ordering::Relaxed) {
            return Err(GitError(tr("Cancelled").into()));
        }
        for f in files.iter_mut().filter(|f| f.binary) {
            (f.base, f.current) = Default::default();
        }
        let parts = Split::divide(&files);
        Ok(Split { source, head, branch, before, after, files, parts, groups: Vec::new(), left: Vec::new(), later: Vec::new(), signed: false })
    }

    /// Writes the trees of the commits the groups make, and compares all of it with the original.
    /// Groups without parts make no commit and have to be left out by the caller.
    pub fn split_check(&self, split: &Split, groups: &[Vec<usize>], cancel: &AtomicBool) -> Result<SplitCheck> {
        let mut seen = HashSet::new();
        if groups.iter().flatten().any(|p| *p >= split.parts.len() || !seen.insert(*p)) {
            return Err(GitError(tr("A change is in two commits").into()));
        }
        let mut of_file: HashMap<usize, Vec<usize>> = HashMap::new();
        for (i, p) in split.parts.iter().enumerate() {
            of_file.entry(p.file).or_default().push(i);
        }
        let mut chosen: HashSet<usize> = HashSet::new();
        // The last step adds what is left out, to compare the sum.
        let rest: Vec<usize> = (0..split.parts.len()).filter(|i| !seen.contains(i)).collect();
        let trees = self.with_split_index(|index| {
            self.git_with(&["read-tree", &split.before], None, Some(index))?;
            let mut trees = Vec::new();
            for group in groups.iter().chain(std::iter::once(&rest)) {
                if cancel.load(Ordering::Relaxed) {
                    return Err(GitError(tr("Cancelled").into()).into());
                }
                chosen.extend(group);
                let mut files: Vec<usize> = group.iter().map(|&p| split.parts[p].file).collect();
                files.sort_unstable();
                files.dedup();
                // Removals first: a file may give way to a folder of its name.
                let (mut gone, mut there) = (Vec::new(), Vec::new());
                for f in files {
                    let file = &split.files[f];
                    let (all, picked): (&[usize], Vec<usize>) = (&of_file[&f], of_file[&f].iter().copied().filter(|p| chosen.contains(p)).collect());
                    let side = if picked.len() == all.len() { file.new.clone() } else { Some(self.partial_blob(split, file, all, &chosen)?) };
                    let zero = "0".repeat(split.after.len());
                    if let Some(old) = &file.old_path {
                        gone.extend(format!("0 {zero}\t{old}\0").into_bytes());
                    }
                    match side {
                        Some((mode, hash)) => there.extend(format!("{mode} {hash}\t{}\0", file.path).into_bytes()),
                        None => gone.extend(format!("0 {zero}\t{}\0", file.path).into_bytes()),
                    }
                }
                gone.extend(there);
                if !gone.is_empty() {
                    self.git_with(&["update-index", "-z", "--index-info"], Some(&gone), Some(index))?;
                }
                trees.push(self.git_with(&["write-tree"], None, Some(index))?.trim().to_string());
            }
            Ok(trees)
        });
        let mut trees = trees?;
        let same = trees.pop().as_deref() == Some(split.after.as_str());
        Ok(SplitCheck { trees, same })
    }

    /// The blob of `file` with only its chosen hunks.
    fn partial_blob(&self, split: &Split, file: &SplitFile, parts: &[usize], chosen: &HashSet<usize>) -> Result<(String, String)> {
        let out: HashSet<String> = parts.iter().filter(|p| !chosen.contains(p)).filter_map(|&p| split.parts[p].hunk.clone()).collect();
        let text = crate::compose(&file.base, &file.current, &out);
        let hash = self.git_with(&["hash-object", "-w", "--stdin"], Some(text.as_bytes()), None)?;
        let mode = file.old.as_ref().map_or("100644", |o| o.0.as_str()).to_string();
        Ok((mode, hash.trim().to_string()))
    }

    /// Makes the commits: messages with their parts, in order. Whatever fails, the branch is
    /// where it was, and no local change is touched.
    pub fn split_run(&self, split: &Split, groups: &[(String, Vec<usize>)], how: &CommitRun) -> std::result::Result<String, CommitError> {
        if groups.is_empty() || groups.iter().any(|g| g.1.is_empty()) {
            return Err(GitError(tr("A commit has no changes").into()).into());
        }
        if groups.iter().any(|g| g.0.trim().is_empty()) {
            return Err(GitError(tr("A commit has no message").into()).into());
        }
        let moved = || GitError(tr("The repository or the files changed since this window was opened. Open it again").into());
        if self.split_allowed()? != (split.head.clone(), split.branch.clone()) {
            return Err(moved().into());
        }
        let parts: Vec<Vec<usize>> = groups.iter().map(|g| g.1.clone()).collect();
        let check = self.split_check(split, &parts, how.cancel)?;
        if !check.same {
            return Err(GitError(tr("The commits together are not the original change, so nothing was committed").into()).into());
        }
        let messages: Vec<&str> = groups.iter().map(|g| g.0.trim()).collect();
        match &split.source {
            SplitSource::Uncommitted => {
                // A path that is gone now is an error of git's: the files changed too.
                if self.snapshot(split.paths()).ok().as_ref() != Some(&split.after) {
                    return Err(moved().into());
                }
                self.commit_trees(split, &messages, &check.trees, how)
            }
            SplitSource::Commit(hash) => {
                if parts.iter().map(Vec::len).sum::<usize>() != split.parts.len() {
                    return Err(GitError(tr("Every change of the commit has to be in one of the new commits").into()).into());
                }
                Ok(self.replace_commit(split, hash, &messages, &check.trees, how.cancel)?)
            }
        }
    }

    fn commit_trees(&self, split: &Split, messages: &[&str], trees: &[String], how: &CommitRun) -> std::result::Result<String, CommitError> {
        let head = || self.git(&["rev-parse", "HEAD"]).map(|h| h.trim().to_string());
        let mut made = 0;
        let mut at = split.head.clone();
        let res = self.with_split_index(|index| {
            for (message, tree) in messages.iter().zip(trees) {
                if how.cancel.load(Ordering::Relaxed) {
                    return Err(GitError(tr("Cancelled").into()).into());
                }
                self.git_with(&["read-tree", tree], None, Some(index))?;
                self.run_commit(&["commit", "-q", "-m", message], &[], Some(index), how)?;
                made += 1;
                at = head()?;
                if self.git(&["rev-parse", "HEAD^{tree}"])?.trim() != tree {
                    return Err(GitError(tr("A Git hook changed what is committed, so the commits would not add up to the original").into()).into());
                }
            }
            Ok(())
        });
        let move_to = |to: &str, from: &str, why: &str| self.git(&["update-ref", "-m", why, "HEAD", to, from]).map(drop);
        if let Err(e) = res {
            if made > 0 {
                if let Err(undo) = move_to(&split.head, &at, &format!("split: stopped after {made}")) {
                    let error = GitError::from(e).0;
                    let words = [("error", error.as_str()), ("commit", split.head.as_str()), ("undo", undo.0.as_str())];
                    return Err(GitError(trf("Splitting failed ({error}), and the branch could not be put back to {commit}: {undo}", &words)).into());
                }
            }
            return Err(e);
        }
        // One action for Undo Git Action in place of one per commit. The commits are made: if
        // this fails they are undone one by one.
        if move_to(&split.head, &at, &format!("split: joining {made}")).is_ok() {
            move_to(&at, &split.head, &format!("split: into {made} commits"))?;
        }
        // The real index: the committed paths as they are in the new HEAD.
        let _ = self.git_paths(&["reset", "-q"], split.paths(), None);
        Ok(trf("Made {n} commits", &[("n", &made.to_string())]))
    }

    fn replace_commit(&self, split: &Split, hash: &str, messages: &[&str], trees: &[String], cancel: &AtomicBool) -> Result<String> {
        let read = |h: &str| RawCommit::parse(&self.run(&["cat-file", "commit", h])?.stdout);
        let committer = self.git(&["var", "GIT_COMMITTER_IDENT"])?.trim().to_string();
        let write = |c: &RawCommit| -> Result<String> {
            if cancel.load(Ordering::Relaxed) {
                return Err(GitError(tr("Cancelled").into()));
            }
            Ok(self.git_with(&["hash-object", "-t", "commit", "-w", "--stdin"], Some(&c.bytes(&committer)), None)?.trim().to_string())
        };
        let original = read(hash)?;
        let mut parent = original.parent.clone();
        for (message, tree) in messages.iter().zip(trees) {
            let c = RawCommit { tree: tree.clone(), parent, author: original.author.clone(), encoding: None, signed: false, message: format!("{message}\n").into_bytes() };
            parent = Some(write(&c)?);
        }
        for later in &split.later {
            parent = Some(write(&RawCommit { parent, ..read(later)? })?);
        }
        let new = parent.ok_or_else(|| GitError(tr("A commit has no changes").into()))?;
        // The new history has to end in the very files the old one did.
        let tree = |h: &str| self.git(&["rev-parse", &format!("{h}^{{tree}}")]);
        if tree(&new)? != tree(&split.head)? {
            return Err(GitError(tr("The commits together are not the original change, so nothing was committed").into()));
        }
        let why = format!("split: a commit into {} commits", messages.len());
        self.git(&["update-ref", "-m", &why, "HEAD", &new, &split.head])?;
        Ok(trf("The commit is split into {n}", &[("n", &messages.len().to_string())]))
    }
}

impl Split {
    fn paths(&self) -> impl Iterator<Item = &str> {
        self.files.iter().flat_map(|f| std::iter::once(f.path.as_str()).chain(f.old_path.as_deref()))
    }
}

fn paths_of(files: &[FileChange]) -> impl Iterator<Item = &str> {
    files.iter().flat_map(|f| std::iter::once(f.path.as_str()).chain(f.old_path.as_deref()))
}

/// A commit object. The author and the message are kept as bytes: they may be in another
/// encoding.
#[derive(Clone, Debug, PartialEq, Eq)]
struct RawCommit {
    tree: String,
    parent: Option<String>,
    author: Vec<u8>,
    encoding: Option<Vec<u8>>,
    signed: bool,
    message: Vec<u8>,
}

impl RawCommit {
    fn parse(bytes: &[u8]) -> Result<RawCommit> {
        let bad = || GitError("cannot read a commit".into());
        let end = bytes.windows(2).position(|w| w == b"\n\n").ok_or_else(bad)?;
        let head = || bytes[..end].split(|b| *b == b'\n');
        let field = |name: &str| head().find_map(|l| l.strip_prefix(name.as_bytes())?.strip_prefix(b" ")).map(<[u8]>::to_vec);
        let hash = |name: &str| field(name).and_then(|f| String::from_utf8(f).ok());
        Ok(RawCommit {
            tree: hash("tree").ok_or_else(bad)?,
            parent: hash("parent"),
            author: field("author").ok_or_else(bad)?,
            encoding: field("encoding"),
            signed: head().any(|l| l.starts_with(b"gpgsig")),
            message: bytes[end + 2..].to_vec(),
        })
    }

    fn bytes(&self, committer: &str) -> Vec<u8> {
        let mut out = format!("tree {}\n", self.tree).into_bytes();
        let mut line = |name: &str, value: &[u8]| {
            out.extend_from_slice(name.as_bytes());
            out.push(b' ');
            out.extend_from_slice(value);
            out.push(b'\n');
        };
        if let Some(p) = &self.parent {
            line("parent", p.as_bytes());
        }
        line("author", &self.author);
        line("committer", committer.as_bytes());
        if let Some(e) = &self.encoding {
            line("encoding", e);
        }
        out.push(b'\n');
        out.extend_from_slice(&self.message);
        out
    }
}
