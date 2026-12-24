//! Inspect Code › Deployment: what must not reach a server (`quality::deploy`): debug modes,
//! keys in the code, open doors, development servers in containers, missing migrations; in a
//! trusted Django project also what its own checks say.

use super::{Quality, Report, Row, Source};
use crate::helper_python::{self, Failure, Python};
use crate::workspace::lsp_ui::NavPos;
use crate::workspace::refactor_ui::plural;
use crate::workspace::report_list::Line;
use crate::workspace::Workspace;
use gpui::{Context, Window};
use i18n::{mark, tr, trf};
use quality::deploy::{self, Finding, Group};
use std::time::Duration;

/// Django loads the whole project twice.
const LIMIT: Duration = Duration::from_secs(120);

#[derive(Default)]
pub(super) struct Found {
    pub findings: Vec<Finding>,
    /// Why Django's own checks were not asked.
    note: Option<String>,
}

/// `python`: the project's, or why there is none to ask.
pub(super) fn find(s: &Source, python: Result<Python, String>) -> Result<Found, String> {
    let mut checked = deploy::check(&s.root, &s.files, &s.texts, &s.cancel).ok_or(tr("Cancelled"))?;
    let mut note = None;
    if let Some(manage) = checked.manage.as_ref().map(|m| s.root.join(m)) {
        let asked = python.and_then(|mut p| {
            p.cwd = manage.parent().unwrap_or(&s.root).to_path_buf();
            let said = helper_python::run(&p, deploy::SCRIPT, &deploy::job(&manage, &checked), true, LIMIT, &s.cancel).map_err(|e| match e {
                Failure::TimedOut => trf("manage.py check did not end in {n} seconds", &[("n", &LIMIT.as_secs().to_string())]),
                Failure::Cancelled => tr("Cancelled").into(),
                Failure::Failed(e) => e,
            })?;
            deploy::read_django(&said, &mut checked)
        });
        note = asked.err();
    }
    Ok(Found { findings: checked.findings, note })
}

pub(super) fn summary(q: &Quality) -> String {
    let all = &q.deploy.findings;
    let serious = all.iter().filter(|f| f.serious).count();
    let found = plural(all.len(), mark("{n} finding"), mark("{n} findings"));
    trf("{findings}, {n} to mend first", &[("findings", &found), ("n", &serious.to_string())])
}

pub(super) fn rows(q: &Quality) -> Vec<(Line, Row)> {
    let mut out = Vec::new();
    for group in Group::ALL {
        let of: Vec<(usize, &Finding)> = q.deploy.findings.iter().enumerate().filter(|(_, f)| f.group == group).collect();
        if of.is_empty() {
            continue;
        }
        let title = tr(group.title());
        let open = q.open(Report::Deploy, title, true);
        out.push((Line { heading: true, open: Some(open), text: title.into(), note: of.len().to_string().into(), ..Default::default() }, Row::Group));
        for (i, f) in of.into_iter().filter(|_| open) {
            let at = if f.rel.is_empty() { String::new() } else { format!("{}:{}", f.rel, f.line + 1) };
            let note = [f.hint.as_str(), &at].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("  ");
            let buttons = if f.fix.is_some() { vec![tr("Fix")] } else { Vec::new() };
            out.push((Line { depth: 1, warn: f.serious, text: f.text.clone().into(), note: note.into(), buttons, ..Default::default() }, Row::Deploy(i)));
        }
    }
    if let Some(n) = &q.deploy.note {
        out.push((Line { dim: true, text: trf("Django's own checks did not run: {error}", &[("error", n)]).into(), ..Default::default() }, Row::Group));
    }
    out
}

impl Workspace {
    /// The interpreter for Django's checks. A restricted project is not asked to be trusted
    /// for them: the rest of the report does without.
    pub(super) fn deploy_python(&mut self, cx: &mut Context<Self>) -> Result<Python, String> {
        if platform::trust::restricted() {
            return Err(tr("the project is in restricted mode").into());
        }
        let root = self.root.clone();
        self.helper_python(&root, cx)
    }

    pub(super) fn open_deploy_finding(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.quality.deploy.findings.get(i).filter(|f| !f.rel.is_empty()) else { return };
        let pos = NavPos { path: self.root.join(&f.rel), line: f.line, col: f.col };
        self.navigate_to(pos, window, cx);
    }

    /// Makes the change in the file's editor, when the text there is still the one checked.
    pub(super) fn fix_deploy_finding(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((rel, fix)) = self.quality.deploy.findings.get(i).and_then(|f| Some((f.rel.clone(), f.fix.clone()?))) else { return };
        self.open_deploy_finding(i, window, cx);
        let path = self.root.join(&rel);
        let Some(ed) = self.active_editor().filter(|e| e.read(cx).path.as_ref() == Some(&path)).cloned() else {
            return self.show_toast(trf("Cannot open {file}", &[("file", &rel)]), true, cx);
        };
        if ed.read(cx).text_string().get(fix.range.clone()) != Some(fix.was.as_str()) {
            self.show_toast(trf("{file} changed meanwhile: check it again", &[("file", &rel)]), true, cx);
            return;
        }
        ed.update(cx, |e, cx| e.apply_byte_edits(vec![(fix.range, fix.with)], cx));
        self.run_report(Report::Deploy, window, cx);
    }
}
