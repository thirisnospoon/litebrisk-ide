//! Several debug sessions at once: which tab a new one takes, which one the Debug window
//! shows, and debugging a Compound. A session is a [`DebugModel`]; `Workspace::debug` is the
//! one in front, on which stepping, evaluating and Stop act.

use super::*;
use crate::ui_kit::OneLine as _;
use crate::workspace::before_launch_ui;
use crate::workspace::menu_ui::Entry;
use i18n::{tr, trf};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// After a step or Resume the session in front is given this long to stop again before one
/// that stopped meanwhile takes its place.
const GRACE: Duration = Duration::from_secs(1);

pub struct Sessions {
    /// In the order of their tabs; never empty, `Workspace::debug` is one of them.
    pub list: Vec<Entity<DebugModel>>,
    pub breakpoints: Entity<Breakpoints>,
    pub prints: super::temp_prints::Prints,
}

/// The window's first session (the Debug window needs one to show) and the breakpoints. The
/// gutter reads the stored breakpoints at the first file open.
pub(in crate::workspace) fn create(root: &Path, window: &Window, cx: &mut Context<Workspace>) -> (Entity<DebugModel>, Sessions) {
    let breakpoints = cx.new(|_| Breakpoints::new(root));
    // The workspace draws the Breakpoints dialog.
    cx.observe(&breakpoints, |_, _, cx| cx.notify()).detach();
    let debug = create_model(root, &breakpoints, window, cx);
    (debug.clone(), Sessions { list: vec![debug], breakpoints, prints: Default::default() })
}

/// How a debug session starts, besides its configuration.
#[derive(Clone, Debug, Default)]
pub struct DebugHow {
    /// The session whose tab it takes (Rerun); without it, see [`choose_tab`].
    pub tab: Option<gpui::WeakEntity<DebugModel>>,
    /// Do not take the Debug window from a running session (the members of a Compound).
    pub behind: bool,
    /// The run is repeated to stop at its failure.
    pub repeat: Option<Repeat>,
}

/// A run that failed, debugged to stop where the exception is raised.
#[derive(Clone, Debug, PartialEq)]
pub struct Repeat {
    /// The exception's type as the output had it (`ValueError`, `shop.errors.OutOfStock`);
    /// None: any that ends the program or a test.
    pub exception: Option<String>,
}

/// What matters of a session's tab when another session is to start.
#[derive(Clone, Copy, Debug, PartialEq)]
struct TabUse {
    /// The last session in it was of the same configuration, process or notebook.
    same: bool,
    live: bool,
    /// Nothing was debugged in it yet.
    fresh: bool,
}

/// The tab a new session takes: the one it had before, else one that is free, the one in
/// `front` first. None: every tab is in use.
fn choose_tab(tabs: &[TabUse], front: usize) -> Option<usize> {
    let free = |t: &TabUse| !t.live;
    tabs.iter()
        .position(|t| t.same)
        .or_else(|| tabs.iter().position(|t| t.fresh && !t.live))
        .or_else(|| tabs.get(front).filter(|t| free(t)).map(|_| front))
        .or_else(|| tabs.iter().position(free))
}

/// Whether the session in front gives way to one that stopped at `stop`. It does not while it
/// is paused, nor in the moment after a step or Resume. A step that takes longer gives way to
/// what stopped since it began (often what it waits for), not to what the user had left aside.
fn gives_way(paused: bool, commanded: Option<(Instant, bool)>, stop: Instant, now: Instant) -> bool {
    !paused
        && match commanded {
            Some((at, step)) => now.saturating_duration_since(at) >= GRACE && (!step || stop > at),
            None => true,
        }
}

impl Workspace {
    pub(in crate::workspace) fn any_debug_live(&self, cx: &gpui::App) -> bool {
        self.debugs.list.iter().any(|d| d.read(cx).is_live())
    }

    /// The session Ctrl+F2 stops: the one in front, else the last one started.
    pub(super) fn debug_to_stop<'a>(&'a self, cx: &gpui::App) -> Option<&'a Entity<DebugModel>> {
        if self.debug.read(cx).is_live() {
            return Some(&self.debug);
        }
        self.debugs.list.iter().filter(|d| d.read(cx).is_live()).max_by_key(|d| d.read(cx).started)
    }

    /// The tab for a session about to start, with what ran in it stopped. `same`: what ran in
    /// a tab before is what starts now.
    pub(super) fn debug_tab(&mut self, how: &DebugHow, same: impl Fn(&DebugModel) -> bool, window: &mut Window, cx: &mut Context<Self>) -> Entity<DebugModel> {
        let wanted = how.tab.as_ref().and_then(|w| w.upgrade()).filter(|d| self.debugs.list.contains(d));
        let model = wanted.or_else(|| {
            let tabs: Vec<TabUse> = self
                .debugs
                .list
                .iter()
                .map(|d| {
                    let d = d.read(cx);
                    TabUse { same: same(d), live: d.is_live(), fresh: d.started.is_none() }
                })
                .collect();
            let front = self.debugs.list.iter().position(|d| *d == self.debug).unwrap_or(0);
            choose_tab(&tabs, front).map(|i| self.debugs.list[i].clone())
        });
        let model = model.unwrap_or_else(|| {
            let d = create_model(&self.root, &self.debugs.breakpoints, window, cx);
            self.debugs.list.push(d.clone());
            d
        });
        if !(how.behind && self.debug.read(cx).is_live()) {
            self.show_debug_session(&model, window, cx);
        }
        if model.read(cx).is_live() {
            model.update(cx, |d, cx| d.stop(cx));
        }
        self.bottom = Some(BottomTool::Debug);
        model
    }

    /// Brings a session to the front of the Debug window, its place in the program to the
    /// editor.
    pub(in crate::workspace) fn show_debug_session(&mut self, model: &Entity<DebugModel>, window: &mut Window, cx: &mut Context<Self>) {
        if self.debug == *model {
            return;
        }
        let old = std::mem::replace(&mut self.debug, model.clone());
        let marked = old.update(cx, |d, cx| {
            d.threads_open = false;
            d.chooser = None;
            cx.notify();
            std::mem::take(&mut d.marked)
        });
        self.clear_debug_marks(&marked, cx);
        if old.read(cx).focus.is_focused(window) {
            window.focus(&model.read(cx).focus.clone());
        }
        model.update(cx, |d, cx| d.brought_to_front(cx));
        cx.notify();
    }

    /// The program of `source` stopped.
    pub(super) fn debug_stopped(&mut self, source: &Entity<DebugModel>, window: &mut Window, cx: &mut Context<Self>) {
        if *source == self.debug {
            self.bottom = Some(BottomTool::Debug);
            return;
        }
        if source.read(cx).paused_thread().is_none() {
            return;
        }
        source.as_mut(cx).waiting = Some(Instant::now());
        if !self.show_waiting_session(window, cx) {
            self.status = trf("'{name}' is paused: its tab in the Debug window shows where", &[("name", &source.read(cx).name)]);
            self.show_waiting_soon(window, cx);
        }
    }

    /// The program in front goes on: a session that waited may have its turn.
    pub(super) fn debug_resumed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.debugs.list.iter().any(|d| d.read(cx).waiting.is_some()) {
            self.show_waiting_soon(window, cx);
        }
    }

    fn show_waiting_soon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.debug.read(cx).paused_thread().is_some() {
            // Its Resume or end brings the next one.
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            // A timer may fire a little early, and the moment has to be over then.
            cx.background_executor().timer(GRACE + Duration::from_millis(50)).await;
            let _ = this.update_in(cx, |this, window, cx| this.show_waiting_session(window, cx));
        })
        .detach();
    }

    /// Shows the session that has been stopped the longest unseen, unless the one in front is
    /// in use.
    pub(super) fn show_waiting_session(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (paused, commanded) = {
            let d = self.debug.read(cx);
            (d.paused_thread().is_some(), d.commanded)
        };
        let now = Instant::now();
        let waiting = self.debugs.list.iter().filter_map(|d| d.read(cx).waiting.map(|at| (at, d)));
        let Some(next) = waiting.filter(|(at, _)| gives_way(paused, commanded, *at, now)).min_by_key(|(at, _)| *at).map(|(_, d)| d.clone()) else {
            return false;
        };
        self.show_debug_session(&next, window, cx);
        self.bottom = Some(BottomTool::Debug);
        true
    }

    /// Execution marks and inline values go, from these files and wherever one is shown.
    pub(super) fn clear_debug_marks(&mut self, marked: &[PathBuf], cx: &mut Context<Self>) {
        for e in self.debug_editors(cx) {
            if e.read(cx).path.as_ref().is_some_and(|p| marked.contains(p)) || e.read(cx).exec_line.is_some() {
                e.update(cx, |e, cx| {
                    e.exec_line = None;
                    e.clear_inline_values();
                    cx.notify();
                });
            }
        }
    }

    pub(in crate::workspace) fn stop_debug_session(&mut self, model: &Entity<DebugModel>, cx: &mut Context<Self>) {
        if model.read(cx).is_live() {
            model.update(cx, |d, cx| d.stop(cx));
        }
    }

    pub(in crate::workspace) fn stop_all_debug(&mut self, cx: &mut Context<Self>) {
        let live: Vec<_> = self.debugs.list.iter().filter(|d| d.read(cx).is_live()).cloned().collect();
        self.status = if live.is_empty() { tr("Nothing to stop").into() } else { tr("Stopped all debug sessions").into() };
        for d in live {
            d.update(cx, |d, cx| d.stop(cx));
        }
        cx.notify();
    }

    /// Closes a session's tab; a program still running in it stops. The last tab stays.
    pub(in crate::workspace) fn close_debug_session(&mut self, model: &Entity<DebugModel>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.debugs.list.iter().position(|d| d == model).filter(|_| self.debugs.list.len() > 1) else { return };
        self.debugs.list.remove(i);
        if self.debug == *model {
            let next = self.debugs.list[i.min(self.debugs.list.len() - 1)].clone();
            self.show_debug_session(&next, window, cx);
        }
        if model.read(cx).is_live() {
            model.update(cx, |d, cx| d.stop(cx));
            // The session is kept until its goodbye to the adapter is over: a debugged
            // notebook cell is let go after it.
            let model = model.clone();
            cx.spawn(async move |_, cx| {
                cx.background_executor().timer(Duration::from_secs(5)).await;
                drop(model);
            })
            .detach();
        }
        cx.notify();
    }

    /// The configurations of a Compound, or a toast that says why there are none to start.
    pub(in crate::workspace) fn compound_to_start(&mut self, cfg: &RunConfig, cx: &mut Context<Self>) -> Option<Vec<RunConfig>> {
        match self.runs.file.compound_members(cfg) {
            Ok(m) if m.is_empty() => self.show_toast(trf("'{name}' has no configurations to run", &[("name", &cfg.name)]), true, cx),
            Ok(m) => return Some(m),
            Err(e) => self.show_toast(e, true, cx),
        }
        None
    }

    /// Debug a Compound: a session for every member. Those without a debugger (npm, Node.js, Docker)
    /// run beside them.
    pub(super) fn debug_compound(&mut self, cfg: &RunConfig, window: &mut Window, cx: &mut Context<Self>) {
        let Some(members) = self.compound_to_start(cfg, cx) else { return };
        let (runs, debugs): (Vec<RunConfig>, Vec<RunConfig>) = members.into_iter().partition(|m| m.kind.is_node() || m.kind == run::RunKind::Compose);
        let (n, m) = (debugs.len(), runs.len());
        let mut launches: Vec<(RunConfig, before_launch_ui::Then)> = runs.into_iter().map(|c| (c, before_launch_ui::Then::Run)).collect();
        launches.extend(debugs.into_iter().map(|c| (c, before_launch_ui::Then::Debug(DebugHow { behind: true, ..Default::default() }))));
        self.launch_members(launches, window, cx);
        self.status = match m {
            0 => trf("Debugging '{name}': {n} configurations", &[("name", &cfg.name), ("n", &n.to_string())]),
            _ => trf(
                "Debugging '{name}': {n} configurations, {m} more (npm, Node.js, Docker) run without the debugger",
                &[("name", &cfg.name), ("n", &n.to_string()), ("m", &m.to_string())],
            ),
        };
    }

    /// The Debug window: the session in front, below the tabs when there are several.
    pub(in crate::workspace) fn render_debug(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        if self.debugs.list.len() < 2 {
            return self.debug.clone().into_any_element();
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.render_debug_tabs(cx))
            .child(div().flex_1().min_h_0().child(self.debug.clone()))
            .into_any_element()
    }

    fn render_debug_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let live = self.debugs.list.iter().filter(|d| d.read(cx).is_live()).count();
        let mut tabs: Vec<gpui::AnyElement> = Vec::new();
        for (i, model) in self.debugs.list.iter().enumerate() {
            let d = model.read(cx);
            let active = *model == self.debug;
            let (icon, color) = match d.state() {
                _ if d.pending => ("loader-circle", Theme::text_muted()),
                Some(State::Paused(_)) => ("tw-pause", Theme::warning()),
                Some(State::Starting | State::Running) => ("play", Theme::run_icon()),
                Some(State::Ended) | None => ("circle-slash", Theme::text_dim()),
            };
            let name = if d.name.is_empty() { tr("No session").to_string() } else { d.name.clone() };
            let (show, middle, close, menu) = (model.clone(), model.clone(), model.clone(), model.clone());
            tabs.push(
                div()
                    .id(("dbg-session", i))
                    .flex_shrink_0()
                    .max_w(ui_px(220.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(8.))
                    .py(px(2.))
                    .rounded(px(5.))
                    .text_color(if active || d.waiting.is_some() { Theme::text() } else { Theme::text_muted() })
                    .when(d.waiting.is_some(), |t| t.bg(Theme::warning_bg()))
                    .when(active, |t| t.bg(Theme::selection_row()))
                    .when(!active, |t| t.hover(|s| s.bg(Theme::hover_row())))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.show_debug_session(&show, window, cx);
                        window.focus(&show.read(cx).focus.clone());
                    }))
                    .on_mouse_down(gpui::MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                    .on_mouse_up(
                        gpui::MouseButton::Middle,
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.close_debug_session(&middle, window, cx);
                        }),
                    )
                    .on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.debug_tab_menu(&menu, e.position, cx);
                        }),
                    )
                    .child(crate::icons::icon(icon, 12., color))
                    .child(div().min_w_0().overflow_hidden().one_line().child(name))
                    .child(div().id(("dbg-session-close", i)).group("close-x").child(crate::icons::close_x("close-x", 12.)).on_click(cx.listener(
                        move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.close_debug_session(&close, window, cx);
                        },
                    )))
                    .into_any_element(),
            );
        }
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(2.))
            .px(px(6.))
            .h(ui_px(28.))
            .border_b_1()
            .border_color(Theme::divider())
            .text_size(ui_px(12.5))
            .child(div().id("dbg-sessions").flex_1().min_w_0().flex().gap(px(2.)).overflow_x_scroll().children(tabs))
            .when(live > 1, |bar| {
                bar.child(
                    div()
                        .id("dbg-stop-all")
                        .flex_shrink_0()
                        .px(px(8.))
                        .py(px(2.))
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .rounded(px(5.))
                        .cursor_pointer()
                        .hover(|s| s.bg(Theme::hover_row()))
                        .active(|s| s.bg(Theme::press()))
                        .child(crate::icons::icon("stop-solid", 11., Theme::error()))
                        .child(tr("Stop All"))
                        .on_click(cx.listener(|this, _, _, cx| this.stop_all_debug(cx))),
                )
            })
    }

    /// Right click on a session's tab.
    fn debug_tab_menu(&mut self, model: &Entity<DebugModel>, pos: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        let d = model.read(cx);
        let (live, rerun) = (d.is_live(), d.can_rerun());
        let ended = self.debugs.list.iter().any(|m| m != model && !m.read(cx).is_live());
        let item = |label: &str, enabled: bool, run: crate::workspace::menu_ui::MenuFn| Entry::Item { label: tr(label).into(), shortcut: String::new(), enabled, run };
        let of = |f: fn(&mut Workspace, &Entity<DebugModel>, &mut Window, &mut Context<Workspace>)| {
            let model = model.clone();
            Rc::new(move |this: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>| f(this, &model, window, cx))
        };
        let entries = vec![
            item(
                i18n::mark("Rerun"),
                rerun,
                of(|this, m, window, cx| {
                    this.show_debug_session(m, window, cx);
                    this.dispatch(Action::RerunDebug, window, cx);
                }),
            ),
            item(i18n::mark("Stop"), live, of(|_, m, _, cx| m.update(cx, |d, cx| d.stop(cx)))),
            item(i18n::mark("Stop All"), self.any_debug_live(cx), of(|this, _, _, cx| this.stop_all_debug(cx))),
            Entry::Separator,
            item(i18n::mark("Close"), true, of(|this, m, window, cx| this.close_debug_session(m, window, cx))),
            item(
                i18n::mark("Close Finished"),
                ended || !live,
                of(|this, _, window, cx| {
                    for d in this.debugs.list.clone() {
                        if !d.read(cx).is_live() {
                            this.close_debug_session(&d, window, cx);
                        }
                    }
                }),
            ),
        ];
        self.open_menu(pos, entries, cx);
    }
}

impl DebugModel {
    pub(super) fn can_rerun(&self) -> bool {
        self.last.is_some() || self.last_attach.is_some() || self.cell.is_some()
    }

    /// The Debug window shows this session again: where it is paused, and the values there.
    fn brought_to_front(&mut self, cx: &mut Context<Self>) {
        self.waiting = None;
        cx.notify();
        if self.paused_thread().is_none() {
            return;
        }
        let Some((path, line)) = self.frames.get(self.frame).and_then(|f| Some((f.path.clone().filter(|p| p.is_file())?, f.line))) else { return };
        self.marked.push(path.clone());
        cx.emit(DebugEvent::ShowFrame(path.clone(), line));
        cx.emit(DebugEvent::InlineValues(path, line, self.first_scope()));
    }

    /// The variables of the first scope as the tree has them (none while it is collapsed).
    fn first_scope(&self) -> Vec<Variable> {
        let from = self.watch_len() + 1;
        let rows = self.vars.iter().skip(from).take_while(|r| r.kind != RowKind::Scope);
        rows.filter(|r| r.depth == 1).map(|r| r.var.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDLE: TabUse = TabUse { same: false, live: false, fresh: false };

    #[test]
    fn a_new_session_takes_a_free_tab() {
        let (live, fresh) = (TabUse { live: true, ..IDLE }, TabUse { fresh: true, ..IDLE });
        // The first session of all; then a second one beside a running one.
        assert_eq!(choose_tab(&[fresh], 0), Some(0));
        assert_eq!(choose_tab(&[live], 0), None);
        // Its own tab again, running or not, wherever it is.
        assert_eq!(choose_tab(&[fresh, live, TabUse { same: true, ..live }], 1), Some(2));
        // A finished session makes room: the one looked at first, never a running one.
        assert_eq!(choose_tab(&[IDLE, live, IDLE], 2), Some(2));
        assert_eq!(choose_tab(&[live, live, IDLE], 0), Some(2));
        assert_eq!(choose_tab(&[live, live], 1), None);
        // One that is starting has been used.
        assert_eq!(choose_tab(&[TabUse { fresh: true, ..live }], 0), None);
    }

    #[test]
    fn a_stop_does_not_take_the_window_from_a_session_in_use() {
        let t = Instant::now();
        let after = |ms| t + Duration::from_millis(ms);
        // Paused in front: never. Running for a while, ended or never started: at once.
        assert!(!gives_way(true, None, after(9000), after(9000)));
        assert!(gives_way(false, None, t, t));
        // Just resumed: it may stop again right away.
        assert!(!gives_way(false, Some((t, false)), after(10), after(10)));
        assert!(gives_way(false, Some((t, false)), after(10), after(1000)));
        // Resumed with another one waiting since before: that one is next.
        assert!(gives_way(false, Some((after(500), false)), t, after(1500)));
        // A step: only what stopped since, when the step takes long.
        assert!(!gives_way(false, Some((t, true)), after(10), after(400)));
        assert!(gives_way(false, Some((t, true)), after(10), after(1200)));
        assert!(!gives_way(false, Some((after(500), true)), t, after(5000)));
    }
}
