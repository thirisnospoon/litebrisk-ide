//! Profiler › Slow Imports: how long each import takes at the start of a program (`python -X
//! importtime`), the ones worth a look first: heavy and unused, or needed only inside
//! functions. The program is read without its `__main__` part, in the background and with a
//! time limit; its code still runs, so only in a trusted project.

use super::packages_ui::spinner;
use super::quality_ui::Source;
use super::report_list::{Line, ReportEvent, ReportList};
use super::{BottomTool, Workspace};
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{div, px, AnyElement, Context, Entity, Window};
use i18n::{tr, trf};
use quality::exec::{self, Stop};
use quality::imports::{self, Advice, Module, Origin};
use run::{RunConfig, RunKind};
use std::collections::HashSet;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(60);
/// An import faster than this is not worth advice (microseconds).
const SLOW: u64 = 10_000;

#[derive(Default)]
pub(super) struct SlowImports {
    list: Option<Entity<ReportList>>,
    /// What was measured: the configuration's or the file's name.
    name: String,
    state: State,
    rows: Vec<Row>,
    /// Rows that are not as they start.
    toggled: HashSet<String>,
}

#[derive(Default)]
enum State {
    #[default]
    None,
    Running(Arc<AtomicBool>),
    Ready(Vec<Module>),
    Failed(String),
}

impl Drop for SlowImports {
    fn drop(&mut self) {
        if let State::Running(c) = &self.state {
            c.store(true, Ordering::Relaxed);
        }
    }
}

#[derive(Clone)]
enum Row {
    Group(String),
    Module(usize),
}

/// What to read: the module's name or the script's path, where, and with which environment.
struct Target {
    name: String,
    what: String,
    module: bool,
    cmd: run::Command,
    /// The file it is, in the project.
    rel: Option<String>,
}

fn target(root: &std::path::Path, cfg: &RunConfig, python: &std::path::Path) -> Option<Target> {
    let (what, module) = match cfg.kind {
        RunKind::Python => (cfg.target.trim().to_string(), cfg.module),
        // `package.main:app`
        RunKind::FastApi | RunKind::Flask => (cfg.target.split(':').next()?.trim().to_string(), true),
        _ => return None,
    };
    if what.is_empty() {
        return None;
    }
    let file = if module { root.join(what.replace('.', "/")).with_extension("py") } else { run::resolve(root, &what) };
    let rel = file.is_file().then(|| run::relativize(root, &file));
    let what = if module { what } else { file.to_string_lossy().into_owned() };
    Some(Target { name: cfg.name.clone(), what, module, cmd: run::build(root, cfg, python), rel })
}

fn measure(s: &Source, t: &Target) -> Result<Vec<Module>, String> {
    let mut c = imports::command(&t.cmd.program, &t.what, t.module);
    c.current_dir(&t.cmd.cwd).envs(&t.cmd.env);
    let out = exec::run(c, None, LIMIT, &s.cancel).map_err(|e| match e {
        Stop::Cancelled => tr("Cancelled").to_string(),
        Stop::TimedOut => trf("Stopped after {n} seconds: does it start a server or wait for something when it is imported?", &[("n", &LIMIT.as_secs().to_string())]),
        Stop::Failed(e) => e,
    })?;
    let (mut modules, rest) = imports::parse(&out.stderr);
    if !out.ok {
        return Err(rest.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or(tr("Python stopped without an answer")).to_string());
    }
    let project = s.project()?;
    let entry = t.rel.as_deref().and_then(|r| project.file(r));
    imports::explain(&mut modules, &project, entry, |rel| s.text(rel), SLOW);
    Ok(modules)
}

/// Where the import of `bound` is in the text now: an edit above it moves it.
fn import_line(text: &str, line: usize, bound: &str) -> usize {
    let found = quality::facts::Facts::read(text).and_then(|f| f.imports.iter().filter(|i| i.bound == bound).map(|i| i.line).min_by_key(|l| l.abs_diff(line)));
    found.unwrap_or(line)
}

fn ms(us: u64) -> String {
    let ms = us as f64 / 1000.0;
    if ms >= 100.0 { format!("{ms:.0} ms") } else { format!("{ms:.1} ms") }
}

/// The rows: what is worth a look, the project's own modules, then the tree of all imports.
fn rows(modules: &[Module], toggled: &HashSet<String>) -> Vec<(Line, Row)> {
    let mut out = Vec::new();
    let cells = |m: &Module| vec![ms(m.own).into(), ms(m.total).into()];
    let place = |m: &Module| m.at.as_ref().map(|(rel, line)| format!("{rel}:{}", line + 1)).unwrap_or_default();
    let mut section = |title: String, open: bool, items: Vec<usize>, note: &dyn Fn(&Module) -> String| {
        if items.is_empty() {
            return;
        }
        let open = open != toggled.contains(&title);
        out.push((Line { open: Some(open), heading: true, text: title.clone().into(), note: items.len().to_string().into(), ..Default::default() }, Row::Group(title)));
        for i in items.into_iter().filter(|_| open) {
            let m = &modules[i];
            let buttons = if m.advice == Some(Advice::Lazy) { vec![tr("Import Lazily")] } else { Vec::new() };
            out.push((Line { depth: 1, text: m.name.clone().into(), note: note(m).into(), cells: cells(m), buttons, ..Default::default() }, Row::Module(i)));
        }
    };
    let mut advised: Vec<usize> = (0..modules.len()).filter(|&i| modules[i].advice.is_some()).collect();
    advised.sort_by_key(|&i| (modules[i].advice != Some(Advice::Unused), std::cmp::Reverse(modules[i].total)));
    section(tr("Worth a look").into(), true, advised, &|m| format!("{}  ·  {}", m.advice.map(|a| tr(a.text())).unwrap_or_default(), place(m)));
    let mut own: Vec<usize> = (0..modules.len()).filter(|&i| modules[i].origin == Origin::Project).collect();
    own.sort_by_key(|&i| std::cmp::Reverse(modules[i].own));
    section(tr("Modules of this project").into(), true, own, &place);

    let title = tr("All imports").to_string();
    let open = !toggled.contains(&title);
    out.push((Line { open: Some(open), heading: true, text: title.clone().into(), note: modules.len().to_string().into(), ..Default::default() }, Row::Group(title)));
    let all: u64 = modules.iter().filter(|m| m.depth == 0).map(|m| m.total).sum();
    // Modules deeper than this are under a closed one.
    let mut hidden = usize::MAX;
    for (i, m) in modules.iter().enumerate().filter(|_| open) {
        if m.depth > hidden {
            continue;
        }
        hidden = usize::MAX;
        let parent = modules.get(i + 1).is_some_and(|n| n.depth > m.depth);
        // The slow ones start open: they lead to what is slow in them.
        let open = parent.then(|| (m.total * 5 > all) != toggled.contains(&m.name));
        if open == Some(false) {
            hidden = m.depth;
        }
        out.push((Line { depth: 1 + m.depth, open, dim: m.origin == Origin::Standard, text: m.name.clone().into(), note: place(m).into(), cells: cells(m), ..Default::default() }, Row::Module(i)));
    }
    out
}

fn summary(name: &str, modules: &[Module]) -> String {
    let of = |o: Origin| ms(modules.iter().filter(|m| m.origin == o).map(|m| m.own).sum());
    let all = ms(modules.iter().map(|m| m.own).sum());
    let args = [("name", name.to_string()), ("all", all), ("project", of(Origin::Project)), ("packages", of(Origin::Package)), ("standard", of(Origin::Standard))];
    trf("'{name}': {all} of imports  ·  project {project}, packages {packages}, standard library {standard}", &args.each_ref().map(|(k, v)| (*k, v.as_str())))
}

impl Workspace {
    /// Opens the tab; measures when there is nothing to show yet.
    pub(super) fn slow_imports(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.bottom = Some(BottomTool::Profiler);
        self.profile.view = super::profile_ui::ProfilerView::Imports;
        window.focus(&self.profile.focus);
        if matches!(self.profile.imports.state, State::None) {
            self.measure_imports(window, cx);
        }
        cx.notify();
    }

    fn measure_imports(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.require_trust(cx) {
            return;
        }
        self.reload_runs(cx);
        let fail = |this: &mut Self, why: &str, cx: &mut Context<Self>| {
            this.profile.imports.state = State::Failed(why.into());
            cx.notify();
        };
        if self.env.read(cx).ssh().is_some() {
            return fail(self, tr("Slow Imports works with a local interpreter only"), cx);
        }
        // The selected configuration when it starts Python code, else the open file.
        let file = self.active_editor().filter(|e| e.read(cx).is_python()).and_then(|e| e.read(cx).path.clone());
        let configs = self.runs.file.selected_config().cloned().into_iter().chain(file.map(|p| RunConfig::for_file(&self.root, &p)));
        let found = configs.filter(|c| !c.interpreter.as_deref().is_some_and(run::ssh::is_uri)).find_map(|c| target(&self.root, &c, &self.config_python(&c, cx)?));
        let Some(target) = found else {
            return fail(self, tr("Open a Python file or select a Python configuration, with an interpreter for the project"), cx);
        };
        self.save_all(cx);
        let cancel = Arc::new(AtomicBool::new(false));
        if let State::Running(old) = std::mem::replace(&mut self.profile.imports.state, State::Running(cancel.clone())) {
            old.store(true, Ordering::Relaxed);
        }
        self.profile.imports.name = target.name.clone();
        let done = |this: &mut Self, res: Result<Vec<Module>, String>, window: &mut Window, cx: &mut Context<Self>| {
            this.profile.imports.state = match res {
                Ok(m) if m.is_empty() => State::Failed(tr("It imports nothing").into()),
                Ok(m) => State::Ready(m),
                Err(e) => State::Failed(e),
            };
            this.imports_rows(true, window, cx);
        };
        self.with_source(cancel, move |s| measure(s, &target), done, window, cx);
        cx.notify();
    }

    fn imports_rows(&mut self, fresh: bool, window: &mut Window, cx: &mut Context<Self>) {
        let list = match &self.profile.imports.list {
            Some(l) => l.clone(),
            None => {
                let focus = self.profile.focus.clone();
                let l = cx.new(|_| ReportList::new(focus, 72.));
                cx.subscribe_in(&l, window, |this, _, ev, window, cx| this.imports_event(ev, window, cx)).detach();
                self.profile.imports.list = Some(l.clone());
                l
            }
        };
        let imports = &mut self.profile.imports;
        let State::Ready(modules) = &imports.state else { return };
        let (lines, rows) = rows(modules, &imports.toggled).into_iter().unzip();
        imports.rows = rows;
        list.update(cx, |l, cx| if fresh { l.show(lines, cx) } else { l.update_lines(lines, cx) });
        cx.notify();
    }

    fn imports_event(&mut self, ev: &ReportEvent, window: &mut Window, cx: &mut Context<Self>) {
        let module = |i: &usize| match (self.profile.imports.rows.get(*i), &self.profile.imports.state) {
            (Some(Row::Module(m)), State::Ready(all)) => all.get(*m).cloned(),
            _ => None,
        };
        match ev {
            ReportEvent::FocusEditor => self.focus_editor(window, cx),
            ReportEvent::Fold(i) => {
                let key = match self.profile.imports.rows.get(*i) {
                    Some(Row::Group(t)) => t.clone(),
                    _ => match module(i) {
                        Some(m) => m.name,
                        None => return,
                    },
                };
                if !self.profile.imports.toggled.remove(&key) {
                    self.profile.imports.toggled.insert(key);
                }
                self.imports_rows(false, window, cx);
            }
            ReportEvent::Open(i) => match module(i) {
                Some(Module { at: Some((rel, line)), bound, .. }) => {
                    self.open_import(&rel, line, &bound, window, cx);
                }
                Some(m) => self.status = trf("'{name}' is not imported by a file of the project", &[("name", &m.name)]),
                None => {}
            },
            ReportEvent::Press(i, _) => {
                if let Some(m) = module(i) {
                    self.import_lazily(m, window, cx);
                }
            }
            ReportEvent::Check(_) => {}
        }
        cx.notify();
    }

    /// Goes to the import and returns the line it is on now.
    fn open_import(&mut self, rel: &str, line: usize, bound: &str, window: &mut Window, cx: &mut Context<Self>) -> usize {
        let path = self.root.join(rel);
        let line = self.file_text(&path, cx).map_or(line, |t| import_line(&t, line, bound));
        self.navigate_to(super::lsp_ui::NavPos { path, line, col: 0 }, window, cx);
        line
    }

    /// Moves the import into the functions that use it, as one undo step.
    fn import_lazily(&mut self, m: Module, window: &mut Window, cx: &mut Context<Self>) {
        let Some((rel, line)) = m.at else { return };
        let now = self.open_import(&rel, line, &m.bound, window, cx);
        let path = self.root.join(&rel);
        let Some(ed) = self.active_editor().filter(|e| e.read(cx).path.as_ref() == Some(&path)).cloned() else { return };
        let text = ed.read(cx).text_string();
        let Some(edits) = imports::lazy(&text, now, &m.bound) else {
            return self.show_toast(tr("The file changed since: measure the imports again").into(), false, cx);
        };
        ed.update(cx, |e, cx| e.apply_byte_edits(edits, cx));
        self.status = trf("'{name}' is now imported where it is used", &[("name", &m.bound)]);
        // Its row has said what it had to.
        if let State::Ready(all) = &mut self.profile.imports.state {
            for m in all.iter_mut().filter(|m| m.at.as_ref().is_some_and(|a| a.0 == rel && a.1 == line)) {
                m.advice = None;
            }
        }
        self.imports_rows(false, window, cx);
    }

    pub(super) fn render_slow_imports(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let i = &self.profile.imports;
        let running = matches!(i.state, State::Running(_));
        let text = match &i.state {
            State::Ready(m) => summary(&i.name, m),
            _ => String::new(),
        };
        let header = ui_kit::tool_header()
            .border_b_1()
            .border_color(Theme::divider())
            .child(ui_kit::tool_title(tr("Profiler")))
            .child(super::profile_ui::view_tab("prof-functions", tr("Functions"), false).on_click(cx.listener(|this, _, window, cx| {
                this.profile.view = super::profile_ui::ProfilerView::Functions;
                window.focus(&this.profile.focus);
                cx.notify();
            })))
            .child(super::profile_ui::view_tab("prof-imports", tr("Slow Imports"), true))
            .child(super::profile_ui::view_tab("prof-memory", tr("Memory Leaks"), false).on_click(cx.listener(|this, _, window, cx| this.memory_search(window, cx))))
            .child(
                ui_kit::header_action("prof-imports-again")
                    .when(!running, |d| d.child(crate::icons::glyph("↻", 14., Theme::accent())))
                    .tooltip(|_, cx| cx.new(|_| super::Tip(tr("Measure again").into())).into())
                    .on_click(cx.listener(|this, _, window, cx| this.measure_imports(window, cx))),
            )
            .child(div().flex_1().min_w_0().one_line().text_size(ui_px(12.)).text_color(Theme::text_muted()).child(text))
            .child(div().flex_none().text_size(ui_px(12.)).text_color(Theme::text_dim()).child(tr("own, with its imports")));
        let body = match &i.state {
            State::Ready(_) => div().flex_1().min_h_0().children(i.list.clone()).into_any_element(),
            State::Failed(e) => ui_kit::empty_state("triangle-alert", e.clone()).into_any_element(),
            State::None => ui_kit::empty_state("timer", tr("Click ↻ to measure the imports of the selected configuration or the open file").to_string()).into_any_element(),
            State::Running(_) => div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .child(spinner("imports-spin"))
                .child(div().text_color(Theme::text_muted()).child(trf("Importing '{name}'…", &[("name", &i.name)])))
                .child(ui_kit::button("imports-cancel", tr("Cancel"), true, false).on_click(cx.listener(|this, _, _, cx| {
                    if let State::Running(c) = std::mem::replace(&mut this.profile.imports.state, State::Failed(tr("Cancelled").into())) {
                        c.store(true, Ordering::Relaxed);
                    }
                    cx.notify();
                })))
                .into_any_element(),
        };
        div()
            .id("slow-imports")
            .size_full()
            .flex()
            .flex_col()
            .track_focus(&self.profile.focus)
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, _, cx| {
                if let Some(l) = this.profile.imports.list.clone() {
                    l.update(cx, |l, cx| l.key(&e.keystroke, cx));
                }
            }))
            .child(header)
            .child(body)
            .into_any_element()
    }

    /// The modules measured last, with the advice (smoke tests).
    #[cfg(feature = "smoke")]
    pub(super) fn measured_imports(&self) -> Option<Result<Vec<Module>, String>> {
        match &self.profile.imports.state {
            State::Ready(m) => Some(Ok(m.clone())),
            State::Failed(e) => Some(Err(e.clone())),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn module(name: &str, depth: usize, total: u64, origin: Origin, advice: Option<Advice>) -> Module {
        Module { name: name.into(), depth, own: total / 2, total, origin, at: Some(("app.py".into(), 2)), bound: name.into(), advice }
    }

    #[test]
    fn an_import_is_found_after_an_edit_above_it() {
        assert_eq!(import_line("import b\nimport a.c\n", 5, "a"), 1);
        assert_eq!(import_line("import b\n", 5, "a"), 5);
    }

    #[test]
    fn unused_heavy_imports_come_first() {
        let modules = [
            module("pandas", 0, 900_000, Origin::Package, Some(Advice::Lazy)),
            module("numpy", 1, 400_000, Origin::Package, None),
            module("json", 2, 100, Origin::Standard, None),
            module("requests", 0, 90_000, Origin::Package, Some(Advice::Unused)),
            module("app.core", 0, 5_000, Origin::Project, None),
        ];
        let shown = |toggled: &[&str]| -> Vec<String> {
            rows(&modules, &toggled.iter().map(|s| s.to_string()).collect()).into_iter().map(|(l, _)| format!("{}{}", " ".repeat(l.depth), l.text)).collect()
        };
        assert_eq!(shown(&[]), ["Worth a look", " requests", " pandas", "Modules of this project", " app.core", "All imports", " pandas", "  numpy", "   json", " requests", " app.core"]);
        assert_eq!(shown(&["pandas", "Worth a look"])[..5], ["Worth a look", "Modules of this project", " app.core", "All imports", " pandas"]);
        assert_eq!(shown(&["pandas"]).len(), 9);
        assert!(summary("app", &modules).starts_with("'app': 698 ms of imports"));
    }
}
