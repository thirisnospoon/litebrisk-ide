//! Replace All in Files: what the user left ticked, in the matches shown and no others; open
//! files through their editors, the rest in the background. One Undo takes it back in all of
//! them.

use super::*;
use search::replace::{undo, Change, Place};
use std::collections::BTreeMap;
use std::hash::{BuildHasher as _, RandomState};

/// A file to change: its path, the name to report, and its matches as they were shown, with
/// whether each is ticked.
pub(super) struct Shown {
    path: PathBuf,
    name: String,
    shown: Vec<(Place, bool)>,
}

/// A file without an editor to change; `index` is its place among all the files.
struct Target {
    index: usize,
    path: PathBuf,
    name: String,
}

/// What a replacement makes of one file's text.
#[derive(Default)]
pub(in crate::workspace) struct Rewritten {
    /// None when it stays as it is.
    pub text: Option<String>,
    /// How to take `text` back.
    pub changes: Vec<Change>,
    pub occurrences: usize,
    /// It is not the text the matches were found in.
    pub stale: bool,
    /// Matches left alone, each by its reason.
    pub left: Vec<&'static str>,
}

impl Rewritten {
    fn of_query(q: &Query, with: &str, text: &str, shown: &[(Place, bool)]) -> Rewritten {
        match q.replace_shown(text, with, shown) {
            Some((new, changes)) => Rewritten { text: Some(new), occurrences: changes.len(), changes, ..Default::default() },
            None => Rewritten { stale: true, ..Default::default() },
        }
    }
}

/// What a replacement did to one file, to take it back.
#[derive(Debug, PartialEq)]
struct Done {
    path: PathBuf,
    name: String,
    changes: Vec<Change>,
    /// The hash of the text it left; the file is taken back only while it has that text.
    left: u64,
}

/// The last Replace All in Files.
pub(super) struct LastReplace {
    hasher: RandomState,
    files: Vec<Done>,
}

/// What Replace All in Files did.
#[derive(Debug, Default, PartialEq)]
pub(in crate::workspace) struct ReplaceOutcome {
    occurrences: usize,
    files: usize,
    /// Files that could not be read or written (or, open in an editor, saved).
    failed: Vec<String>,
    /// Files left alone because the replace was cancelled first.
    skipped: usize,
    /// Files that are not as they were shown, or changed (by a save in an editor, or another
    /// program) between the read and the write: left as they are, not overwritten.
    pub(in crate::workspace) changed: Vec<String>,
    /// Matches a replacement by structure leaves alone, by the reason.
    left: BTreeMap<&'static str, usize>,
    /// How to take it back.
    done: Vec<Done>,
}

impl ReplaceOutcome {
    fn add(&mut self, o: ReplaceOutcome) {
        self.occurrences += o.occurrences;
        self.files += o.files;
        self.failed.extend(o.failed);
        self.skipped += o.skipped;
        self.changed.extend(o.changed);
        self.done.extend(o.done);
        for (why, n) in o.left {
            *self.left.entry(why).or_default() += n;
        }
    }

    pub(in crate::workspace) fn leave(&mut self, reasons: Vec<&'static str>) {
        for why in reasons {
            *self.left.entry(why).or_default() += 1;
        }
    }

    /// The summary, and whether it reports a problem.
    pub(in crate::workspace) fn message(&self) -> (String, bool) {
        let files = files_text;
        let occurrences = if self.occurrences == 1 { tr("1 occurrence").to_string() } else { trf("{n} occurrences", &[("n", &self.occurrences.to_string())]) };
        let mut msg = trf("Replaced {occurrences} in {files}", &[("occurrences", &occurrences), ("files", &files(self.files))]);
        if self.skipped > 0 {
            msg.push_str(&trf("; cancelled, {files} left unchanged", &[("files", &files(self.skipped))]));
        }
        if !self.failed.is_empty() {
            msg.push_str(&trf("; could not change: {files}", &[("files", &some_names(&self.failed))]));
        }
        if !self.changed.is_empty() {
            msg.push_str(&trf("; changed meanwhile, left alone: {files}", &[("files", &some_names(&self.changed))]));
        }
        for (why, n) in &self.left {
            msg.push_str(&trf("; {matches} left alone: {why}", &[("matches", &matches_text(*n, false)), ("why", tr(why))]));
        }
        (msg, !self.left.is_empty() || self.skipped > 0 || !self.failed.is_empty() || !self.changed.is_empty())
    }
}

/// Changes each file of `targets`, reading and writing it directly. `before` keeps a file's old text (in Local History) before it is written.
/// Checks `cancel` between files and counts the files handled in `done`. A file whose matches
/// are not the ones shown is not written, nor one whose time or size changed after it was
/// read (an editor saved it meanwhile): the replacement would undo that save.
fn replace_in_files(
    targets: &[Target],
    change: impl Fn(usize, &str) -> Rewritten,
    cancel: &AtomicBool,
    done: &AtomicUsize,
    hasher: &RandomState,
    before: impl Fn(&Path, &str),
) -> ReplaceOutcome {
    let mut out = ReplaceOutcome::default();
    for (i, t) in targets.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            out.skipped = targets.len() - i;
            break;
        }
        let read_at = file_stamp(&t.path);
        match search::read_text(&t.path) {
            Some(text) => {
                let new = change(t.index, &text);
                out.leave(new.left);
                if new.stale {
                    out.changed.push(t.name.clone());
                } else if let Some(made) = new.text {
                    before(&t.path, &text);
                    if read_at.is_none() || file_stamp(&t.path) != read_at {
                        out.changed.push(t.name.clone());
                    } else if crate::editor::write_atomic(&t.path, made.as_bytes()).is_ok() {
                        out.occurrences += new.occurrences;
                        out.files += 1;
                        out.done.push(Done { path: t.path.clone(), name: t.name.clone(), changes: new.changes, left: hasher.hash_one(&made) });
                    } else {
                        out.failed.push(t.name.clone());
                    }
                }
            }
            // It had matches when searched: since gone, or no longer text.
            None => out.failed.push(t.name.clone()),
        }
        done.fetch_add(1, Ordering::Relaxed);
    }
    out
}

/// Takes `files` back on disk: (files restored, names of those that are not as they were left).
fn undo_in_files(files: &[Done], hasher: &RandomState) -> (Vec<PathBuf>, Vec<String>) {
    let (mut restored, mut other) = (Vec::new(), Vec::new());
    for d in files {
        let text = search::read_text(&d.path).filter(|t| hasher.hash_one(t) == d.left);
        match text.and_then(|t| undo(&t, &d.changes)).map(|old| crate::editor::write_atomic(&d.path, old.as_bytes())) {
            Some(Ok(())) => restored.push(d.path.clone()),
            _ => other.push(d.name.clone()),
        }
    }
    (restored, other)
}

/// A file's modification time and size.
fn file_stamp(p: &Path) -> Option<(std::time::SystemTime, u64)> {
    let m = std::fs::metadata(p).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// The first names of `files`, and how many more there are.
pub(super) fn some_names(files: &[String]) -> String {
    const SHOWN: usize = 5;
    let mut names = files.iter().take(SHOWN).cloned().collect::<Vec<_>>().join(", ");
    if files.len() > SHOWN {
        names.push_str(&trf(" and {n} more", &[("n", &(files.len() - SHOWN).to_string())]));
    }
    names
}

impl Find {
    /// How many matches are ticked, in how many files.
    pub(super) fn ticked(&self) -> (usize, usize) {
        let ticked = self.results.matches.iter().enumerate().filter(|(i, _)| !self.unticked.contains(i));
        let (mut n, mut files, mut last) = (0, 0, None);
        for (_, m) in ticked {
            n += 1;
            files += usize::from(last != Some(m.file));
            last = Some(m.file);
        }
        (n, files)
    }

    /// Ticks or unticks the match `i`, or all of its file.
    pub(super) fn toggle_tick(&mut self, i: usize, whole_file: bool) {
        let Some(m) = self.results.matches.get(i) else { return };
        let on = self.unticked.contains(&i);
        let which: Vec<usize> = if whole_file {
            (0..self.results.matches.len()).filter(|&j| self.results.matches[j].file == m.file).collect()
        } else {
            vec![i]
        };
        for j in which {
            if on {
                self.unticked.remove(&j);
            } else {
                self.unticked.insert(j);
            }
        }
        self.confirm_replace = false;
    }

    /// The matches shown, by file, without the files that have none ticked.
    fn targets(&self, files: &FileList) -> Vec<Shown> {
        let mut v: Vec<(usize, Shown)> = Vec::new();
        for (i, m) in self.results.matches.iter().enumerate() {
            if v.last().is_none_or(|(f, _)| *f != m.file) {
                let name = files.files[m.file].clone();
                v.push((m.file, Shown { path: files.root.join(&name), name, shown: Vec::new() }));
            }
            if let Some((_, t)) = v.last_mut() {
                t.shown.push(((m.line, m.col.start), !self.unticked.contains(&i)));
            }
        }
        v.into_iter().map(|(_, t)| t).filter(|t| t.shown.iter().any(|(_, take)| *take)).collect()
    }
}

impl Workspace {
    pub(super) fn replace_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let f = &self.find;
        let (Some(files), Some(q)) = (f.files.clone(), f.query.clone()) else { return };
        // The matches of the query before: those of the one typed are on their way.
        if f.searching || f.results.matches.is_empty() {
            return;
        }
        if f.results.truncated {
            return self.show_toast(trf("More than {n} matches: narrow the search before replacing", &[("n", &LIMIT.to_string())]), true, cx);
        }
        let targets = f.targets(&files);
        if targets.is_empty() {
            return self.show_toast(tr("Nothing is ticked").into(), true, cx);
        }
        if !f.confirm_replace {
            self.find.confirm_replace = true;
            cx.notify();
            return;
        }
        if self.find.replacing.is_some() {
            return self.show_toast(tr("Replace All is still running: wait for it, or cancel it in the status bar").into(), true, cx);
        }
        let with = f.replace.clone();
        let (shown, files): (Vec<_>, Vec<_>) = targets.into_iter().map(|t| (t.shown, (t.path, t.name))).unzip();
        self.find.open = false;
        self.focus_editor(window, cx);
        self.replace_everywhere(files, move |i, text| Rewritten::of_query(&q, &with, text, &shown[i]), |_, _, _| {}, window, cx);
    }

    /// Changes `files` (path, name to report; `change` gets the file's index and its text): the
    /// open ones through their editors, the rest in the background, with the progress in the
    /// status bar. `then` runs when all is written. One Undo takes it back.
    pub(in crate::workspace) fn replace_everywhere(
        &mut self,
        files: Vec<(PathBuf, String)>,
        change: impl Fn(usize, &str) -> Rewritten + Send + 'static,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let hasher = RandomState::new();
        let mut out = ReplaceOutcome::default();
        // Open documents are changed through the editor, on this thread, so the replacement
        // can be undone; there are few of them. The rest is read and written in the background.
        let open_editors = self.file_editors(cx);
        let mut closed = Vec::new();
        for (index, (path, name)) in files.into_iter().enumerate() {
            let Some(ed) = open_editors.iter().find(|e| e.read(cx).path.as_deref() == Some(path.as_path())) else {
                closed.push(Target { index, path, name });
                continue;
            };
            ed.update(cx, |e, cx| {
                let new = change(index, &e.buffer.text());
                out.leave(new.left);
                if new.stale {
                    out.changed.push(name);
                    return;
                }
                let Some(text) = new.text else { return };
                e.buffer.set_text(&text);
                cx.notify();
                // Not written (changed on disk, or an error): the edit stays in the editor, and
                // the file is reported rather than counted as done.
                if matches!(e.save(), Ok(true)) {
                    out.occurrences += new.occurrences;
                    out.files += 1;
                } else {
                    out.failed.push(name.clone());
                }
                out.done.push(Done { path, name, changes: new.changes, left: hasher.hash_one(e.buffer.text()) });
            });
        }
        if closed.is_empty() {
            self.replace_finished(out, hasher, cx);
            return then(self, window, cx);
        }
        let job = Replacing { done: Arc::new(AtomicUsize::new(0)), total: closed.len(), cancel: Arc::new(AtomicBool::new(false)) };
        let (done, cancel) = (job.done.clone(), job.cancel.clone());
        self.find.replacing = Some(job);
        self.status = tr("Replacing in files…").into();
        let bg = cx.background_executor().clone();
        let work = bg.spawn(async move {
            // Closed files have no undo of their own: Local History keeps the old text too.
            let bg_out = replace_in_files(&closed, change, &cancel, &done, &hasher, |p, t| history::record(p, t, history::Label::BeforeRefactor));
            out.add(bg_out);
            (out, hasher)
        });
        cx.spawn_in(window, async move |this, cx| {
            // Progress in the status bar while the files are written.
            let mut work = std::pin::pin!(work);
            loop {
                let tick = bg.timer(Duration::from_millis(150));
                match futures::future::select(work.as_mut(), std::pin::pin!(tick)).await {
                    futures::future::Either::Left(((out, hasher), _)) => {
                        let _ = this.update_in(cx, |this, window, cx| {
                            this.find.replacing = None;
                            this.replace_finished(out, hasher, cx);
                            then(this, window, cx);
                        });
                        return;
                    }
                    futures::future::Either::Right(_) => {
                        if this.update(cx, |_, cx| cx.notify()).is_err() {
                            return;
                        }
                    }
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn replace_finished(&mut self, mut out: ReplaceOutcome, hasher: RandomState, cx: &mut Context<Self>) {
        let (msg, error) = out.message();
        if !out.done.is_empty() {
            self.find.last_replace = Some(LastReplace { hasher, files: std::mem::take(&mut out.done) });
        }
        self.status = msg.clone();
        self.show_toast(msg, error, cx);
        self.refresh_git(cx);
        self.schedule_search(cx);
        cx.notify();
    }

    /// Ctrl+Z in a file as the last Replace All in Files left it: that is undone, in all files.
    pub(in crate::workspace) fn undo_replace_here(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(ed) = self.focused_editor(window, cx).or_else(|| self.active_editor().cloned()) else { return false };
        let here = self.find.last_replace.as_ref().is_some_and(|l| {
            let e = ed.read(cx);
            l.files.iter().any(|d| e.path.as_ref() == Some(&d.path) && (l.hasher.hash_one(e.buffer.text()) == d.left || l.hasher.hash_one(e.buffer.text_for_save()) == d.left))
        });
        if here {
            self.undo_replace_in_files(cx);
        }
        here
    }

    pub(in crate::workspace) fn can_undo_replace(&self) -> bool {
        self.find.last_replace.is_some() && self.find.replacing.is_none()
    }

    /// Takes the last Replace All in Files back. A file that was changed since stays as it is
    /// and is named.
    pub(in crate::workspace) fn undo_replace_in_files(&mut self, cx: &mut Context<Self>) {
        if !self.can_undo_replace() {
            return;
        }
        let Some(LastReplace { hasher, files }) = self.find.last_replace.take() else { return };
        let open = self.file_editors(cx);
        let (mut closed, mut other, mut restored) = (Vec::new(), Vec::new(), 0);
        for d in files {
            let Some(ed) = open.iter().find(|e| e.read(cx).path.as_ref() == Some(&d.path)) else {
                closed.push(d);
                continue;
            };
            // The changes count bytes of the text they were made in: the editor's own, or, for
            // a file opened since, the one on disk with its line ends.
            let old = ed.read_with(cx, |e, _| {
                let own = [e.buffer.text(), e.buffer.text_for_save()].into_iter().find(|t| hasher.hash_one(t) == d.left)?;
                undo(&own, &d.changes)
            });
            let saved = old.is_some_and(|old| {
                ed.update(cx, |e, cx| {
                    e.buffer.set_text(&old.replace("\r\n", "\n"));
                    cx.notify();
                    matches!(e.save(), Ok(true))
                })
            });
            if saved {
                restored += 1;
            } else {
                other.push(d.name);
            }
        }
        let work = cx.background_executor().spawn(async move { undo_in_files(&closed, &hasher) });
        cx.spawn(async move |this, cx| {
            let (paths, more) = work.await;
            let _ = this.update(cx, |this, cx| {
                other.extend(more);
                let n = files_text(restored + paths.len());
                let mut msg = trf("Replace in Files is undone in {files}", &[("files", &n)]);
                if !other.is_empty() {
                    msg.push_str(&trf("; changed since, left alone: {files}", &[("files", &some_names(&other))]));
                }
                if let (Some(ty), false) = (this.lsp.ty(), paths.is_empty()) {
                    ty.files_changed(&paths);
                }
                this.status = msg.clone();
                this.show_toast(msg, !other.is_empty(), cx);
                this.refresh_git(cx);
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn dir(name: &str, files: &[(&str, &str)]) -> Dir {
        let d = std::env::temp_dir().join(format!("litebrisk-replace {name} \u{444} {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        for (name, text) in files {
            std::fs::write(d.join(name), text).unwrap();
        }
        Dir(d)
    }

    fn query(q: &str) -> Query {
        Query::new(&Options { query: q.into(), case_sensitive: true, ..Options::default() }).unwrap()
    }

    /// Every match of "old" in the files as they are now, ticked.
    fn targets(d: &Dir, names: &[&str]) -> Vec<Shown> {
        let one = |name: &&str| {
            let (path, mut found) = (d.0.join(name), Vec::new());
            query("old").find_in(0, &std::fs::read_to_string(&path).unwrap_or_default(), &mut found, usize::MAX);
            Shown { path, name: name.to_string(), shown: found.iter().map(|m| ((m.line, m.col.start), true)).collect() }
        };
        names.iter().map(one).collect()
    }

    fn run(t: &[Shown], before: impl Fn(&Path, &str, &AtomicBool)) -> (ReplaceOutcome, RandomState) {
        let (cancel, done, hasher) = (AtomicBool::new(false), AtomicUsize::new(0), RandomState::new());
        let files: Vec<_> = t.iter().enumerate().map(|(index, t)| Target { index, path: t.path.clone(), name: t.name.clone() }).collect();
        let change = |i: usize, text: &str| Rewritten::of_query(&query("old"), "new", text, &t[i].shown);
        let out = replace_in_files(&files, change, &cancel, &done, &hasher, |p, text| before(p, text, &cancel));
        assert_eq!(done.load(Ordering::Relaxed) + out.skipped, t.len());
        (out, hasher)
    }

    #[test]
    fn partial_failures_are_reported_and_one_undo_takes_all_back() {
        let d = dir("partial", &[("a.py", "old = 1\r\nprint(old)\r\n"), ("b.py", "old, old\n"), ("c.py", "old\n")]);
        let read = |n: &str| std::fs::read_to_string(d.0.join(n)).unwrap();
        let mut t = targets(&d, &["a.py", "b.py", "c.py", "gone.py"]);
        t[1].shown[0].1 = false;
        // One more match than was shown.
        std::fs::write(d.0.join("c.py"), "old\nold\n").unwrap();
        let kept = std::cell::RefCell::new(Vec::new());
        let (out, hasher) = run(&t, |p, text, _| kept.borrow_mut().push((p.to_path_buf(), text.to_string())));
        assert_eq!((out.occurrences, out.files, out.skipped), (3, 2, 0));
        assert_eq!((&out.failed, &out.changed), (&vec!["gone.py".to_string()], &vec!["c.py".to_string()]));
        // Line endings as they were; the old text went to Local History first.
        assert_eq!((read("a.py").as_str(), read("b.py").as_str(), read("c.py").as_str()), ("new = 1\r\nprint(new)\r\n", "old, new\n", "old\nold\n"));
        assert_eq!(kept.borrow()[0], (d.0.join("a.py"), "old = 1\r\nprint(old)\r\n".to_string()));
        let (msg, problem) = out.message();
        assert!(problem && msg.contains("could not change: gone.py") && msg.contains("left alone: c.py"), "{msg}");

        std::fs::write(d.0.join("b.py"), "old, new, more\n").unwrap();
        let (restored, other) = undo_in_files(&out.done, &hasher);
        assert_eq!((restored, other), (vec![d.0.join("a.py")], vec!["b.py".to_string()]));
        assert_eq!((read("a.py").as_str(), read("b.py").as_str()), ("old = 1\r\nprint(old)\r\n", "old, new, more\n"));
    }

    #[test]
    fn cancelled_replace_leaves_the_rest_alone() {
        let names = ["f0.txt", "f1.txt", "f2.txt", "f3.txt"];
        let d = dir("cancel", &names.map(|n| (n, "old")));
        // Cancel arrives while the second file is written.
        let (out, _) = run(&targets(&d, &names), |p, _, cancel| cancel.store(p.ends_with("f1.txt"), Ordering::Relaxed));
        assert_eq!((out.occurrences, out.files, out.skipped), (2, 2, 2));
        assert_eq!(names.map(|n| std::fs::read_to_string(d.0.join(n)).unwrap()), ["new", "new", "old", "old"]);
        let (msg, problem) = out.message();
        assert!(problem && msg.contains("cancelled, 2 files left unchanged"), "{msg}");
    }

    #[test]
    fn a_file_saved_between_read_and_write_is_left_alone() {
        let d = dir("raced", &[("a.py", "old = 1\n"), ("b.py", "old = 2\n")]);
        // An editor saves `a` after the worker read it.
        let (out, _) = run(&targets(&d, &["a.py", "b.py"]), |p, _, _| {
            if p.ends_with("a.py") {
                std::fs::write(p, "old = 1  # saved in the editor\n").unwrap();
            }
        });
        assert_eq!((out.occurrences, out.files, &out.changed), (1, 1, &vec!["a.py".to_string()]));
        assert_eq!(std::fs::read_to_string(d.0.join("a.py")).unwrap(), "old = 1  # saved in the editor\n");
        assert_eq!(std::fs::read_to_string(d.0.join("b.py")).unwrap(), "new = 2\n");
    }
}
