//! Known vulnerabilities of the project's packages (run::env::vulns): Problems › Vulnerable
//! Dependencies, marks in requirements files and `pyproject.toml`, and the update to a
//! version without them.
//!
//! Off until the user turns it on, because the names and versions of the packages go to
//! osv.dev. Asked when such a file or the tab is opened, only in a trusted project.

use super::lsp_ui::NavPos;
use super::problems_ui::Intent;
use super::refactor_ui::pos_of;
use super::{PopupItem, Target, Workspace};
use crate::editor::{DiagSource, Editor};
use crate::theme::{ui_px, Theme};
use gpui::prelude::*;
use gpui::{div, px, uniform_list, ClickEvent, Context, Entity, UniformListScrollHandle, Window};
use http_client::client::{self, Cancel};
use i18n::{tr, trf};
use lint::{Diagnostic, Severity};
use run::env::{declared, manager, versions, vulns};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use vulns::{Finding, Report};

/// The code of the marks. Upper case: ty's codes are lower case.
const VULNERABLE: &str = "VULNERABLE";

#[derive(Clone, Copy)]
enum Row {
    Package(usize),
    /// A finding and one of its vulnerabilities.
    One(usize, usize),
}

#[derive(Default)]
pub(super) struct Vulns {
    report: Option<Arc<Report>>,
    rows: Vec<Row>,
    running: bool,
    /// Something changed while a check ran: another one follows it.
    again: bool,
    selected: usize,
    scroll: UniformListScrollHandle,
}

impl Vulns {
    pub(super) fn count(&self) -> Option<usize> {
        self.report.as_ref().filter(|_| settings::vulnerable_packages()).map(|r| r.findings.len())
    }

    fn set(&mut self, report: Report) {
        let rows = report.findings.iter().enumerate();
        self.rows = rows.flat_map(|(i, f)| std::iter::once(Row::Package(i)).chain((0..f.vulnerabilities.len()).map(move |k| Row::One(i, k)))).collect();
        self.selected = self.selected.min(self.rows.len().saturating_sub(1));
        self.report = Some(Arc::new(report));
    }
}

/// What can be done about a vulnerable package.
#[derive(Clone)]
pub(super) enum VulnAction {
    /// To this version.
    Update(String, String),
    /// Where the project declares it.
    Declared(String),
    /// The page about a vulnerability.
    Page(String),
}

/// A request to the database.
fn send(url: &str, json: Option<String>) -> Result<String, String> {
    let r = client::send(&crate::schemas::request(url, json), &Cancel::default())?;
    match r.status {
        200 if r.truncated => Err(trf("{site}: the answer is too long", &[("site", vulns::SITE)])),
        200 => String::from_utf8(r.body).map_err(|e| e.to_string()),
        s => Err(format!("{}: {s} {}", vulns::SITE, r.reason)),
    }
}

fn severity_name(s: &str) -> &'static str {
    match s {
        "CRITICAL" => tr("critical"),
        "HIGH" => tr("high"),
        "MODERATE" => tr("moderate"),
        "LOW" => tr("low"),
        _ => "",
    }
}

fn message(f: &Finding) -> String {
    let first = &f.vulnerabilities[0];
    let what = match f.vulnerabilities.len() {
        1 => trf("{package} {version} has a known vulnerability: {id}", &[("package", &f.package.name), ("version", &f.package.version), ("id", first.title())]),
        n => trf(
            "{package} {version} has {n} known vulnerabilities, among them {id}",
            &[("package", &f.package.name), ("version", &f.package.version), ("n", &n.to_string()), ("id", first.title())],
        ),
    };
    let about = if first.summary.is_empty() { String::new() } else { format!(" ({})", first.summary) };
    let fixed = match &f.fixed {
        Some(v) => trf("Fixed in {version}", &[("version", v)]),
        None => tr("There is no fixed version yet").into(),
    };
    format!("{what}{about}. {fixed}")
}

fn marks(path: &Path, text: &str, findings: &[Finding]) -> Vec<Diagnostic> {
    vulns::in_file(path, text, findings)
        .into_iter()
        .map(|(r, f)| Diagnostic {
            file: path.to_path_buf(),
            code: VULNERABLE.into(),
            message: message(f),
            severity: Severity::Warning,
            start: pos_of(text, r.start),
            end: pos_of(text, r.end),
            fix: None,
            noqa_line: None,
        })
        .collect()
}

impl Workspace {
    fn vulns_wanted() -> bool {
        settings::vulnerable_packages() && !platform::trust::restricted()
    }

    /// Asks about the project's packages; answers of the last hours are used again, unless
    /// `anew`.
    pub(super) fn check_vulns(&mut self, anew: bool, cx: &mut Context<Self>) {
        if !Self::vulns_wanted() {
            return;
        }
        if self.vulns.running {
            self.vulns.again = true;
            return;
        }
        self.vulns.running = true;
        let (root, python) = (self.root.clone(), self.interpreter(cx).map(|i| i.path));
        let task = cx.background_executor().spawn(async move {
            let packages = vulns::packages(python.as_deref(), &root);
            vulns::check(&packages, anew, &send)
        });
        cx.spawn(async move |this, cx| {
            let report = task.await;
            let _ = this.update(cx, |this, cx| {
                this.vulns.running = false;
                this.vulns.set(report);
                if std::mem::take(&mut this.vulns.again) {
                    this.check_vulns(false, cx);
                }
                let eds: Vec<_> = this.editors().filter(|e| e.read(cx).path.as_deref().is_some_and(versions::has_dependencies)).cloned().collect();
                for ed in eds {
                    let (version, text) = (ed.read(cx).buffer.version(), ed.read(cx).text_string());
                    this.vulns_mark(ed, version, text, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Part of the as-you-type check of a file with dependencies.
    pub(super) fn vulns_check(&mut self, ed: Entity<Editor>, version: u64, text: &str, cx: &mut Context<Self>) {
        if !ed.read(cx).path.as_deref().is_some_and(versions::has_dependencies) {
            return;
        }
        if self.vulns.report.is_none() && Self::vulns_wanted() {
            self.check_vulns(false, cx);
        }
        self.vulns_mark(ed, version, text.to_string(), cx);
    }

    fn vulns_mark(&mut self, ed: Entity<Editor>, version: u64, text: String, cx: &mut Context<Self>) {
        let Some(path) = ed.read(cx).path.clone() else { return };
        let report = self.vulns.report.clone().filter(|_| Self::vulns_wanted());
        let task = cx.background_executor().spawn(async move { report.map(|r| marks(&path, &text, &r.findings)).unwrap_or_default() });
        cx.spawn(async move |_, cx| {
            let found = task.await;
            let _ = ed.update(cx, |e, cx| {
                if e.set_diagnostics(DiagSource::Vulnerable, version, found) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// A package was installed or updated: what was found is old.
    pub(super) fn vulns_packages_changed(&mut self, cx: &mut Context<Self>) {
        if self.vulns.report.is_some() {
            self.check_vulns(false, cx);
        }
    }

    fn vuln_choices(f: &Finding, one: Option<&vulns::Vulnerability>) -> Vec<PopupItem> {
        let item = |label: String, detail: String, a| PopupItem { label, detail, hint: String::new(), target: Target::Intention(Box::new(Intent::Vulnerable(a))) };
        let name = &f.package.name;
        let mut out = Vec::new();
        if let Some(v) = &f.fixed {
            let detail = tr("without known vulnerabilities").to_string();
            out.push(item(trf("Update '{name}' to {version}", &[("name", name), ("version", v)]), detail, VulnAction::Update(name.clone(), v.clone())));
        }
        let pages = one.into_iter().chain(f.vulnerabilities.iter().filter(|_| one.is_none()).take(5));
        out.extend(pages.map(|v| item(trf("Read about {id}", &[("id", v.title())]), vulns::SITE.into(), VulnAction::Page(v.id.clone()))));
        out
    }

    /// Alt+Enter on the line of a marked package of a requirements file or `pyproject.toml`.
    pub(super) fn vuln_items(&self, ed: &Entity<Editor>, cx: &gpui::App) -> Vec<PopupItem> {
        let e = ed.read(cx);
        let (Some(path), Some(report)) = (e.path.as_deref(), &self.vulns.report) else { return Vec::new() };
        if !Self::vulns_wanted() || !e.diagnostics.iter().any(|d| d.code == VULNERABLE) {
            return Vec::new();
        }
        let text = e.text_string();
        let line = e.caret_line_col().0;
        let found = vulns::in_file(path, &text, &report.findings);
        found.into_iter().filter(|(r, _)| (pos_of(&text, r.start).line..=pos_of(&text, r.end).line).contains(&line)).flat_map(|(_, f)| Self::vuln_choices(f, None)).collect()
    }

    pub(super) fn vuln_action(&mut self, a: VulnAction, window: &mut Window, cx: &mut Context<Self>) {
        match a {
            VulnAction::Update(name, version) => self.update_vulnerable(name, version, cx),
            VulnAction::Page(id) => {
                if let Err(e) = crate::links::open_url(cx, &format!("https://{}/vulnerability/{id}", vulns::SITE)) {
                    self.status = e;
                }
            }
            VulnAction::Declared(name) => {
                let Some(f) = self.vulns.report.as_ref().and_then(|r| r.findings.iter().find(|f| f.package.name == name).cloned()) else { return };
                let place = declared::files(&self.root).into_iter().find_map(|p| {
                    let text = self.current_text(&p, cx);
                    let at = vulns::in_file(&p, &text, std::slice::from_ref(&f)).first()?.0.start;
                    Some((pos_of(&text, at), p))
                });
                match place {
                    Some((at, path)) => self.navigate_to(NavPos { path, line: at.line, col: at.col }, window, cx),
                    None => self.status = trf("'{name}' is not in the project's files: another package needs it", &[("name", &name)]),
                }
            }
        }
        cx.notify();
    }

    /// Installs the fixed version. In a uv or Poetry project the tool writes it into
    /// `pyproject.toml` and the lock file; elsewhere the files that name another version are
    /// changed here.
    fn update_vulnerable(&mut self, name: String, version: String, cx: &mut Context<Self>) {
        if !self.require_trust(cx) {
            return;
        }
        let (Some(python), remote) = self.packages_python(cx) else {
            self.status = tr("No Python interpreter: set one for the project to install packages").into();
            return;
        };
        let root = self.root.clone();
        let task = cx.background_executor().spawn(async move { remote.is_none() && manager::project_tool(&root, &python).is_some() });
        cx.spawn(async move |this, cx| {
            let has_tool = task.await;
            let _ = this.update(cx, |this, cx| {
                if has_tool {
                    return this.queue_install(format!("{name}>={version}"), cx);
                }
                let mut edits: Vec<lsp::FileEdits> = Vec::new();
                let mut hashed: Option<PathBuf> = None;
                for path in declared::files(&this.root) {
                    let text = this.current_text(&path, cx);
                    let Some((r, content)) = vulns::update(&path, &text, &name, &version) else { continue };
                    if text.contains("--hash=") {
                        hashed = Some(path);
                        continue;
                    }
                    edits.push((path, vec![lint::Edit { start: pos_of(&text, r.start), end: pos_of(&text, r.end), content }]));
                }
                let (_, failed) = this.apply_file_edits(edits, cx);
                if !failed.is_empty() {
                    this.show_toast(trf("Could not write: {files}", &[("files", &failed.join("; "))]), true, cx);
                } else if let Some(p) = hashed {
                    let file = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    this.show_toast(trf("{file} has hashes and was not changed: compile it again", &[("file", &file)]), false, cx);
                }
                this.queue_install(format!("{name}=={version}"), cx);
            });
        })
        .detach();
    }

    fn turn_on_vulns(&mut self, cx: &mut Context<Self>) {
        let mut s = settings::current();
        s.vulnerable_packages = true;
        settings::apply(&s);
        if let Err(e) = settings::save(&s) {
            self.status = trf("Cannot save settings: {err}", &[("err", &e.to_string())]);
        }
        self.check_vulns(false, cx);
        cx.notify();
    }

    /// The tab was opened.
    pub(super) fn vulns_shown(&mut self, cx: &mut Context<Self>) {
        if self.vulns.report.is_none() {
            self.check_vulns(false, cx);
        }
    }

    pub(super) fn vulns_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let last = self.vulns.rows.len().saturating_sub(1);
        let v = &mut self.vulns;
        match key {
            "up" => v.selected = v.selected.saturating_sub(1),
            "down" => v.selected = (v.selected + 1).min(last),
            "home" => v.selected = 0,
            "end" => v.selected = last,
            "enter" if !settings::vulnerable_packages() => self.turn_on_vulns(cx),
            "enter" => self.vuln_menu(self.vulns.selected),
            "f4" => {
                let name = self.vulns.report.as_ref().zip(self.vulns.rows.get(self.vulns.selected)).map(|(r, row)| {
                    let (Row::Package(i) | Row::One(i, _)) = *row;
                    r.findings[i].package.name.clone()
                });
                if let Some(n) = name {
                    self.vuln_action(VulnAction::Declared(n), window, cx);
                }
            }
            "escape" => {
                self.focus_editor(window, cx);
                return true;
            }
            _ => return false,
        }
        self.vulns.scroll.scroll_to_item(self.vulns.selected, gpui::ScrollStrategy::Center);
        cx.notify();
        true
    }

    /// What can be done about the row.
    fn vuln_menu(&mut self, row: usize) {
        let (Some(report), Some(row)) = (self.vulns.report.clone(), self.vulns.rows.get(row)) else { return };
        let (f, one) = match *row {
            Row::Package(i) => (&report.findings[i], None),
            Row::One(i, k) => (&report.findings[i], report.findings[i].vulnerabilities.get(k)),
        };
        let mut items = Self::vuln_choices(f, one);
        items.push(PopupItem {
            label: tr("Go to its declaration").into(),
            detail: String::new(),
            hint: "F4".into(),
            target: Target::Intention(Box::new(Intent::Vulnerable(VulnAction::Declared(f.package.name.clone())))),
        });
        self.open_intentions(&[], Vec::new(), items, Vec::new());
    }

    /// The part of the header after the tabs: when the data is from, and the new check.
    pub(super) fn vulns_header(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut parts = Vec::new();
        if let Some(r) = self.vulns.report.as_ref().filter(|_| Self::vulns_wanted()) {
            parts.push(trf("Checked: {n}", &[("n", &(r.asked - r.unknown).to_string())]));
            if let Some(at) = r.at {
                parts.push(trf("data of {when}", &[("when", &crate::ago::ago(at as i64))]));
            }
            if r.private > 0 {
                parts.push(trf("private, not sent: {n}", &[("n", &r.private.to_string())]));
            }
        }
        let on = Self::vulns_wanted();
        div()
            .flex()
            .items_center()
            .min_w_0()
            .gap(px(6.))
            .when(on, |d| {
                d.child(
                    div()
                        .id("vulns-refresh")
                        .px(px(8.))
                        .py(px(2.))
                        .rounded(px(5.))
                        .cursor_pointer()
                        .text_color(Theme::text_muted())
                        .hover(|s| s.bg(Theme::hover_row()))
                        .child(if self.vulns.running { div().child(tr("Checking…")).into_any_element() } else { crate::icons::glyph("↻", 14., Theme::text_muted()) })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.check_vulns(true, cx);
                            cx.notify();
                        })),
                )
            })
            .when(!parts.is_empty(), |d| {
                // A narrow window has no room for all of it: the rest is in the tooltip.
                let (line, tip) = (parts.join(" · "), gpui::SharedString::from(parts.join("\n")));
                d.child(
                    div()
                        .id("vulns-summary")
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(ui_px(12.))
                        .text_color(Theme::text_dim())
                        .tooltip(move |_, cx| cx.new(|_| super::Tip(tip.clone())).into())
                        .child(line),
                )
            })
    }

    pub(super) fn render_vulns(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let empty = |icon, text: String| crate::ui_kit::empty_state(icon, text);
        if !settings::vulnerable_packages() {
            let text = trf(
                "Compares the project's packages with the public database of known vulnerabilities at {site}. The names and versions of the packages are sent there, and nothing else: no code, no file names. Packages from folders, Git or another package index are left out.",
                &[("site", vulns::SITE)],
            );
            let button = crate::ui_kit::button("vulns-on", tr("Turn On"), true, true).on_click(cx.listener(|this, _, _, cx| this.turn_on_vulns(cx)));
            return empty("tw-packages", text).child(button).into_any_element();
        }
        if platform::trust::restricted() {
            return empty("triangle-alert", tr("The packages of a project that is not trusted are not checked").into()).into_any_element();
        }
        let Some(report) = self.vulns.report.clone() else {
            return empty("tw-packages", tr("Checking the packages…").into()).into_any_element();
        };
        let failed = report.error.as_ref().map(|e| match report.at {
            Some(_) => trf("Older data is shown. {error}", &[("error", e)]),
            None => trf("Cannot check the packages. {error}", &[("error", e)]),
        });
        if report.findings.is_empty() {
            return match failed {
                Some(e) => empty("triangle-alert", e),
                None if report.asked == 0 => empty("tw-packages", tr("The project has no packages to check").into()),
                None => empty("circle-check", tr("No known vulnerabilities").into()),
            }
            .into_any_element();
        }
        let list = uniform_list(
            "vulns",
            self.vulns.rows.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                let focused = this.problems.focus.is_focused(window);
                range.filter_map(|i| Some(this.render_vuln_row(i, *this.vulns.rows.get(i)?, focused, cx))).collect()
            }),
        );
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .children(failed.map(|e| div().px(px(12.)).py(px(3.)).text_size(ui_px(12.)).text_color(Theme::text_muted()).child(e)))
            .child(list.track_scroll(self.vulns.scroll.clone()).flex_1())
            .into_any_element()
    }

    fn render_vuln_row(&self, i: usize, row: Row, focused: bool, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(report) = &self.vulns.report else { return div().into_any_element() };
        let selected = self.vulns.selected == i;
        let base = div()
            .id(("vuln", i))
            .h(ui_px(22.))
            .w_full()
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(ui_px(13.))
            .cursor_pointer()
            .when(selected, |d| d.bg(if focused { Theme::selection_row() } else { Theme::hover_row() }))
            .when(!selected, |d| d.hover(|s| s.bg(Theme::hover_row())))
            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                this.vulns.selected = i;
                window.focus(&this.problems.focus.clone());
                if e.click_count() >= 2 {
                    this.vuln_menu(i);
                }
                cx.notify();
            }));
        let dim = |t: String| div().flex_shrink_0().text_color(Theme::text_dim()).text_size(ui_px(12.)).child(t);
        let link = |id: &'static str, label: String| {
            div().id((id, i)).flex_shrink_0().text_size(ui_px(12.)).text_color(Theme::accent()).hover(|s| s.underline()).child(label)
        };
        let action = |a: VulnAction| {
            cx.listener(move |this: &mut Self, _: &ClickEvent, window, cx| {
                cx.stop_propagation();
                this.vuln_action(a.clone(), window, cx);
            })
        };
        match row {
            Row::Package(f) => {
                let f = &report.findings[f];
                let (name, version) = (f.package.name.clone(), f.package.version.clone());
                base.pl(px(12.))
                    .child(div().w(px(14.)).flex().items_center().child(crate::icons::glyph("⚠", 14., Theme::hues().amber)))
                    .child(div().flex_shrink_0().child(name.clone()))
                    .child(dim(version))
                    .map(|d| match &f.fixed {
                        Some(v) => d.child(link("vuln-update", trf("Update to {version}", &[("version", v)])).on_click(action(VulnAction::Update(name, v.clone())))),
                        None => d.child(dim(tr("There is no fixed version yet").into())),
                    })
                    .into_any_element()
            }
            Row::One(f, k) => {
                let v = &report.findings[f].vulnerabilities[k];
                base.pl(px(34.))
                    .child(link("vuln-page", v.title().to_string()).on_click(action(VulnAction::Page(v.id.clone()))))
                    .when(!v.severity.is_empty(), |d| d.child(dim(severity_name(&v.severity).into())))
                    .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(v.summary.clone()))
                    .into_any_element()
            }
        }
    }

    /// Smoke tests: the findings (name, fixed version, count) and whether a check runs.
    #[cfg(feature = "smoke")]
    pub(super) fn vulns_for_smoke(&self) -> Option<Vec<(String, Option<String>, usize)>> {
        let r = self.vulns.report.as_ref().filter(|_| !self.vulns.running)?;
        Some(r.findings.iter().map(|f| (f.package.name.clone(), f.fixed.clone(), f.vulnerabilities.len())).collect())
    }

    #[cfg(feature = "smoke")]
    pub(super) fn turn_on_vulns_for_smoke(&mut self, cx: &mut Context<Self>) {
        self.turn_on_vulns(cx);
    }
}
