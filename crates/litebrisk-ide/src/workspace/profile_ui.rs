//! Profile: the run goes through cProfile, then the Profiler tool window shows a table of
//! functions (Name, Call Count, Own Time, Time) sortable by a click on a column header;
//! a double click or Enter opens the function. The slower functions also show their time in the
//! editor (`editor/profile_hints.rs`).

use super::run_marks_ui::norm;
use super::{BottomTool, Workspace};
use crate::editor::Editor;
use crate::theme::ui_px;
use crate::theme::Theme;
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{div, px, App, Context, Entity, EventEmitter, FocusHandle, Window};
use i18n::{mark, tr, trf};
use keymap::Action;
use run::profile::{self, Hint, Profile, Row, SortBy};
use run::RunKind;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

/// Rows shown at most (the slowest by the current sort come first).
const MAX_ROWS: usize = 1000;

/// The Profiler tool window as `Workspace` holds it: its focus and its model, which is
/// created when the first profile comes in or the window first opens.
pub struct Profiler {
    pub focus: FocusHandle,
    model: Option<Entity<ProfileModel>>,
    pub(super) view: View,
    pub imports: super::slow_imports_ui::SlowImports,
    pub memory: super::memory_search_ui::MemorySearch,
    pub(super) tests: super::slow_tests_ui::SlowTests,
}

/// The tabs of the Profiler.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum View {
    #[default]
    Functions,
    Imports,
    Tests,
    Memory,
}

/// The title and the tabs of the window's header, for the tabs the workspace draws.
pub(super) fn header_tabs(shown: View, cx: &Context<Workspace>) -> Vec<gpui::AnyElement> {
    let go = |v: View| {
        cx.listener(move |this: &mut Workspace, _: &gpui::ClickEvent, window, cx| match v {
            View::Functions => {
                this.profile.view = View::Functions;
                window.focus(&this.profile.focus);
                cx.notify();
            }
            View::Imports => this.slow_imports(window, cx),
            View::Tests => this.slow_tests(window, cx),
            View::Memory => this.memory_search(window, cx),
        })
    };
    vec![
        crate::ui_kit::tool_title(tr("Profiler")).into_any_element(),
        view_tab("prof-functions", tr("Functions"), shown == View::Functions).on_click(go(View::Functions)).into_any_element(),
        view_tab("prof-imports", tr("Slow Imports"), shown == View::Imports).on_click(go(View::Imports)).into_any_element(),
        view_tab("prof-tests", tr("Slow Tests"), shown == View::Tests).on_click(go(View::Tests)).into_any_element(),
        view_tab("prof-memory", tr("Memory Leaks"), shown == View::Memory).on_click(go(View::Memory)).into_any_element(),
    ]
}

/// A tab of the Profiler's header.
pub(super) fn view_tab(id: &'static str, label: &'static str, on: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_none()
        .px(px(8.))
        .py(px(3.))
        .rounded(px(5.))
        .cursor_pointer()
        .text_size(ui_px(13.))
        .text_color(if on { Theme::text() } else { Theme::text_muted() })
        .when(on, |d| d.bg(Theme::selection_row()))
        .when(!on, |d| d.hover(|s| s.bg(Theme::hover_row())))
        .child(label)
}

impl Profiler {
    pub fn new(cx: &mut Context<Workspace>) -> Self {
        Self { focus: cx.focus_handle(), model: None, view: View::default(), imports: Default::default(), memory: Default::default(), tests: Default::default() }
    }

    /// Whether there is a profile to show (the stripe button shows then).
    pub fn has_profile(&self, cx: &App) -> bool {
        self.model.as_ref().is_some_and(|m| m.read(cx).stats.is_some())
    }
}

/// What the Profiler model asks of the workspace.
pub enum ProfileEvent {
    /// Open a function's file at its (1-based) line.
    Open(PathBuf, usize),
    Status(String),
    /// Esc: back to the editor.
    FocusEditor,
    /// A header button that runs an action (Profile again).
    Dispatch(Action),
    /// The profile and its times in the editors go.
    Clear,
}

/// One profiled run.
struct Stats {
    /// As measured, for the Call Graph; `rows` are its functions in the table's order.
    profile: Arc<Profile>,
    rows: Vec<Row>,
    total: f64,
    /// The configuration that was profiled.
    name: String,
    /// What the editors show, by [`norm`]ed path.
    hints: HashMap<String, Vec<Hint>>,
    /// When the run started: a file changed since is not what was measured.
    since: SystemTime,
}

/// The last profile, its sort, and the window that shows it.
pub struct ProfileModel {
    root: PathBuf,
    focus: FocusHandle,
    stats: Option<Stats>,
    sort: SortBy,
    desc: bool,
    selected: usize,
    /// The list's scroll: Up / Down keep the selected row in view.
    scroll: gpui::ScrollHandle,
}

pub struct Pending {
    name: String,
    since: SystemTime,
    python: PathBuf,
    /// A run on an SSH interpreter, with its stats file on the host.
    remote: Option<(run::ssh::SshInterpreter, String)>,
}

thread_local! {
    /// Where the column headers were painted (Name, Calls, Own, Total): smoke clicks aim here.
    static HEADERS: std::cell::RefCell<[Option<gpui::Bounds<gpui::Pixels>>; 4]> = const { std::cell::RefCell::new([None, None, None, None]) };
}

fn track(i: usize) -> impl IntoElement {
    gpui::canvas(move |b, _, _| HEADERS.with(|c| c.borrow_mut()[i] = Some(b)), |_, _, _, _| {}).absolute().top_0().left_0().size_full()
}

#[cfg(feature = "smoke")]
fn header_center(i: usize) -> Option<(f32, f32)> {
    HEADERS.with(|c| c.borrow()[i]).map(|b| (f32::from(b.center().x), f32::from(b.center().y)))
}

fn ms(s: f64) -> String {
    let ms = s * 1000.0;
    if ms >= 100.0 {
        format!("{ms:.0}")
    } else {
        format!("{ms:.1}")
    }
}

type Profiled = (Arc<Profile>, HashMap<String, Vec<Hint>>);

fn with_hints(p: Profile) -> Profiled {
    let hints = profile::hints(&p.rows, p.total).into_iter().map(|(file, h)| (norm(file.as_ref()), h)).collect();
    (Arc::new(p), hints)
}

impl Workspace {
    /// Run › Profile: the selected configuration, else the current file, under cProfile.
    pub(super) fn profile_run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reload_runs(cx);
        let Some(cfg) = self.runs.file.selected_config().cloned().or_else(|| self.context_config(window, cx)) else {
            self.status = tr("Nothing to profile: open a Python file or select a configuration").into();
            return;
        };
        self.profile_config(cfg, window, cx);
    }

    pub(super) fn profile_config(&mut self, cfg: run::RunConfig, window: &mut Window, cx: &mut Context<Self>) {
        // Profiling runs the configuration (its interpreter, its Before launch command).
        if !self.require_trust(cx) {
            return;
        }
        if cfg.kind == RunKind::Compound {
            self.show_toast(trf("'{name}' is a Compound: profile its configurations one at a time", &[("name", &cfg.name)]), true, cx);
            return;
        }
        if self.remote_blocks(&cfg, tr("Profiling"), cx) {
            return;
        }
        // On an SSH interpreter the stats stay on the host until the run ends (cProfile is in
        // the standard library: nothing to install there).
        let remote = self.ssh_for(&cfg, cx);
        let python = match &remote {
            Some(r) => PathBuf::from(&r.python),
            None => match self.config_python(&cfg, cx) {
                Some(p) => p,
                None => {
                    self.show_toast(tr("No Python interpreter configured: create a .venv or install Python").into(), true, cx);
                    return;
                }
            },
        };
        if self.before_launch(&cfg, super::before_launch_ui::Then::Profile, window, cx) {
            return;
        }
        self.save_all(cx);
        if !self.env_files_ok(&cfg, cx) {
            return;
        }
        let stats = match &remote {
            Some(r) => PathBuf::from(profile::remote_stats_file(&r.remote_root)),
            None => {
                let stats = profile::stats_file(&self.root);
                if let Some(dir) = stats.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let _ = std::fs::remove_file(&stats);
                stats
            }
        };
        let mut cmd = run::build(&self.root, &cfg, &python);
        profile::wrap(&mut cmd, &cfg, &stats);
        let remote = remote.map(|r| {
            cmd = run::ssh::wrap(&self.root, &r, &cfg, &cmd);
            (r, stats.to_string_lossy().into_owned())
        });
        self.prof_pending = Some(Pending { name: cfg.name.clone(), since: SystemTime::now(), python, remote });
        let name = cfg.name.clone();
        self.run_command(cfg, cmd, window, cx);
        self.status = trf("Profiling '{name}'", &[("name", &name)]);
    }

    /// A Run tab finished: if it was the profiled run, read the stats.
    pub(super) fn profile_finished(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.prof_pending.as_ref().is_none_or(|p| p.name != name) {
            return;
        }
        let Some(p) = self.prof_pending.take() else { return };
        let stats = profile::stats_file(&self.root);
        let out = stats.with_extension("json");
        let name = p.name.clone();
        let (root, since) = (self.root.clone(), p.since);
        let task = cx.background_executor().spawn(async move {
            if let Some((r, rstats)) = &p.remote {
                let text = run::ssh::run_script(&r.host, &profile::remote_dump_script(&r.python, rstats), None).map_err(|e| {
                    if e.contains("No such file") {
                        tr("the run wrote no profile (did it exit through os._exit?)").to_string()
                    } else {
                        trf("cannot read the profile on {host}: {e}", &[("host", &run::ssh::place(&r.host)), ("e", &e)])
                    }
                })?;
                return profile::parse_remote(&text, &root, &r.remote_root).map(with_hints);
            }
            if !stats.is_file() {
                return Err(tr("the run wrote no profile (did it exit through os._exit?)").to_string());
            }
            let mut c = std::process::Command::new(&p.python);
            c.arg("-c").arg(profile::DUMP).arg(&stats).arg(&out);
            platform::process::no_window(&mut c);
            let res = c.output().map_err(|e| trf("cannot read the profile: {e}", &[("e", &e.to_string())]))?;
            if !res.status.success() {
                return Err(String::from_utf8_lossy(&res.stderr).lines().last().unwrap_or("pstats failed").to_string());
            }
            profile::parse(&std::fs::read_to_string(&out).map_err(|e| e.to_string())?).map(with_hints)
        });
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match res {
                    Ok((profile, hints)) => {
                        let (rows, total) = (profile.rows.clone(), profile.total);
                        this.status =
                            trf("Profile of '{name}': {n} functions, {ms} ms", &[("name", &name), ("n", &rows.len().to_string()), ("ms", &ms(total))]);
                        let m = this.profile_model(window, cx);
                        m.update(cx, |m, cx| m.set_stats(Stats { profile, rows, total, name, hints, since }, cx));
                        this.redraw_call_graph(cx);
                        this.bottom = Some(BottomTool::Profiler);
                        this.profile.view = View::Functions;
                        this.push_all_profile_hints(cx);
                    }
                    Err(e) => this.show_toast(trf("Profile of '{name}': {e}", &[("name", &name), ("e", &e)]), true, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The last profile and the name of its configuration.
    pub(super) fn last_profile(&self, cx: &App) -> Option<(Arc<Profile>, String)> {
        let s = self.profile.model.as_ref()?.read(cx).stats.as_ref()?;
        Some((s.profile.clone(), s.name.clone()))
    }

    /// Show the last profile's times on an editor (or clear them).
    pub(super) fn push_profile_hints(&self, ed: &Entity<Editor>, cx: &mut Context<Self>) {
        let hints = self.profile.model.as_ref().and_then(|m| m.read(cx).stats.as_ref()).and_then(|s| {
            let e = ed.read(cx);
            let path = e.path.as_ref().filter(|_| !e.buffer.is_dirty())?;
            let hints = s.hints.get(&norm(path))?;
            let changed = std::fs::metadata(path).and_then(|m| m.modified()).ok()?;
            (changed <= s.since).then(|| hints.clone())
        });
        ed.update(cx, |e, cx| {
            e.set_profile_hints(hints.as_deref());
            cx.notify();
        });
    }

    fn push_all_profile_hints(&self, cx: &mut Context<Self>) {
        for ed in self.editors().cloned().collect::<Vec<_>>() {
            self.push_profile_hints(&ed, cx);
        }
    }

    /// The Profiler model, created on first use.
    fn profile_model(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<ProfileModel> {
        if let Some(m) = &self.profile.model {
            return m.clone();
        }
        let m = cx.new(|_| ProfileModel::new(self.root.clone(), self.profile.focus.clone()));
        cx.subscribe_in(&m, window, |this, _, ev, window, cx| this.on_profile_event(ev, window, cx)).detach();
        self.profile.model = Some(m.clone());
        m
    }

    fn on_profile_event(&mut self, ev: &ProfileEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            ProfileEvent::Open(path, line) => {
                self.open_file(path, window, cx);
                if let Some(ed) = self.active_editor().cloned() {
                    ed.update(cx, |e, cx| e.go_to_line(line.saturating_sub(1), cx));
                }
            }
            ProfileEvent::Status(s) => self.status = s.clone(),
            ProfileEvent::FocusEditor => self.focus_editor(window, cx),
            ProfileEvent::Dispatch(action) => self.dispatch_clicked(*action, window, cx),
            ProfileEvent::Clear => {
                if let Some(m) = &self.profile.model {
                    m.update(cx, |m, cx| {
                        m.stats = None;
                        cx.notify();
                    });
                }
                self.push_all_profile_hints(cx);
                self.bottom = None;
                self.focus_editor(window, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn toggle_profiler_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.profile_model(window, cx);
        self.toggle_bottom(BottomTool::Profiler, window, cx);
        if self.bottom == Some(BottomTool::Profiler) && (self.profile.view != View::Functions || self.profile.has_profile(cx)) {
            window.focus(&self.profile.focus);
        }
        cx.notify();
    }

    pub(super) fn render_profiler(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        match self.profile.view {
            View::Functions => self.profile_model(window, cx).into_any_element(),
            View::Imports => self.render_slow_imports(cx),
            View::Tests => self.render_slow_tests(cx),
            View::Memory => self.render_memory(cx),
        }
    }

    // --- Smoke --------------------------------------------------------------------------

    /// The functions of the profile shown (smoke tests).
    #[cfg(feature = "smoke")]
    pub(super) fn profiled_functions(&self, cx: &App) -> Vec<String> {
        let stats = self.profile.model.as_ref().and_then(|m| m.read(cx).stats.as_ref());
        stats.map(|p| p.rows.iter().map(|r| r.name(&self.root)).collect()).unwrap_or_default()
    }

    /// LITEBRISK_IDE_SMOKE_PROFILE=1|hold on an empty folder: writes `prof.py` (a slow loop, a
    /// recursive fib, many cheap calls), profiles it, checks the top rows, sorts by real
    /// clicks on the Call Count and Name headers, and opens a function by Enter.
    #[cfg(feature = "smoke")]
    pub(super) fn profile_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let _ = std::fs::write(
            root.join("prof.py"),
            "import time\n\n\ndef slow():\n    t = time.perf_counter()\n    while time.perf_counter() - t < 0.2:\n        pass\n\n\ndef fib(n):\n    return n if n < 2 else fib(n - 1) + fib(n - 2)\n\n\ndef cheap(x):\n    return x * 2\n\n\nif __name__ == \"__main__\":\n    slow()\n    fib(15)\n    print(sum(cheap(i) for i in range(5000)))\n",
        );
        self.open_file(&root.join("prof.py"), window, cx);
        HEADERS.with(|c| *c.borrow_mut() = [None, None, None, None]);
        cx.spawn_in(window, async move |this, cx| {
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(std::time::Duration::from_millis(ms));
            for _ in 0..100 {
                pause(100).await;
                if this.update(cx, |t, cx| t.interpreter(cx).is_some()).unwrap_or(false) {
                    break;
                }
            }
            let _ = this.update_in(cx, |this, window, cx| this.dispatch(Action::Profile, window, cx));
            for _ in 0..300 {
                pause(100).await;
                if this.update(cx, |t, cx| t.profile.has_profile(cx)).unwrap_or(false) {
                    break;
                }
            }
            let top = |this: &Workspace, n: usize, cx: &gpui::App| {
                this.profile
                    .model
                    .as_ref()
                    .and_then(|m| m.read(cx).stats.as_ref())
                    .map(|p| {
                        p.rows
                            .iter()
                            .take(n)
                            .map(|r| format!("{} calls={} own={} total={}", r.name(&this.root), r.calls, ms(r.own), ms(r.total)))
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default()
            };
            let _ = this.update(cx, |this, cx| {
                eprintln!("smoke-profile: window {}, status {:?}", this.bottom == Some(BottomTool::Profiler), this.status);
                eprintln!("smoke-profile: by own time {:?}", top(this, 3, cx));
            });
            if std::env::var("LITEBRISK_IDE_SMOKE_PROFILE").as_deref() == Ok("hold") {
                return;
            }
            // Real clicks on the headers.
            for (i, what) in [(1usize, "call count"), (0, "name")] {
                for _ in 0..30 {
                    pause(100).await;
                    if header_center(i).is_some() {
                        break;
                    }
                }
                let _ = this.update_in(cx, |_, window, _| {
                    let scale = window.scale_factor();
                    if let Some((x, y)) = header_center(i) {
                        super::smoke::win_input::click(x * scale, y * scale);
                    }
                });
                pause(400).await;
                let _ = this.update(cx, |this, cx| {
                    let p = this.profile.model.as_ref().map(|m| m.read(cx)).filter(|m| m.stats.is_some());
                    eprintln!("smoke-profile: click {what} -> sort {:?} desc {:?}, top {:?}", p.map(|p| p.sort), p.map(|p| p.desc), top(this, 2, cx));
                });
            }
            let _ = this.update_in(cx, |this, window, cx| {
                // Back to own time; Enter on the fib row opens its definition.
                if let Some(m) = this.profile.model.clone() {
                    let ev = m.update(cx, |m, cx| {
                        m.sort_by(SortBy::Own, cx);
                        m.selected = m.stats.as_ref().and_then(|s| s.rows.iter().position(|r| r.func == "fib")).unwrap_or(0);
                        m.key("enter", cx)
                    });
                    if let Some(ev) = ev {
                        this.on_profile_event(&ev, window, cx);
                    }
                }
                let at = this.active_editor().map(|e| {
                    (e.read(cx).path.clone().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())), e.read(cx).caret_line_col().0 + 1)
                });
                eprintln!("smoke-profile: enter on fib -> {at:?}");
                cx.quit();
            });
        })
        .detach();
    }
}

impl EventEmitter<ProfileEvent> for ProfileModel {}

impl ProfileModel {
    /// No profile yet, for the project at `root`; `focus` is the tool window's.
    pub fn new(root: PathBuf, focus: FocusHandle) -> Self {
        Self { root, focus, stats: None, sort: SortBy::Own, desc: true, selected: 0, scroll: gpui::ScrollHandle::new() }
    }

    /// A new profile, the slowest by own time first.
    fn set_stats(&mut self, mut stats: Stats, cx: &mut Context<Self>) {
        profile::sort(&mut stats.rows, SortBy::Own, true, &self.root);
        self.stats = Some(stats);
        self.sort = SortBy::Own;
        self.desc = true;
        self.selected = 0;
        cx.notify();
    }

    /// A click on a column header: sort by it, or flip the order.
    fn sort_by(&mut self, by: SortBy, cx: &mut Context<Self>) {
        let Some(s) = self.stats.as_mut() else { return };
        self.desc = if self.sort == by { !self.desc } else { by != SortBy::Name };
        self.sort = by;
        profile::sort(&mut s.rows, by, self.desc, &self.root);
        self.selected = 0;
        cx.notify();
    }

    /// Row `i`'s function: its source, or why there is none.
    fn open(&self, i: usize) -> Option<ProfileEvent> {
        let row = self.stats.as_ref()?.rows.get(i)?;
        Some(match row.source() {
            Some((path, line)) => ProfileEvent::Open(path, line),
            None => ProfileEvent::Status(trf("{func} has no Python source", &[("func", &row.func)])),
        })
    }

    /// A key pressed in the list with no modifier held; what the workspace has to do.
    fn key(&mut self, key: &str, cx: &mut Context<Self>) -> Option<ProfileEvent> {
        let n = self.stats.as_ref().map_or(0, |s| s.rows.len().min(MAX_ROWS));
        let ev = match key {
            "down" if self.selected + 1 < n => {
                self.selected += 1;
                None
            }
            "up" => {
                self.selected = self.selected.saturating_sub(1);
                None
            }
            "enter" => self.open(self.selected),
            "escape" => Some(ProfileEvent::FocusEditor),
            _ => return None,
        };
        self.scroll.scroll_to_item(self.selected);
        cx.notify();
        ev
    }
}

/// The header's title and tabs.
fn tabs(cx: &Context<ProfileModel>) -> [gpui::AnyElement; 5] {
    let memory = view_tab("prof-memory", tr("Memory Leaks"), false).on_click(cx.listener(|_, _, _, cx| cx.emit(ProfileEvent::Dispatch(Action::FindMemoryLeaks))));
    let imports = view_tab("prof-imports", tr("Slow Imports"), false).on_click(cx.listener(|_, _, _, cx| cx.emit(ProfileEvent::Dispatch(Action::SlowImports))));
    let tests = view_tab("prof-tests", tr("Slow Tests"), false).on_click(cx.listener(|_, _, _, cx| cx.emit(ProfileEvent::Dispatch(Action::SlowTests))));
    let title = crate::ui_kit::tool_title(tr("Profiler"));
    [title.into_any_element(), view_tab("prof-functions", tr("Functions"), true).into_any_element(), imports.into_any_element(), tests.into_any_element(), memory.into_any_element()]
}

/// The window before the first profile.
fn no_profile(cx: &Context<ProfileModel>) -> gpui::Div {
    let text = div().p(px(10.)).text_size(ui_px(13.)).text_color(Theme::text_dim()).child(tr("No profile yet: Run › Profile"));
    div().size_full().flex().flex_col().child(crate::ui_kit::tool_header().border_b_1().border_color(Theme::divider()).children(tabs(cx))).child(text)
}

impl Render for ProfileModel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(p) = &self.stats else { return no_profile(cx).into_any_element() };
        let root = self.root.clone();
        let (sort, desc) = (self.sort, self.desc);
        let col = |i: usize, by: SortBy, title: &'static str, w: Option<f32>| {
            let on = sort == by;
            let arrow = if on {
                if desc {
                    " ▾"
                } else {
                    " ▴"
                }
            } else {
                ""
            };
            div()
                .id(("prof-h", i))
                .relative()
                .h_full()
                .flex()
                .items_center()
                .px(px(6.))
                .cursor_pointer()
                .when_some(w, |d, w| d.w(px(w)).flex_shrink_0().justify_end())
                .when(w.is_none(), |d| d.flex_1())
                .when(on, |d| d.text_color(Theme::text()))
                .hover(|s| s.bg(Theme::hover_row()))
                .active(|s| s.bg(Theme::press()))
                .child(format!("{}{arrow}", tr(title)))
                .child(track(i))
                .on_click(cx.listener(move |this, _, _, cx| this.sort_by(by, cx)))
        };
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
            .children(tabs(cx))
            .child(
                div()
                    .id("prof-rerun")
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
                    .tooltip(|_, cx| cx.new(|_| super::Tip(tr("Profile again").into())).into())
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ProfileEvent::Dispatch(Action::Profile)))),
            )
            .child(
                div()
                    .id("prof-clear")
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
                    .tooltip(|_, cx| cx.new(|_| super::Tip(tr("Hide the profile (the times in the editor and this table)").into())).into())
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ProfileEvent::Clear))),
            )
            .child(view_tab("prof-graph", tr("Call Graph"), false).on_click(cx.listener(|_, _, _, cx| cx.emit(ProfileEvent::Dispatch(Action::ShowCallGraph)))))
            .child(div().flex_1().min_w_0().one_line().text_size(ui_px(12.5)).text_color(Theme::text_muted()).child(trf(
                "'{name}': {n} functions, {ms} ms total (times in ms)",
                &[("name", &p.name), ("n", &p.rows.len().to_string()), ("ms", &ms(p.total))],
            )));
        let header = div()
            .flex()
            .flex_shrink_0()
            .h(ui_px(24.))
            .px(px(2.))
            .text_size(ui_px(12.))
            .text_color(Theme::text_dim())
            .border_b_1()
            .border_color(Theme::divider())
            .child(col(0, SortBy::Name, mark("Name"), None))
            .child(col(1, SortBy::Calls, mark("Call Count"), Some(100.)))
            .child(col(2, SortBy::Own, mark("Own Time"), Some(100.)))
            .child(col(3, SortBy::Total, mark("Time"), Some(100.)));
        let num = |s: String| div().w(px(100.)).flex_shrink_0().px(px(6.)).flex().justify_end().child(s);
        let list = div()
            .id("prof-list")
            .track_focus(&self.focus)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .text_size(ui_px(12.5))
            .font_family(crate::theme::mono_font())
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, _, cx| {
                if !e.keystroke.modifiers.modified() {
                    if let Some(ev) = this.key(&e.keystroke.key, cx) {
                        cx.emit(ev);
                    }
                }
            }))
            .children(p.rows.iter().take(MAX_ROWS).enumerate().map(|(i, r)| {
                let sel = i == self.selected;
                let calls = if r.calls != r.primitive { format!("{}/{}", r.calls, r.primitive) } else { r.calls.to_string() };
                div()
                    .id(("prof-row", i))
                    .w_full()
                    .h(ui_px(20.))
                    .px(px(2.))
                    .flex()
                    .items_center()
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .when(sel, |d| d.bg(Theme::selection_row()))
                    .when(!sel, |d| d.hover(|s| s.bg(Theme::hover_row())))
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |this, e: &gpui::MouseDownEvent, w, cx| {
                            this.selected = i;
                            w.focus(&this.focus);
                            if e.click_count >= 2 {
                                if let Some(ev) = this.open(i) {
                                    cx.emit(ev);
                                }
                            }
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px(px(6.))
                            .overflow_hidden()
                            .one_line()
                            .text_color(if r.file == "~" { Theme::text_muted() } else { Theme::text() })
                            .child(r.name(&root)),
                    )
                    .child(num(calls))
                    .child(num(ms(r.own)))
                    .child(num(ms(r.total)))
            }));
        div().id("profiler-window").size_full().flex().flex_col().child(toolbar).child(header).child(list).into_any_element()
    }
}
