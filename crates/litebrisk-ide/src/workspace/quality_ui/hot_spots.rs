//! Inspect Code › Hot Spots: files that are changed and repaired often and are large or
//! complex, from the local Git history of a chosen period. A place to look at, not a verdict:
//! the first rows say so.

use super::{Quality, Report, Row};
use crate::theme::Theme;
use crate::ui_kit;
use crate::workspace::report_list::Line;
use crate::workspace::Workspace;
use git::HotFile;
use gpui::prelude::*;
use gpui::{div, AnyElement, Context};
use i18n::{mark, tr, trf};
use std::cmp::Reverse;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

/// Files listed.
const SHOWN: usize = 200;
/// Files read for their size, the most often changed ones.
const READ: usize = 1500;
const MAX_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Against {
    #[default]
    Size,
    /// Python only.
    Complexity,
}

#[derive(Clone, Debug)]
pub(super) struct Hot {
    pub file: HotFile,
    pub path: PathBuf,
    /// Lines with something on them.
    pub lines: usize,
    /// The cognitive complexity of all its functions; `None`: not Python.
    pub complexity: Option<u32>,
}

pub(super) struct Found {
    pub files: Vec<Hot>,
    commits: usize,
    skipped: usize,
    /// How far back, in days; `None`: all of it.
    pub days: Option<u32>,
    pub against: Against,
}

impl Default for Found {
    fn default() -> Self {
        Found { files: Vec::new(), commits: 0, skipped: 0, days: Some(365), against: Against::Size }
    }
}

/// How often it is worked on (a repair counts twice) times how much there is to work through.
fn heat(h: &Hot, against: Against) -> u64 {
    let often = (h.file.changes + h.file.fixes) as u64;
    often
        * match against {
            Against::Size => h.lines as u64,
            Against::Complexity => h.complexity.unwrap_or(0) as u64,
        }
}

fn sort(files: &mut [Hot], against: Against) {
    files.sort_by(|a, b| Reverse(heat(a, against)).cmp(&Reverse(heat(b, against))).then_with(|| a.file.path.cmp(&b.file.path)));
}

/// Written by a tool, or a list that grows with every change: often changed for no reason of
/// its own.
fn is_generated(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    name.ends_with(".lock") || name.ends_with(".min.js") || name.ends_with(".svg") || name.starts_with("changelog") || ["package-lock.json", "pnpm-lock.yaml", "go.sum"].contains(&name.as_str())
}

/// `texts`: what is open and not saved, by path.
pub(super) fn find(repo: Option<git::Repo>, texts: &HashMap<PathBuf, String>, days: Option<u32>, against: Against, cancel: &AtomicBool) -> Result<Found, String> {
    let repo = repo.ok_or_else(|| tr("Version control is not enabled for this project").to_string())?;
    let since = days.map_or(0, |d| update::now() as i64 - i64::from(d) * 24 * 60 * 60);
    let hot = repo.hot_files(since, cancel).map_err(|e| e.to_string())?;
    let mut files = Vec::new();
    for file in hot.files.into_iter().filter(|f| !is_generated(&f.path)).take(READ) {
        if cancel.load(Ordering::Relaxed) {
            return Err(tr("Cancelled").into());
        }
        let path = repo.abs(&file.path);
        let small = || std::fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() <= MAX_BYTES);
        let read = || small().then(|| std::fs::read_to_string(&path).ok()).flatten();
        // A picture, or not there in the working tree.
        let Some(text) = texts.get(&path).cloned().or_else(read) else { continue };
        let python = path.extension().is_some_and(|e| e == "py" || e == "pyi");
        let complexity = python.then(|| {
            let tree = syntax::parse_full(syntax::Lang::Python, &text, None);
            tree.map_or(0, |t| quality::complexity::of(&t, &text).iter().map(|s| s.cognitive).sum())
        });
        files.push(Hot { file, path, lines: text.lines().filter(|l| !l.trim().is_empty()).count(), complexity });
    }
    sort(&mut files, against);
    Ok(Found { files, commits: hot.commits, skipped: hot.skipped, days, against })
}

pub(super) fn summary(q: &Quality) -> String {
    let h = &q.hot;
    let mut text = trf("Files changed: {files}, commits: {commits}", &[("files", &h.files.len().to_string()), ("commits", &h.commits.to_string())]);
    if h.skipped > 0 {
        text.push_str(&trf("; commits with too many files to count: {n}", &[("n", &h.skipped.to_string())]));
    }
    text
}

pub(super) fn rows(q: &Quality) -> Vec<(Line, Row)> {
    let h = &q.hot;
    let mut out = Vec::new();
    let listed = h.files.iter().enumerate().filter(|(_, f)| h.against == Against::Size || f.complexity.is_some());
    let listed: Vec<_> = listed.take(SHOWN).collect();
    if listed.is_empty() {
        return out;
    }
    let say = |t: &'static str| (Line { dim: true, text: t.into(), ..Default::default() }, Row::Group);
    out.push(say(tr("High in the list: much work goes into a large file, so a better structure or more tests may pay off there first.")));
    out.push(say(tr("It does not say that the file, or anyone who works on it, is bad. A new feature makes a file hot as well as trouble does.")));
    out.push(say(tr("Fixes are told only by words in commit messages (fix, bug, regression), so they are a guess.")));
    let cells = [mark("Changes"), mark("Fixes"), mark("People"), mark("Lines"), mark("Complexity")].map(|t| tr(t).into()).to_vec();
    out.push((Line { heading: true, text: tr("File").into(), cells, ..Default::default() }, Row::Group));
    for (i, f) in listed {
        let (dir, name) = f.file.path.rsplit_once('/').unwrap_or(("", &f.file.path));
        let n = |n: usize| n.to_string().into();
        out.push((
            Line {
                text: name.to_string().into(),
                note: dir.to_string().into(),
                cells: vec![n(f.file.changes), n(f.file.fixes), n(f.file.authors), n(f.lines), f.complexity.map(|c| c.to_string()).unwrap_or_default().into()],
                buttons: vec![tr("History"), tr("Who Knows")],
                ..Default::default()
            },
            Row::Hot(i),
        ));
    }
    out
}

impl Workspace {
    pub(super) fn hot_controls(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let h = &self.quality.hot;
        let label = |t: &'static str| div().text_color(Theme::text_dim()).child(t).into_any_element();
        let periods = [(Some(90), "hot-90", mark("3 months")), (Some(365), "hot-365", mark("A year")), (None, "hot-all", mark("All time"))];
        let against = [(Against::Size, "hot-size", mark("Size")), (Against::Complexity, "hot-cx", mark("Complexity"))];
        let mut v = vec![label(tr("Period"))];
        v.extend(periods.map(|(days, id, name)| {
            let pick = cx.listener(move |this, _, window, cx| this.hot_period(days, window, cx));
            ui_kit::chip(id, tr(name).to_string(), h.days == days, false).on_click(pick).into_any_element()
        }));
        v.push(label(tr("Changes against")));
        v.extend(against.map(|(by, id, name)| {
            let pick = cx.listener(move |this, _, _, cx| {
                this.quality.hot.against = by;
                sort(&mut this.quality.hot.files, by);
                this.quality.shown = None;
                this.quality_rows(Report::HotSpots, cx);
            });
            ui_kit::chip(id, tr(name).to_string(), h.against == by, false).on_click(pick).into_any_element()
        }));
        v
    }

    pub(in crate::workspace) fn hot_period(&mut self, days: Option<u32>, window: &mut gpui::Window, cx: &mut Context<Self>) {
        self.quality.hot.days = days;
        self.run_report(Report::HotSpots, window, cx);
    }

    /// (path, changes, fixes, complexity) in the order of the list.
    #[cfg(feature = "smoke")]
    pub(in crate::workspace) fn hot_smoke(&self) -> Vec<(String, usize, usize, Option<u32>)> {
        self.quality.hot.files.iter().map(|h| (h.file.path.clone(), h.file.changes, h.file.fixes, h.complexity)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hot(path: &str, changes: usize, fixes: usize, lines: usize, complexity: Option<u32>) -> Hot {
        Hot { file: HotFile { path: path.into(), changes, fixes, ..Default::default() }, path: path.into(), lines, complexity }
    }

    #[test]
    fn the_order_of_the_list() {
        let mut v = vec![hot("small.py", 50, 0, 10, Some(1)), hot("big.py", 5, 5, 400, Some(20)), hot("b.md", 2, 0, 2000, None), hot("a.md", 2, 0, 2000, None)];
        let names = |v: &[Hot]| v.iter().map(|h| h.file.path.clone()).collect::<Vec<_>>().join(" ");
        sort(&mut v, Against::Size);
        assert_eq!(names(&v), "a.md b.md big.py small.py");
        sort(&mut v, Against::Complexity);
        assert_eq!(names(&v), "big.py small.py a.md b.md");
    }

    #[test]
    fn what_tools_write_is_left_out() {
        assert!(is_generated("a/uv.lock") && is_generated("CHANGELOG.md") && is_generated("web/package-lock.json"));
        assert!(!is_generated("app/lock.py") && !is_generated("clock.py"));
    }
}
