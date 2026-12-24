//! "What Changed Since It Passed", for a failed test: its last failed run against the last one
//! in which it passed (`run::good_run`). The changed code the test runs comes first, as far as
//! a run with coverage or the code itself tells; the text a file had is found in Git or in
//! Local History by its fingerprint.

use super::page_ui::Report;
use super::quality_ui::Source;
use super::refactor_ui::plural;
use super::report_list::Line;
use super::Workspace;
use git::Repo;
use gpui::{Context, Window};
use i18n::{mark, tr, trf};
use quality::affected::{self, Change};
use run::good_run::{self, text_mark, Difference, FileChange, How};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

/// Changed lines shown of one file.
const MAX_LINES: usize = 40;
/// Changed files whose way to the test is looked for.
const MAX_REACH: usize = 60;

type Row = (Line, Option<(PathBuf, usize)>);

/// A file that differs, with what is known of it.
struct Changed {
    file: FileChange,
    old: Option<String>,
    /// The text the test failed with; `None` when it changed again since.
    new: Option<String>,
    /// The test runs lines of it that changed: these, as they are now (0-based).
    lines: Vec<usize>,
    reached: bool,
}

/// The text of `rel` that has the fingerprint `mark`: of the commit the test passed on, or of
/// a revision in Local History.
fn old_text(root: &Path, repo: Option<&Repo>, commit: Option<&str>, rel: &str, mark: u64) -> Option<String> {
    let path = root.join(rel);
    let is_it = |t: &String| text_mark(t) == mark;
    let committed = repo.zip(commit).and_then(|(r, c)| r.file_at(c, &r.rel(&path)?).ok()?);
    committed.filter(is_it).or_else(|| history::revisions(&path).iter().filter_map(|r| r.text().ok()).find(is_it))
}

fn changed(s: &Source, repo: Option<&Repo>, python: Option<&Path>, test: &str, d: &Difference) -> Result<Vec<Changed>, String> {
    let read = |f: &FileChange| {
        let old = f.was.and_then(|m| old_text(&s.root, repo, d.commit.as_deref(), &f.rel, m));
        let new = s.text(&f.rel).filter(|t| f.now == Some(text_mark(t)));
        Changed { file: f.clone(), old, new, lines: Vec::new(), reached: false }
    };
    let mut all: Vec<Changed> = d.files.iter().map(read).collect();
    // The lines the test ran in the last run with coverage, of the text the file has now.
    let data = run::coverage::data_file(&s.root);
    let written = std::fs::metadata(&data).and_then(|m| m.modified()).ok();
    let ran = python.map(|p| quality::contexts::lines_of(p, &s.root, &data, test, &s.cancel)).unwrap_or_default();
    let project = s.project()?;
    let plain = test.find("::").and_then(|i| Some(i + test[i..].find('[')?)).map_or(test, |i| &test[..i]);
    let mut left = MAX_REACH;
    for c in &mut all {
        let fresh = std::fs::metadata(s.root.join(&c.file.rel)).and_then(|m| m.modified()).ok() <= written;
        if let (Some(ran), Some(new), true) = (ran.get(&c.file.rel), &c.new, fresh && written.is_some()) {
            let back = Change { rel: c.file.rel.clone(), old: Some(new.clone()), new: Some(c.old.clone().unwrap_or_default()) };
            if c.old.is_some() || c.file.was.is_none() {
                c.lines = affected::changed_lines(&back).into_iter().filter(|l| ran.contains(l)).collect();
                c.lines.sort_unstable();
            }
            c.reached = !c.lines.is_empty() || c.old.is_none();
        }
        let known = c.old.is_some() || c.file.was.is_none();
        if !c.reached && left > 0 && known && (c.new.is_some() || c.file.now.is_none()) {
            left -= 1;
            let change = Change { rel: c.file.rel.clone(), old: c.old.clone(), new: c.new.clone() };
            c.reached = affected::reaches(&project, &change, plain);
        }
    }
    all.sort_by_key(|c| (!c.reached, c.lines.is_empty()));
    Ok(all)
}

/// The rows of one changed file: itself, and its changed lines when they are known.
fn file_rows(root: &Path, c: &Changed, out: &mut Vec<Row>) {
    let (rel, path) = (&c.file.rel, root.join(&c.file.rel));
    let lines: Vec<usize> = match (&c.old, &c.new) {
        (Some(old), Some(new)) => {
            let back = Change { rel: rel.clone(), old: Some(new.clone()), new: Some(old.clone()) };
            let mut v: Vec<usize> = affected::changed_lines(&back).into_iter().collect();
            v.sort_unstable();
            v
        }
        _ => Vec::new(),
    };
    let note = match (c.file.was, c.file.now) {
        (None, _) => tr("new file").to_string(),
        (_, None) => tr("deleted").to_string(),
        _ if c.new.is_none() => tr("changed, and changed again since the test failed").to_string(),
        _ if c.old.is_none() => tr("changed; the text it had is neither in Git nor in Local History").to_string(),
        _ if lines.is_empty() => tr("only removed lines, or lines in another order").to_string(),
        _ => plural(lines.len(), mark("{n} changed line"), mark("{n} changed lines")),
    };
    let first = c.lines.first().or(lines.first()).copied().unwrap_or(0) + 1;
    let place = c.file.now.is_some().then(|| (path.clone(), first));
    out.push((Line { depth: 1, text: rel.clone().into(), note: note.into(), ..Default::default() }, place));
    let Some(new) = c.new.as_deref().filter(|_| c.reached) else { return };
    let text: Vec<&str> = new.lines().collect();
    let shown: Vec<usize> = if c.lines.is_empty() { lines } else { c.lines.clone() };
    let shown: Vec<usize> = shown.into_iter().filter(|&l| text.get(l).is_some_and(|t| !t.trim().is_empty())).collect();
    for &l in shown.iter().take(MAX_LINES) {
        let code: String = text[l].trim().chars().take(200).collect();
        out.push((Line { depth: 2, text: format!("{}: {code}", l + 1).into(), ..Default::default() }, Some((path.clone(), l + 1))));
    }
    if shown.len() > MAX_LINES {
        let more = trf("{n} more", &[("n", &(shown.len() - MAX_LINES).to_string())]);
        out.push((Line { depth: 2, dim: true, text: more.into(), ..Default::default() }, None));
    }
}

fn report(root: &Path, name: &str, d: &Difference, files: &[Changed]) -> Report {
    let mut rows: Vec<Row> = Vec::new();
    let heading = |text: &str| (Line { heading: true, text: text.to_string().into(), ..Default::default() }, None);
    let row = |text: String, note: String| (Line { depth: 1, text: text.into(), note: note.into(), ..Default::default() }, None);
    for (reached, title) in [(true, tr("Changed code this test uses")), (false, tr("Other changed files"))] {
        if files.iter().any(|c| c.reached == reached) {
            rows.push(heading(title));
            files.iter().filter(|c| c.reached == reached).for_each(|c| file_rows(root, c, &mut rows));
        }
    }
    if let Some((was, now)) = &d.python {
        rows.push(heading(tr("Python")));
        rows.push(row(format!("{was} → {now}"), String::new()));
    }
    if !d.packages.is_empty() {
        rows.push(heading(tr("Packages")));
        rows.extend(d.packages.iter().map(|(name, was, now)| {
            let note = match (was, now) {
                (None, Some(v)) => trf("installed since: {version}", &[("version", v)]),
                (Some(v), None) => trf("not installed any more: {version}", &[("version", v)]),
                (a, b) => format!("{} → {}", a.as_deref().unwrap_or_default(), b.as_deref().unwrap_or_default()),
            };
            row(name.clone(), note)
        }));
    }
    if !d.env.is_empty() {
        rows.push(heading(tr("Environment variables")));
        rows.extend(d.env.iter().map(|(name, how)| {
            let note = match how {
                How::Added => tr("set since"),
                How::Removed => tr("not set any more"),
                How::Changed => tr("another value"),
            };
            row(name.clone(), note.to_string())
        }));
    }
    let times = [("passed", history::age(d.passed_at)), ("failed", history::age(d.failed_at))];
    let note = match d.is_empty() {
        true => tr("The files, the packages, the environment variables and Python are the same. The test can depend on time, on the order of the tests, on the network or on something else outside the project.").to_string(),
        false => trf("passed {passed}, failed {failed}", &times.each_ref().map(|(k, v)| (*k, v.as_str()))),
    };
    Report { head: name.to_string().into(), note: note.into(), rows, ..Default::default() }
}

impl Workspace {
    /// Compares the last failed run of the test `id` with its last good one.
    pub(super) fn compare_with_good_run(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let (repo, root, test) = (self.git(cx).map(|g| g.repo.clone()), self.root.clone(), id.clone());
        // The database of coverage is read with Python, only in a trusted project.
        let python = self.interpreter(cx).map(|i| i.path).filter(|_| !platform::trust::restricted());
        self.status = tr("Comparing with the last good run…").into();
        let work = move |s: &Source| {
            let Some(d) = good_run::compare(&s.root, &test) else { return Ok(None) };
            let files = changed(s, repo.as_ref(), python.as_deref(), &test, &d)?;
            Ok(Some(report(&root, &test, &d, &files)))
        };
        let done = move |this: &mut Self, res: Result<Option<Report>, String>, window: &mut Window, cx: &mut Context<Self>| {
            this.status = String::new();
            match res {
                Ok(Some(r)) => {
                    let title = trf("Since It Passed: {name}", &[("name", id.rsplit("::").next().unwrap_or(&id))]);
                    this.open_report_page(title, "⇆", r, 60., window, cx);
                }
                Ok(None) => this.show_toast(tr("This test has not passed here since Litebrisk IDE keeps its runs, or a file changed while it ran").into(), false, cx),
                Err(e) => this.show_toast(e, true, cx),
            }
        };
        self.with_source(Arc::new(AtomicBool::new(false)), work, done, window, cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_code_of_the_test_first() {
        let file = |rel: &str, was, now| FileChange { rel: rel.into(), was, now };
        let one = |f: FileChange, old: Option<&str>, new: Option<&str>, lines: &[usize], reached| Changed { file: f, old: old.map(Into::into), new: new.map(Into::into), lines: lines.to_vec(), reached };
        let files = [
            one(file("shop.py", Some(1), Some(2)), Some("a\nb\nc\n"), Some("a\nї = 2\nz\n"), &[1], true),
            one(file("new.py", None, Some(2)), None, Some("x\n"), &[], false),
            one(file("lost.py", Some(1), Some(2)), None, Some("x\n"), &[], false),
        ];
        let d = Difference {
            packages: vec![("rich".into(), Some("1".into()), Some("2".into()))],
            env: vec![("API_KEY".into(), How::Changed)],
            python: Some(("3.12.1".into(), "3.13.0".into())),
            ..Default::default()
        };
        let r = report(Path::new("/p"), "t", &d, &files);
        let text: Vec<String> = r.rows.iter().map(|(l, at)| format!("{}|{}|{}", l.text, l.note, at.as_ref().map_or(0, |a| a.1))).collect();
        let want = [
            "Changed code this test uses||0",
            "shop.py|2 changed lines|2",
            "2: ї = 2||2",
            "Other changed files||0",
            "new.py|new file|1",
            "lost.py|changed; the text it had is neither in Git nor in Local History|1",
            "Python||0",
            "3.12.1 → 3.13.0||0",
            "Packages||0",
            "rich|1 → 2|0",
            "Environment variables||0",
            "API_KEY|another value|0",
        ];
        assert_eq!(text, want);
        assert!(report(Path::new("/p"), "t", &Difference::default(), &[]).rows.is_empty());
    }
}
