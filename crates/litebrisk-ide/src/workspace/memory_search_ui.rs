//! Profiler › Memory Leaks: two snapshots of a program that runs or is paused in the debugger,
//! and what grew between them, by type and by the line that allocated it (`run::memory`).
//! A program answers while it runs only when it was started from this tab.

use super::packages_ui::spinner;
use super::profile_ui::{view_tab, ProfilerView};
use super::report_list::{Line, ReportEvent, ReportList};
use super::{BottomTool, Workspace};
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{div, px, AnyElement, Context, Entity, Window};
use i18n::{tr, trf};
use keymap::Action;
use run::memory::{self, Growth, Snapshot};
use run::RunKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Rows of a section; what comes after them is too small to matter.
const ROWS: usize = 200;

/// Who is asked.
#[derive(Clone)]
enum Program {
    /// Started from the tab: its processes answer through this folder.
    Running(PathBuf),
    /// Paused in the debugger: the client and the frame to evaluate in.
    Paused(Arc<dap::Client>, i64),
}

#[derive(Default)]
pub(super) struct MemorySearch {
    list: Option<Entity<ReportList>>,
    /// The run started from the tab: its folder and its name.
    run: Option<(PathBuf, String)>,
    first: Option<Vec<Snapshot>>,
    growth: Option<Growth>,
    places: Vec<Option<(PathBuf, usize)>>,
    /// All types and lines, not only those of the project.
    all: bool,
    error: Option<String>,
    /// A snapshot is being taken; dropped with a new search.
    asking: Option<gpui::Task<()>>,
}

fn bytes(n: i64) -> String {
    super::compare_speed_ui::memory(n.max(0) as u64)
}

/// The rows of `g`: the lines that allocated what is still there, then the types.
fn rows(g: &Growth, root: &Path, all: bool) -> Vec<(Line, Option<(PathBuf, usize)>)> {
    let mut out = Vec::new();
    let cells = |(count, size): (i64, i64)| vec![format!("+{count}").into(), format!("+{}", bytes(size)).into()];
    let heading = |text: &str, n: usize| (Line { heading: true, text: text.to_string().into(), note: n.to_string().into(), ..Default::default() }, None);
    let inside = |f: &str| Path::new(f).strip_prefix(root).ok().filter(|_| run::traceback::in_project(root, f)).map(Path::to_path_buf);
    let lines: Vec<_> = g.lines.iter().filter(|(f, ..)| all || inside(f).is_some()).collect();
    if !lines.is_empty() {
        out.push(heading(tr("Lines that allocated what is still there"), lines.len()));
    }
    for (file, line, by) in lines.into_iter().take(ROWS) {
        let shown = inside(file).map_or_else(|| file.clone(), |r| r.display().to_string());
        out.push((Line { depth: 1, text: format!("{shown}:{line}").into(), cells: cells(*by), ..Default::default() }, Some((PathBuf::from(file), *line))));
    }
    if !g.types.is_empty() {
        out.push(heading(tr("Types with more objects"), g.types.len()));
    }
    for (name, by) in g.types.iter().take(ROWS) {
        out.push((Line { depth: 1, text: name.clone().into(), cells: cells(*by), ..Default::default() }, None));
    }
    out
}

async fn ask(program: Program, first: bool, bg: gpui::BackgroundExecutor) -> Result<Vec<Snapshot>, String> {
    match program {
        Program::Running(dir) => match bg.spawn(async move { memory::ask(&dir, first) }).await {
            all if all.is_empty() => Err(tr("The program does not answer: it has ended, or its Python is older than 3.7").into()),
            all => Ok(all),
        },
        Program::Paused(client, frame) => {
            let start_over = if first { "True" } else { "False" };
            let expression = format!("{}.answer({start_over})", dap::inject::module(memory::NAME, memory::MODULE));
            let reply = client.request("evaluate", serde_json::json!({"expression": expression, "frameId": frame, "context": "clipboard"})).await;
            let reply = reply.map_err(|_| tr("The program has ended").to_string())??;
            let result = reply.get("result").and_then(|r| r.as_str()).unwrap_or_default();
            let one = dap::values::decode_hex_repr(result).and_then(|json| memory::parse(&json));
            one.map(|s| vec![s]).ok_or_else(|| trf("The program did not answer: {e}", &[("e", &result.chars().take(200).collect::<String>())]))
        }
    }
}

impl Workspace {
    /// Find Memory Leaks: opens the tab.
    pub(super) fn memory_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.bottom = Some(BottomTool::Profiler);
        self.profile.view = ProfilerView::Memory;
        window.focus(&self.profile.focus);
        cx.notify();
    }

    fn run_selected_for_memory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reload_runs(cx);
        let Some(cfg) = self.runs.file.selected_config().cloned().or_else(|| self.context_config(window, cx)) else {
            return self.show_toast(tr("Open a Python file or select a configuration").into(), false, cx);
        };
        self.run_for_memory(cfg, window, cx);
    }

    /// Runs `cfg` so that it can be asked while it runs.
    pub(super) fn run_for_memory(&mut self, cfg: run::RunConfig, window: &mut Window, cx: &mut Context<Self>) {
        if !self.require_trust(cx) || self.remote_blocks(&cfg, tr("Find Memory Leaks"), cx) {
            return;
        }
        if cfg.kind == RunKind::Compound || self.ssh_for(&cfg, cx).is_some() {
            return self.show_toast(tr("The search works for one program with a local interpreter").into(), true, cx);
        }
        let Some(python) = self.config_python(&cfg, cx) else {
            return self.show_toast(tr("No Python interpreter configured: create a .venv or install Python").into(), true, cx);
        };
        if self.before_launch(&cfg, super::before_launch_ui::Then::Memory, window, cx) {
            return;
        }
        self.save_all(cx);
        if !self.env_files_ok(&cfg, cx) {
            return;
        }
        let mut cmd = run::build(&self.root, &cfg, &python);
        if let Err(e) = memory::attach(&mut cmd) {
            return self.show_toast(e.to_string(), true, cx);
        }
        self.run_command(cfg, cmd, window, cx);
    }

    /// A run of [`Self::run_for_memory`] starts, the first time or by Rerun.
    pub(super) fn memory_for(&mut self, name: &str, cmd: &mut run::Command) {
        // The folder of the run before goes away with its tab.
        if memory::folder(cmd).is_none() || memory::attach(cmd).is_err() {
            return;
        }
        let list = self.profile.memory.list.take();
        self.profile.memory = MemorySearch { list, run: memory::folder(cmd).map(|d| (d, name.to_string())), ..Default::default() };
    }

    /// The debugger when it is paused, else the run started from the tab.
    fn memory_program(&self, cx: &gpui::App) -> Option<Program> {
        self.debug.read(cx).paused_client().map(|(client, frame)| Program::Paused(client, frame)).or_else(|| self.profile.memory.run.as_ref().map(|r| Program::Running(r.0.clone())))
    }

    pub(super) fn memory_snapshot(&mut self, first: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(program) = self.memory_program(cx) else { return };
        let bg = cx.background_executor().clone();
        let m = &mut self.profile.memory;
        m.error = None;
        m.asking = Some(cx.spawn_in(window, async move |this, cx| {
            let taken = ask(program, first, bg).await;
            let _ = this.update_in(cx, |this, window, cx| {
                let m = &mut this.profile.memory;
                m.asking = None;
                match taken {
                    Err(e) => m.error = Some(e),
                    Ok(all) if first => (m.first, m.growth) = (Some(all), None),
                    Ok(all) => {
                        let before = m.first.as_deref().unwrap_or_default();
                        // The debugger went over to another program.
                        if !all.iter().any(|a| before.iter().any(|b| b.pid == a.pid)) {
                            m.error = Some(tr("This is another program than the one of the first snapshot: take the first one again").into());
                        } else {
                            m.growth = Some(memory::growth(before, &all));
                            this.memory_growth_rows(window, cx);
                        }
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn memory_growth_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let list = match &self.profile.memory.list {
            Some(l) => l.clone(),
            None => {
                let focus = self.profile.focus.clone();
                let l = cx.new(|_| ReportList::new(focus, 84.));
                cx.subscribe_in(&l, window, |this, _, ev, window, cx| match ev {
                    ReportEvent::FocusEditor => this.focus_editor(window, cx),
                    ReportEvent::Open(i) => {
                        if let Some(Some((path, line))) = this.profile.memory.places.get(*i).cloned() {
                            this.navigate_to(super::lsp_ui::NavPos { path, line: line.saturating_sub(1), col: 0 }, window, cx);
                        }
                    }
                    _ => {}
                })
                .detach();
                self.profile.memory.list = Some(l.clone());
                l
            }
        };
        let m = &mut self.profile.memory;
        let Some(g) = &m.growth else { return };
        let (lines, places) = rows(g, &self.root, m.all).into_iter().unzip();
        m.places = places;
        list.update(cx, |l, cx| l.show(lines, cx));
        cx.notify();
    }

    pub(super) fn render_memory(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let program = self.memory_program(cx);
        let m = &self.profile.memory;
        let busy = m.asking.is_some();
        let ready = program.is_some() && !busy;
        let what = match (&program, &m.run) {
            (Some(Program::Paused(..)), _) => tr("The program that is paused in the debugger").to_string(),
            (Some(_), Some((_, name))) => format!("'{name}'"),
            _ => String::new(),
        };
        let text = match &m.growth {
            Some(g) => {
                let all = trf("{what}: {size} allocated since the first snapshot are still there", &[("what", &what), ("size", &bytes(g.bytes))]);
                if g.partial { format!("{all}  ·  {}", tr("too many objects: strings and numbers are not counted")) } else { all }
            }
            None => what,
        };
        let button = |id, label, on: bool, primary| ui_kit::button(id, label, on, primary).flex_none();
        let tab = |id, label, view: ProfilerView, cx: &mut Context<Self>| {
            view_tab(id, label, false).on_click(cx.listener(move |this, _, window, cx| match view {
                ProfilerView::Imports => this.dispatch(Action::SlowImports, window, cx),
                _ => {
                    this.profile.view = view;
                    window.focus(&this.profile.focus);
                    cx.notify();
                }
            }))
        };
        let header = ui_kit::tool_header()
            .border_b_1()
            .border_color(Theme::divider())
            .child(ui_kit::tool_title(tr("Profiler")))
            .child(tab("prof-functions", tr("Functions"), ProfilerView::Functions, cx))
            .child(tab("prof-imports", tr("Slow Imports"), ProfilerView::Imports, cx))
            .child(view_tab("prof-memory", tr("Memory Leaks"), true))
            .child(div().flex_1().min_w_0().one_line().text_size(ui_px(12.)).text_color(Theme::text_muted()).child(text))
            .when(m.growth.is_some(), |d| {
                d.child(view_tab("memory-all", tr("With Libraries"), m.all).on_click(cx.listener(|this, _, window, cx| {
                    this.profile.memory.all = !this.profile.memory.all;
                    this.memory_growth_rows(window, cx);
                })))
            })
            .when(m.first.is_some(), |d| {
                let again = button("memory-first", tr("Start Over"), ready, false);
                let compare = button("memory-compare", tr("Compare"), ready, true);
                d.child(again.when(ready, |b| b.on_click(cx.listener(|this, _, window, cx| this.memory_snapshot(true, window, cx)))))
                    .child(compare.when(ready, |b| b.on_click(cx.listener(|this, _, window, cx| this.memory_snapshot(false, window, cx)))))
            });
        let hint = |text: String, button: Option<gpui::Stateful<gpui::Div>>| {
            let text = div().max_w(px(560.)).text_center().text_color(Theme::text_muted()).child(text);
            div().flex_1().min_h_0().p(px(12.)).flex().flex_col().items_center().justify_center().gap(px(10.)).child(text).children(button).into_any_element()
        };
        let run = |cx: &mut Context<Self>| button("memory-run", tr("Run for the Search"), true, true).on_click(cx.listener(|this, _, window, cx| this.run_selected_for_memory(window, cx)));
        let body = if busy {
            let row = div().flex().items_center().gap(px(10.)).child(spinner("memory-spin"));
            div().flex_1().flex().items_center().justify_center().child(row.child(div().text_color(Theme::text_muted()).child(tr("Looking at the objects of the program…")))).into_any_element()
        } else if let Some(e) = &m.error {
            hint(e.clone(), Some(run(cx)))
        } else if m.growth.as_ref().is_some_and(|g| rows(g, &self.root, m.all).is_empty()) {
            hint(tr("Nothing grew since the first snapshot").into(), None)
        } else if m.growth.is_some() {
            div().flex_1().min_h_0().children(m.list.clone()).into_any_element()
        } else if m.first.is_some() {
            hint(tr("Now let the program do what you suspect, best a few times, then click Compare. New allocations are traced from here on: the program is slower until it ends, several times where it creates many objects.").into(), None)
        } else if program.is_some() {
            let take = button("memory-take", tr("Take First Snapshot"), true, true).on_click(cx.listener(|this, _, window, cx| this.memory_snapshot(true, window, cx)));
            hint(tr("Take the first snapshot when the program has started and rests, then let it do what you suspect and compare.").into(), Some(take))
        } else {
            hint(tr("Shows what a program holds more and more of. Run the selected configuration for the search, or pause it in the debugger.").into(), Some(run(cx)))
        };
        div()
            .id("memory-search")
            .size_full()
            .flex()
            .flex_col()
            .track_focus(&self.profile.focus)
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, _, cx| {
                if let Some(l) = this.profile.memory.list.clone() {
                    l.update(cx, |l, cx| l.key(&e.keystroke, cx));
                }
            }))
            .child(header)
            .child(body)
            .into_any_element()
    }

    /// Whether a first snapshot is there, the rows shown and the error (smoke tests).
    #[cfg(feature = "smoke")]
    pub(super) fn memory_for_smoke(&self, cx: &gpui::App) -> (bool, Vec<String>, Option<String>) {
        let m = &self.profile.memory;
        let list = m.list.as_ref().filter(|_| m.growth.is_some()).map(|l| l.read(cx).lines().iter().map(|l| format!("{} {}", l.text, l.cells.join(" "))).collect());
        (m.first.is_some() && m.asking.is_none(), list.unwrap_or_default(), m.error.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_of_the_project_first() {
        let root = std::env::temp_dir().join("проєкт x");
        let own = root.join("app.py").display().to_string();
        let lib = root.join(".venv").join("site-packages").join("lib.py").display().to_string();
        let g = Growth { types: vec![("shop.Order".into(), (100, 4800))], lines: vec![(lib, 1, (1, 5000)), (own.clone(), 6, (100, 2_097_152))], bytes: 9, partial: false };
        let text = |all| rows(&g, &root, all).iter().map(|(l, at)| format!("{}|{}|{}", l.text, l.cells.join(" "), at.is_some())).collect::<Vec<_>>();
        assert_eq!(text(false)[1..], ["app.py:6|+100 +2.0 MB|true".to_string(), "Types with more objects||false".into(), "shop.Order|+100 +4.7 KB|false".into()]);
        assert_eq!(text(true).len(), 5);
        assert!(rows(&Growth::default(), &root, true).is_empty());
    }
}
