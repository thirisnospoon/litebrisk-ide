//! Run Tests on Several Pythons…: the chosen tests run in one environment after another
//! (`run::matrix`), and one table shows them by version, those that differ first. An
//! environment is made only after its commands were shown and agreed to.

use super::git_merge_ui::dialog_frame;
use super::packages_ui::spinner;
use super::report_list::{Line, ReportEvent, ReportList};
use super::Workspace;
use crate::theme::{mono_font, ui_px, Theme};
use crate::ui_kit;
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{div, px, AnyElement, Context, Entity, FocusHandle, KeyDownEvent, Window};
use i18n::{tr, trf};
use run::env::logged::{self, Failure, Log};
use run::matrix::{self, Env, Found, Group, Origin, Row, Run};
use run::pytest::{format_duration, TestStatus};
use run::{RunConfig, RunKind};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// The width of a version's column.
const CELL: f32 = 92.;

enum Outcome {
    Waiting,
    Running,
    Done(Run),
    Failed(String),
}

struct Column {
    env: Env,
    outcome: Outcome,
}

/// An environment that is about to be made.
struct Making {
    version: String,
    base: Option<PathBuf>,
    /// The commands as they are shown before they run.
    lines: Vec<String>,
    log: Option<Log>,
    error: Option<String>,
}

pub(super) struct TestPythons {
    /// The table outlives its window: it opens again with the last one.
    open: bool,
    cfg: RunConfig,
    found: Option<Found>,
    uv: Option<PathBuf>,
    chosen: HashSet<PathBuf>,
    at: usize,
    columns: Vec<Column>,
    /// The table is shown, not the choice of the environments.
    results: bool,
    working: Option<Arc<AtomicBool>>,
    making: Option<Making>,
    list: Entity<ReportList>,
    rows: Vec<Shown>,
    table: Vec<Row>,
    closed: HashSet<&'static str>,
    opened: HashSet<String>,
    focus: FocusHandle,
    back: Option<FocusHandle>,
}

impl Drop for TestPythons {
    fn drop(&mut self) {
        if let Some(c) = &self.working {
            c.store(true, Ordering::Relaxed);
        }
    }
}

#[derive(Clone, Copy)]
enum Shown {
    Group(&'static str),
    Test(usize),
}

fn group_title(g: Group) -> &'static str {
    match g {
        Group::Differs => i18n::mark("Not the same everywhere"),
        Group::FailsEverywhere => i18n::mark("Fail everywhere"),
        Group::Same => i18n::mark("The same everywhere"),
    }
}

fn origin_text(e: &Env, root: &std::path::Path) -> String {
    match &e.origin {
        Origin::Project => run::Interpreter::venv_dir_of(&e.python).map(|d| run::relativize(root, &d)).unwrap_or_else(|| tr("the project's environment").into()),
        Origin::Tox(n) => format!("tox: {n}"),
        Origin::Nox(n) => format!("nox: {n}"),
        Origin::Made => tr("made for these runs").into(),
        Origin::System => e.python.display().to_string(),
    }
}

fn cell(c: Option<&matrix::Outcome>, ran: bool) -> String {
    match c {
        Some(o) => match o.status {
            TestStatus::Passed => format!("✓ {}", format_duration(o.seconds)),
            TestStatus::Skipped => tr("skipped").into(),
            TestStatus::Failed | TestStatus::Error => format!("✗ {}", tr("failed")),
            TestStatus::Pending | TestStatus::Running => tr("not finished").into(),
        },
        None if ran => tr("no such test").into(),
        None => String::new(),
    }
}

fn lines(table: &[Row], columns: &[(String, bool)], closed: &HashSet<&'static str>, opened: &HashSet<String>) -> Vec<(Line, Shown)> {
    let mut out: Vec<(Line, Shown)> = Vec::new();
    for g in [Group::Differs, Group::FailsEverywhere, Group::Same] {
        let of: Vec<usize> = (0..table.len()).filter(|i| table[*i].group == g).collect();
        if of.is_empty() {
            continue;
        }
        let title = group_title(g);
        let open = !closed.contains(title);
        out.push((Line { open: Some(open), heading: true, text: tr(title).into(), note: of.len().to_string().into(), ..Default::default() }, Shown::Group(title)));
        for i in of.into_iter().filter(|_| open) {
            let r = &table[i];
            let (module, name) = r.id.split_once("::").unwrap_or(("", &r.id));
            let failures: Vec<(&str, &str)> = r.cells.iter().zip(columns).filter_map(|(c, (v, _))| Some((v.as_str(), c.as_ref()?.message.as_str()))).filter(|(_, m)| !m.is_empty()).collect();
            let unfolded = opened.contains(&r.id);
            let cells = r.cells.iter().zip(columns).map(|(c, (_, ran))| cell(c.as_ref(), *ran).into()).collect();
            let open = (!failures.is_empty()).then_some(unfolded);
            out.push((Line { depth: 1, open, text: name.to_string().into(), note: module.to_string().into(), cells, ..Default::default() }, Shown::Test(i)));
            if unfolded {
                out.extend(failures.into_iter().map(|(v, m)| (Line { depth: 3, dim: true, text: format!("{v}: {m}").into(), ..Default::default() }, Shown::Test(i))));
            }
        }
    }
    out
}

impl TestPythons {
    fn select(&mut self, cx: &mut Context<Workspace>) {
        // Everything that can run is chosen at the start.
        let Some(f) = &self.found else { return };
        self.chosen = f.envs.iter().filter(|e| e.ready).map(|e| e.python.clone()).collect();
        self.at = 0;
        cx.notify();
    }

    fn refresh(&mut self, fresh: bool, cx: &mut Context<Workspace>) {
        let runs: Vec<Option<Run>> = self.columns.iter().map(|c| if let Outcome::Done(r) = &c.outcome { Some(r.clone()) } else { None }).collect();
        self.table = matrix::table(&runs);
        self.relist(fresh, cx);
    }

    fn relist(&mut self, fresh: bool, cx: &mut Context<Workspace>) {
        let columns: Vec<(String, bool)> = self.columns.iter().map(|c| (c.env.version.clone(), matches!(&c.outcome, Outcome::Done(r) if r.error.is_none()))).collect();
        let (lines, rows) = lines(&self.table, &columns, &self.closed, &self.opened).into_iter().unzip();
        self.rows = rows;
        self.list.update(cx, |l, cx| if fresh { l.show(lines, cx) } else { l.update_lines(lines, cx) });
        cx.notify();
    }
}

/// The interpreters with "can run the tests", whether the runs are over, the rows of the table.
#[cfg(feature = "smoke")]
type PythonsState = (Vec<(String, bool)>, bool, Vec<String>);

impl Workspace {
    /// The tests to run: the one selected in the Run window, those at the caret, or the
    /// selected configuration.
    fn tests_config(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<RunConfig> {
        let tests = |c: &RunConfig| matches!(c.kind, RunKind::Pytest | RunKind::Unittest | RunKind::Doctest);
        let selected = self.run_panel_focused(window, cx).then(|| self.runs.panel.as_ref()?.read(cx).selected_config()).flatten();
        let context = selected.filter(tests).or_else(|| self.context_config(window, cx).filter(tests));
        self.reload_runs(cx);
        context.or_else(|| self.runs.file.selected_config().filter(|c| tests(c)).cloned()).or_else(|| {
            // Nothing says which: all of them.
            let mut c = RunConfig::for_tests_with(&self.root, &self.root, &[], self.default_test_kind(cx));
            c.target.clear();
            tests(&c).then_some(c)
        })
    }

    /// Run Tests on Several Pythons…
    pub(super) fn test_pythons(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.require_trust(cx) {
            return;
        }
        let Some(cfg) = self.tests_config(window, cx) else {
            return self.show_toast(tr("Put the caret on a pytest or unittest test first").into(), true, cx);
        };
        let back = window.focused(cx);
        // The runs going on, or the last table of the same tests.
        if let Some(t) = self.building.pythons.as_mut().filter(|t| t.working.is_some() || t.results && t.cfg.target == cfg.target && t.cfg.kind == cfg.kind) {
            (t.open, t.back) = (true, back);
            window.focus(&t.focus);
            return cx.notify();
        }
        let focus = cx.focus_handle();
        let list = cx.new(|_| ReportList::new(focus.clone(), CELL));
        cx.subscribe_in(&list, window, |this, _, ev, window, cx| this.pythons_event(ev, window, cx)).detach();
        window.focus(&focus);
        self.building.pythons = Some(TestPythons {
            open: true,
            cfg,
            found: None,
            uv: None,
            chosen: HashSet::new(),
            at: 0,
            columns: Vec::new(),
            results: false,
            working: None,
            making: None,
            list,
            rows: Vec::new(),
            table: Vec::new(),
            closed: HashSet::new(),
            opened: HashSet::new(),
            focus,
            back,
        });
        self.find_pythons(cx);
        cx.notify();
    }

    fn find_pythons(&mut self, cx: &mut Context<Self>) {
        let Some(t) = self.building.pythons.as_ref() else { return };
        let (root, kind, list) = (self.root.clone(), t.cfg.kind, t.list.entity_id());
        let task = cx.background_executor().spawn(async move { (matrix::find(&root, kind), run::pyproj::find_tool(run::pyproj::Manager::Uv, None)) });
        cx.spawn(async move |this, cx| {
            let (found, uv) = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(t) = this.building.pythons.as_mut().filter(|t| t.list.entity_id() == list) else { return };
                (t.found, t.uv) = (Some(found), uv);
                t.select(cx);
            });
        })
        .detach();
    }

    fn close_pythons(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.building.pythons.as_mut() else { return };
        t.open = false;
        match t.back.take() {
            Some(f) => window.focus(&f),
            None => self.focus_editor(window, cx),
        }
        cx.notify();
    }

    /// Runs the tests in the chosen environments, one after another: tests may share files, a
    /// port or a database.
    fn run_pythons(&mut self, cx: &mut Context<Self>) {
        self.save_all(cx);
        let Some(t) = self.building.pythons.as_mut().filter(|t| t.working.is_none()) else { return };
        let Some(found) = &t.found else { return };
        t.columns = found.envs.iter().filter(|e| t.chosen.contains(&e.python)).map(|e| Column { env: e.clone(), outcome: Outcome::Waiting }).collect();
        if t.columns.is_empty() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        t.working = Some(cancel.clone());
        t.results = true;
        t.opened.clear();
        t.refresh(true, cx);
        let (root, cfg) = (self.root.clone(), t.cfg.clone());
        let envs: Vec<Env> = t.columns.iter().map(|c| c.env.clone()).collect();
        cx.spawn(async move |this, cx| {
            for (i, env) in envs.into_iter().enumerate() {
                let mine = |this: &mut Self| this.building.pythons.as_ref().is_some_and(|t| t.working.as_ref().is_some_and(|w| Arc::ptr_eq(w, &cancel)));
                let started = this.update(cx, |this, cx| {
                    if !mine(this) {
                        return false;
                    }
                    if let Some(c) = this.building.pythons.as_mut().and_then(|t| t.columns.get_mut(i)) {
                        c.outcome = Outcome::Running;
                    }
                    cx.notify();
                    true
                });
                if !started.unwrap_or(false) {
                    return;
                }
                let (root, cfg, stop) = (root.clone(), cfg.clone(), cancel.clone());
                let res = cx.background_executor().spawn(async move { matrix::run(&root, &cfg, &env.python, &Log::default(), &stop) }).await;
                let go_on = this.update(cx, |this, cx| {
                    if !mine(this) {
                        return false;
                    }
                    let Some(t) = this.building.pythons.as_mut() else { return false };
                    let stopped = res == Err(Failure::Cancelled);
                    if let Some(c) = t.columns.get_mut(i) {
                        c.outcome = match res {
                            Ok(r) => Outcome::Done(r),
                            Err(Failure::Failed(e)) => Outcome::Failed(e),
                            Err(Failure::Cancelled) => Outcome::Failed(tr("Stopped").into()),
                        };
                    }
                    t.refresh(false, cx);
                    !stopped
                });
                if !go_on.unwrap_or(false) {
                    break;
                }
            }
            let _ = this.update(cx, |this, cx| {
                let Some(t) = this.building.pythons.as_mut().filter(|t| t.working.as_ref().is_some_and(|w| Arc::ptr_eq(w, &cancel))) else { return };
                t.working = None;
                for c in t.columns.iter_mut().filter(|c| matches!(c.outcome, Outcome::Waiting)) {
                    c.outcome = Outcome::Failed(tr("Stopped").into());
                }
                if !t.open {
                    let differ = t.table.iter().filter(|r| r.group == Group::Differs).count();
                    this.status = trf("Tests on several Pythons: {n} are not the same everywhere", &[("n", &differ.to_string())]);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Shows the commands that would make an environment.
    fn ask_python(&mut self, version: String, base: Option<PathBuf>, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let Some(t) = self.building.pythons.as_mut() else { return };
        let Some(commands) = matrix::make_commands(&root, &version, base.as_deref(), t.uv.as_deref()) else { return };
        t.making = Some(Making { version, base, lines: commands.iter().map(logged::command_line).collect(), log: None, error: None });
        cx.notify();
    }

    fn make_python(&mut self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let Some(t) = self.building.pythons.as_mut().filter(|t| t.working.is_none()) else { return };
        let Some(m) = t.making.as_mut() else { return };
        let Some(commands) = matrix::make_commands(&root, &m.version, m.base.as_deref(), t.uv.as_deref()) else { return };
        let (cancel, log, version) = (Arc::new(AtomicBool::new(false)), Log::default(), m.version.clone());
        (m.log, m.error) = (Some(log.clone()), None);
        t.working = Some(cancel.clone());
        let task = {
            let cancel = cancel.clone();
            cx.background_executor().spawn(async move { matrix::make(&root, &version, commands, &log, &cancel) })
        };
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(t) = this.building.pythons.as_mut().filter(|t| t.working.as_ref().is_some_and(|w| Arc::ptr_eq(w, &cancel))) else { return };
                t.working = None;
                match res {
                    Ok(()) => {
                        (t.making, t.found) = (None, None);
                        this.find_pythons(cx);
                    }
                    Err(e) => {
                        if let Some(m) = t.making.as_mut() {
                            m.log = None;
                            m.error = Some(match e {
                                Failure::Cancelled => tr("Stopped").into(),
                                Failure::Failed(e) => e,
                            });
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn pythons_event(&mut self, ev: &ReportEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.building.pythons.as_mut() else { return };
        match ev {
            ReportEvent::Fold(i) => {
                match t.rows.get(*i) {
                    Some(Shown::Group(g)) => {
                        if !t.closed.remove(g) {
                            t.closed.insert(g);
                        }
                    }
                    Some(Shown::Test(r)) => {
                        let Some(id) = t.table.get(*r).map(|r| r.id.clone()) else { return };
                        if !t.opened.remove(&id) {
                            t.opened.insert(id);
                        }
                    }
                    None => return,
                }
                t.relist(false, cx);
            }
            ReportEvent::Open(i) => {
                let Some(Shown::Test(r)) = t.rows.get(*i).copied() else { return };
                let Some((path, line)) = t.table.get(r).and_then(|r| Some((r.file.clone()?, r.line.unwrap_or(1)))) else { return };
                // The table is there again with the same action.
                t.open = false;
                self.navigate_to(super::lsp_ui::NavPos { path, line: line.saturating_sub(1), col: 0 }, window, cx);
            }
            ReportEvent::FocusEditor => self.close_pythons(window, cx),
            ReportEvent::Check(_) | ReportEvent::Press(..) => {}
        }
        cx.notify();
    }

    pub(super) fn test_pythons_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(t) = self.building.pythons.as_mut().filter(|t| t.open) else { return false };
        let k = &e.keystroke;
        let n = t.found.as_ref().map_or(0, |f| f.envs.len());
        match k.key.as_str() {
            "escape" => match &t.working {
                // Making an environment stops; test runs go on without the window.
                Some(c) if t.making.is_some() => c.store(true, Ordering::Relaxed),
                None if t.making.is_some() => t.making = None,
                _ => self.close_pythons(window, cx),
            },
            "enter" if t.making.is_some() => self.make_python(cx),
            _ if t.making.is_some() => {}
            "enter" if !t.results => self.run_pythons(cx),
            _ if t.results => {
                let list = t.list.clone();
                list.update(cx, |l, cx| l.key(k, cx));
            }
            "up" => t.at = t.at.saturating_sub(1),
            "down" => t.at = (t.at + 1).min(n.saturating_sub(1)),
            "space" => {
                let at = t.at;
                self.check_python(at, cx);
            }
            _ => {}
        }
        cx.notify();
        true
    }

    fn check_python(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(t) = self.building.pythons.as_mut() else { return };
        t.at = i;
        if let Some(e) = t.found.as_ref().and_then(|f| f.envs.get(i)).filter(|e| e.ready) {
            if !t.chosen.remove(&e.python) {
                t.chosen.insert(e.python.clone());
            }
        }
        cx.notify();
    }

    #[cfg(feature = "smoke")]
    pub(super) fn pythons_state(&self, cx: &gpui::App) -> Option<PythonsState> {
        let t = self.building.pythons.as_ref()?;
        let envs = t.found.as_ref()?.envs.iter().map(|e| (e.version.clone(), e.ready)).collect();
        let lines = t.list.read(cx).lines().iter().map(|l| format!("{}{} | {}", " ".repeat(l.depth), l.text, l.cells.join(" | "))).collect();
        Some((envs, t.results && t.working.is_none(), lines))
    }

    pub(super) fn render_test_pythons(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.building.pythons.as_ref().filter(|t| t.open)?;
        let body = if let Some(m) = &t.making {
            self.render_making(t, m, cx)
        } else if t.results {
            self.render_matrix(t, cx)
        } else {
            self.render_pythons(t, cx)
        };
        let body = body.track_focus(&t.focus);
        Some(div().absolute().top_0().left_0().size_full().flex().justify_center().items_start().pt(px(30.)).occlude().child(body).into_any_element())
    }

    /// Which environments: a checkbox each, and what can be made.
    fn render_pythons(&self, t: &TestPythons, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let dim = |s: String| div().text_size(ui_px(12.)).text_color(Theme::text_dim()).child(s);
        let mut list = Vec::new();
        for (i, e) in t.found.iter().flat_map(|f| &f.envs).enumerate() {
            let on = t.chosen.contains(&e.python);
            let label = div().w(ui_px(92.)).flex_none().when(!e.ready, |d| d.text_color(Theme::text_muted())).child(format!("Python {}", e.full));
            let place = div().flex_1().min_w_0().one_line().text_size(ui_px(12.)).text_color(Theme::text_dim()).child(if e.ready { origin_text(e, &self.root) } else { format!("{}  ·  {}", tr("no pytest"), origin_text(e, &self.root)) });
            let row = div().id(("py-env", i)).h(ui_px(28.)).px(px(8.)).rounded(px(5.)).flex().items_center().gap(px(8.)).when(i == t.at, |d| d.bg(Theme::selection_row()));
            let (version, base) = (e.version.clone(), e.python.clone());
            list.push(
                row.when(e.ready, |d| {
                    d.cursor_pointer().child(ui_kit::checkbox(("py-check", i), on, false, "", "").flex_none()).on_click(cx.listener(move |this, _, _, cx| this.check_python(i, cx)))
                })
                .when(!e.ready, |d| d.child(div().w(ui_px(24.)).flex_none()))
                .child(label)
                .child(place)
                .when(!e.ready, |d| {
                    d.child(ui_kit::button("py-make", tr("Make an Environment…"), true, false).on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.ask_python(version.clone(), Some(base.clone()), cx);
                    })))
                })
                .into_any_element(),
            );
        }
        let missing = t.found.as_ref().map(|f| f.missing.clone()).unwrap_or_default();
        if !missing.is_empty() {
            let row = div().flex().flex_wrap().items_center().gap(px(6.)).pl(px(8.)).pt(px(6.)).child(dim(tr("Not on this computer:").into()));
            // Only uv can get a Python.
            let row = if t.uv.is_some() {
                row.children(missing.into_iter().enumerate().map(|(i, v)| {
                    ui_kit::chip(("py-get", i), trf("Get {version}…", &[("version", &v)]), false, false).on_click(cx.listener(move |this, _, _, cx| this.ask_python(v.clone(), None, cx)))
                }))
            } else {
                row.child(dim(missing.join(", ")))
            };
            list.push(row.into_any_element());
        }
        if let Some(names) = t.found.as_ref().map(|f| &f.declared).filter(|d| !d.is_empty()) {
            let names = names.iter().take(12).cloned().collect::<Vec<_>>().join(", ");
            list.push(dim(trf("In the tox configuration, not made yet: {names}. `tox run --notest` makes them", &[("names", &names)])).pl(px(8.)).pt(px(6.)).into_any_element());
        }
        let looking = t.found.is_none().then(|| div().flex().items_center().gap(px(8.)).child(spinner("py-spin")).child(dim(tr("Looking for interpreters…").into())));
        let ready = !t.chosen.is_empty();
        dialog_frame("test-pythons", 640., tr("Run Tests on Several Pythons"))
            .child(div().flex_none().pb(px(8.)).one_line().text_color(Theme::text_muted()).child(t.cfg.name.clone()))
            .child(div().id("py-envs").flex_1().min_h(ui_px(90.)).overflow_y_scroll().flex().flex_col().children(looking).children(list))
            .child(
                div()
                    .flex_none()
                    .pt(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().one_line().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(tr("One after another · ↑ ↓ Space choose · Enter run")))
                    .child(ui_kit::button("py-cancel", tr("Cancel"), true, false).on_click(cx.listener(|this, _, w, cx| this.close_pythons(w, cx))))
                    .child(ui_kit::button("py-run", tr("Run Tests"), ready, true).when(ready, |b| b.on_click(cx.listener(|this, _, _, cx| this.run_pythons(cx))))),
            )
    }

    /// The question before an environment is made, and the progress.
    fn render_making(&self, t: &TestPythons, m: &Making, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let busy = t.working.is_some();
        let commands = m.lines.iter().map(|l| div().child(l.clone()));
        let state = match (&m.log, &m.error) {
            (Some(log), _) => div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(spinner("py-make-spin"))
                .child(div().min_w_0().one_line().text_size(ui_px(12.)).text_color(Theme::text_muted()).child(log.last().unwrap_or_default())),
            (None, Some(e)) => div().text_color(Theme::error()).text_size(ui_px(12.)).child(e.clone()),
            _ => div(),
        };
        dialog_frame("test-pythons-make", 640., tr("Make an Environment"))
            .child(div().flex_none().pb(px(8.)).text_color(Theme::text_muted()).child(trf(
                "An environment with Python {version} is made outside the project. These commands run, and they download packages:",
                &[("version", &m.version)],
            )))
            .child(
                div()
                    .id("py-commands")
                    .flex_1()
                    .min_h(ui_px(50.))
                    .overflow_y_scroll()
                    .p(px(10.))
                    .rounded(px(ui_kit::RADIUS))
                    .bg(Theme::editor_bg())
                    .border_1()
                    .border_color(Theme::divider())
                    .font_family(mono_font())
                    .text_size(ui_px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .children(commands),
            )
            .child(state.flex_none().pt(px(8.)).min_h(ui_px(26.)))
            .child(
                div()
                    .flex_none()
                    .pt(px(8.))
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(ui_kit::button("py-back", if busy { tr("Stop") } else { tr("Back") }, true, false).on_click(cx.listener(|this, _, _, cx| {
                        if let Some(t) = this.building.pythons.as_mut() {
                            match &t.working {
                                Some(c) => c.store(true, Ordering::Relaxed),
                                None => t.making = None,
                            }
                        }
                        cx.notify();
                    })))
                    .child(ui_kit::button("py-make-now", tr("Make"), !busy, true).when(!busy, |b| b.on_click(cx.listener(|this, _, _, cx| this.make_python(cx))))),
            )
    }

    fn render_matrix(&self, t: &TestPythons, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let busy = t.working.is_some();
        let differ = t.table.iter().filter(|r| r.group == Group::Differs).count();
        let summary = match (busy, differ) {
            (true, _) => tr("Running…").to_string(),
            (false, 0) => tr("Every test has the same outcome on every version").into(),
            (false, n) => trf("Not the same everywhere: {n}", &[("n", &n.to_string())]),
        };
        let heads = t.columns.iter().enumerate().map(|(i, c)| {
            let tip: gpui::SharedString = format!("{}\n{}", c.env.full, c.env.python.display()).into();
            div()
                .id(("py-head", i))
                .w(ui_px(CELL))
                .flex_none()
                .flex()
                .justify_end()
                .items_center()
                .gap(px(5.))
                .when(matches!(c.outcome, Outcome::Running), |d| d.child(spinner(("py-running", i))))
                .child(c.env.version.clone())
                .tooltip(move |_, cx| cx.new(|_| super::Tip(tip.clone())).into())
        });
        let errors = t.columns.iter().filter_map(|c| match &c.outcome {
            Outcome::Failed(e) => Some((c, e.as_str())),
            Outcome::Done(Run { error: Some(e), .. }) => Some((c, e.as_str())),
            _ => None,
        });
        let errors: Vec<_> = errors.map(|(c, e)| div().text_size(ui_px(12.)).text_color(Theme::error()).child(trf("{version}: no tests ran. {error}", &[("version", &c.env.version), ("error", e)]))).collect();
        dialog_frame("test-pythons-table", 960., tr("Tests on Several Pythons"))
            .h(gpui::relative(0.86))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .pr(px(8.))
                    .pb(px(6.))
                    .border_b_1()
                    .border_color(Theme::divider())
                    .gap(px(6.))
                    .child(div().flex_1().min_w_0().one_line().text_color(Theme::text_muted()).child(format!("{}  ·  {summary}", t.cfg.name)))
                    .children(heads),
            )
            .child(div().flex_1().min_h_0().child(t.list.clone()))
            .children((!errors.is_empty()).then(|| div().id("py-errors").flex_none().max_h(ui_px(90.)).overflow_y_scroll().pt(px(6.)).flex().flex_col().gap(px(3.)).children(errors)))
            .child(
                div()
                    .flex_none()
                    .pt(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().one_line().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(tr("→ what failed · F4 or Ctrl+click opens the test · Esc hides the table, the runs go on")))
                    .when(busy, |d| {
                        d.child(ui_kit::button("py-stop", tr("Stop"), true, false).on_click(cx.listener(|this, _, _, cx| {
                            if let Some(c) = this.building.pythons.as_ref().and_then(|t| t.working.as_ref()) {
                                c.store(true, Ordering::Relaxed);
                            }
                            cx.notify();
                        })))
                    })
                    .when(!busy, |d| {
                        d.child(ui_kit::button("py-choose", tr("Other Versions…"), true, false).on_click(cx.listener(|this, _, _, cx| {
                            if let Some(t) = this.building.pythons.as_mut() {
                                t.results = false;
                            }
                            cx.notify();
                        })))
                        .child(ui_kit::button("py-again", tr("Run Again"), true, false).on_click(cx.listener(|this, _, _, cx| this.run_pythons(cx))))
                    })
                    .child(ui_kit::button("py-close", tr("Close"), true, true).on_click(cx.listener(|this, _, w, cx| this.close_pythons(w, cx)))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_as_rows() {
        let of = |status, message: &str| Some(matrix::Outcome { status, seconds: 0.012, message: message.into() });
        let row = |id: &str, cells, group| Row { id: id.into(), file: None, line: None, cells, group };
        let table = [
            row("t.py::new", vec![of(TestStatus::Failed, "boom"), of(TestStatus::Passed, "")], Group::Differs),
            row("t.py::same", vec![of(TestStatus::Passed, ""), None], Group::Same),
        ];
        let columns = [("3.12".to_string(), true), ("3.14".to_string(), true)];
        let shown = |closed: &[&'static str], opened: &[&str]| -> Vec<String> {
            let all = lines(&table, &columns, &closed.iter().copied().collect(), &opened.iter().map(|s| s.to_string()).collect());
            all.iter().map(|(l, _)| format!("{} {}", l.text, l.cells.join(","))).collect()
        };
        assert_eq!(shown(&[], &["t.py::new"]), ["Not the same everywhere ", "new ✗ failed,✓ 12 ms", "3.12: boom ", "The same everywhere ", "same ✓ 12 ms,no such test"]);
        assert_eq!(shown(&["The same everywhere"], &[]).len(), 3);
    }
}
