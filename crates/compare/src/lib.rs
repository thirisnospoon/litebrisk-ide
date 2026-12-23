//! Comparing two folders: the files that are only on one side and the ones that differ, by
//! size and time first and by content where those do not decide. The listings can come from
//! anywhere: this crate reads local folders ([`scan`]), `deploy` those on a server.
//! Copying to the other side, with undo through Local History, is in [`transfer`].

pub mod transfer;

use i18n::tr;
use project::Structure;
use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    File,
    /// Listed only when it is empty: the files of the others stand for them.
    Dir,
    /// A link to a folder (never followed, so links in a circle do no harm), a link that leads
    /// nowhere or to another machine, by what it points to.
    Link(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub kind: Kind,
    pub size: u64,
    /// Milliseconds since the Unix epoch.
    pub mtime: i64,
}

/// The files of a folder by their path in it, with `/`.
pub type Listing = BTreeMap<String, Entry>;

/// How far a scan or a comparison is, and the way to stop it from another thread.
#[derive(Default)]
pub struct Progress {
    cancelled: AtomicBool,
    done: AtomicUsize,
}

impl Progress {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    pub fn step(&self) {
        self.done.fetch_add(1, Ordering::Relaxed);
    }

    /// The next stage of the same work counts from zero.
    pub fn restart(&self) {
        self.done.store(0, Ordering::Relaxed);
    }

    /// Files looked at so far.
    pub fn done(&self) -> usize {
        self.done.load(Ordering::Relaxed)
    }
}

/// What a comparison leaves out: version control and caches always; folders the IDE excludes
/// (`.venv`, `node_modules`, build output, the user's marks) unless told not to; and `patterns`.
#[derive(Clone, Default)]
pub struct Ignore {
    /// The folders whose surroundings decide whether a name is excluded: one of them is enough.
    bases: Vec<Base>,
    /// Globs (`*.log`, `media`, `docs/build`) of files and folders.
    patterns: Vec<String>,
    /// Where the compared folder is in the folder that the globs are for.
    prefix: String,
}

#[derive(Clone)]
struct Base {
    dir: PathBuf,
    /// The project `dir` is in, else `dir`.
    root: PathBuf,
    marks: Structure,
}

impl Ignore {
    /// The excluded folders of `dirs`; those in the project at `root` by its marks. The marks
    /// say nothing about a folder that is excluded itself: it was chosen all the same.
    pub fn excluded_in(dirs: &[&Path], root: &Path) -> Self {
        let bases = dirs
            .iter()
            .map(|d| match project::rel_path(root, d) {
                Some(rel) => {
                    let marks = Some(Structure::load(root)).filter(|m| !m.is_excluded(&rel)).unwrap_or_default();
                    Base { dir: d.to_path_buf(), root: root.to_path_buf(), marks }
                }
                None => Base { dir: d.to_path_buf(), root: d.to_path_buf(), marks: Structure::default() },
            })
            .collect();
        Self { bases, ..Self::default() }
    }

    /// Also what matches `patterns`, which are for a folder that has the compared one at
    /// `prefix` (`""` for itself).
    pub fn with_patterns(mut self, patterns: &[String], prefix: &str) -> Self {
        self.patterns = patterns.iter().map(|p| p.trim().trim_end_matches('/').to_string()).filter(|p| !p.is_empty()).collect();
        self.prefix = if prefix.is_empty() { String::new() } else { format!("{prefix}/") };
        self
    }

    /// Whether `rel` itself is left out (its folders are asked about before it).
    pub fn skips(&self, rel: &str, is_dir: bool) -> bool {
        let name = rel.rsplit('/').next().unwrap_or(rel);
        if project::is_hidden(name) {
            return true;
        }
        if !self.patterns.is_empty() {
            let rel = format!("{}{rel}", self.prefix);
            if self.patterns.iter().any(|p| project::editorconfig::glob_matches(p, &rel)) {
                return true;
            }
        }
        is_dir
            && self.bases.iter().any(|b| {
                let dir = b.dir.join(rel);
                project::is_excluded_dir(&dir, &b.root) || project::rel_path(&b.root, &dir).is_some_and(|r| b.marks.is_excluded(&r))
            })
    }

    /// Whether `rel` or a folder it is in is left out.
    pub fn skips_path(&self, rel: &str, is_dir: bool) -> bool {
        rel.match_indices('/').any(|(i, _)| self.skips(&rel[..i], true)) || self.skips(rel, is_dir)
    }
}

#[derive(Debug, Default)]
pub struct Scan {
    pub entries: Listing,
    /// Folders and files that could not be read, or whose names are not text.
    pub unreadable: Vec<String>,
}

pub fn mtime_ms(m: &std::fs::Metadata) -> i64 {
    m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as i64)
}

/// Lists the folder `root`; an error only when it cannot be read at all, or was cancelled.
pub fn scan(root: &Path, ignore: &Ignore, progress: &Progress) -> Result<Scan, String> {
    std::fs::read_dir(root).map_err(|e| format!("{}: {e}", root.display()))?;
    let mut out = Scan::default();
    let mut stack = vec![String::new()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(root.join(&dir)) else {
            out.unreadable.push(dir);
            continue;
        };
        let mut empty = true;
        for e in rd {
            if progress.is_cancelled() {
                return Err(tr("Cancelled").into());
            }
            empty = false;
            let Ok(e) = e else {
                out.unreadable.push(dir.clone());
                continue;
            };
            let name = e.file_name();
            let rel = |n: &str| if dir.is_empty() { n.to_string() } else { format!("{dir}/{n}") };
            let (Some(name), Ok(kind)) = (name.to_str(), e.file_type()) else {
                out.unreadable.push(rel(&name.to_string_lossy()));
                continue;
            };
            let rel = rel(name);
            if ignore.skips(&rel, kind.is_dir()) {
                continue;
            }
            if kind.is_dir() {
                stack.push(rel);
                continue;
            }
            progress.step();
            match entry(&e.path(), kind.is_symlink()) {
                Ok(entry) => drop(out.entries.insert(rel, entry)),
                Err(_) => out.unreadable.push(rel),
            }
        }
        if empty && !dir.is_empty() {
            out.entries.insert(dir, Entry { kind: Kind::Dir, size: 0, mtime: 0 });
        }
    }
    Ok(out)
}

fn entry(path: &Path, link: bool) -> std::io::Result<Entry> {
    if link {
        let to = std::fs::read_link(path)?;
        // Not even looked at when it leads to another machine (see `is_remote_path`).
        let file = !platform::fs::is_remote_path(&to) && std::fs::metadata(path).is_ok_and(|m| m.is_file());
        if !file {
            return Ok(Entry { kind: Kind::Link(to.to_string_lossy().replace('\\', "/")), size: 0, mtime: 0 });
        }
    }
    let m = std::fs::metadata(path)?;
    Ok(Entry { kind: Kind::File, size: m.len(), mtime: mtime_ms(&m) })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    LeftOnly,
    RightOnly,
    Different,
    Equal,
    /// The same but for its line ends (when those are ignored).
    EqualText,
    /// Size and time do not decide: the contents have to be read ([`Row::decide`]).
    Undecided,
    /// Its contents could not be read, and why.
    Unreadable(String),
}

#[derive(Clone, Debug)]
pub struct Row {
    pub path: String,
    /// Its path on the right where it differs in case only (on systems that ignore case).
    pub right_path: Option<String>,
    pub left: Option<Entry>,
    pub right: Option<Entry>,
    pub status: Status,
}

impl Row {
    pub fn on_right(&self) -> &str {
        self.right_path.as_deref().unwrap_or(&self.path)
    }

    pub fn is_file(&self) -> bool {
        [&self.left, &self.right].into_iter().flatten().all(|e| e.kind == Kind::File)
    }

    /// The outcome of comparing the contents.
    pub fn decide(&mut self, same: Result<Same, String>) {
        self.status = match same {
            Ok(Same::Exactly) => Status::Equal,
            Ok(Same::Text) => Status::EqualText,
            Ok(Same::No) => Status::Different,
            Err(e) => Status::Unreadable(e),
        };
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    /// Files that differ only in line ends are equal.
    pub ignore_line_ends: bool,
    /// One side knows times in whole seconds only.
    pub whole_seconds: bool,
    pub ignore_case: bool,
}

/// Pairs two listings. Rows whose contents have to be read come back as [`Status::Undecided`].
pub fn pair(left: Listing, mut right: Listing, o: Options) -> Vec<Row> {
    // What has no exact counterpart, by its name in lower case.
    let mut folded: HashMap<String, String> = HashMap::new();
    if o.ignore_case {
        folded.extend(right.keys().filter(|k| !left.contains_key(*k)).map(|k| (k.to_lowercase(), k.clone())));
    }
    let mut rows: Vec<Row> = Vec::with_capacity(left.len().max(right.len()));
    for (path, l) in left {
        let other = if right.contains_key(&path) { None } else { folded.remove(&path.to_lowercase()) };
        let r = right.remove(other.as_deref().unwrap_or(&path));
        let status = match &r {
            None => Status::LeftOnly,
            Some(r) => first_look(&l, r, o),
        };
        rows.push(Row { path, right_path: other, left: Some(l), right: r, status });
    }
    rows.extend(right.into_iter().map(|(path, r)| Row { path, right_path: None, left: None, right: Some(r), status: Status::RightOnly }));
    rows.sort_by(|a, b| a.path.cmp(&b.path));
    rows
}

fn first_look(l: &Entry, r: &Entry, o: Options) -> Status {
    if l.kind != Kind::File || r.kind != Kind::File {
        return if l.kind == r.kind { Status::Equal } else { Status::Different };
    }
    if l.size != r.size {
        // A CR at every byte at most: more than that is no difference of line ends.
        let may_be_text = o.ignore_line_ends && l.size.max(r.size) <= l.size.min(r.size).saturating_mul(2);
        return if may_be_text { Status::Undecided } else { Status::Different };
    }
    let unit = if o.whole_seconds { 1000 } else { 1 };
    if l.mtime.div_euclid(unit) == r.mtime.div_euclid(unit) {
        Status::Equal
    } else {
        Status::Undecided
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Same {
    Exactly,
    /// But for the line ends.
    Text,
    No,
}

/// Decides the undecided rows of two local folders; false when it was cancelled.
pub fn decide_local(rows: &mut [Row], left: &Path, right: &Path, o: Options, progress: &Progress) -> bool {
    for r in rows.iter_mut().filter(|r| r.status == Status::Undecided) {
        if progress.is_cancelled() {
            return false;
        }
        let (a, b) = (left.join(&r.path), right.join(r.on_right()));
        let same = std::fs::File::open(a)
            .and_then(|a| same_content(a, std::fs::File::open(b)?, o.ignore_line_ends, &|| progress.is_cancelled()))
            .map_err(|e| e.to_string());
        if progress.is_cancelled() {
            return false;
        }
        r.decide(same);
        progress.step();
    }
    true
}

const CHUNK: usize = 64 * 1024;
/// A NUL this near the start makes a file binary, as Git decides it.
const TEXT_PROBE: usize = 8000;

/// Compares two contents. Line ends are looked through in text only: in a binary file a CR is
/// data. `stop` is asked between pieces.
pub fn same_content(mut a: impl Read, mut b: impl Read, ignore_line_ends: bool, stop: &dyn Fn() -> bool) -> std::io::Result<Same> {
    let (mut x, mut y) = (Side::new(), Side::new());
    let (mut exact, mut first, mut text) = (true, true, ignore_line_ends);
    loop {
        if stop() {
            return Err(std::io::Error::new(std::io::ErrorKind::Interrupted, tr("Cancelled")));
        }
        let (n, m) = (x.fill(&mut a)?, y.fill(&mut b)?);
        exact = exact && x.raw[..n] == y.raw[..m];
        if std::mem::take(&mut first) {
            let binary = |s: &[u8]| s[..s.len().min(TEXT_PROBE)].contains(&0);
            text = text && !binary(&x.raw[..n]) && !binary(&y.raw[..m]);
        }
        if !exact && !text {
            return Ok(Same::No);
        }
        if text {
            x.normalize(n);
            y.normalize(m);
            let k = x.text.len().min(y.text.len());
            if x.text[..k] != y.text[..k] {
                return Ok(Same::No);
            }
            x.text.drain(..k);
            y.text.drain(..k);
        }
        if n == 0 && m == 0 {
            return Ok(match exact {
                true => Same::Exactly,
                false if x.text.is_empty() && y.text.is_empty() => Same::Text,
                false => Same::No,
            });
        }
    }
}

/// One side of [`same_content`]: the piece read last, and its text with LF ends not yet
/// matched with the other side's.
struct Side {
    raw: Vec<u8>,
    text: Vec<u8>,
    /// The last piece ended with a CR: whether it belongs to a CRLF is seen in the next.
    cr: bool,
}

impl Side {
    fn new() -> Self {
        Self { raw: vec![0; CHUNK], text: Vec::new(), cr: false }
    }

    /// Reads a whole piece, so that both sides stay in step; less only at the end.
    fn fill(&mut self, r: &mut impl Read) -> std::io::Result<usize> {
        let mut n = 0;
        while n < CHUNK {
            match r.read(&mut self.raw[n..]) {
                Ok(0) => break,
                Ok(k) => n += k,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(n)
    }

    fn normalize(&mut self, n: usize) {
        for &b in &self.raw[..n] {
            if std::mem::take(&mut self.cr) && b != b'\n' {
                self.text.push(b'\r');
            }
            if b == b'\r' {
                self.cr = true;
            } else {
                self.text.push(b);
            }
        }
        if n == 0 && std::mem::take(&mut self.cr) {
            self.text.push(b'\r');
        }
    }
}

#[cfg(test)]
mod tests;
