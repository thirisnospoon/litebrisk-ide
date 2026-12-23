//! The Actions tab: the list of runs with its filters, and what keeps it up to date while it
//! is on screen. The run on the right is in `run_view`, its log in `log_view`, the form of a
//! run by hand and the questions before anything is sent in `start`.

use super::log_view::{LogSearch, LogView};
use super::start::StartForm;
use super::{tabs, HubEvent, HubTab, MenuItem};
use crate::theme::{ui_px, Theme};
use crate::ui_kit::{self, OneLine};
use git::github::ago_short;
use gpui::prelude::*;
use gpui::{
    div, px, uniform_list, AnyElement, ClickEvent, Context, EventEmitter, FocusHandle, MouseButton, ScrollHandle, ScrollStrategy, SharedString,
    UniformListScrollHandle, Window,
};
use hub::graph::Node;
use hub::poll::{self, Budget};
use hub::runs::{self, duration, Act, Annotation, Artifact, Job, Run, RunQuery, State, StatusFilter, Workflow, PAGE};
use hub::trends::Trend;
use hub::workflow::JobDef;
use hub::{Failure, Fresh, Service};
use i18n::{mark, tr, trf};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

const ROW_H: f32 = 42.;
/// Finished runs a trend looks at (one page of the service at most).
const TREND_PAGES: usize = 2;

/// What a menu or button of the tab does.
#[derive(Clone, Debug)]
pub(in crate::workspace) enum Cmd {
    Workflow(Option<u64>),
    Branch(Option<String>),
    Status(Option<StatusFilter>),
    Ask(Act),
    OpenForm(u64),
    Job(u64),
    /// A value for an input of the form.
    Choose(String, String),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum RunTab {
    Jobs,
    Log,
    Annotations,
    Artifacts,
    Trend,
}

/// The run on the right; its parts arrive one by one.
pub(super) struct Shown {
    pub run: Run,
    pub defs: Option<Vec<JobDef>>,
    pub jobs: Option<Vec<Job>>,
    pub jobs_tag: Option<String>,
    pub nodes: Vec<Node>,
    /// Opened matrix nodes.
    pub open: HashSet<String>,
    pub job: Option<u64>,
    /// The user chose the job, so an update does not choose another.
    pub picked: bool,
    pub logs: HashMap<u64, LogView>,
    /// By job; asked for once a job has ended.
    pub annotations: HashMap<u64, Vec<Annotation>>,
    pub artifacts: Option<Result<Vec<Artifact>, String>>,
    pub error: Option<String>,
}

impl Shown {
    pub fn job(&self) -> Option<&Job> {
        self.jobs.as_ref()?.iter().find(|j| Some(j.id) == self.job)
    }

    pub fn notes(&self) -> usize {
        self.annotations.values().map(Vec::len).sum()
    }
}

pub(super) struct ActionsModel {
    pub root: PathBuf,
    pub service: Option<Arc<dyn Service>>,
    pub focus: FocusHandle,
    pub query: RunQuery,
    /// The branch that is checked out.
    pub branch: String,
    pub runs: Vec<Run>,
    tag: Option<String>,
    pages: usize,
    /// The last page was full: there may be older runs.
    more: bool,
    loading: bool,
    pub error: Option<String>,
    pub workflows: Vec<Workflow>,
    me: Option<String>,
    scroll: UniformListScrollHandle,
    pub shown: Option<Shown>,
    pub tab: RunTab,
    pub detail_scroll: ScrollHandle,
    /// The width of the run on the right at the last paint.
    pub(super) detail_width: Rc<Cell<f32>>,
    generation: u64,
    /// Of `shown`: an answer for another run is dropped.
    pub shown_gen: u64,
    /// Looks are due while the tab is on screen: set by painting, taken by each look.
    painted: bool,
    polling: bool,
    poll_gen: u64,
    failures: u32,
    budget: Budget,
    pub log_times: bool,
    pub log_search: Option<LogSearch>,
    pub confirm: Option<Act>,
    pub sending: bool,
    pub form: Option<StartForm>,
    pub trend: Option<(u64, Result<Trend, String>)>,
    /// Artifacts on their way to the disk.
    pub downloading: HashSet<u64>,
}

impl EventEmitter<HubEvent> for ActionsModel {}

pub(super) fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The icon and colour of a state.
pub(super) fn state_look(s: State) -> (&'static str, gpui::Hsla) {
    match s {
        State::Success => ("circle-check", Theme::run_passed()),
        State::Failure => ("circle-x", Theme::error()),
        State::TimedOut => ("timer", Theme::error()),
        State::Running => ("loader-circle", Theme::accent()),
        State::Queued => ("circle", Theme::text_dim()),
        State::Waiting => ("timer", Theme::warning()),
        State::Cancelled => ("circle-slash", Theme::text_muted()),
        State::Skipped => ("chevrons-right", Theme::text_dim()),
        State::Neutral => ("circle", Theme::text_muted()),
        State::ActionRequired => ("circle-alert", Theme::warning()),
    }
}

/// The state's icon; the one of a run that goes on turns.
pub(super) fn state_icon(id: impl Into<gpui::ElementId>, s: State, size: f32) -> AnyElement {
    use gpui::{Animation, AnimationExt, Transformation};
    let (icon, color) = state_look(s);
    let icon = crate::icons::ui_icon(icon, size, color);
    if s != State::Running || !settings::animations() {
        return icon.into_any_element();
    }
    icon.with_animation(id, Animation::new(std::time::Duration::from_millis(1400)).repeat(), |i, d| {
        i.with_transformation(Transformation::rotate(gpui::percentage(d)))
    })
    .into_any_element()
}

pub(super) fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut gpui::App) -> gpui::AnyView {
    let text = text.into();
    move |_, cx| cx.new(|_| crate::workspace::Tip(text.clone())).into()
}

impl ActionsModel {
    pub fn new(root: PathBuf, service: Option<Arc<dyn Service>>, focus: FocusHandle, branch: String) -> Self {
        Self {
            root,
            service,
            focus,
            query: RunQuery { branch: Some(branch.clone()).filter(|b| !b.is_empty()), ..RunQuery::default() },
            branch,
            runs: Vec::new(),
            tag: None,
            pages: 1,
            more: false,
            loading: false,
            error: None,
            workflows: Vec::new(),
            me: None,
            scroll: UniformListScrollHandle::new(),
            shown: None,
            tab: RunTab::Jobs,
            detail_scroll: ScrollHandle::new(),
            detail_width: Rc::new(Cell::new(1000.)),
            generation: 0,
            shown_gen: 0,
            painted: false,
            polling: false,
            poll_gen: 0,
            failures: 0,
            budget: Budget::default(),
            log_times: false,
            log_search: None,
            confirm: None,
            sending: false,
            form: None,
            trend: None,
            downloading: HashSet::new(),
        }
    }

    /// The branch was switched: a list that showed the old one follows.
    pub fn set_branch(&mut self, branch: String, cx: &mut Context<Self>) {
        if self.branch == branch || branch.is_empty() {
            return;
        }
        let follows = self.query.branch.as_deref() == Some(&self.branch);
        self.branch = branch.clone();
        if follows {
            self.query.branch = Some(branch);
            self.reload(cx);
        }
    }

    /// Reads everything again.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.workflows.clear();
        self.trend = None;
        self.tag = None;
        if let Some(s) = self.shown.as_mut() {
            s.jobs_tag = None;
            s.artifacts = None;
        }
        self.look(cx);
    }

    /// Another list: the filter changed.
    fn reload(&mut self, cx: &mut Context<Self>) {
        self.runs.clear();
        self.tag = None;
        self.pages = 1;
        self.more = false;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.look(cx);
    }

    /// One look at the service: the list, and the shown run while it goes on. The next look
    /// is set when the answer is here.
    pub fn look(&mut self, cx: &mut Context<Self>) {
        let Some(service) = self.service.clone() else {
            self.error = Some(git::github::NO_GH.into());
            return cx.notify();
        };
        self.polling = true;
        self.poll_gen += 1;
        self.loading = self.runs.is_empty() || self.pages > 1;
        self.generation += 1;
        let gen = self.generation;
        if self.workflows.is_empty() {
            self.load_workflows(service.clone(), cx);
        }
        let (query, pages, tag) = (self.query.clone(), self.pages, self.tag.clone().filter(|_| self.pages == 1));
        let task = cx.background_executor().spawn(async move { pages_of(&*service, &query, pages, tag.as_deref()) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |t, cx| {
                if t.generation == gen {
                    t.loading = false;
                    t.take_runs(res, cx);
                    t.wait_for_next(cx);
                    cx.notify();
                }
            });
        })
        .detach();
        self.look_at_shown(cx);
        cx.notify();
    }

    fn take_runs(&mut self, res: Result<Fresh<Vec<Run>>, Failure>, cx: &mut Context<Self>) {
        match res {
            Ok(f) => {
                self.failures = 0;
                self.error = None;
                self.budget = f.budget;
                self.tag = f.tag;
                let Some(runs) = f.value else { return };
                self.more = runs.len() >= self.pages * PAGE;
                self.runs = runs;
                cx.emit(HubEvent::Seen(self.runs.clone()));
                match self.shown.as_mut() {
                    Some(s) => {
                        if let Some(r) = self.runs.iter().find(|r| r.id == s.run.id) {
                            // Run again: its jobs are others now.
                            if r.attempt != s.run.attempt {
                                s.jobs_tag = None;
                                s.picked = false;
                                s.logs.clear();
                                s.annotations.clear();
                                s.artifacts = None;
                            }
                            s.run = r.clone();
                        }
                    }
                    None => {
                        if let Some(r) = self.runs.first().cloned() {
                            self.show(r, cx);
                        }
                    }
                }
            }
            Err(e) => {
                self.failures += 1;
                self.budget = e.budget;
                self.error = Some(e.text);
            }
        }
    }

    fn load_workflows(&mut self, service: Arc<dyn Service>, cx: &mut Context<Self>) {
        let task = cx.background_executor().spawn(async move { service.workflows() });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |t, cx| {
                // The list says what is wrong; without the names the filter is just empty.
                if let Ok(w) = res {
                    t.workflows = w;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Something on screen goes on, so the next look comes soon.
    fn active(&self) -> bool {
        self.runs.iter().any(|r| r.state.active()) || self.shown.as_ref().is_some_and(|s| s.run.state.active())
    }

    fn wait_for_next(&mut self, cx: &mut Context<Self>) {
        self.poll_gen += 1;
        let gen = self.poll_gen;
        let timer = cx.background_executor().timer(poll::next(self.active(), self.failures, self.budget, now()));
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |t, cx| {
                if t.poll_gen != gen {
                    return;
                }
                // Not painted since the last answer: the tab is hidden or the window
                // minimized. Painting it again looks at once.
                if !std::mem::take(&mut t.painted) {
                    t.polling = false;
                    return;
                }
                t.look(cx);
            });
        })
        .detach();
    }

    pub fn older(&mut self, cx: &mut Context<Self>) {
        if self.more && !self.loading {
            self.pages += 1;
            self.look(cx);
        }
    }

    pub fn selected(&self) -> Option<usize> {
        let id = self.shown.as_ref()?.run.id;
        self.runs.iter().position(|r| r.id == id)
    }

    fn select(&mut self, i: usize, cx: &mut Context<Self>) {
        if let Some(r) = self.runs.get(i).cloned() {
            self.scroll.scroll_to_item(i, ScrollStrategy::Center);
            if self.shown.as_ref().is_none_or(|s| s.run.id != r.id) {
                self.show(r, cx);
            }
            cx.notify();
        }
    }

    pub fn run_cmd(&mut self, cmd: Cmd, window: &mut Window, cx: &mut Context<Self>) {
        match cmd {
            Cmd::Workflow(w) => {
                self.query.workflow = w;
                self.reload(cx);
            }
            Cmd::Branch(b) => {
                self.query.branch = b;
                self.reload(cx);
            }
            Cmd::Status(s) => {
                self.query.status = s;
                self.reload(cx);
            }
            Cmd::Ask(act) => {
                self.confirm = Some(act);
                cx.notify();
            }
            Cmd::Job(id) => {
                self.pick_job(id, cx);
                self.set_tab(RunTab::Log, cx);
                self.search_log(cx);
            }
            Cmd::Choose(input, value) => self.set_choice(&input, value, cx),
            Cmd::OpenForm(w) => self.open_form(w, window, cx),
        }
    }

    /// Only the runs the signed-in account started.
    fn toggle_mine(&mut self, cx: &mut Context<Self>) {
        if self.query.actor.take().is_some() {
            return self.reload(cx);
        }
        if let Some(me) = &self.me {
            self.query.actor = Some(me.clone());
            return self.reload(cx);
        }
        let Some(service) = self.service.clone() else { return };
        let task = cx.background_executor().spawn(async move { service.me() });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |t, cx| match res {
                Ok(me) => {
                    t.query.actor = Some(me.clone());
                    t.me = Some(me);
                    t.reload(cx);
                }
                Err(e) => cx.emit(HubEvent::Toast(e.text, true)),
            });
        })
        .detach();
    }

    /// A key with the list focused and no modifier; false when it is not one of the tab's.
    pub fn key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let n = self.runs.len();
        let at = self.selected().unwrap_or(0);
        match key {
            "up" => self.select(at.saturating_sub(1), cx),
            "down" => self.select((at + 1).min(n.saturating_sub(1)), cx),
            "home" => self.select(0, cx),
            "end" => self.select(n.saturating_sub(1), cx),
            "enter" => self.set_tab(if self.tab == RunTab::Jobs { RunTab::Log } else { RunTab::Jobs }, cx),
            "escape" if self.confirm.take().is_some() => cx.notify(),
            "escape" => cx.emit(HubEvent::FocusEditor),
            _ => return false,
        }
        true
    }

    // --- Rendering -------------------------------------------------------------------------

    fn filter_button(&self, id: &'static str, label: String, set: bool, items: fn(&Self) -> Vec<MenuItem>, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id(id)
            .min_w_0()
            .max_w(px(150.))
            .h(ui_px(22.))
            .px(px(7.))
            .flex()
            .items_center()
            .gap(px(3.))
            .rounded(px(4.))
            .cursor_pointer()
            .text_size(ui_px(12.5))
            .text_color(if set { Theme::text() } else { Theme::text_muted() })
            .when(set, |d| d.bg(Theme::selection_row()))
            .when(!set, |d| d.hover(|s| s.bg(Theme::hover_row())))
            .child(div().min_w_0().one_line().child(label))
            .child(crate::icons::ui_icon("chevron-down", 12., Theme::text_dim()))
            .on_click(cx.listener(move |t, e: &ClickEvent, _, cx| cx.emit(HubEvent::Menu { at: e.position(), items: items(t) })))
    }

    fn workflow_items(&self) -> Vec<MenuItem> {
        let mut v = vec![MenuItem::choice(tr("All workflows"), self.query.workflow.is_none(), Cmd::Workflow(None))];
        v.extend(self.workflows.iter().map(|w| MenuItem::choice(&w.name, self.query.workflow == Some(w.id), Cmd::Workflow(Some(w.id)))));
        v
    }

    fn branch_items(&self) -> Vec<MenuItem> {
        let chosen = self.query.branch.as_deref();
        let mut v = vec![MenuItem::choice(tr("All branches"), chosen.is_none(), Cmd::Branch(None))];
        let mut names: Vec<&str> = vec![&self.branch];
        names.extend(chosen);
        names.extend(self.runs.iter().map(|r| r.branch.as_str()));
        let mut seen = HashSet::new();
        for b in names.into_iter().filter(|b| !b.is_empty() && seen.insert(*b)).take(20) {
            v.push(MenuItem::choice(b, chosen == Some(b), Cmd::Branch(Some(b.to_string()))));
        }
        v
    }

    fn status_items(&self) -> Vec<MenuItem> {
        let mut v = vec![MenuItem::choice(tr("Any status"), self.query.status.is_none(), Cmd::Status(None))];
        v.extend(StatusFilter::ALL.map(|s| MenuItem::choice(tr(s.label()), self.query.status == Some(s), Cmd::Status(Some(s)))));
        v
    }

    fn start_items(&self) -> Vec<MenuItem> {
        let mut v: Vec<MenuItem> = self.workflows.iter().filter(|w| w.enabled).map(|w| MenuItem::new(&w.name, true, Cmd::OpenForm(w.id))).collect();
        if v.is_empty() {
            v.push(MenuItem::new(tr("No workflows"), false, Cmd::Workflow(None)));
        }
        v
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let q = &self.query;
        let workflow = q.workflow.and_then(|w| self.workflows.iter().find(|f| f.id == w)).map_or_else(|| tr("All workflows").to_string(), |w| w.name.clone());
        let branch = q.branch.clone().unwrap_or_else(|| tr("All branches").into());
        let status = q.status.map_or(tr("Any status"), |s| tr(s.label())).to_string();
        let mine = q.actor.is_some();
        let low = self.budget.limit.zip(self.budget.remaining).filter(|(l, r)| r * 4 < *l);
        let note = match (&self.error, low) {
            // An error with a list still on screen: beside it, not instead of it.
            (Some(e), _) if !self.runs.is_empty() => (e.clone(), Theme::warning()),
            (_, Some((_, r))) => (trf("{n} calls to GitHub left this hour", &[("n", &r.to_string())]), Theme::text_dim()),
            _ if self.loading => (tr("Loading…").to_string(), Theme::text_dim()),
            _ => (String::new(), Theme::text_dim()),
        };
        ui_kit::tool_header()
            .border_b_1()
            .border_color(Theme::divider())
            .child(tabs(HubTab::Actions, cx, |_, tab, cx| cx.emit(HubEvent::Tab(tab))))
            .child(self.filter_button("runs-workflow", workflow, q.workflow.is_some(), Self::workflow_items, cx))
            .child(self.filter_button("runs-branch", branch, q.branch.is_some(), Self::branch_items, cx))
            .child(self.filter_button("runs-status", status, q.status.is_some(), Self::status_items, cx))
            .child(
                div()
                    .id("runs-mine")
                    .h(ui_px(22.))
                    .px(px(7.))
                    .flex()
                    .flex_none()
                    .items_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .text_size(ui_px(12.5))
                    .text_color(if mine { Theme::text() } else { Theme::text_muted() })
                    .when(mine, |d| d.bg(Theme::selection_row()))
                    .when(!mine, |d| d.hover(|s| s.bg(Theme::hover_row())))
                    .child(tr("Mine"))
                    .tooltip(tip(tr("Only the runs you started")))
                    .on_click(cx.listener(|t, _, _, cx| t.toggle_mine(cx))),
            )
            .child(div().flex_1().min_w_0().px(px(8.)).one_line().text_size(ui_px(12.)).text_color(note.1).child(note.0))
            .child(
                ui_kit::header_action("runs-start")
                    .child(crate::icons::ui_icon("play", 14., Theme::text_muted()))
                    .tooltip(tip(tr("Run a workflow…")))
                    .on_click(cx.listener(|t, e: &ClickEvent, _, cx| cx.emit(HubEvent::Menu { at: e.position(), items: t.start_items() }))),
            )
            .child(
                ui_kit::header_action("runs-refresh")
                    .child(crate::icons::ui_icon("rotate-cw", 14., Theme::text_muted()))
                    .tooltip(tip(tr("Refresh")))
                    .on_click(cx.listener(|t, _, _, cx| t.refresh(cx))),
            )
    }

    fn row(&self, i: usize, r: &Run, now: u64, cx: &mut Context<Self>) -> AnyElement {
        let on = self.shown.as_ref().is_some_and(|s| s.run.id == r.id);
        let took = r.seconds(now).map(duration).unwrap_or_default();
        let short = &r.sha[..r.sha.len().min(7)];
        // With one branch in the list its name says nothing new.
        let place = if self.query.branch.is_some() || r.branch.is_empty() { short.to_string() } else { format!("{} · {short}", r.branch) };
        let who = format!("{} #{} · {place} · {} · {}", r.workflow_name, r.number, r.event.replace('_', " "), r.actor);
        div()
            .id(("run-row", i))
            .w_full()
            .h(ui_px(ROW_H))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(9.))
            .cursor_pointer()
            .when(on, |d| d.bg(Theme::selection_row()))
            .when(!on, |d| d.hover(|s| s.bg(Theme::hover_row())))
            .child(state_icon(("run-icon", i), r.state, 16.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .child(div().one_line().text_size(ui_px(13.)).text_color(Theme::text()).child(r.title.clone()))
                    .child(div().one_line().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(who)),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap(px(1.))
                    .text_size(ui_px(11.5))
                    .child(div().text_color(Theme::text_muted()).child(if took.is_empty() { tr(r.state.label()).to_string() } else { took }))
                    .child(div().text_color(Theme::text_dim()).child(ago_short(&r.created, now))),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |t, _, w, cx| {
                    w.focus(&t.focus);
                    t.select(i, cx);
                }),
            )
            .into_any_element()
    }

    fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let body = match &self.error {
            Some(e) if self.runs.is_empty() => div()
                .p(px(12.))
                .text_size(ui_px(12.5))
                .text_color(Theme::text_muted())
                .whitespace_normal()
                .child(e.clone())
                .into_any_element(),
            _ if self.runs.is_empty() && self.loading => skeleton().into_any_element(),
            _ if self.runs.is_empty() => {
                let filtered = self.query != RunQuery::default();
                let text = if filtered { mark("No runs match the filter") } else { mark("No runs yet") };
                div()
                    .p(px(12.))
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(8.))
                    .text_size(ui_px(12.5))
                    .text_color(Theme::text_dim())
                    .child(tr(text))
                    .when(filtered, |d| {
                        d.child(ui_kit::button("runs-all", tr("Show All Runs"), true, false).h(ui_px(24.)).on_click(cx.listener(|t, _, _, cx| {
                            t.query = RunQuery::default();
                            t.reload(cx);
                        })))
                    })
                    .into_any_element()
            }
            _ => {
                let now = now();
                let n = self.runs.len() + usize::from(self.more);
                uniform_list(
                    "run-rows",
                    n,
                    cx.processor(move |t, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|i| match t.runs.get(i).cloned() {
                                Some(r) => t.row(i, &r, now, cx),
                                None => div()
                                    .id("runs-older")
                                    .h(ui_px(ROW_H))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_size(ui_px(12.5))
                                    .text_color(Theme::accent())
                                    .hover(|s| s.bg(Theme::hover_row()))
                                    .child(if t.loading { tr("Loading…") } else { tr("Show Older Runs") })
                                    .on_click(cx.listener(|t, _, _, cx| t.older(cx)))
                                    .into_any_element(),
                            })
                            .collect()
                    }),
                )
                .size_full()
                .track_scroll(self.scroll.clone())
                .into_any_element()
            }
        };
        div()
            .id("run-list")
            .track_focus(&self.focus)
            .flex_none()
            .w(gpui::relative(0.34))
            .min_w(px(230.))
            .max_w(px(440.))
            .h_full()
            .border_r_1()
            .border_color(Theme::divider())
            .child(body)
            .into_any_element()
    }

    pub fn load_trend(&mut self, cx: &mut Context<Self>) {
        let (Some(service), Some(workflow)) = (self.service.clone(), self.shown.as_ref().map(|s| s.run.workflow)) else { return };
        if self.trend.as_ref().is_some_and(|t| t.0 == workflow) {
            return;
        }
        // Of one branch when the list is: a feature branch says little about main.
        let query = RunQuery { workflow: Some(workflow), branch: self.query.branch.clone(), ..RunQuery::default() };
        let task = cx.background_executor().spawn(async move { pages_of(&*service, &query, TREND_PAGES, None) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |t, cx| {
                t.trend = Some((workflow, res.map(|f| Trend::of(&f.value.unwrap_or_default())).map_err(|e| e.text)));
                cx.notify();
            });
        })
        .detach();
    }
}

/// The first `pages` pages as one list.
fn pages_of(service: &dyn Service, query: &RunQuery, pages: usize, tag: Option<&str>) -> Result<Fresh<Vec<Run>>, Failure> {
    let mut all = service.runs(query, 1, tag)?;
    let Some(runs) = all.value.as_mut() else { return Ok(all) };
    for page in 2..=pages {
        if runs.len() < (page - 1) * PAGE {
            break;
        }
        let next = service.runs(query, page, None)?;
        all.budget = next.budget;
        let known: HashSet<u64> = runs.iter().map(|r| r.id).collect();
        // A run that came between two calls pushes the last of a page onto the next one.
        runs.extend(next.value.unwrap_or_default().into_iter().filter(|r| !known.contains(&r.id)));
    }
    Ok(all)
}

/// Rows to come, so the list does not jump when they do.
fn skeleton() -> gpui::Div {
    let bar = |w: f32, h: f32| div().h(ui_px(h)).w(gpui::relative(w)).rounded(px(3.)).bg(Theme::hover_row());
    div().children([0.62, 0.48, 0.7].map(|w| {
        div()
            .h(ui_px(ROW_H))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(9.))
            .child(div().size(ui_px(16.)).flex_none().rounded_full().bg(Theme::hover_row()))
            .child(div().flex_1().flex().flex_col().gap(px(6.)).child(bar(w, 9.)).child(bar(w * 0.7, 7.)))
    }))
}

impl Render for ActionsModel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.painted = true;
        if !std::mem::replace(&mut self.polling, true) {
            // Not from inside painting: a look changes the model.
            cx.spawn(async move |this, cx| {
                let _ = this.update(cx, |t, cx| t.look(cx));
            })
            .detach();
        }
        let right = if self.form.is_some() { self.render_form(window, cx) } else { self.render_run(window, cx) };
        div()
            .id("actions-window")
            .size_full()
            .flex()
            .flex_col()
            .child(self.render_toolbar(cx))
            .child(div().flex_1().min_h_0().flex().child(self.render_list(cx)).child(right))
            .children(self.render_question(cx))
    }
}

/// The time a run took, for a toast.
pub(super) fn run_summary(r: &Run) -> String {
    let took = r.seconds(now()).map(runs::duration).unwrap_or_default();
    trf("{workflow} on {branch}: {state} ({time})", &[("workflow", &r.workflow_name), ("branch", &r.branch), ("state", tr(r.state.label())), ("time", &took)])
}
