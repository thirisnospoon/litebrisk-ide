//! "This project has no environment yet": one quiet offer for a trusted project that says
//! what it needs, and the dialog that shows the steps, does them with their whole output, and
//! goes on after one that failed. What the steps are and how they run is
//! `scaffold::setup`; Add Interpreter runs its conda environments through the same dialog.

use super::git_merge_ui::{button, dialog_frame};
use super::Workspace;
use crate::theme::{mono_font, ui_px, Theme};
use crate::ui_kit;
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{div, px, uniform_list, Context, FocusHandle, KeyDownEvent, ScrollStrategy, SharedString, Task, UniformListScrollHandle, Window};
use i18n::{tr, trf};
use run::env::logged::Log;
use run::InterpKind;
use scaffold::setup::{self, Action, Found, Plan, State, Step};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The user said no for this project: an empty file in its state folder.
const DECLINED: &str = "setup-declined";
/// How often the dialog looks for new output while the steps run.
const REDRAW: Duration = Duration::from_millis(120);

#[derive(Default)]
pub(super) struct ProjectSetup {
    /// Asked for since the project opened: the machine is looked at again after every new
    /// environment, the offer comes once.
    checked: bool,
    look: Option<Task<()>>,
    looking: bool,
    offer: Option<Plan>,
    dialog: Option<Dialog>,
    /// The dialog is on screen; hidden, its steps go on.
    open: bool,
}

struct Dialog {
    /// `None` while the project is looked at.
    plan: Option<Plan>,
    /// The steps the user left ticked.
    on: Vec<bool>,
    states: Arc<Mutex<Vec<State>>>,
    log: Log,
    lines: Vec<SharedString>,
    written: usize,
    cancel: Arc<AtomicBool>,
    running: bool,
    started: bool,
    /// The environment made or used so far, for another try.
    python: Option<PathBuf>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
}

impl Drop for Dialog {
    /// The window closes: what was started ends too.
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Dialog {
    fn new(plan: Option<Plan>, python: Option<PathBuf>, cx: &mut Context<Workspace>) -> Dialog {
        let mut d = Dialog {
            plan: None,
            on: Vec::new(),
            states: Default::default(),
            log: Log::default(),
            lines: Vec::new(),
            written: 0,
            cancel: Default::default(),
            running: false,
            started: false,
            python,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
        };
        if let Some(p) = plan {
            d.set_plan(p);
        }
        d
    }

    fn set_plan(&mut self, plan: Plan) {
        self.on = vec![true; plan.steps.len()];
        self.states = Arc::new(Mutex::new(vec![State::Waiting; plan.steps.len()]));
        self.plan = Some(plan);
    }

    fn steps(&self) -> &[Step] {
        self.plan.as_ref().map_or(&[], |p| &p.steps)
    }

    fn states(&self) -> Vec<State> {
        self.states.lock().map(|s| s.clone()).unwrap_or_default()
    }

    fn all_done(&self) -> bool {
        self.states().iter().all(|s| *s == State::Done)
    }

    /// Takes over the output written since the last look; the list stays at its end.
    fn read_log(&mut self) -> bool {
        let written = self.log.written();
        if written == self.written {
            return false;
        }
        self.written = written;
        self.lines = self.log.lines().into_iter().map(SharedString::from).collect();
        self.scroll.scroll_to_item(self.lines.len() - 1, ScrollStrategy::Bottom);
        true
    }
}

/// Smokes ask for the offer: in the others it would cover what they look at.
fn wanted() -> bool {
    #[cfg(feature = "smoke")]
    let asked = std::env::var_os("LITEBRISK_IDE_SMOKE_PROJSETUP").is_some();
    #[cfg(not(feature = "smoke"))]
    let asked = false;
    settings::current().project_setup && (asked || !crate::smoke::active())
}

impl Workspace {
    /// The environment the project already works in, which a plan installs into.
    fn project_environment(&self, cx: &gpui::App) -> Option<PathBuf> {
        let env = self.env.read(cx);
        let chosen = env.selected().is_some();
        env.interpreter().filter(|i| i.kind == InterpKind::Venv || chosen && i.kind == InterpKind::Conda).map(|i| i.path)
    }

    /// The machine's interpreters are known, or the project was trusted: offer to set it up
    /// when it has no environment and says what it needs.
    pub(super) fn check_project_setup(&mut self, cx: &mut Context<Self>) {
        let env = self.env.read(cx);
        let has = env.selected().is_some() || !env.venvs.is_empty();
        let Some(all) = env.all.clone() else { return };
        if self.project_setup.checked || has || platform::trust::restricted() || !wanted() {
            return;
        }
        (self.project_setup.checked, self.project_setup.looking) = (true, true);
        let (root, runs) = (self.root.clone(), self.runs.file.clone());
        let task = cx.background_executor().spawn(async move {
            if project::state_file(&root, DECLINED).exists() || setup::has_environment(&root, &all) {
                return None;
            }
            Some(setup::plan(&root, &Found::look(&all), None, &runs)).filter(Plan::worth_offering)
        });
        // Held, so that a newer look or "Never" ends this one: its answer would be out of date.
        self.project_setup.look = Some(cx.spawn(async move |this, cx| {
            let plan = task.await;
            let _ = this.update(cx, |this, cx| {
                this.project_setup.looking = false;
                cx.notify();
                let Some(plan) = plan else { return };
                // Not when an environment was chosen or is being made meanwhile.
                let env = this.env.read(cx);
                if env.selected().is_none() && env.venvs.is_empty() && !env.busy && this.project_setup.dialog.is_none() {
                    this.project_setup.offer = Some(plan);
                }
            });
        }));
    }

    /// Set Up Project…: the steps for this project as it is now, or the ones running.
    pub(super) fn open_project_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.require_trust(cx) {
            return;
        }
        self.popup = None;
        self.project_setup.open = true;
        let offered = self.project_setup.offer.take();
        if self.project_setup.dialog.as_ref().is_none_or(|d| !d.running) {
            let current = self.project_environment(cx);
            let look = offered.is_none();
            self.project_setup.dialog = Some(Dialog::new(offered, current.clone(), cx));
            if look {
                self.look_at_project(current, cx);
            }
        }
        if let Some(d) = &self.project_setup.dialog {
            window.focus(&d.focus);
        }
        cx.notify();
    }

    fn look_at_project(&mut self, current: Option<PathBuf>, cx: &mut Context<Self>) {
        let all = self.env.read(cx).all.clone();
        let (root, runs) = (self.root.clone(), self.runs.file.clone());
        let task = cx.background_executor().spawn(async move {
            let all = all.unwrap_or_else(|| run::discover_all(&root));
            setup::plan(&root, &Found::look(&all), current.as_deref(), &runs)
        });
        cx.spawn(async move |this, cx| {
            let plan = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(d) = this.project_setup.dialog.as_mut().filter(|d| d.plan.is_none()) {
                    d.set_plan(plan);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// One step chosen elsewhere (Add Interpreter): shown and started at once.
    pub(super) fn run_setup_step(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        if !self.require_trust(cx) {
            return;
        }
        if !self.project_setup.dialog.as_ref().is_some_and(|d| d.running) {
            self.project_setup.offer = None;
            self.project_setup.dialog = Some(Dialog::new(Some(Plan { steps: vec![step], notes: Vec::new() }), None, cx));
            self.start_project_setup(cx);
        }
        // With another setup running, that one is shown.
        self.open_project_setup(window, cx);
    }

    /// Does the ticked steps; again after a failure, those not done yet.
    fn start_project_setup(&mut self, cx: &mut Context<Self>) {
        if !self.require_trust(cx) {
            return;
        }
        if self.env.read(cx).busy {
            self.show_toast(tr("An environment is being created already: wait for it to finish").into(), true, cx);
            return;
        }
        let Some(d) = self.project_setup.dialog.as_mut().filter(|d| !d.running && d.plan.is_some()) else { return };
        if !d.started {
            let mut on = std::mem::take(&mut d.on).into_iter();
            let mut plan = d.plan.take().unwrap_or_default();
            plan.steps.retain(|_| on.next().unwrap_or(true));
            d.set_plan(plan);
        }
        if d.steps().is_empty() {
            return;
        }
        d.started = true;
        d.running = true;
        d.cancel = Default::default();
        let before = d.states();
        if let Ok(mut s) = d.states.lock() {
            s.iter_mut().filter(|s| **s != State::Done).for_each(|s| *s = State::Waiting);
        }
        let (steps, states, log, cancel, current) = (d.steps().to_vec(), d.states.clone(), d.log.clone(), d.cancel.clone(), d.python.clone());
        let root = self.root.clone();
        self.env.update(cx, |e, cx| e.set_busy(true, cx));
        let started = Instant::now();
        let task = cx.background_executor().spawn(async move {
            setup::execute(&root, &steps, &before, current, &log, &cancel, |i, state| {
                if let Ok(mut s) = states.lock() {
                    s[i] = state;
                }
            })
        });
        self.watch_setup_log(cx);
        cx.spawn(async move |this, cx| {
            let python = task.await;
            let _ = this.update(cx, |this, cx| this.project_setup_ended(python, started.elapsed(), cx));
        })
        .detach();
        cx.notify();
    }

    /// Redraws the dialog while the steps run and only when something new was written.
    fn watch_setup_log(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut seen = Vec::new();
            loop {
                cx.background_executor().timer(REDRAW).await;
                let more = this.update(cx, |this, cx| {
                    let shown = this.project_setup.open;
                    let Some(d) = this.project_setup.dialog.as_mut().filter(|d| d.running) else { return false };
                    let states = d.states();
                    if shown && (d.read_log() || states != seen) {
                        seen = states;
                        cx.notify();
                    }
                    true
                });
                if !more.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    fn project_setup_ended(&mut self, python: Option<PathBuf>, took: Duration, cx: &mut Context<Self>) {
        self.env.update(cx, |e, cx| e.set_busy(false, cx));
        let Some(d) = self.project_setup.dialog.as_mut() else { return };
        d.running = false;
        d.read_log();
        d.python = python.clone().or(d.python.take());
        let (done, hidden) = (d.all_done(), !self.project_setup.open);
        let states = d.states();
        let finished: Vec<Step> = d.steps().iter().zip(&states).filter(|(_, s)| **s == State::Done).map(|(s, _)| s.clone()).collect();
        for step in &finished {
            if let Action::Runs(configs) = &step.action {
                self.add_setup_runs(configs, cx);
            }
        }
        // Steps that only added run configurations left the environment as it was.
        let installed = finished.iter().any(|s| !matches!(s.action, Action::Runs(_)));
        if let Some(python) = python.filter(|_| installed) {
            let msg = if done { tr("The environment is ready") } else { tr("The environment was made, but not every step worked") };
            self.env.update(cx, |e, cx| e.use_new_environment(python, msg.into(), cx));
        }
        if hidden && !done {
            self.show_toast(tr("Setting up the project did not finish: Tools › Set Up Project… shows why").into(), true, cx);
        }
        self.long_task_ended(took);
        cx.notify();
    }

    fn add_setup_runs(&mut self, configs: &[run::RunConfig], cx: &mut Context<Self>) {
        let file = &mut self.runs.file;
        let new: Vec<_> = configs.iter().filter(|c| file.get(&c.name).is_none()).cloned().collect();
        if new.is_empty() {
            return;
        }
        if file.selected_config().is_none() {
            file.selected = Some(new[0].name.clone());
        }
        file.configurations.extend(new);
        self.save_runs(cx);
    }

    fn decline_project_setup(&mut self, cx: &mut Context<Self>) {
        (self.project_setup.look, self.project_setup.looking) = (None, false);
        self.project_setup.offer = None;
        let saved = project::create_state_dir(&self.root).and_then(|_| std::fs::write(project::state_file(&self.root, DECLINED), ""));
        self.status = match saved {
            Ok(()) => tr("Not offered again for this project: Tools › Set Up Project… does it any time").into(),
            Err(e) => trf("Cannot remember the answer: {error}", &[("error", &e.to_string())]),
        };
        cx.notify();
    }

    /// Esc, Close and Hide: the steps that run go on.
    fn hide_project_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.project_setup.open = false;
        // Kept after a failure too, for Set Up Project… to show it.
        if self.project_setup.dialog.as_ref().is_some_and(|d| !d.running && (d.all_done() || !d.started)) {
            self.project_setup.dialog = None;
        }
        self.focus_editor(window, cx);
        cx.notify();
    }

    pub(super) fn project_setup_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.project_setup.open {
            return false;
        }
        let Some(d) = &self.project_setup.dialog else { return false };
        match e.keystroke.key.as_str() {
            "escape" => self.hide_project_setup(window, cx),
            "enter" if d.started && !d.running && d.all_done() => self.hide_project_setup(window, cx),
            "enter" if !d.running => self.start_project_setup(cx),
            _ => {}
        }
        true
    }

    /// Whether there is something to offer is not known yet.
    pub(super) fn setup_pending(&self) -> bool {
        self.project_setup.looking
    }

    pub(super) fn setup_offered(&self) -> bool {
        self.project_setup.offer.is_some()
    }

    pub(super) fn render_setup_offer(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let plan = self.project_setup.offer.as_ref()?;
        let steps = plan.steps.iter().map(|s| div().flex().gap(px(6.)).child(div().text_color(Theme::text_dim()).child("•")).child(div().flex_1().min_w_0().child(s.title.clone())));
        Some(
            div()
                .id("setup-offer")
                .occlude()
                .absolute()
                .bottom(ui_px(28.) + px(60.))
                .right(super::toast_right())
                .w(ui_px(440.))
                .p(px(12.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .rounded(px(8.))
                .bg(Theme::panel())
                .border_1()
                .border_color(Theme::divider())
                .map(ui_kit::floating)
                .text_size(ui_px(13.))
                .text_color(Theme::text())
                .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(tr("This project has no Python environment yet")))
                .child(div().flex().flex_col().gap(px(3.)).text_size(ui_px(12.)).text_color(Theme::text_muted()).children(steps))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.))
                        .child(ui_kit::button("setup-go", tr("Set Up"), true, true).on_click(cx.listener(|this, _, window, cx| {
                            this.open_project_setup(window, cx);
                            this.start_project_setup(cx);
                        })))
                        .child(ui_kit::button("setup-details", tr("Details…"), true, false).on_click(cx.listener(|this, _, window, cx| this.open_project_setup(window, cx))))
                        .child(ui_kit::button("setup-later", tr("Not Now"), true, false).on_click(cx.listener(|this, _, _, cx| {
                            this.project_setup.offer = None;
                            cx.notify();
                        })))
                        .child(ui_kit::button("setup-never", tr("Never for this project"), true, false).on_click(cx.listener(|this, _, _, cx| this.decline_project_setup(cx)))),
                )
                .into_any_element(),
        )
    }

    pub(super) fn render_project_setup(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let d = self.project_setup.dialog.as_ref().filter(|_| self.project_setup.open)?;
        let states = d.states();
        let steps: Vec<_> = d.steps().iter().enumerate().map(|(i, s)| self.render_setup_step(d, i, s, states.get(i), cx)).collect();
        let (looking, nothing) = (d.plan.is_none(), d.plan.as_ref().is_some_and(|p| p.steps.is_empty()));
        let notes = d.plan.iter().flat_map(|p| p.notes.iter()).map(|n| {
            div()
                .flex()
                .gap(px(8.))
                .text_size(ui_px(12.))
                .text_color(Theme::text_muted())
                .child(div().flex_shrink_0().pt(px(1.)).child(crate::icons::ui_icon("lightbulb", 14., Theme::text_muted())))
                .child(div().flex_1().min_w_0().child(n.clone()))
        });
        let output = d.started.then(|| {
            div()
                .mt(px(4.))
                .h(ui_px(180.))
                .flex_shrink_0()
                .rounded(px(5.))
                .border_1()
                .border_color(Theme::divider())
                .bg(Theme::editor_bg())
                .p(px(6.))
                .font_family(mono_font())
                .text_size(ui_px(12.))
                .flex()
                .flex_col()
                .child(
                    uniform_list(
                        "setup-log",
                        d.lines.len(),
                        cx.processor(|this, range: std::ops::Range<usize>, _, _| {
                            let lines = this.project_setup.dialog.as_ref().map(|d| d.lines.get(range).unwrap_or_default().to_vec()).unwrap_or_default();
                            lines.into_iter().map(|l| div().w_full().h(ui_px(17.)).one_line().child(l)).collect::<Vec<_>>()
                        }),
                    )
                    .flex_1()
                    .track_scroll(d.scroll.clone()),
                )
        });
        let failed = d.started && !d.running && !d.all_done();
        let status = match (looking, nothing, d.running, failed, d.started) {
            (true, ..) => tr("Looking at the project…"),
            (_, true, ..) => tr("Nothing to set up: no requirements or project files were found"),
            (_, _, true, ..) => tr("Working… Hide leaves it running"),
            (_, _, _, true, _) => tr("Not every step worked. Try Again does only what is not done yet"),
            (_, _, _, _, true) => tr("Done"),
            _ => tr("Nothing has been changed yet"),
        };
        let ready = !d.on.iter().all(|on| !on) && !looking;
        let body = dialog_frame("project-setup", 700., tr("Set Up Project"))
            .track_focus(&d.focus)
            .child(
                div()
                    .id("setup-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .children(steps)
                    .children(notes)
                    .children(output),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .pt(px(14.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div().flex_1().min_w_0().one_line().text_size(ui_px(12.)).text_color(if failed { Theme::error() } else { Theme::text_dim() }).child(status),
                    )
                    .when(d.started, |x| {
                        x.child(button("setup-copy", tr("Copy Output"), false).on_click(cx.listener(|this, _, _, cx| {
                            if let Some(d) = &this.project_setup.dialog {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(d.log.lines().join("\n")));
                            }
                        })))
                    })
                    .when(d.running, |x| {
                        x.child(button("setup-cancel", tr("Cancel"), false).on_click(cx.listener(|this, _, _, _| {
                            if let Some(d) = &this.project_setup.dialog {
                                d.cancel.store(true, Ordering::Relaxed);
                            }
                        })))
                        .child(button("setup-hide", tr("Hide"), false).on_click(cx.listener(|this, _, w, cx| this.hide_project_setup(w, cx))))
                    })
                    .when(!d.running, |x| {
                        x.child(button("setup-close", tr("Close"), false).on_click(cx.listener(|this, _, w, cx| this.hide_project_setup(w, cx))))
                            .when(!d.started && !nothing, |x| {
                                x.child(ui_kit::button("setup-start", tr("Set Up"), ready, true).on_click(cx.listener(|this, _, _, cx| this.start_project_setup(cx))))
                            })
                            .when(failed, |x| {
                                x.child(ui_kit::button("setup-again", tr("Try Again"), true, true).on_click(cx.listener(|this, _, _, cx| this.start_project_setup(cx))))
                            })
                    }),
            );
        Some(div().absolute().top_0().left_0().size_full().flex().justify_center().items_start().pt(px(40.)).occlude().child(body).into_any_element())
    }

    fn render_setup_step(&self, d: &Dialog, i: usize, step: &Step, state: Option<&State>, cx: &mut Context<Self>) -> gpui::AnyElement {
        let icon = |name, color| crate::icons::ui_icon(name, 14., color).into_any_element();
        let mark = match state {
            _ if !d.started => super::git_ui::checkbox(Some(d.on.get(i) == Some(&true))).into_any_element(),
            Some(State::Running) => super::packages_ui::spinner(("setup-spin", i)).into_any_element(),
            Some(State::Done) => icon("circle-check", Theme::run_passed()),
            Some(State::Failed(_)) => icon("circle-x", Theme::error()),
            Some(State::Skipped) => icon("circle-slash", Theme::text_dim()),
            _ => icon("circle", Theme::text_dim()),
        };
        let note = match state {
            Some(State::Failed(e)) => Some((e.clone(), Theme::error())),
            Some(State::Skipped) => Some((tr("Skipped: it needs the environment").to_string(), Theme::text_dim())),
            _ => None,
        };
        div()
            .id(("setup-step", i))
            .flex()
            .gap(px(8.))
            .when(!d.started, |x| {
                x.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(on) = this.project_setup.dialog.as_mut().and_then(|d| d.on.get_mut(i)) {
                        *on = !*on;
                        cx.notify();
                    }
                }))
            })
            .child(div().w(ui_px(18.)).flex_shrink_0().pt(px(4.)).child(mark))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(step.title.clone())
                    .children(note.map(|(t, c)| div().text_size(ui_px(12.)).text_color(c).child(t))),
            )
            .into_any_element()
    }
}

/// What the smokes look at and press.
#[cfg(feature = "smoke")]
impl Workspace {
    pub(super) fn project_setup_looked(&self) -> bool {
        self.project_setup.checked
    }

    pub(super) fn project_setup_look_again(&mut self, cx: &mut Context<Self>) {
        self.project_setup.checked = false;
        self.project_setup.look = None;
        self.check_project_setup(cx);
    }

    pub(super) fn project_setup_offer(&self) -> Option<Vec<String>> {
        self.project_setup.offer.as_ref().map(|p| p.steps.iter().map(|s| s.title.clone()).collect())
    }

    pub(super) fn project_setup_never(&mut self, cx: &mut Context<Self>) {
        self.decline_project_setup(cx);
    }

    pub(super) fn project_setup_states(&self) -> Vec<String> {
        self.project_setup.dialog.as_ref().map(|d| d.states().iter().map(|s| format!("{s:?}")).collect()).unwrap_or_default()
    }

    pub(super) fn project_setup_running(&self) -> bool {
        self.project_setup.dialog.as_ref().is_some_and(|d| d.running)
    }

    pub(super) fn project_setup_log(&self) -> String {
        self.project_setup.dialog.as_ref().map(|d| d.log.lines().join("\n")).unwrap_or_default()
    }

    pub(super) fn project_setup_cancel(&self) {
        if let Some(d) = &self.project_setup.dialog {
            d.cancel.store(true, Ordering::Relaxed);
        }
    }
}
