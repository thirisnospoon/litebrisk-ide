//! Python Packages › Check Requirements: the packages requirements files and `pyproject.toml`
//! declare that no import was found of, and imported ones they do not declare, each fixed
//! with a button that changes only its own line. The check reads files only, in the
//! background, when asked for: `scaffold::requirements`.

use super::packages_ui::spinner;
use super::{BottomTool, Workspace};
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{div, px, uniform_list, Context, UniformListScrollHandle, Window};
use i18n::{tr, trf};
use run::env::declared::{self, Declared};
#[cfg(feature = "smoke")]
use run::env::packages::normalize;
use scaffold::requirements::{self, Missing, Report, Unused};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Shown in Python Packages in place of the package list.
#[derive(Default)]
pub(super) struct RequirementsCheck {
    /// `None` while the project is read.
    report: Option<Report>,
    rows: Vec<Row>,
    cancel: Arc<AtomicBool>,
    scroll: UniformListScrollHandle,
}

impl Drop for RequirementsCheck {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

#[derive(Clone)]
enum Row {
    Heading(&'static str, Option<All>),
    Unused(Unused),
    Missing(Missing),
}

/// What a heading's button does to every row under it.
#[derive(Clone, Copy, PartialEq)]
enum All {
    Remove,
    Add,
}

fn rows(r: &Report) -> Vec<Row> {
    let (unsure, sure): (Vec<_>, Vec<_>) = r.unused.iter().cloned().partition(|u| u.doubt.is_some());
    let mut out = Vec::new();
    let mut section = |title, all: Option<All>, rows: Vec<Row>| {
        if !rows.is_empty() {
            out.push(Row::Heading(title, all.filter(|_| rows.len() > 1)));
            out.extend(rows);
        }
    };
    section(tr("Imported, but not in the requirements"), Some(All::Add), r.missing.iter().cloned().map(Row::Missing).collect());
    section(tr("No import found: probably not needed"), Some(All::Remove), sure.into_iter().map(Row::Unused).collect());
    section(tr("Not imported, but may be used another way"), None, unsure.into_iter().map(Row::Unused).collect());
    out
}

/// The edit that turns the bytes `range` of `text` into `new`.
fn edit(text: &str, range: std::ops::Range<usize>, new: String) -> lint::Edit {
    let pos = |at: usize| {
        let before = &text[..at];
        let start = before.rfind('\n').map_or(0, |i| i + 1);
        lint::Pos { line: before.matches('\n').count(), col: before[start..].chars().count() }
    };
    lint::Edit { start: pos(range.start), end: pos(range.end), content: new }
}

impl Workspace {
    /// Find Unneeded and Missing Requirements: opens Python Packages on the check.
    pub(super) fn open_requirements_check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.bottom != Some(BottomTool::Packages) {
            self.toggle_python_packages(window, cx);
        }
        self.check_requirements(cx);
    }

    fn check_requirements(&mut self, cx: &mut Context<Self>) {
        // The files are read from the disk.
        self.save_all(cx);
        // The packages of an SSH interpreter are on its host: names go by the table then.
        let (python, remote) = self.packages_python(cx);
        let python = python.filter(|_| remote.is_none());
        let Some(p) = self.packages.as_mut() else { return };
        let check = RequirementsCheck::default();
        let cancel = check.cancel.clone();
        p.check = Some(check);
        cx.notify();
        let root = self.root.clone();
        let mine = cancel.clone();
        let task = cx
            .background_executor()
            // Listed anew: the project's list follows the disk with a delay.
            .spawn(async move { requirements::check(&root, &project::FileList::scan(&root).files, python.as_deref(), index::imports::is_stdlib, &cancel) });
        cx.spawn(async move |this, cx| {
            let Some(report) = task.await else { return };
            let _ = this.update(cx, |this, cx| {
                let Some(c) = this.packages.as_mut().and_then(|p| p.check.as_mut()).filter(|c| Arc::ptr_eq(&c.cancel, &mine)) else { return };
                c.rows = rows(&report);
                c.report = Some(report);
                cx.notify();
            });
        })
        .detach();
    }

    /// Changes one file of requirements through its editor when it is open. `change` finds
    /// its place in the text as it is now; `false` when it is not there any more.
    fn edit_requirements(&mut self, file: &Path, change: impl FnOnce(&str) -> Option<(std::ops::Range<usize>, String)>, cx: &mut Context<Self>) -> bool {
        let open = self.editors().find(|e| e.read(cx).path.as_deref() == Some(file)).map(|e| e.read(cx).text_string());
        let text = match open.map(Ok).unwrap_or_else(|| std::fs::read_to_string(file)) {
            Ok(t) => t.replace("\r\n", "\n"),
            Err(e) => {
                self.show_toast(trf("Cannot read {path}: {error}", &[("path", &file.display().to_string()), ("error", &e.to_string())]), true, cx);
                return false;
            }
        };
        let Some((range, new)) = change(&text) else {
            let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
            self.show_toast(trf("{file} has no place for this change: edit it by hand", &[("file", &name)]), true, cx);
            return false;
        };
        let (_, failed) = self.apply_file_edits(vec![(file.to_path_buf(), vec![edit(&text, range, new)])], cx);
        if let Some(e) = failed.first() {
            self.show_toast(e.clone(), true, cx);
            return false;
        }
        true
    }

    fn remove_requirement(&mut self, u: &Unused, cx: &mut Context<Self>) -> bool {
        let file = u.file.clone();
        let find = |text: &str| -> Option<(std::ops::Range<usize>, String)> {
            let all = declared::declared(&file, text);
            let same = |d: &&Declared| d.spec == u.declared.spec && d.name == u.declared.name;
            Some((declared::remove(text, all.iter().find(same)?)?, String::new()))
        };
        self.edit_requirements(&u.file, find, cx)
    }

    pub(super) fn add_requirement(&mut self, m: &Missing, cx: &mut Context<Self>) -> bool {
        let change = |text: &str| declared::add(&m.target, text, &m.name, m.version.as_deref()).map(|(at, new)| (at..at, new));
        if !self.edit_requirements(&m.target, change, cx) {
            return false;
        }
        // uv and Poetry install it with the sync offered after the change of pyproject.toml.
        let managed = self.packages.as_ref().is_some_and(|p| matches!(p.project, Some(Some(_))));
        if m.version.is_none() && !managed && !platform::trust::restricted() {
            self.queue_install(m.name.clone(), cx);
        }
        true
    }

    /// Fixes the rows picked by `which`, then takes them out of the report.
    fn fix_requirements(&mut self, which: impl Fn(&Row) -> bool, cx: &mut Context<Self>) {
        let Some(picked) = self.packages.as_ref().and_then(|p| p.check.as_ref()).map(|c| c.rows.iter().filter(|r| which(r)).cloned().collect::<Vec<_>>()) else { return };
        let mut changed: Vec<PathBuf> = Vec::new();
        for row in &picked {
            let (done, file) = match row {
                Row::Unused(u) => (self.remove_requirement(u, cx), &u.file),
                Row::Missing(m) => (self.add_requirement(m, cx), &m.target),
                Row::Heading(..) => continue,
            };
            if !done {
                break;
            }
            changed.push(file.clone());
            if let Some(c) = self.packages.as_mut().and_then(|p| p.check.as_mut()) {
                if let Some(r) = c.report.as_mut() {
                    match row {
                        Row::Unused(u) => r.unused.retain(|x| x != u),
                        Row::Missing(m) => r.missing.retain(|x| x != m),
                        Row::Heading(..) => {}
                    }
                    c.rows = rows(r);
                }
            }
        }
        if !changed.is_empty() {
            self.save_all(cx);
            // Files that are not open: the offer to sync looks at them too.
            self.pyproject_saved(&changed, cx);
            self.refresh_git(cx);
            changed.dedup();
            let names: Vec<_> = changed.iter().filter_map(|f| f.file_name()).map(|n| n.to_string_lossy()).collect();
            self.status = trf("Changed {file}", &[("file", &names.join(", "))]);
        }
        cx.notify();
    }

    fn open_requirement(&mut self, row: &Row, window: &mut Window, cx: &mut Context<Self>) {
        let (path, line) = match row {
            Row::Unused(u) => {
                let text = std::fs::read_to_string(&u.file).unwrap_or_default();
                let at = declared::declared(&u.file, &text).into_iter().find(|d| d.name == u.declared.name).map_or(0, |d| d.range.start);
                (u.file.clone(), text[..at].matches('\n').count())
            }
            Row::Missing(m) => (self.root.join(&m.at.0), m.at.1),
            Row::Heading(..) => return,
        };
        self.navigate_to(super::lsp_ui::NavPos { path, line, col: 0 }, window, cx);
    }

    /// The report in place of the package list, when it was asked for.
    pub(super) fn render_requirements_check(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let c = self.packages.as_ref()?.check.as_ref()?;
        let title = match &c.report {
            None => tr("Reading the project's imports…").to_string(),
            Some(r) if r.files.is_empty() => tr("No requirements.txt or pyproject.toml to check").to_string(),
            Some(r) if r.unused.is_empty() && r.missing.is_empty() => tr("Every requirement is imported, and every import is in the requirements").to_string(),
            Some(r) => {
                let names: Vec<_> = r.files.iter().map(|f| f.strip_prefix(&self.root).unwrap_or(f).to_string_lossy().replace('\\', "/")).collect();
                trf("Checked against the imports: {files}", &[("files", &names.join(", "))])
            }
        };
        let guess = c.report.as_ref().is_some_and(|r| !r.environment && !r.files.is_empty());
        let header = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(8.))
            .px(px(10.))
            .min_h(ui_px(30.))
            .border_b_1()
            .border_color(Theme::divider())
            .when(c.report.is_none(), |d| d.child(spinner("req-spin")))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().one_line().text_color(Theme::text_muted()).child(title))
                    .when(guess, |d| {
                        d.child(div().one_line().text_size(ui_px(12.)).text_color(Theme::text_dim()).child(tr("The environment's packages cannot be read here: import names are partly a guess")))
                    }),
            )
            .child(ui_kit::button("req-again", tr("Check Again"), c.report.is_some(), false).on_click(cx.listener(|this, _, _, cx| this.check_requirements(cx))))
            .child(ui_kit::button("req-back", tr("Back to Packages"), true, false).on_click(cx.listener(|this, _, _, cx| {
                if let Some(p) = this.packages.as_mut() {
                    p.check = None;
                }
                cx.notify();
            })));
        let list = uniform_list("req-rows", c.rows.len(), cx.processor(|this, range: std::ops::Range<usize>, _, cx| this.requirement_rows(range, cx)))
            .flex_1()
            .track_scroll(c.scroll.clone());
        Some(div().flex_1().min_h_0().flex().flex_col().text_size(ui_px(13.)).child(header).child(list).into_any_element())
    }

    fn requirement_rows(&self, range: std::ops::Range<usize>, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let Some(c) = self.packages.as_ref().and_then(|p| p.check.as_ref()) else { return Vec::new() };
        let line = |i: usize| div().id(("req-row", i)).w_full().h(ui_px(26.)).px(px(10.)).flex().items_center().gap(px(10.));
        let small = |text: String| div().flex_1().min_w_0().one_line().text_size(ui_px(12.)).text_color(Theme::text_muted()).child(text);
        let mut out = Vec::new();
        for i in range {
            let Some(row) = c.rows.get(i) else { continue };
            let (name, detail, label) = match row {
                Row::Heading(title, all) => {
                    let all = *all;
                    let label = if all == Some(All::Remove) { tr("Remove All") } else { tr("Add All") };
                    let button = all.map(|all| {
                        ui_kit::button("req-all", label, true, false).h(ui_px(20.)).on_click(cx.listener(move |this, _, _, cx| {
                            this.fix_requirements(
                                move |r| match r {
                                    Row::Unused(u) => all == All::Remove && u.doubt.is_none(),
                                    Row::Missing(_) => all == All::Add,
                                    Row::Heading(..) => false,
                                },
                                cx,
                            )
                        }))
                    });
                    out.push(line(i).child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(*title)).children(button).into_any_element());
                    continue;
                }
                Row::Unused(u) => {
                    let file = u.file.strip_prefix(&self.root).unwrap_or(&u.file).to_string_lossy().replace('\\', "/");
                    let detail = u.doubt.as_ref().map_or(file.clone(), |d| format!("{file} · {d}"));
                    (u.declared.spec.clone(), detail, tr("Remove"))
                }
                Row::Missing(m) => {
                    let at = format!("{}:{}", m.at.0, m.at.1 + 1);
                    let at = if m.files > 1 { trf("{place} and {n} more files", &[("place", &at), ("n", &(m.files - 1).to_string())]) } else { at };
                    let target = m.target.strip_prefix(&self.root).unwrap_or(&m.target).to_string_lossy().replace('\\', "/");
                    let what = match &m.version {
                        Some(v) => trf("import {module} in {place} · {version} is installed · goes to {file}", &[("module", &m.module), ("place", &at), ("version", v), ("file", &target)]),
                        None => trf("import {module} in {place} · not installed · goes to {file}", &[("module", &m.module), ("place", &at), ("file", &target)]),
                    };
                    (m.name.clone(), what, tr("Add"))
                }
            };
            let tip = detail.clone();
            out.push(
                line(i)
                    .cursor_pointer()
                    .tooltip(move |_, cx| cx.new(|_| super::Tip(tip.clone().into())).into())
                    .hover(|s| s.bg(Theme::hover_row()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let row = this.packages.as_ref().and_then(|p| p.check.as_ref()).and_then(|c| c.rows.get(i)).cloned();
                        if let Some(row) = row {
                            this.open_requirement(&row, window, cx);
                        }
                    }))
                    .child(div().w(ui_px(170.)).flex_shrink_0().one_line().child(name))
                    .child(small(detail))
                    .child(ui_kit::button("req-fix", label, true, false).h(ui_px(20.)).on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let row = this.packages.as_ref().and_then(|p| p.check.as_ref()).and_then(|c| c.rows.get(i)).cloned();
                        match row {
                            Some(Row::Unused(u)) => this.fix_requirements(move |r| matches!(r, Row::Unused(x) if *x == u), cx),
                            Some(Row::Missing(m)) => this.fix_requirements(move |r| matches!(r, Row::Missing(x) if *x == m), cx),
                            _ => {}
                        }
                    })))
                    .into_any_element(),
            );
        }
        out
    }

    /// Whether `name` is in the report, and in which part: for the smoke.
    #[cfg(feature = "smoke")]
    pub(super) fn requirement_state(&self, name: &str) -> Option<&'static str> {
        let r = self.packages.as_ref()?.check.as_ref()?.report.as_ref()?;
        let same = |n: &str| normalize(n) == normalize(name);
        if r.missing.iter().any(|m| same(&m.name)) {
            return Some("missing");
        }
        let u = r.unused.iter().find(|u| same(&u.declared.name));
        Some(u.map_or("fine", |u| if u.doubt.is_some() { "maybe unused" } else { "unused" }))
    }

    /// Presses the button of `name`'s row.
    #[cfg(feature = "smoke")]
    pub(super) fn requirement_fix(&mut self, name: &str, cx: &mut Context<Self>) {
        let name = normalize(name);
        self.fix_requirements(
            move |r| match r {
                Row::Unused(u) => normalize(&u.declared.name) == name,
                Row::Missing(m) => normalize(&m.name) == name,
                Row::Heading(..) => false,
            },
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_count_characters() {
        let text = "# привіт 🙂 x\nflask\n";
        let at = text.find("flask").unwrap();
        let e = edit(text, at..at + 5, String::new());
        assert_eq!((e.start, e.end), (lint::Pos { line: 1, col: 0 }, lint::Pos { line: 1, col: 5 }));
        let at = text.find('x').unwrap();
        assert_eq!(edit(text, at..at, "y".into()).start.col, 11);
    }
}
