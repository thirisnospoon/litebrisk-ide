//! Run with Coverage: the run goes through coverage.py, then the Coverage tool window lists
//! the folders and files of the project with their percentage, the least covered first, the
//! Project tree shows the same numbers and the editors show green / red gutter bars.

use super::run_marks_ui::norm;
use super::{BottomTool, Workspace};
use crate::editor::Editor;
use crate::theme::ui_px;
use crate::theme::Theme;
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
#[cfg(feature = "smoke")]
use gpui::EntityInputHandler;
use gpui::{div, px, uniform_list, App, Context, Entity, EventEmitter, FocusHandle, Window};
use i18n::{tr, trf};
use keymap::Action;
use run::coverage::{self, Report};
use run::coverage_folders::{self, Node};
use run::{RunConfig, RunKind};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

/// The Coverage tool window as `Workspace` holds it: its focus and its model, which is
/// created when the first report comes in or the window first opens.
pub struct Coverage {
    pub focus: FocusHandle,
    model: Option<Entity<CoverageModel>>,
}

impl Coverage {
    pub fn new(cx: &mut Context<Workspace>) -> Self {
        Self { focus: cx.focus_handle(), model: None }
    }

    /// The report shown, if there is one.
    pub fn report<'a>(&'a self, cx: &'a App) -> Option<&'a Report> {
        self.model.as_ref().and_then(|m| m.read(cx).report.as_ref())
    }

    /// What the Project tree shows beside a file or a folder.
    pub fn note(&self, path: &std::path::Path, cx: &App) -> Option<gpui::SharedString> {
        let m = self.model.as_ref()?.read(cx);
        m.report.as_ref()?;
        m.notes.get(&norm(path)).cloned()
    }

    /// Drops the report.
    fn clear(&self, cx: &mut App) {
        if let Some(m) = &self.model {
            m.update(cx, |m, cx| m.clear(cx));
        }
    }
}

/// What the Coverage model asks of the workspace.
pub enum CoverageEvent {
    /// Open a file, at its first missed line if it has one.
    Open(PathBuf, Option<usize>),
    /// Esc: back to the editor.
    FocusEditor,
    /// A header button that runs an action (Run with Coverage again).
    Dispatch(Action),
    /// ✕: hide the report and the gutter marks.
    Clear,
}

/// The last coverage report, and the window that lists its files.
pub struct CoverageModel {
    focus: FocusHandle,
    report: Option<Report>,
    /// The configuration that was measured.
    name: String,
    /// The folders and files, and those shown now.
    nodes: Vec<Node>,
    rows: Vec<usize>,
    closed: HashSet<String>,
    /// Percentages for the Project tree, by path.
    notes: HashMap<String, gpui::SharedString>,
    selected: usize,
    /// The list's scroll: Up / Down keep the selected row in view.
    scroll: gpui::UniformListScrollHandle,
}

/// `85%`, or what stands for it where nothing was measured.
fn percent(n: &Node) -> Option<String> {
    match n.percent() {
        Some(p) => Some(format!("{p:.0}%")),
        None if n.unloaded > 0 => Some(tr("not loaded").into()),
        None => None,
    }
}

/// A coverage run in progress: its tab name, interpreter and working directory.
pub struct Pending {
    name: String,
    python: PathBuf,
    cwd: PathBuf,
    /// A run on an SSH interpreter: the host, and the run's folder and data file there.
    remote: Option<(run::ssh::SshInterpreter, String, String)>,
}

impl Workspace {
    /// Run › Run with Coverage: the selected configuration, else the current file.
    pub(super) fn run_with_coverage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Checking for coverage.py already starts the configuration's interpreter.
        if !self.require_trust(cx) {
            return;
        }
        self.reload_runs(cx);
        let Some(cfg) = self.runs.file.selected_config().cloned().or_else(|| self.context_config(window, cx)) else {
            self.status = tr("Nothing to run with coverage: open a Python file or select a configuration").into();
            return;
        };
        if cfg.kind == RunKind::Compound {
            self.show_toast(trf("'{name}' is a Compound: run its configurations with coverage one at a time", &[("name", &cfg.name)]), true, cx);
            return;
        }
        if let Some(r) = self.ssh_for(&cfg, cx) {
            // coverage.py must be importable on the host.
            let (host, py) = (r.host.clone(), r.python.clone());
            let task = cx.background_executor().spawn(async move {
                let script = format!("{} -c 'import coverage'", run::ssh::quote(&py));
                run::ssh::run_script(&host, &script, None)
            });
            cx.spawn_in(window, async move |this, cx| {
                let res = task.await;
                let _ = this.update_in(cx, |this, window, cx| {
                    match res {
                        Ok(_) => this.start_coverage_run(cfg, PathBuf::from(&r.python), window, cx),
                        Err(e) if e.contains("No module named") => this.show_toast(
                            trf(
                                "coverage is not installed for {python} on {host}: run `{python} -m pip install coverage` there",
                                &[("python", &r.python), ("host", &run::ssh::place(&r.host))],
                            ),
                            true,
                            cx,
                        ),
                        Err(e) => this.show_toast(trf("Cannot reach {host}: {error}", &[("host", &run::ssh::place(&r.host)), ("error", &e)]), true, cx),
                    }
                    cx.notify();
                });
            })
            .detach();
            return;
        }
        if self.remote_blocks(&cfg, tr("Coverage"), cx) {
            return;
        }
        let Some(python) = self.config_python(&cfg, cx) else {
            self.show_toast(tr("No Python interpreter configured: create a .venv or install Python").into(), true, cx);
            return;
        };
        // coverage.py must be importable by the run's interpreter.
        let check = python.clone();
        let task = cx.background_executor().spawn(async move { has_coverage(&check) });
        cx.spawn_in(window, async move |this, cx| {
            let ok = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if ok {
                    this.start_coverage_run(cfg, python, window, cx);
                } else {
                    this.install_offer =
                        Some(super::install_offer_ui::InstallOffer { package: "coverage", python, then: super::install_offer_ui::Then::Coverage(Box::new(cfg)) });
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn config_python(&self, cfg: &RunConfig, cx: &gpui::App) -> Option<PathBuf> {
        match &cfg.interpreter {
            Some(p) => Some(run::resolve(&self.root, p)),
            None => self.interpreter(cx).map(|i| i.path),
        }
    }

    pub(super) fn start_coverage_run(&mut self, cfg: RunConfig, python: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if !self.require_trust(cx) {
            return;
        }
        if self.before_launch(&cfg, super::before_launch_ui::Then::Coverage(python.clone()), window, cx) {
            return;
        }
        self.save_all(cx);
        if !self.env_files_ok(&cfg, cx) {
            return;
        }
        let remote = self.ssh_for(&cfg, cx);
        let data = match &remote {
            Some(r) => PathBuf::from(coverage::remote_data_file(&r.remote_root)),
            None => coverage::data_file(&self.root),
        };
        if remote.is_none() {
            if let Some(dir) = data.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::remove_file(&data);
        }
        let mut cmd = run::build(&self.root, &cfg, &python);
        // `coverage run` without `--append` starts the data file afresh, also on the host.
        coverage::wrap(&mut cmd, &cfg, &data);
        let cwd = cmd.cwd.clone();
        let remote = remote.map(|r| {
            let rcwd = run::ssh::to_remote(&self.root, &r.remote_root, &cwd.to_string_lossy());
            cmd = run::ssh::wrap(&self.root, &r, &cfg, &cmd);
            (r, rcwd, data.to_string_lossy().into_owned())
        });
        self.cov_pending = Some(Pending { name: cfg.name.clone(), python, cwd, remote });
        let name = cfg.name.clone();
        self.run_command(cfg, cmd, window, cx);
        self.status = trf("Running '{name}' with coverage", &[("name", &name)]);
    }

    /// A Run tab finished: if it was the coverage run, read the report.
    pub(super) fn coverage_finished(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.cov_pending.as_ref().is_none_or(|p| p.name != name) {
            return;
        }
        let Some(p) = self.cov_pending.take() else { return };
        let (root, data) = (self.root.clone(), coverage::data_file(&self.root));
        let out = data.with_extension("json");
        let name = p.name.clone();
        let task = cx.background_executor().spawn(async move {
            if let Some((r, rcwd, rdata)) = &p.remote {
                let text = run::ssh::run_script(&r.host, &coverage::remote_json_script(&r.python, rdata, rcwd), None).map_err(|e| {
                    if e.contains("No data") {
                        tr("the run produced no coverage data").to_string()
                    } else {
                        e
                    }
                })?;
                return with_folders(&root, coverage::parse_remote(&text, &root, &r.remote_root, rcwd)?);
            }
            if !data.is_file() {
                return Err(tr("the run produced no coverage data").to_string());
            }
            let res = coverage::json_command(&p.python, &data, &out, &p.cwd).output().map_err(|e| trf("cannot run coverage: {error}", &[("error", &e.to_string())]))?;
            if !res.status.success() {
                let err = String::from_utf8_lossy(&res.stderr);
                return Err(err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or(tr("coverage json failed")).trim().to_string());
            }
            let text = std::fs::read_to_string(&out).map_err(|e| e.to_string())?;
            with_folders(&root, coverage::parse(&text, &root, &p.cwd)?)
        });
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match res {
                    Ok((report, nodes)) => {
                        this.status = trf(
                            "Coverage of '{name}': {percent}% of lines in {n} files",
                            &[("name", &name), ("percent", &format!("{:.0}", report.percent)), ("n", &report.files.len().to_string())],
                        );
                        let m = this.coverage_model(window, cx);
                        m.update(cx, |m, cx| m.set_report(report, nodes, name, cx));
                        this.bottom = Some(BottomTool::Coverage);
                        let eds: Vec<_> = this.editors().cloned().collect();
                        for ed in eds {
                            this.push_coverage(&ed, cx);
                        }
                    }
                    Err(e) => this.show_toast(trf("Coverage of '{name}': {error}", &[("name", &name), ("error", &e)]), true, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Show the current report on an editor (or clear it).
    pub(super) fn push_coverage(&self, ed: &Entity<Editor>, cx: &mut Context<Self>) {
        let Some(path) = ed.read(cx).path.clone() else { return };
        let key = norm(&path);
        let file = self.coverage.report(cx).and_then(|r| r.files.iter().find(|f| norm(&f.path) == key)).cloned();
        ed.update(cx, |e, cx| {
            e.set_coverage(file.as_ref().map(|f| (f.covered.as_slice(), f.missed.as_slice())));
            cx.notify();
        });
    }

    /// Hide the marks and the report (the window's ✕).
    fn clear_coverage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.coverage.clear(cx);
        let eds: Vec<_> = self.editors().cloned().collect();
        for ed in eds {
            self.push_coverage(&ed, cx);
        }
        if self.bottom == Some(BottomTool::Coverage) {
            self.bottom = None;
        }
        self.focus_editor(window, cx);
        cx.notify();
    }

    /// The Coverage model, created on first use.
    fn coverage_model(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<CoverageModel> {
        if let Some(m) = &self.coverage.model {
            return m.clone();
        }
        let m = cx.new(|_| CoverageModel::new(self.coverage.focus.clone()));
        cx.subscribe_in(&m, window, |this, _, ev, window, cx| this.on_coverage_event(ev, window, cx)).detach();
        self.coverage.model = Some(m.clone());
        m
    }

    fn on_coverage_event(&mut self, ev: &CoverageEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            CoverageEvent::Open(path, line) => {
                self.open_file(path, window, cx);
                if let (Some(l), Some(ed)) = (line, self.active_editor().cloned()) {
                    ed.update(cx, |e, cx| e.go_to_line(*l, cx));
                }
            }
            CoverageEvent::FocusEditor => self.focus_editor(window, cx),
            CoverageEvent::Dispatch(action) => self.dispatch_clicked(*action, window, cx),
            CoverageEvent::Clear => self.clear_coverage(window, cx),
        }
        cx.notify();
    }

    pub(super) fn toggle_coverage_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.coverage_model(window, cx);
        self.toggle_bottom(BottomTool::Coverage, window, cx);
        if self.bottom == Some(BottomTool::Coverage) && self.coverage.report(cx).is_some() {
            window.focus(&self.coverage.focus);
        }
        cx.notify();
    }

    pub(super) fn render_coverage(&self) -> gpui::AnyElement {
        match &self.coverage.model {
            Some(m) => m.clone().into_any_element(),
            None => no_report().into_any_element(),
        }
    }

    // --- Smoke --------------------------------------------------------------------------

    #[cfg(feature = "smoke")]
    pub(super) fn coverage_rows(&self, cx: &gpui::App) -> Vec<String> {
        self.coverage.model.as_ref().map(|m| m.read(cx).shown()).unwrap_or_default()
    }

    /// LITEBRISK_IDE_SMOKE_COVERAGE=1|hold on an empty folder: writes `calc.py` and `test_calc.py`,
    /// runs the script and then pytest with coverage, prints the report and the gutter marks;
    /// checks that an edit hides the marks and ✕ clears them.
    #[cfg(feature = "smoke")]
    pub(super) fn coverage_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let _ = std::fs::write(
            root.join("calc.py"),
            "def add(a, b):\n    return a + b\n\n\ndef sub(a, b):\n    return a - b\n\n\nif __name__ == \"__main__\":\n    print(add(2, 3))\n",
        );
        let _ = std::fs::write(
            root.join("test_calc.py"),
            "from calc import add, sub\n\n\ndef test_add():\n    assert add(1, 2) == 3\n\n\ndef test_sub():\n    assert sub(3, 1) == 2\n",
        );
        self.open_file(&root.join("calc.py"), window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(std::time::Duration::from_millis(ms));
            for _ in 0..100 {
                pause(100).await;
                if this.update(cx, |t, cx| t.interpreter(cx).is_some()).unwrap_or(false) {
                    break;
                }
            }
            // =offer: in a project whose venv has no coverage.py, the install offer appears
            // (and stays for a screenshot).
            if std::env::var("LITEBRISK_IDE_SMOKE_COVERAGE").as_deref() == Ok("offer") {
                let _ = this.update_in(cx, |this, window, cx| this.dispatch(Action::RunWithCoverage, window, cx));
                for _ in 0..100 {
                    pause(100).await;
                    if this.update(cx, |t, _| t.install_offer.is_some()).unwrap_or(false) {
                        break;
                    }
                }
                let _ = this.update(cx, |this, cx| {
                    eprintln!(
                        "smoke-coverage: offer for {:?}, interpreter {:?}",
                        this.install_offer.as_ref().and_then(|o| match &o.then {
                            super::install_offer_ui::Then::Coverage(c) => Some(c.name.clone()),
                            _ => None,
                        }),
                        this.interpreter_label(cx)
                    )
                });
                return;
            }
            let marks = |this: &Workspace, cx: &gpui::App| {
                this.active_editor().map(|e| {
                    let e = e.read(cx);
                    (0..e.buffer.len_lines()).filter_map(|l| e.coverage_at(l).map(|h| format!("{}{}", l + 1, if h { "+" } else { "-" }))).collect::<Vec<_>>()
                })
            };
            let report = |this: &Workspace, cx: &gpui::App| {
                this.coverage.report(cx).map(|r| {
                    (
                        r.percent.round(),
                        r.files
                            .iter()
                            .map(|f| {
                                format!("{} {:.0}% {}/{}", f.path.file_name().unwrap_or_default().to_string_lossy(), f.percent, f.covered.len(), f.statements)
                            })
                            .collect::<Vec<_>>(),
                    )
                })
            };
            for (step, file) in [("script", "calc.py"), ("pytest", "test_calc.py")] {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.open_file(&this.root.join(file), window, cx);
                    this.runs.file.selected = None;
                    this.coverage.clear(cx);
                    this.dispatch(Action::RunWithCoverage, window, cx);
                });
                for _ in 0..300 {
                    pause(100).await;
                    if this.update(cx, |t, cx| t.coverage.report(cx).is_some()).unwrap_or(false) {
                        break;
                    }
                }
                let _ = this.update_in(cx, |this, window, cx| {
                    eprintln!("smoke-coverage: {step}: window {:?}, report {:?}", this.bottom == Some(BottomTool::Coverage), report(this, cx));
                    this.open_file(&this.root.join("calc.py"), window, cx);
                    if let Some(ed) = this.active_editor().cloned() {
                        this.push_coverage(&ed, cx);
                    }
                    eprintln!("smoke-coverage: {step}: calc.py marks {:?}", marks(this, cx));
                });
            }
            let hold = std::env::var("LITEBRISK_IDE_SMOKE_COVERAGE").as_deref() == Ok("hold");
            let _ = this.update_in(cx, |this, window, cx| {
                if hold {
                    return;
                }
                // Enter in the window opens the first file at its first missed line.
                if let Some(m) = this.coverage.model.clone() {
                    if let Some(ev) = m.update(cx, |m, cx| {
                        m.selected = 0;
                        m.key("enter", cx)
                    }) {
                        this.on_coverage_event(&ev, window, cx);
                    }
                }
                let at = this.active_editor().map(|e| {
                    (e.read(cx).path.clone().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())), e.read(cx).caret_line_col().0 + 1)
                });
                eprintln!("smoke-coverage: enter -> {at:?}");
                if let Some(ed) = this.active_editor().cloned() {
                    ed.update(cx, |e, cx| e.replace_text_in_range(None, "x = 1  # edited", window, cx));
                }
                eprintln!("smoke-coverage: after an edit marks {:?}", marks(this, cx));
                this.clear_coverage(window, cx);
                eprintln!("smoke-coverage: cleared -> report {:?}, window {:?}", report(this, cx), this.bottom);
                cx.quit();
            });
        })
        .detach();
    }
}

impl EventEmitter<CoverageEvent> for CoverageModel {}

impl CoverageModel {
    /// No report yet; `focus` is the tool window's.
    pub fn new(focus: FocusHandle) -> Self {
        Self { focus, report: None, name: String::new(), nodes: Vec::new(), rows: Vec::new(), closed: HashSet::new(), notes: HashMap::new(), selected: 0, scroll: gpui::UniformListScrollHandle::new() }
    }

    /// The report of the configuration `name`.
    pub fn set_report(&mut self, report: Report, nodes: Vec<Node>, name: String, cx: &mut Context<Self>) {
        self.report = Some(report);
        self.notes = nodes.iter().filter_map(|n| Some((norm(&n.path), percent(n)?.into()))).collect();
        self.rows = coverage_folders::shown(&nodes, &self.closed);
        self.nodes = nodes;
        self.name = name;
        self.selected = 0;
        self.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
        cx.notify();
    }

    /// Opens or closes the folder of row `i`.
    fn fold(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(n) = self.node(i).filter(|n| n.folder) else { return };
        let rel = n.rel.clone();
        if !self.closed.remove(&rel) {
            self.closed.insert(rel);
        }
        self.rows = coverage_folders::shown(&self.nodes, &self.closed);
        cx.notify();
    }

    fn node(&self, i: usize) -> Option<&Node> {
        self.nodes.get(*self.rows.get(i)?)
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.report = None;
        cx.notify();
    }

    /// Selects row `i`; the file and its first missed line, like a jump to what still needs
    /// a test.
    fn open(&self, i: usize) -> Option<CoverageEvent> {
        self.report.as_ref()?;
        let n = self.node(i).filter(|n| !n.folder)?;
        Some(CoverageEvent::Open(n.path.clone(), n.first_missed))
    }

    /// A key pressed in the list with no modifier held; what the workspace has to do.
    fn key(&mut self, key: &str, cx: &mut Context<Self>) -> Option<CoverageEvent> {
        let n = self.rows.len();
        let folder = self.node(self.selected).filter(|n| n.folder).map(|n| !self.closed.contains(&n.rel));
        let ev = match key {
            "left" if folder == Some(true) => {
                self.fold(self.selected, cx);
                None
            }
            // To the folder it is in.
            "left" => {
                let depth = self.node(self.selected).map_or(0, |n| n.depth);
                self.selected = (0..self.selected).rev().find(|i| self.node(*i).is_some_and(|n| n.depth < depth)).unwrap_or(self.selected);
                None
            }
            "right" | "enter" if folder == Some(false) => {
                self.fold(self.selected, cx);
                None
            }
            "enter" if folder == Some(true) => {
                self.fold(self.selected, cx);
                None
            }
            "down" if self.selected + 1 < n => {
                self.selected += 1;
                None
            }
            "up" => {
                self.selected = self.selected.saturating_sub(1);
                None
            }
            "enter" => self.open(self.selected),
            "escape" => Some(CoverageEvent::FocusEditor),
            _ => return None,
        };
        self.scroll.scroll_to_item(self.selected, gpui::ScrollStrategy::Top);
        cx.notify();
        ev
    }
}

/// The window before the first report.
fn no_report() -> gpui::Div {
    div().p(px(10.)).text_size(ui_px(13.)).text_color(Theme::text_dim()).child(tr("No coverage data: Run › Run with Coverage"))
}

impl Render for CoverageModel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(report) = &self.report else { return no_report().into_any_element() };
        let toolbar = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(6.))
            .pl(px(12.))
            .pr(px(6.))
            .h(px(crate::ui_kit::header_h()))
            .border_b_1()
            .border_color(Theme::divider())
            .child(crate::ui_kit::tool_title(tr("Coverage")))
            .child(
                div()
                    .id("cov-rerun")
                    .size(ui_px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(5.))
                    .cursor_pointer()
                    .text_color(Theme::accent())
                    .hover(|s| s.bg(Theme::hover_row()))
                    .active(|s| s.bg(Theme::press()))
                    .child("↻")
                    .tooltip(|_, cx| cx.new(|_| super::Tip(tr("Run with Coverage again").into())).into())
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(CoverageEvent::Dispatch(Action::RunWithCoverage)))),
            )
            .child(
                div()
                    .id("cov-clear")
                    .size(ui_px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(5.))
                    .cursor_pointer()
                    .text_color(Theme::text_muted())
                    .hover(|s| s.bg(Theme::hover_row()))
                    .active(|s| s.bg(Theme::press()))
                    .child("✕")
                    .tooltip(|_, cx| cx.new(|_| super::Tip(tr("Hide coverage (gutter marks and this report)").into())).into())
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(CoverageEvent::Clear))),
            )
            .child(div().text_size(ui_px(12.5)).text_color(Theme::text_muted()).child({
                let all = trf("'{name}': {percent}% of lines covered", &[("name", &self.name), ("percent", &format!("{:.0}", report.percent))]);
                match self.nodes.iter().filter(|n| !n.folder && n.unloaded > 0).count() {
                    0 => all,
                    n => format!("{all}  ·  {}", trf("files the run did not load, not counted: {n}", &[("n", &n.to_string())])),
                }
            }));
        let header = div()
            .flex()
            .flex_shrink_0()
            .h(ui_px(22.))
            .items_center()
            .px(px(8.))
            .text_size(ui_px(12.))
            .text_color(Theme::text_dim())
            .border_b_1()
            .border_color(Theme::divider())
            .child(div().flex_1().child(tr("File")))
            .child(div().w(px(120.)).child(tr("% Lines")))
            .child(div().w(px(110.)).child(tr("Covered / Total")));
        let list = uniform_list(
            "cov-list",
            self.rows.len(),
            cx.processor(|this, range: std::ops::Range<usize>, window, cx| {
                let focused = this.focus.is_focused(window);
                range.filter_map(|i| Some(this.row(i, this.node(i)?, focused, cx).into_any_element())).collect::<Vec<_>>()
            }),
        )
        .track_scroll(self.scroll.clone())
        .size_full();
        let list = div()
            .id("cov-keys")
            .track_focus(&self.focus)
            .flex_1()
            .min_h_0()
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, _, cx| {
                if !e.keystroke.modifiers.modified() {
                    if let Some(ev) = this.key(&e.keystroke.key, cx) {
                        cx.emit(ev);
                    }
                }
            }))
            .when(self.rows.is_empty(), |d| d.child(div().p(px(10.)).text_size(ui_px(13.)).text_color(Theme::text_dim()).child(tr("No project files were executed"))))
            .child(list);
        div().id("coverage-window").size_full().flex().flex_col().child(toolbar).child(header).child(list).into_any_element()
    }
}

impl CoverageModel {
    fn row(&self, i: usize, n: &Node, focused: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let sel = i == self.selected;
        let bar = |pct: f64| {
            let w = 60.0f64;
            div()
                .w(px(w as f32))
                .h(ui_px(6.))
                .rounded(px(3.))
                .bg(Theme::coverage_miss())
                .child(div().h_full().rounded(px(3.)).w(px((w * pct / 100.0) as f32)).bg(Theme::coverage_hit()))
        };
        let lines = if n.statements > 0 { format!("{} / {}", n.covered, n.statements) } else { String::new() };
        // A folder says how many of its files are not in its numbers.
        let note = (n.folder && n.unloaded > 0).then(|| trf("not loaded: {n}", &[("n", &n.unloaded.to_string())]));
        let (icon, color) = super::file_icon(&n.name, n.folder);
        div()
            .id(("cov-row", i))
            .w_full()
            .h(ui_px(22.))
            .pl(px(8. + 16. * n.depth as f32))
            .pr(px(8.))
            .flex()
            .items_center()
            .gap(px(4.))
            .text_size(ui_px(13.))
            .whitespace_nowrap()
            .overflow_hidden()
            .cursor_pointer()
            .when(sel, |d| d.bg(if focused { Theme::selection_row() } else { Theme::hover_row() }))
            .when(!sel, |d| d.hover(|s| s.bg(Theme::hover_row())))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, e: &gpui::MouseDownEvent, w, cx| {
                    this.selected = i;
                    w.focus(&this.focus);
                    if e.click_count == 2 {
                        this.fold(i, cx);
                        if let Some(ev) = this.open(i) {
                            cx.emit(ev);
                        }
                    }
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id(("cov-fold", i))
                    .w(px(12.))
                    .flex_none()
                    .child(crate::icons::tree_arrow(n.folder, !self.closed.contains(&n.rel), Theme::text_muted()))
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            this.selected = i;
                            w.focus(&this.focus);
                            this.fold(i, cx);
                        }),
                    ),
            )
            .child(div().w(ui_px(16.)).flex_none().child(crate::icons::glyph(icon, 14., color)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .gap(px(8.))
                    .child(div().one_line().text_color(if n.unloaded > 0 && !n.folder { Theme::text_muted() } else { Theme::text() }).child(n.name.clone()))
                    .children(note.map(|t| div().flex_none().text_size(ui_px(12.)).text_color(Theme::text_dim()).child(t))),
            )
            .child(
                div()
                    .w(px(120.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .children(n.percent().map(bar))
                    .children(percent(n).map(|p| div().text_size(ui_px(12.)).when(n.percent().is_none(), |d| d.text_color(Theme::text_dim())).child(p))),
            )
            .child(div().w(px(110.)).flex_none().text_size(ui_px(12.)).text_color(Theme::text_muted()).child(lines))
    }

    /// The rows as text (smoke tests).
    #[cfg(feature = "smoke")]
    pub fn shown(&self) -> Vec<String> {
        (0..self.rows.len()).filter_map(|i| self.node(i)).map(|n| format!("{}{} {}", " ".repeat(n.depth), n.name, percent(n).unwrap_or_default())).collect()
    }
}

/// The report with its folders, and the files of the project the run did not load.
fn with_folders(root: &std::path::Path, report: Report) -> Result<(Report, Vec<Node>), String> {
    let files = project::FileList::scan(root).files;
    let unloaded = coverage_folders::unloaded(root, &files, &report);
    let nodes = coverage_folders::tree(root, &report, &unloaded);
    Ok((report, nodes))
}

/// `python -c "import coverage"` succeeds.
fn has_coverage(python: &std::path::Path) -> bool {
    if run::pytest::has_package(python, "coverage") == Some(true) {
        return true;
    }
    let mut c = std::process::Command::new(python);
    c.args(["-c", "import coverage"]);
    platform::process::no_window(&mut c);
    c.output().is_ok_and(|o| o.status.success())
}
