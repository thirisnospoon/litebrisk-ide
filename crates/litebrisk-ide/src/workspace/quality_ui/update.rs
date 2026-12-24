//! Inspect Code › What Changes in …: what a newer version of an installed package breaks in
//! this project (`quality::api`). Opened from the note about a newer version and from Python
//! Packages: only then the newer version is downloaded, to be read.

use super::{Quality, Report, Row, Source, State};
use crate::ui_kit;
use crate::workspace::refactor_ui::plural;
use crate::workspace::report_list::Line;
use crate::workspace::Workspace;
use gpui::prelude::*;
use gpui::{AnyElement, Context, Window};
use i18n::{mark, tr, trf};
use quality::api::{self, Change, Package, Severity};
use run::env::logged::{Failure, Log};
use run::env::wheel::{self, Contents};
use run::env::{installed, packages};
use std::path::{Path, PathBuf};

/// Names listed of what is new or changed in the package.
const SHOWN: usize = 300;

/// The question: which package, and the version it may be updated to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::workspace) struct Wanted {
    pub name: String,
    pub version: String,
}

#[derive(Default)]
pub(super) struct Found {
    pub wanted: Option<Wanted>,
    installed: String,
    report: api::Report,
    /// Modules of machine code without a stub.
    compiled: usize,
    /// What the new version asks for and the installed one did not.
    needs: Vec<String>,
    changelog: Vec<String>,
    url: Option<String>,
}

fn needs(old: &Contents, new: &Contents) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(p) = new.requires_python().filter(|p| old.requires_python() != Some(p)) {
        out.push(format!("Python {p}"));
    }
    let before = old.requires();
    out.extend(new.requires().into_iter().filter(|r| !before.contains(r)).map(str::to_string));
    out
}

pub(super) fn find(s: &Source, python: Option<&Path>, wanted: Wanted, log: &Log) -> Result<Found, String> {
    let python = python.ok_or_else(|| tr("No Python interpreter").to_string())?;
    let dists = installed::dists(python).unwrap_or_default();
    let dist = dists.get(&packages::normalize(&wanted.name)).ok_or_else(|| trf("{package} is not installed: there is no version to compare with", &[("package", &wanted.name)]))?;
    let old = wheel::installed(dist);
    let old_api = Package::read(&old.files, &old.binaries);
    if old_api.is_empty() {
        return Err(trf("The installed {package} has no Python code to compare", &[("package", &wanted.name)]));
    }
    let new = wheel::fetch(python, &s.root, &wanted.name, &wanted.version, log, &s.cancel).map_err(|e| match e {
        Failure::Cancelled => tr("Cancelled").to_string(),
        Failure::Failed(e) => e,
    })?;
    let new_api = Package::read(&new.files, &new.binaries);
    if new_api.is_empty() {
        return Err(trf("{package} {version} has no Python code to compare", &[("package", &wanted.name), ("version", &wanted.version)]));
    }
    let read = |rel: &str, text: &str| Some((rel.to_string(), api::read_uses(text, old_api.roots()))).filter(|(_, u)| !u.is_empty());
    let uses = quality::project::each_python(&s.root, &s.files, &s.texts, &s.cancel, read).ok_or_else(|| tr("Cancelled").to_string())?;
    let changelog = new.changes(&dist.version, &wanted.version).map(|t| t.lines().map(str::to_string).collect()).unwrap_or_default();
    Ok(Found {
        installed: dist.version.clone(),
        report: api::compare(&old_api, &new_api, &uses),
        compiled: old_api.compiled(),
        needs: needs(&old, &new),
        changelog,
        url: new.changelog_url().map(str::to_string),
        wanted: Some(wanted),
    })
}

pub(super) fn summary(q: &Quality) -> String {
    let f = &q.update;
    let Some(w) = &f.wanted else { return String::new() };
    if !matches!(q.states.get(&Report::Update), Some(State::Ready)) {
        return format!("{} {}", w.name, w.version);
    }
    let breaks = f.report.findings.iter().filter(|x| x.severity == Severity::Breaks).count();
    let checked = plural(f.report.compared, mark("{n} use in this project compared"), mark("{n} uses in this project compared"));
    let found = if breaks == 0 { tr("nothing seen that breaks").to_string() } else { plural(breaks, mark("{n} place breaks"), mark("{n} places break")) };
    format!("{} {} → {}  ·  {found}  ·  {checked}", w.name, f.installed, w.version)
}

pub(super) fn rows(q: &Quality) -> Vec<(Line, Row)> {
    let f = &q.update;
    let r = &f.report;
    let mut out: Vec<(Line, Row)> = Vec::new();
    let heading = |out: &mut Vec<(Line, Row)>, title: &'static str, n: usize, start: bool| {
        if n == 0 {
            return false;
        }
        let title = tr(title);
        let open = q.open(Report::Update, title, start);
        out.push((Line { open: Some(open), heading: true, text: title.into(), note: n.to_string().into(), ..Default::default() }, Row::Group));
        open
    };
    let severities = [
        (Severity::Breaks, mark("Breaks in this project")),
        (Severity::Changes, mark("Works, and may do something else")),
        (Severity::Warns, mark("Works, with a warning that it goes away")),
    ];
    for (severity, title) in severities {
        let items: Vec<_> = r.findings.iter().filter(|x| x.severity == severity).collect();
        if heading(&mut out, title, items.len(), true) {
            for x in items {
                let line = Line { depth: 1, warn: severity == Severity::Breaks, text: format!("{}: {}", x.path, x.text).into(), note: format!("{}:{}", x.rel, x.line + 1).into(), ..Default::default() };
                out.push((line, Row::Place { rel: x.rel.clone(), line: x.line, col: x.col }));
            }
        }
    }
    if heading(&mut out, mark("New requirements"), f.needs.len(), true) {
        out.extend(f.needs.iter().map(|n| (Line { depth: 1, text: n.clone().into(), ..Default::default() }, Row::Group)));
    }
    // What a look at the code cannot tell is said, not left out.
    let mut limits = vec![tr("Objects whose class is not seen in the code, what functions do inside, and names made at run time are not compared: the tests tell more").to_string()];
    if f.compiled > 0 {
        limits.push(plural(f.compiled, mark("{n} compiled module has no stub: its names are not known"), mark("{n} compiled modules have no stubs: their names are not known")));
    }
    if heading(&mut out, mark("Not seen by this check"), limits.len() + r.unseen.len(), r.findings.is_empty()) {
        out.extend(limits.into_iter().map(|l| (Line { depth: 1, dim: true, text: l.into(), ..Default::default() }, Row::Group)));
        for (rel, line, what) in &r.unseen {
            out.push((Line { depth: 1, text: what.clone().into(), note: format!("{rel}:{}", line + 1).into(), ..Default::default() }, Row::Place { rel: rel.clone(), line: *line, col: 0 }));
        }
    }
    let whole = |out: &mut Vec<(Line, Row)>, title: &'static str, list: &[Change]| {
        if heading(out, title, list.len(), false) {
            out.extend(list.iter().take(SHOWN).map(|c| (Line { depth: 1, text: c.path.clone().into(), note: c.text.clone().into(), ..Default::default() }, Row::Group)));
        }
    };
    whole(&mut out, mark("Removed from the package"), &r.removed);
    whole(&mut out, mark("Other parameters"), &r.changed);
    if heading(&mut out, mark("New in the package"), r.added.len(), false) {
        out.extend(r.added.iter().take(SHOWN).map(|n| (Line { depth: 1, text: n.clone().into(), ..Default::default() }, Row::Group)));
    }
    let lines = f.changelog.iter().filter(|l| !l.trim().is_empty()).count();
    if heading(&mut out, mark("Changelog"), lines + usize::from(f.url.is_some()), true) {
        if let Some(u) = &f.url {
            out.push((Line { depth: 1, text: u.clone().into(), buttons: vec![tr("Open")], ..Default::default() }, Row::Link(u.clone())));
        }
        for l in f.changelog.iter().filter(|l| !l.trim().is_empty()) {
            let indent = l.chars().take_while(|c| *c == ' ').count() / 2;
            out.push((Line { depth: 1 + indent.min(4), dim: !l.starts_with('#'), text: l.trim().to_string().into(), ..Default::default() }, Row::Group));
        }
    }
    out
}

impl Workspace {
    /// What `version` of `name` breaks: downloads it to read it. Asked for by a click only.
    pub(in crate::workspace) fn what_changes(&mut self, wanted: Wanted, window: &mut Window, cx: &mut Context<Self>) {
        if !self.require_trust(cx) {
            return;
        }
        self.quality.update = Found { wanted: Some(wanted), ..Default::default() };
        // A report on another update is not shown under this one's name.
        self.quality.shown = None;
        self.quality.states.remove(&Report::Update);
        self.quality.toggled.retain(|(r, _)| *r != Report::Update);
        self.open_report(Report::Update, window, cx);
    }

    pub(in crate::workspace) fn has_update_report(&self) -> bool {
        self.quality.update.wanted.is_some()
    }

    pub(super) fn update_python(&self, cx: &gpui::App) -> Option<PathBuf> {
        self.interpreter(cx).map(|i| i.path)
    }

    /// Update the package, once the user has seen what it does: in Python Packages.
    pub(super) fn update_controls(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let open = ui_kit::button("upd-packages", tr("Python Packages"), true, false).on_click(cx.listener(|this, _, window, cx| {
            this.toggle_python_packages(window, cx);
        }));
        vec![open.into_any_element()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_requirements() {
        let c = |m: &str| Contents { metadata: m.into(), ..Default::default() };
        let old = c("Requires-Python: >=3.8\nRequires-Dist: a\nRequires-Dist: b\n\n");
        let new = c("Requires-Python: >=3.10\nRequires-Dist: a\nRequires-Dist: c>=2\n\n");
        assert_eq!(needs(&old, &new), ["Python >=3.10", "c>=2"]);
        assert!(needs(&old, &old).is_empty());
    }

    #[test]
    fn rows_say_what_is_not_seen() {
        let mut q = Quality::default();
        q.update.wanted = Some(Wanted { name: "x".into(), version: "2".into() });
        let shown = rows(&q);
        assert_eq!(shown.len(), 2, "with nothing found the limits are still said");
        q.update.compiled = 1;
        q.update.url = Some("https://e.org".into());
        q.update.changelog = vec!["## 2".into(), String::new(), "  - é".into()];
        assert_eq!(rows(&q).len(), 7);
    }
}
