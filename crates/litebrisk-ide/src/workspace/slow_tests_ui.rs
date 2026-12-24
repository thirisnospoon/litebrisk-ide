//! Profiler › Slow Tests: where the time of the last test run went (`run::test_times`): the
//! fixtures with what they cost over the whole run and what a wider scope would change, the
//! slowest tests with their setup and teardown apart, and the import of the test modules.

use super::profile_ui::{header_tabs, View};
use super::report_list::{Line, ReportEvent, ReportList};
use super::{BottomTool, Workspace};
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{div, AnyElement, Context, Entity, Window};
use i18n::{tr, trf};
use run::pytest::format_duration;
use run::test_times::{wider, Fixture, Times};
use std::collections::HashSet;
use std::path::PathBuf;

/// The slowest ones are listed; the rest of thousands would only hide them.
const SHOWN: usize = 200;

#[derive(Default)]
pub(super) struct SlowTests {
    list: Option<Entity<ReportList>>,
    name: String,
    times: Option<Times>,
    /// Where each row leads.
    rows: Vec<Row>,
    /// Closed sections.
    closed: HashSet<&'static str>,
}

#[derive(Clone, Default)]
struct Row {
    section: Option<&'static str>,
    at: Option<(PathBuf, usize)>,
}

fn at(file: PathBuf, line: Option<usize>) -> Option<(PathBuf, usize)> {
    (!file.as_os_str().is_empty()).then(|| (file, line.unwrap_or(1).saturating_sub(1)))
}

fn scope_note(f: &Fixture) -> String {
    let times = trf("scope '{scope}', set up {n}×", &[("scope", &f.scope), ("n", &f.count.to_string())]);
    if f.library { format!("{times}  ·  {}", tr("comes with a package")) } else { times }
}

/// What a wider scope would change, without a promise.
fn advice(f: &Fixture, all: &[Fixture]) -> Option<String> {
    let w = wider(f, all)?;
    let args = [("scope", w.scope.to_string()), ("times", w.times.to_string()), ("now", f.count.to_string()), ("time", format_duration(w.saves))];
    let args = args.each_ref().map(|(k, v)| (*k, v.as_str()));
    let mut s = trf("With scope '{scope}' set up {times}× instead of {now}×: up to {time} less, if no test changes it", &args);
    if let Some(b) = &w.blocked {
        s.push_str("  ·  ");
        s.push_str(&trf("pytest refuses that while it asks for '{fixture}', which is made more often", &[("fixture", b)]));
    }
    Some(s)
}

fn rows(t: &Times, closed: &HashSet<&'static str>) -> Vec<(Line, Row)> {
    let mut out: Vec<(Line, Row)> = Vec::new();
    let time = |s: f64| gpui::SharedString::from(if s > 0.0 { format_duration(s) } else { String::new() });
    let cells = |setup: f64, call: f64, teardown: f64, all: f64| vec![time(setup), time(call), time(teardown), time(all)];
    let head = |title: &'static str, n: usize, sum: Vec<gpui::SharedString>| {
        let note = if n > SHOWN { trf("the slowest {n} of {all}", &[("n", &SHOWN.to_string()), ("all", &n.to_string())]) } else { n.to_string() };
        let line = Line { open: Some(!closed.contains(title)), heading: true, text: tr(title).into(), note: note.into(), cells: sum, ..Default::default() };
        (line, Row { section: Some(title), at: None })
    };
    const FIXTURES: &str = i18n::mark("Fixtures");
    const TESTS: &str = i18n::mark("Tests");
    const MODULES: &str = i18n::mark("Import of test modules");
    if !t.fixtures.is_empty() {
        let sum = |f: fn(&Fixture) -> f64| t.fixtures.iter().map(f).sum::<f64>();
        out.push(head(FIXTURES, t.fixtures.len(), cells(sum(|f| f.setup), 0.0, sum(|f| f.teardown), sum(Fixture::total))));
        for f in t.fixtures.iter().take(SHOWN).filter(|_| !closed.contains(FIXTURES)) {
            let line = Line { depth: 1, dim: f.library, text: f.name.clone().into(), note: scope_note(f).into(), cells: cells(f.setup, 0.0, f.teardown, f.total()), ..Default::default() };
            let place = at(PathBuf::from(&f.file), f.line);
            out.push((line, Row { section: None, at: place.clone() }));
            if let Some(a) = advice(f, &t.fixtures) {
                out.push((Line { depth: 2, warn: true, text: a.into(), ..Default::default() }, Row { section: None, at: place }));
            }
        }
    }
    if !t.tests.is_empty() {
        out.push(head(TESTS, t.tests.len(), cells(t.setup, t.call, t.teardown, t.setup + t.call + t.teardown)));
        for s in t.tests.iter().take(SHOWN).filter(|_| !closed.contains(TESTS)) {
            let c = match s.phases {
                Some([a, b, c]) => cells(a, b, c, s.seconds),
                None => cells(0.0, 0.0, 0.0, s.seconds),
            };
            let (module, name) = s.id.split_once("::").unwrap_or(("", &s.id));
            let line = Line { depth: 1, text: name.to_string().into(), note: module.to_string().into(), cells: c, ..Default::default() };
            out.push((line, Row { section: None, at: s.file.clone().and_then(|f| at(f, s.line)) }));
        }
    }
    if !t.modules.is_empty() {
        out.push(head(MODULES, t.modules.len(), cells(0.0, 0.0, 0.0, t.import)));
        for m in t.modules.iter().take(SHOWN).filter(|_| !closed.contains(MODULES)) {
            let line = Line { depth: 1, text: m.id.clone().into(), cells: cells(0.0, 0.0, 0.0, m.seconds), ..Default::default() };
            out.push((line, Row { section: None, at: at(m.file.clone(), None) }));
        }
    }
    out
}

fn summary(name: &str, t: &Times) -> String {
    let s = format_duration;
    let args = [("name", name.to_string()), ("all", s(t.all())), ("setup", s(t.setup)), ("call", s(t.call)), ("teardown", s(t.teardown)), ("import", s(t.import))];
    trf("'{name}': {all}  ·  setup {setup}, tests {call}, teardown {teardown}, import {import}", &args.each_ref().map(|(k, v)| (*k, v.as_str())))
}

impl Workspace {
    /// Slow Tests: of the test run shown in the Run window.
    pub(super) fn slow_tests(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let found = self.runs.panel.as_ref().and_then(|p| p.read(cx).test_times());
        // Another run tab: what was read before stays.
        if let Some((name, times)) = found {
            (self.profile.tests.name, self.profile.tests.times) = (name, Some(times));
            self.slow_tests_rows(true, window, cx);
        }
        self.bottom = Some(BottomTool::Profiler);
        self.profile.view = View::Tests;
        window.focus(&self.profile.focus);
        cx.notify();
    }

    fn slow_tests_rows(&mut self, fresh: bool, window: &mut Window, cx: &mut Context<Self>) {
        let list = match &self.profile.tests.list {
            Some(l) => l.clone(),
            None => {
                let focus = self.profile.focus.clone();
                let l = cx.new(|_| ReportList::new(focus, 92.));
                cx.subscribe_in(&l, window, |this, _, ev, window, cx| this.slow_tests_event(ev, window, cx)).detach();
                self.profile.tests.list = Some(l.clone());
                l
            }
        };
        let s = &mut self.profile.tests;
        let Some(times) = &s.times else { return };
        let (lines, rows) = rows(times, &s.closed).into_iter().unzip();
        s.rows = rows;
        list.update(cx, |l, cx| if fresh { l.show(lines, cx) } else { l.update_lines(lines, cx) });
        cx.notify();
    }

    #[cfg(feature = "smoke")]
    pub(super) fn slow_tests_lines(&self, cx: &gpui::App) -> Vec<String> {
        let list = self.profile.tests.list.as_ref().map(|l| l.read(cx).lines().iter().map(|l| format!("{} | {} | {}", l.text, l.note, l.cells.join(" "))).collect());
        list.unwrap_or_default()
    }

    fn slow_tests_event(&mut self, ev: &ReportEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            ReportEvent::FocusEditor => self.focus_editor(window, cx),
            ReportEvent::Fold(i) => {
                let Some(title) = self.profile.tests.rows.get(*i).and_then(|r| r.section) else { return };
                if !self.profile.tests.closed.remove(title) {
                    self.profile.tests.closed.insert(title);
                }
                self.slow_tests_rows(false, window, cx);
            }
            ReportEvent::Open(i) => {
                if let Some((path, line)) = self.profile.tests.rows.get(*i).and_then(|r| r.at.clone()).filter(|(p, _)| p.is_file()) {
                    self.navigate_to(super::lsp_ui::NavPos { path, line, col: 0 }, window, cx);
                }
            }
            ReportEvent::Check(_) | ReportEvent::Press(..) => {}
        }
        cx.notify();
    }

    pub(super) fn render_slow_tests(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.profile.tests;
        let text = s.times.as_ref().map(|t| summary(&s.name, t)).unwrap_or_default();
        let apart = s.times.as_ref().is_none_or(|t| t.tests.iter().any(|t| t.phases.is_some()));
        let header = ui_kit::tool_header()
            .border_b_1()
            .border_color(Theme::divider())
            .children(header_tabs(View::Tests, cx))
            .child(div().flex_1().min_w_0().one_line().text_size(ui_px(12.)).text_color(Theme::text_muted()).child(text))
            .child(div().flex_none().text_size(ui_px(12.)).text_color(Theme::text_dim()).child(if apart {
                tr("setup, test, teardown, all")
            } else {
                tr("this runner does not tell setup and teardown apart")
            }));
        let body = match &s.times {
            Some(t) if !t.tests.is_empty() || !t.modules.is_empty() => div().flex_1().min_h_0().children(s.list.clone()).into_any_element(),
            _ => ui_kit::empty_state("timer", tr("Run tests first, then open their tab in the Run window and choose Slow Tests in its ⋮ menu").to_string()).into_any_element(),
        };
        div()
            .id("slow-tests")
            .size_full()
            .flex()
            .flex_col()
            .track_focus(&self.profile.focus)
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, _, cx| {
                if let Some(l) = this.profile.tests.list.clone() {
                    l.update(cx, |l, cx| l.key(&e.keystroke, cx));
                }
            }))
            .child(header)
            .child(body)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use run::test_times::{ModuleTime, Slow};

    #[test]
    fn sections_and_advice() {
        let db = Fixture { name: "db".into(), scope: "function".into(), file: "conftest.py".into(), line: Some(4), count: 10, setup: 5.0, modules: 1, params: 1, ..Default::default() };
        let t = Times {
            tests: vec![Slow { id: "tests/test_a.py::test_x".into(), seconds: 2.0, phases: Some([1.0, 1.0, 0.0]), file: None, line: None }],
            fixtures: vec![db],
            modules: vec![ModuleTime { id: "tests/test_a.py".into(), file: "test_a.py".into(), seconds: 0.5 }],
            ..Default::default()
        };
        let all = rows(&t, &HashSet::new());
        let texts: Vec<String> = all.iter().map(|(l, _)| l.text.to_string()).collect();
        assert_eq!((texts.len(), texts[1].as_str(), texts[4].as_str(), texts[6].as_str()), (7, "db", "test_x", "tests/test_a.py"));
        assert!(texts[2].starts_with("With scope 'module' set up 1× instead of 10×: up to 4 sec 500 ms less"), "{}", texts[2]);
        assert_eq!(all[1].1.at, Some((PathBuf::from("conftest.py"), 3)));
        assert_eq!(rows(&t, &["Fixtures"].into()).len(), 5);
        assert!(rows(&Times::default(), &HashSet::new()).is_empty());
    }
}
