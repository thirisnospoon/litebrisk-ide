//! The moments of a file's past for the history slider, from Local History and Git together,
//! and their texts: what is loaded next, and what is let go when it takes too much memory.

use git::{FileVersion, LineChange, Repo};
use history::Revision;
use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use syntax::Highlight;
use text::encoding::{self, Decoded};

/// Commits looked at, at most.
pub const MAX_COMMITS: usize = 1000;
/// Larger contents are not shown, as in the editor.
const MAX_BYTES: u64 = 32 << 20;
/// Larger texts are shown without colors: finding them takes too long for every version.
const MAX_COLORED: usize = 1 << 20;
/// What the loaded versions may take.
const MEMORY: usize = 96 << 20;
/// Versions one load brings, at most.
const BATCH: usize = 8;

#[derive(Clone, Debug)]
pub enum Source {
    Local(Revision),
    Commit(FileVersion),
    /// The text in the editor.
    Now,
}

#[derive(Clone, Debug)]
pub struct Moment {
    /// Milliseconds since 1970, UTC.
    pub at: i64,
    pub source: Source,
}

/// The moments, oldest first; the last one is now. `revisions` and `commits` come newest first.
/// Commits keep Git's order, whatever their clocks said.
pub fn moments(revisions: Vec<Revision>, commits: Vec<FileVersion>, now: i64) -> Vec<Moment> {
    let mut bound = now;
    let mut all: Vec<(i64, Moment)> = commits
        .into_iter()
        .map(|c| {
            let at = c.commit.time.saturating_mul(1000);
            bound = bound.min(at);
            (bound, Moment { at, source: Source::Commit(c) })
        })
        .chain(revisions.into_iter().map(|r| (r.at as i64, Moment { at: r.at as i64, source: Source::Local(r) })))
        .collect();
    // Newest first here, and stable: of two commits of one second the newer stays first.
    all.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    let past = all.into_iter().rev().map(|(_, m)| m);
    past.chain([Moment { at: now, source: Source::Now }]).collect()
}

/// A version's text, ready to be drawn.
#[derive(Debug, Default, PartialEq)]
pub struct Text {
    text: String,
    /// Where each line begins.
    starts: Vec<u32>,
    colors: Vec<(Range<u32>, Highlight)>,
    /// It has a private key, so all of one is hidden.
    pub pem: bool,
    /// The line that makes the text as wide as it is.
    pub longest: usize,
}

impl Text {
    pub fn new(text: String, lang: Option<syntax::Lang>) -> Self {
        let starts = std::iter::once(0).chain(text.bytes().enumerate().filter(|b| b.1 == b'\n').map(|(i, _)| i as u32 + 1)).collect();
        let colors = match lang {
            Some(l) if text.len() <= MAX_COLORED => {
                let mut t = syntax::SyntaxTree::new(l);
                t.parse(&text);
                t.highlights(&text, 0..text.len()).into_iter().map(|s| (s.range.start as u32..s.range.end as u32, s.kind)).collect()
            }
            _ => Vec::new(),
        };
        let pem = text.contains("PRIVATE KEY-----");
        let mut t = Self { text, starts, colors, pem, longest: 0 };
        t.longest = (0..t.lines()).max_by_key(|i| t.range(*i).len()).unwrap_or(0);
        t
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    pub fn lines(&self) -> usize {
        self.starts.len()
    }

    fn range(&self, i: usize) -> Range<usize> {
        let at = |i: usize| self.starts.get(i).map_or(self.text.len(), |s| *s as usize);
        let (start, end) = (at(i), at(i + 1));
        start..end - usize::from(i + 1 < self.starts.len())
    }

    /// A line without its end, and its colors in it.
    pub fn line(&self, i: usize) -> (&str, Vec<(Range<usize>, Highlight)>) {
        let r = self.range(i);
        let first = self.colors.partition_point(|c| c.0.end as usize <= r.start);
        let colors = self.colors[first..]
            .iter()
            .take_while(|c| (c.0.start as usize) < r.end)
            .map(|(c, kind)| ((c.start as usize).max(r.start) - r.start..(c.end as usize).min(r.end) - r.start, *kind))
            .collect();
        (&self.text[r], colors)
    }

    fn bytes(&self) -> usize {
        self.text.len() + self.starts.len() * 4 + self.colors.len() * std::mem::size_of::<(Range<u32>, Highlight)>()
    }

    /// The line of `to` where `line` of this text is, for the view to stay in place: the same
    /// distance from the start or from the end of the texts, by what they have in common.
    pub fn line_in(&self, to: &Text, line: usize) -> usize {
        let same_start = self.text.bytes().zip(to.text.bytes()).take_while(|(a, b)| a == b).count();
        if self.range(line).end <= same_start {
            return line;
        }
        let same_end = self.text.bytes().rev().zip(to.text.bytes().rev()).take_while(|(a, b)| a == b).count();
        if self.range(line).start + same_end >= self.text.len() {
            return (line + to.lines()).saturating_sub(self.lines()).min(to.lines() - 1);
        }
        line.min(to.lines() - 1)
    }
}

/// A moment's contents.
#[derive(Clone, Debug)]
pub enum Version {
    Text(Arc<Text>),
    /// Why there is no text to show.
    None(String),
}

impl Version {
    fn from_bytes(bytes: &[u8], lang: Option<syntax::Lang>) -> Self {
        match encoding::decode(bytes, encoding::system_legacy()) {
            Decoded::Text { text, .. } => Version::Text(Arc::new(Text::new(text.replace("\r\n", "\n"), lang))),
            Decoded::Binary => Version::None(i18n::tr("Binary file: not shown as text").into()),
        }
    }

    pub fn text(&self) -> Option<&Arc<Text>> {
        match self {
            Version::Text(t) => Some(t),
            Version::None(_) => None,
        }
    }
}

/// What one load found.
pub enum Loaded {
    Version(usize, Version),
    /// What changed in a moment since the one before it.
    Changes(usize, Vec<LineChange>),
}

/// The loaded part of a timeline.
#[derive(Default)]
pub struct Store {
    versions: Vec<Option<Version>>,
    changes: Vec<Option<Vec<LineChange>>>,
    /// The memory of the largest version so far: the guess for one not loaded yet.
    largest: usize,
}

fn cost(v: &Version) -> usize {
    v.text().map_or(0, |t| t.bytes())
}

impl Store {
    pub fn new(len: usize) -> Self {
        Self { versions: vec![None; len], changes: vec![None; len], largest: 0 }
    }

    pub fn version(&self, i: usize) -> Option<&Version> {
        self.versions.get(i)?.as_ref()
    }

    pub fn changes(&self, i: usize) -> Option<&[LineChange]> {
        self.changes.get(i)?.as_deref()
    }

    /// Keeps what was loaded; far from `at` goes what is too much for the memory.
    pub fn put(&mut self, loaded: Loaded, at: usize) {
        match loaded {
            Loaded::Changes(i, c) => {
                if let Some(slot) = self.changes.get_mut(i) {
                    *slot = Some(c);
                }
            }
            Loaded::Version(i, v) => {
                self.largest = self.largest.max(cost(&v));
                if let Some(slot) = self.versions.get_mut(i) {
                    *slot = Some(v);
                }
                while self.used() > MEMORY {
                    let Some(far) = self.farthest(at).filter(|f| f.abs_diff(at) > 1) else { break };
                    self.versions[far] = None;
                }
            }
        }
    }

    fn used(&self) -> usize {
        self.versions.iter().flatten().map(cost).sum()
    }

    fn loaded(&self) -> impl Iterator<Item = usize> + '_ {
        self.versions.iter().enumerate().filter(|v| v.1.is_some()).map(|v| v.0)
    }

    fn farthest(&self, at: usize) -> Option<usize> {
        self.loaded().filter(|i| self.version(*i).is_some_and(|v| cost(v) > 0)).max_by_key(|i| i.abs_diff(at))
    }

    /// The loaded version nearest to `at`; of two, the older one.
    pub fn nearest(&self, at: usize) -> Option<usize> {
        self.loaded().min_by_key(|i| i.abs_diff(at))
    }

    /// What to load next around `at`, the nearest first. Empty when all that fits is there.
    pub fn wanted(&self, at: usize) -> Vec<usize> {
        let mut missing: Vec<usize> = (0..self.versions.len()).filter(|i| self.versions[*i].is_none()).collect();
        missing.sort_by_key(|i| i.abs_diff(at));
        let free = MEMORY.saturating_sub(self.used()) / self.largest.max(1);
        // Beyond the free memory only what is nearer than something that is loaded.
        let far = self.farthest(at).map_or(0, |f| f.abs_diff(at));
        missing.into_iter().enumerate().take(BATCH).take_while(|(n, i)| *n < free || i.abs_diff(at) < 2 || i.abs_diff(at) < far).map(|m| m.1).collect()
    }
}

/// Loads `wanted`, handing over each as soon as it is there, with its changes and those of the
/// moment after it when the neighbor is known. `known` has the loaded versions beside them.
pub fn load(wanted: &[(usize, Source)], mut known: Vec<(usize, Version)>, repo: Option<&Repo>, lang: Option<syntax::Lang>, cancel: &AtomicBool, send: &mut dyn FnMut(Loaded)) {
    let mut done = |i: usize, v: Version, send: &mut dyn FnMut(Loaded)| {
        send(Loaded::Version(i, v.clone()));
        for older in [i.checked_sub(1), Some(i)].into_iter().flatten() {
            let get = |i: usize| known.iter().find(|k| k.0 == i).map(|k| &k.1);
            let (a, b) = if older == i { (Some(&v), get(i + 1)) } else { (get(older), Some(&v)) };
            if let (Some(a), Some(b)) = (a.and_then(Version::text), b.and_then(Version::text)) {
                send(Loaded::Changes(older + 1, git::line_changes(a.as_str(), b.as_str())));
            }
        }
        known.push((i, v));
    };
    let mut blobs = Vec::new();
    for (i, source) in wanted {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        match source {
            Source::Local(r) => done(*i, r.text().map_or_else(Version::None, |t| Version::Text(Arc::new(Text::new(t.replace("\r\n", "\n"), lang)))), send),
            Source::Commit(c) => blobs.push((*i, c.blob.as_str())),
            Source::Now => {}
        }
    }
    let (Some(repo), false) = (repo, blobs.is_empty()) else { return };
    let names: Vec<&str> = blobs.iter().map(|b| b.1).collect();
    let mut left = blobs.iter().map(|b| b.0);
    let read = repo.blobs(&names, MAX_BYTES, cancel, &mut |_, bytes| {
        let Some(i) = left.next() else { return };
        let v = bytes.map_or_else(|| Version::None(i18n::tr("This version is too large to show, or missing from the repository").into()), |b| Version::from_bytes(&b, lang));
        done(i, v, send);
    });
    if let Err(e) = read {
        // Not asked for again and again.
        left.for_each(|i| send(Loaded::Version(i, Version::None(e.to_string()))));
    }
}

/// The moments of the file at `path`, and why Git had none to add, if it should have.
pub fn read(path: &Path, repo: Option<&Repo>, cancel: &AtomicBool) -> (Vec<Moment>, Option<String>) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
    let (commits, error) = match repo.and_then(|r| Some((r, r.rel(path)?))) {
        None => (Vec::new(), None),
        Some((repo, rel)) => match repo.file_versions(&rel, MAX_COMMITS, cancel) {
            Ok(v) => (v, None),
            // A repository without a commit is not an error.
            Err(e) if e.0.contains("ambiguous argument 'HEAD'") || e.0.contains("bad revision 'HEAD'") => (Vec::new(), None),
            Err(e) => (Vec::new(), Some(e.0)),
        },
    };
    (moments(history::revisions(path), commits, now), error)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Text {
        Text::new(s.into(), None)
    }

    /// A version that takes this much memory, by its line table.
    fn sized(kb: usize) -> Version {
        Version::Text(Arc::new(Text { starts: vec![0; kb << 8], ..Text::default() }))
    }

    fn commit(time: i64, subject: &str) -> FileVersion {
        let commit = git::Commit { hash: subject.into(), parents: Vec::new(), author: String::new(), email: String::new(), time, refs: Vec::new(), subject: subject.into() };
        FileVersion { commit, path: "a".into(), blob: String::new() }
    }

    #[test]
    fn commits_keep_their_order_whatever_their_clocks_say() {
        // Newest first: the middle one was made on a computer whose clock is ahead.
        let m = moments(Vec::new(), vec![commit(300, "c"), commit(9_999_999, "b"), commit(100, "a2"), commit(100, "a1")], 400_000);
        let names: Vec<&str> = m.iter().map(|m| if let Source::Commit(c) = &m.source { c.commit.subject.as_str() } else { "now" }).collect();
        assert_eq!(names, ["a1", "a2", "b", "c", "now"]);
        assert_eq!(moments(Vec::new(), Vec::new(), 5).len(), 1);
    }

    #[test]
    fn lines_and_colors() {
        let t = Text::new("def f():\n    return 'ї'\n".into(), Some(syntax::Lang::Python));
        assert_eq!((t.lines(), t.line(1).0, t.line(2).0), (3, "    return 'ї'", ""));
        let (line, colors) = t.line(1);
        assert!(colors.iter().any(|(r, _)| &line[r.clone()] == "return"), "{colors:?}");
        assert_eq!(text("").lines(), 1);
        assert_eq!(text("").line(0).0, "");
        assert_eq!(text("a\n\nb").line(1).0, "");
    }

    #[test]
    fn the_view_stays_at_its_line() {
        let (a, b) = (text("1\n2\n3\n4\n5\n"), text("1\n2\nnew\nnew\n3\n4\n5\n"));
        assert_eq!((a.line_in(&b, 0), a.line_in(&b, 3), b.line_in(&a, 5)), (0, 5, 3));
        assert_eq!(a.line_in(&text(""), 4), 0);
        assert_eq!(text("").line_in(&a, 0), 0);
        assert_eq!(text("x\ny\nz").line_in(&text("q"), 2), 0);
    }

    #[test]
    fn nearest_versions_come_first() {
        let mut s = Store::new(20);
        assert_eq!(s.nearest(5), None);
        assert_eq!(s.wanted(10), [10, 9, 11, 8, 12, 7, 13, 6]);
        assert_eq!(s.wanted(19)[..3], [19, 18, 17]);
        s.put(Loaded::Version(9, sized(1)), 10);
        s.put(Loaded::Version(11, sized(1)), 10);
        assert_eq!(s.nearest(10), Some(9));
        for i in 0..20 {
            s.put(Loaded::Version(i, Version::None(String::new())), 10);
        }
        assert!(s.wanted(3).is_empty());
    }

    /// Loading ends: what does not fit is not loaded and dropped over and over.
    #[test]
    fn memory_is_limited_and_loading_ends() {
        for kb in [100, 5_000, 40_000] {
            let mut s = Store::new(300);
            for at in [299, 0, 150] {
                let mut loads = 0;
                loop {
                    let w = s.wanted(at);
                    if w.is_empty() {
                        break;
                    }
                    loads += w.len();
                    assert!(loads <= 2000, "{kb} KB at {at}: does not end");
                    w.into_iter().for_each(|i| s.put(Loaded::Version(i, sized(kb)), at));
                }
                assert!([at.saturating_sub(1), at].iter().all(|i| s.version(*i).is_some()), "{kb} KB at {at}");
                assert!(s.used() <= MEMORY.max(4 * (kb << 10)), "{kb} KB: {}", s.used());
            }
        }
    }

    #[test]
    fn versions_and_their_changes_are_loaded() {
        let dir = std::env::temp_dir().join(format!("litebrisk-slider-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sh = |args: &[&str]| {
            let id = ["-c", "user.name=T", "-c", "user.email=t@example.com", "-c", "core.autocrlf=false"];
            assert!(std::process::Command::new("git").arg("-C").arg(&dir).args(id).args(args).output().unwrap().status.success(), "{args:?}");
        };
        let file = dir.join("файл.txt");
        let go = AtomicBool::new(false);
        sh(&["init", "-q"]);
        let repo = Repo::discover(&dir).unwrap();
        assert!(read(&file, Some(&repo), &go).1.is_none(), "no commit yet is not an error");
        for (n, bytes) in [&b"one\r\ntwo\r\n"[..], b"one\ntwo\nthree\n", b"a\0\0b", "\u{feff}один\n".as_bytes()].iter().enumerate() {
            std::fs::write(&file, bytes).unwrap();
            sh(&["add", "-A"]);
            sh(&["commit", "-q", "-m", &n.to_string()]);
        }
        let (m, error) = read(&file, Some(&repo), &go);
        assert_eq!((m.len(), error), (5, None));
        let wanted: Vec<(usize, Source)> = [3, 1, 0, 2].iter().map(|i| (*i, m[*i].source.clone())).collect();
        let mut s = Store::new(5);
        s.put(Loaded::Version(4, Version::Text(Arc::new(text("один\nдва\n")))), 4);
        load(&wanted, vec![(4, s.version(4).unwrap().clone())], Some(&repo), None, &go, &mut |l| s.put(l, 4));
        assert_eq!(s.version(0).and_then(Version::text).unwrap().as_str(), "one\ntwo\n");
        assert_eq!(s.changes(1).unwrap().iter().map(|c| (c.lines.start, c.lines.end)).collect::<Vec<_>>(), [(2, 3)]);
        assert!(s.version(2).unwrap().text().is_none() && s.changes(2).is_none() && s.changes(3).is_none());
        assert_eq!(s.changes(4).unwrap().len(), 1);
        // Stopped: nothing more comes.
        go.store(true, Ordering::Relaxed);
        load(&wanted, Vec::new(), Some(&repo), None, &go, &mut |_| panic!("cancelled"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
