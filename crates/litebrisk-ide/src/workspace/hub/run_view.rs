//! A run in the Actions tab: its jobs as a graph with their times as bars, the steps of the
//! chosen job, annotations, artifacts and the workflow's trend. The log is in `log_view`.

use super::actions::{now, state_icon, state_look, tip, ActionsModel, Cmd, RunTab, Shown};
use super::log_view::LogView;
use super::{HubEvent, MenuItem};
use crate::theme::{mono_font, ui_px, ui_scale, Theme};
use crate::ui_kit::{self, OneLine};
use git::github::ago;
use gpui::prelude::*;
use gpui::{canvas, div, fill, point, px, size, AnyElement, Bounds, ClickEvent, Context, PathBuilder, SharedString, Window};
use hub::graph::{self, Metrics, Node, Place};
use hub::runs::{duration, Act, Job, Level, Run, State};
use hub::workflow::Definition;
use hub::Service;
use i18n::{mark, tr, trf};
use std::collections::{HashMap, HashSet};
use std::path::Path;

const CARD: Metrics = Metrics { card_w: 176., min_w: 96., open_w: 224., card_h: 46., row_h: 24., gap_x: 38., gap_y: 10. };
const STEPS_W: f32 = 320.;
/// A narrower run has its steps under the graph, not beside it.
const BESIDE_W: f32 = 720.;
const PAD: f32 = 12.;
const TREND_H: f32 = 96.;
/// Runs the trend's chart has room for.
const TREND_BARS: usize = 60;

/// The jobs of the workflow as the run's commit has it: from the local repository, else from
/// the service (a commit that was not fetched).
fn definition(root: &Path, service: &dyn Service, run: &Run) -> Definition {
    let local = git::Repo::discover(root).and_then(|r| r.file_at(&run.sha, &run.path).ok().flatten());
    // Without the file every job stands alone, which is still worth seeing.
    local.or_else(|| service.file(&run.path, &run.sha).ok()).map(|t| Definition::parse(&t)).unwrap_or_default()
}

impl ActionsModel {
    pub(super) fn show(&mut self, run: Run, cx: &mut Context<Self>) {
        self.shown_gen += 1;
        self.detail_scroll.set_offset(point(px(0.), px(0.)));
        self.confirm = None;
        self.shown = Some(Shown {
            run,
            defs: None,
            jobs: None,
            jobs_tag: None,
            nodes: Vec::new(),
            open: HashSet::new(),
            job: None,
            picked: false,
            logs: HashMap::new(),
            annotations: HashMap::new(),
            artifacts: None,
            error: None,
        });
        if self.tab == RunTab::Trend {
            self.load_trend(cx);
        }
        self.look_at_shown(cx);
        self.load_defs(cx);
    }

    /// Opens the run `id`, wherever it stands in the list.
    pub fn show_run(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(r) = self.runs.iter().find(|r| r.id == id).cloned() {
            self.show(r, cx);
            return cx.notify();
        }
        let Some(service) = self.service.clone() else { return };
        let task = cx.background_executor().spawn(async move { service.run(id) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |t, cx| {
                match res {
                    Ok(r) => t.show(r, cx),
                    Err(e) => cx.emit(HubEvent::Toast(e.text, true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_defs(&mut self, cx: &mut Context<Self>) {
        let (Some(service), Some(run)) = (self.service.clone(), self.shown.as_ref().map(|s| s.run.clone())) else { return };
        let (root, gen) = (self.root.clone(), self.shown_gen);
        let task = cx.background_executor().spawn(async move { definition(&root, &*service, &run) });
        cx.spawn(async move |this, cx| {
            let d = task.await;
            let _ = this.update(cx, |t, cx| {
                if let Some(s) = t.shown.as_mut().filter(|_| t.shown_gen == gen) {
                    s.defs = Some(d.jobs);
                    s.rebuild();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Reads the shown run's jobs, unless it has ended and they are here.
    pub(super) fn look_at_shown(&mut self, cx: &mut Context<Self>) {
        let (Some(service), Some(s)) = (self.service.clone(), self.shown.as_ref()) else { return };
        let settled = |j: &Vec<Job>| j.iter().all(|j| !j.state.active());
        if !s.run.state.active() && s.jobs_tag.is_some() && s.jobs.as_ref().is_some_and(settled) {
            return;
        }
        let (id, tag, gen) = (s.run.id, s.jobs_tag.clone(), self.shown_gen);
        let task = cx.background_executor().spawn(async move { service.jobs(id, tag.as_deref().filter(|t| !t.is_empty())) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |t, cx| {
                let Some(s) = t.shown.as_mut().filter(|_| t.shown_gen == gen) else { return };
                match res {
                    Ok(f) => {
                        s.error = None;
                        // A service without tags: something has to say that they were read.
                        s.jobs_tag = f.tag.or_else(|| Some(String::new()));
                        if let Some(jobs) = f.value {
                            s.jobs = Some(jobs);
                            s.rebuild();
                            s.choose();
                        }
                    }
                    Err(e) => s.error = Some(e.text),
                }
                t.load_annotations(cx);
                if t.tab == RunTab::Log {
                    t.load_log(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The annotations of jobs that did not just pass, once each.
    fn load_annotations(&mut self, cx: &mut Context<Self>) {
        let (Some(service), Some(s)) = (self.service.clone(), self.shown.as_mut()) else { return };
        let gen = self.shown_gen;
        let jobs = s.jobs.iter().flatten().filter(|j| !j.state.active() && j.state != State::Skipped);
        // A matrix of hundreds is not worth hundreds of calls: failed jobs first, then a few.
        let mut ids: Vec<(bool, u64)> = jobs.filter(|j| !s.annotations.contains_key(&j.id)).map(|j| (!j.state.failed(), j.id)).collect();
        ids.sort();
        let ids: Vec<u64> = ids.into_iter().map(|i| i.1).take(12usize.saturating_sub(s.annotations.len())).collect();
        if ids.is_empty() {
            return;
        }
        for id in &ids {
            s.annotations.insert(*id, Vec::new());
        }
        let task = cx.background_executor().spawn(async move { ids.into_iter().filter_map(|id| Some((id, service.annotations(id).ok()?))).collect::<Vec<_>>() });
        cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |t, cx| {
                if let Some(s) = t.shown.as_mut().filter(|_| t.shown_gen == gen) {
                    s.annotations.extend(found);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn load_artifacts(&mut self, cx: &mut Context<Self>) {
        let (Some(service), Some(s)) = (self.service.clone(), self.shown.as_ref()) else { return };
        if s.artifacts.is_some() {
            return;
        }
        let (id, gen) = (s.run.id, self.shown_gen);
        let task = cx.background_executor().spawn(async move { service.artifacts(id) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |t, cx| {
                if let Some(s) = t.shown.as_mut().filter(|_| t.shown_gen == gen) {
                    s.artifacts = Some(res.map_err(|e| e.text));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn set_tab(&mut self, tab: RunTab, cx: &mut Context<Self>) {
        self.tab = tab;
        self.detail_scroll.set_offset(point(px(0.), px(0.)));
        match tab {
            RunTab::Log => self.load_log(cx),
            RunTab::Artifacts => self.load_artifacts(cx),
            RunTab::Trend => self.load_trend(cx),
            RunTab::Jobs | RunTab::Annotations => {}
        }
        cx.notify();
    }

    pub(super) fn pick_job(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(s) = self.shown.as_mut() {
            s.job = Some(id);
            s.picked = true;
        }
        cx.notify();
    }

    fn pick_node(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(s) = self.shown.as_mut() else { return };
        let Some(n) = s.nodes.get(i) else { return };
        if n.folds() && !s.open.remove(&n.id) {
            s.open.insert(n.id.clone());
        }
        // The job of the node that matters: a failed one, else the slowest.
        let jobs = s.jobs.as_deref().unwrap_or_default();
        if let Some(id) = worst(n.jobs.iter().filter_map(|j| jobs.get(*j))) {
            self.pick_job(id, cx);
        }
        cx.notify();
    }

    fn save_artifact(&mut self, id: u64, name: &str, cx: &mut Context<Self>) {
        let Some(service) = self.service.clone() else { return };
        if self.downloading.contains(&id) {
            return;
        }
        // The name comes from the run: only what a file may be called.
        let name: String = name.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c }).collect();
        let rx = cx.prompt_for_new_path(&self.root, Some(&format!("{name}.zip")));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = rx.await else { return };
            let started = this.update(cx, |t, cx| {
                cx.notify();
                t.downloading.insert(id)
            });
            if !started.unwrap_or(false) {
                return;
            }
            let to = path.clone();
            let res = cx.background_executor().spawn(async move { service.download(id, &to) }).await;
            let _ = this.update(cx, |t, cx| {
                t.downloading.remove(&id);
                cx.emit(match res {
                    Ok(()) => HubEvent::Toast(trf("Saved {path}", &[("path", &path.display().to_string())]), false),
                    Err(e) => HubEvent::Toast(trf("Cannot download the artifact: {error}", &[("error", &e.text)]), true),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn rerun_items(&self) -> Vec<MenuItem> {
        let Some(s) = &self.shown else { return Vec::new() };
        let (run, number) = (s.run.id, s.run.number);
        let failed = s.run.state.failed() || s.run.state == State::Cancelled;
        let mut v = Vec::new();
        for debug in [false, true] {
            let label = |plain, with| tr(if debug { with } else { plain }).to_string();
            if debug {
                v.push(MenuItem::Separator);
            }
            v.push(MenuItem::new(&label(mark("All Jobs"), mark("All Jobs with Debug Logging")), true, Cmd::Ask(Act::RerunAll { run, number, debug })));
            v.push(MenuItem::new(&label(mark("Failed Jobs"), mark("Failed Jobs with Debug Logging")), failed, Cmd::Ask(Act::RerunFailed { run, number, debug })));
            if let Some(j) = s.job() {
                let text = if debug { mark("Job “{name}” with Debug Logging") } else { mark("Job “{name}”") };
                v.push(MenuItem::new(&trf(text, &[("name", &j.name)]), true, Cmd::Ask(Act::RerunJob { job: j.id, name: j.name.clone(), debug })));
            }
        }
        v
    }

    // --- Rendering -------------------------------------------------------------------------

    fn tab_button(&self, tab: RunTab, label: String, cx: &mut Context<Self>) -> impl IntoElement {
        let on = self.tab == tab;
        div()
            .id(SharedString::from(format!("run-tab-{tab:?}")))
            .h_full()
            .flex_none()
            .px(px(8.))
            .flex()
            .items_center()
            .cursor_pointer()
            .border_b_2()
            .border_color(if on { Theme::accent() } else { gpui::transparent_black() })
            .text_color(if on { Theme::text() } else { Theme::text_muted() })
            .hover(|s| s.text_color(Theme::text()))
            .child(label)
            .on_click(cx.listener(move |t, _, _, cx| t.set_tab(tab, cx)))
    }

    pub(super) fn render_run(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(s) = &self.shown else {
            let text = if self.runs.is_empty() { "" } else { tr("Select a run") };
            return div().flex_1().p(px(12.)).text_color(Theme::text_dim()).child(text).into_any_element();
        };
        let now = now();
        let r = &s.run;
        let (url, active) = (r.url.clone(), r.state.active());
        let cancel = Act::Cancel { run: r.id, number: r.number };
        let header = div()
            .flex_none()
            .h(ui_px(32.))
            .pl(px(12.))
            .pr(px(6.))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(state_icon("run-shown", r.state, 16.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .one_line()
                    .text_size(ui_px(14.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(Theme::text())
                    .child(format!("{}  #{}", r.title, r.number)),
            )
            .when(active, |d| {
                d.child(ui_kit::button("run-cancel", tr("Cancel Run"), true, false).h(ui_px(24.)).on_click(cx.listener(move |t, _, _, cx| {
                    t.confirm = Some(cancel.clone());
                    cx.notify();
                })))
            })
            .when(!active, |d| {
                d.child(
                    ui_kit::button("run-again", tr("Run Again"), true, false)
                        .h(ui_px(24.))
                        .gap(px(4.))
                        .child(crate::icons::ui_icon("chevron-down", 12., Theme::text_dim()))
                        .on_click(cx.listener(|t, e: &ClickEvent, _, cx| cx.emit(HubEvent::Menu { at: e.position(), items: t.rerun_items() }))),
                )
            })
            .child(
                ui_kit::header_action("run-web")
                    .child(crate::icons::ui_icon("external-link", 14., Theme::text_muted()))
                    .tooltip(tip(tr("Open on GitHub")))
                    .on_click(move |_, _, cx| {
                        let _ = crate::links::open_url(cx, &url);
                    }),
            );
        let count = |label: &str, n: usize| if n > 0 { format!("{label} {n}") } else { label.to_string() };
        let artifacts = s.artifacts.as_ref().and_then(|a| a.as_ref().ok()).map_or(0, Vec::len);
        let mut meta = vec![tr(r.state.label()).to_string()];
        meta.extend(r.seconds(now).map(duration));
        if r.attempt > 1 {
            meta.push(trf("attempt {n}", &[("n", &r.attempt.to_string())]));
        }
        let when = ago(&r.created, now);
        let tabs = div()
            .flex_none()
            .h(ui_px(28.))
            .px(px(6.))
            .flex()
            .items_end()
            .gap(px(2.))
            .text_size(ui_px(12.5))
            .border_b_1()
            .border_color(Theme::divider())
            .child(self.tab_button(RunTab::Jobs, tr("Jobs").into(), cx))
            .child(self.tab_button(RunTab::Log, tr("Log").into(), cx))
            .child(self.tab_button(RunTab::Annotations, count(tr("Annotations"), s.notes()), cx))
            .child(self.tab_button(RunTab::Artifacts, count(tr("Artifacts"), artifacts), cx))
            .child(self.tab_button(RunTab::Trend, tr("Trend").into(), cx))
            .child(
                div()
                    .h_full()
                    .flex_1()
                    .min_w_0()
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .justify_end()
                    .text_size(ui_px(11.5))
                    .text_color(Theme::text_dim())
                    .child(div().id("run-meta").min_w_0().one_line().child(meta.join(" · ")).tooltip(tip(when))),
            );
        let body = match (&s.error, self.tab) {
            (Some(e), RunTab::Jobs | RunTab::Log) if s.jobs.is_none() => note(e.clone()),
            (_, RunTab::Jobs) => self.render_jobs(now, cx),
            (_, RunTab::Log) => self.render_log(window, cx),
            (_, RunTab::Annotations) => self.render_annotations(cx),
            (_, RunTab::Artifacts) => self.render_artifacts(cx),
            (_, RunTab::Trend) => self.render_trend(cx),
        };
        let width = self.detail_width.clone();
        let probe = canvas(
            move |b, window, _| {
                let w = f32::from(b.size.width);
                if (width.get() - w).abs() > 1. {
                    width.set(w);
                    window.refresh();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        let body = div().flex_1().min_h_0().relative().flex().flex_col().child(probe).child(body);
        div().flex_1().min_w_0().h_full().flex().flex_col().child(header).child(tabs).child(body).into_any_element()
    }

    fn render_jobs(&self, now: u64, cx: &mut Context<Self>) -> AnyElement {
        let Some(s) = &self.shown else { return div().into_any_element() };
        let Some(jobs) = &s.jobs else { return note(tr("Loading…").into()) };
        if s.nodes.is_empty() {
            return note(tr("The run has no jobs yet").into());
        }
        let width = self.detail_width.get();
        let beside = width >= BESIDE_W * ui_scale();
        let room = if beside { width - STEPS_W * ui_scale() } else { width } - 2. * PAD;
        let (graph, steps) = (self.render_graph(s, jobs, room, now, cx), self.render_steps(s, now, cx));
        let area = div().id("run-graph").flex_1().min_w_0().min_h_0().overflow_scroll().track_scroll(&self.detail_scroll);
        if !beside {
            return area.flex().flex_col().child(graph).child(steps.border_t_1()).into_any_element();
        }
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .child(area.h_full().child(graph))
            .child(div().id("run-steps").flex_none().w(ui_px(STEPS_W)).h_full().overflow_y_scroll().border_l_1().border_color(Theme::divider()).child(steps))
            .into_any_element()
    }

    /// `room`: the width the graph should not go over, as far as its cards allow.
    fn render_graph(&self, s: &Shown, jobs: &[Job], room: f32, now: u64, cx: &mut Context<Self>) -> gpui::Div {
        let k = ui_scale();
        let m = Metrics { card_w: CARD.card_w * k, min_w: CARD.min_w * k, open_w: CARD.open_w * k, card_h: CARD.card_h * k, row_h: CARD.row_h * k, gap_x: CARD.gap_x, gap_y: CARD.gap_y };
        let places = graph::layout(&s.nodes, &s.open, &m, room);
        let spans: Vec<Option<(u64, u64)>> = s.nodes.iter().map(|n| n.span(jobs, now)).collect();
        let axis = axis_of(spans.iter().flatten().copied());
        // The job that took longest; with one job there is nothing to compare.
        let slowest = slowest(spans.iter().map(|s| s.map_or(0, |s| s.1 - s.0)));
        let (w, h) = places.iter().fold((0f32, 0f32), |a, p| (a.0.max(p.x + p.w), a.1.max(p.y + p.h)));
        let chosen = s.nodes.iter().position(|n| n.jobs.iter().any(|j| jobs.get(*j).map(|j| j.id) == s.job));
        // A line is drawn once; the chosen job's own come last, over the others.
        let mut edges: Vec<(Place, Place, bool)> = Vec::new();
        for (i, n) in s.nodes.iter().enumerate() {
            edges.extend(n.needs.iter().map(|f| (places[*f], places[i], chosen == Some(i) || chosen == Some(*f))));
        }
        edges.sort_by_key(|e| e.2);
        let mid = m.card_h / 2.;
        let lines = canvas(
            |_, _, _| {},
            move |b, _, window, _| {
                for (from, to, on) in &edges {
                    let a = b.origin + point(px(from.x + from.w), px(from.y + mid));
                    let z = b.origin + point(px(to.x), px(to.y + mid));
                    let bend = (z.x - a.x) / 2.;
                    let mut p = PathBuilder::stroke(px(1.5));
                    p.move_to(a);
                    p.cubic_bezier_to(z, point(a.x + bend, a.y), point(z.x - bend, z.y));
                    let color = if *on { Theme::accent() } else { Theme::text_dim().opacity(0.45) };
                    if let Ok(path) = p.build() {
                        window.paint_path(path, color);
                    }
                    window.paint_quad(fill(Bounds::new(point(z.x - px(2.), z.y - px(2.)), size(px(4.), px(4.))), color).corner_radii(px(2.)));
                }
            },
        )
        .absolute()
        .size_full();
        let cards = s.nodes.iter().enumerate().map(|(i, n)| {
            let bar = Bar { span: spans[i], axis, state: n.state, slowest: slowest == Some(i) };
            self.render_card(s, jobs, i, n, places[i], &m, bar, chosen == Some(i), now, cx)
        });
        let cards: Vec<AnyElement> = cards.collect();
        div().flex_none().p(px(PAD)).child(div().relative().w(px(w)).h(px(h)).child(lines).children(cards))
    }

    #[allow(clippy::too_many_arguments)]
    fn render_card(&self, s: &Shown, jobs: &[Job], i: usize, n: &Node, p: Place, m: &Metrics, bar: Bar, chosen: bool, now: u64, cx: &mut Context<Self>) -> AnyElement {
        let open = n.folds() && s.open.contains(&n.id);
        let took = bar.took();
        let faint = matches!(n.state, State::Skipped | State::Queued | State::Waiting);
        // A dot per job of a matrix: how it goes, without opening it.
        let pips = div().flex_none().flex().items_center().gap(px(2.)).when(n.folds(), |d| {
            d.children(n.jobs.iter().take(8).filter_map(|j| jobs.get(*j)).map(|j| div().size(ui_px(5.)).rounded_full().bg(state_look(j.state).1)))
                .child(div().pl(px(2.)).child(format!("×{}", n.jobs.len())))
                .child(crate::icons::ui_icon(if open { "chevron-up" } else { "chevron-down" }, 12., Theme::text_dim()))
        });
        let tip_text = match (bar.slowest, took.is_empty()) {
            (true, _) => trf("{name}: {time}, the slowest", &[("name", &n.label), ("time", &took)]),
            (_, true) => format!("{}: {}", n.label, tr(n.state.label())),
            _ => format!("{}: {took}", n.label),
        };
        let head = div()
            .id(("run-node", i))
            .h(px(m.card_h - 2.))
            .px(px(9.))
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(4.))
            .cursor_pointer()
            .hover(|s| s.bg(Theme::hover_row()))
            .tooltip(tip(tip_text))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(state_icon(("run-node-icon", i), n.state, 14.))
                    .child(div().flex_1().min_w_0().one_line().text_size(ui_px(12.5)).text_color(if faint { Theme::text_muted() } else { Theme::text() }).child(n.label.clone()))
                    .child(div().flex_none().text_size(ui_px(11.)).text_color(Theme::text_muted()).child(took)),
            )
            .child(div().flex().items_center().gap(px(6.)).text_size(ui_px(10.5)).text_color(Theme::text_dim()).child(bar.render(4.).flex_1()).child(pips))
            .on_click(cx.listener(move |t, e: &ClickEvent, _, cx| {
                t.pick_node(i, cx);
                if e.click_count() == 2 {
                    t.set_tab(RunTab::Log, cx);
                }
            }));
        let rows = n.jobs.iter().filter(|_| open).filter_map(|j| jobs.get(*j)).map(|j| {
            let (id, on) = (j.id, s.job == Some(j.id));
            let part = Bar { span: j.span(now), axis: bar.axis, state: j.state, slowest: false };
            div()
                .id(("run-matrix", j.id as usize))
                .h(px(m.row_h))
                .px(px(9.))
                .flex()
                .items_center()
                .gap(px(6.))
                .cursor_pointer()
                .tooltip(tip(j.name.clone()))
                .text_size(ui_px(12.))
                .when(on, |d| d.bg(Theme::selection_row()))
                .when(!on, |d| d.hover(|s| s.bg(Theme::hover_row())))
                .child(state_icon(("run-matrix-icon", j.id as usize), j.state, 12.))
                .child(div().flex_1().min_w_0().one_line().text_color(Theme::text()).child(graph::short_name(n, &j.name).to_string()))
                .child(div().flex_none().text_size(ui_px(11.)).text_color(Theme::text_muted()).child(part.took()))
                .on_click(cx.listener(move |t, e: &ClickEvent, _, cx| {
                    t.pick_job(id, cx);
                    if e.click_count() == 2 {
                        t.set_tab(RunTab::Log, cx);
                    }
                }))
        });
        let rows: Vec<_> = rows.collect();
        div()
            .absolute()
            .left(px(p.x))
            .top(px(p.y))
            .w(px(p.w))
            .h(px(p.h))
            .rounded(px(7.))
            .overflow_hidden()
            .border_1()
            .border_color(if chosen { Theme::accent() } else { Theme::divider() })
            .bg(Theme::panel_alt())
            .child(head)
            .children(rows)
            .into_any_element()
    }

    /// The steps of the chosen job, each with its share of the job's time.
    fn render_steps(&self, s: &Shown, now: u64, cx: &mut Context<Self>) -> gpui::Div {
        let col = div().flex_none().pb(px(6.)).border_color(Theme::divider());
        let Some(j) = s.job() else {
            return col.p(px(12.)).text_size(ui_px(12.5)).text_color(Theme::text_dim()).child(tr("Select a job to see its steps"));
        };
        let spans: Vec<Option<(u64, u64)>> = j.steps.iter().map(|s| s.span(now)).collect();
        let axis = axis_of(spans.iter().flatten().copied());
        let slowest = slowest(spans.iter().map(|s| s.map_or(0, |s| s.1 - s.0)));
        let on = if j.runner.is_empty() { j.labels.join(", ") } else { j.runner.clone() };
        let head = div()
            .px(px(12.))
            .pt(px(9.))
            .pb(px(5.))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().min_w_0().one_line().text_size(ui_px(12.5)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(Theme::text()).child(j.name.clone()))
            .child(div().flex_1().min_w_0().one_line().text_right().text_size(ui_px(11.)).text_color(Theme::text_dim()).child(on));
        let rows = j.steps.iter().enumerate().map(|(i, st)| {
            let bar = Bar { span: spans[i], axis, state: st.state, slowest: slowest == Some(i) };
            let quiet = st.state == State::Skipped;
            div()
                .id(("run-step", i))
                .h(ui_px(24.))
                .px(px(12.))
                .flex()
                .items_center()
                .gap(px(7.))
                .cursor_pointer()
                .hover(|s| s.bg(Theme::hover_row()))
                .child(state_icon(("run-step-icon", i), st.state, 13.))
                .child(div().flex_1().min_w_0().one_line().text_size(ui_px(12.)).text_color(if quiet { Theme::text_dim() } else { Theme::text() }).child(st.name.clone()))
                .child(bar.render(4.).flex_none().w(gpui::relative(0.25)))
                .child(
                    div()
                        .flex_none()
                        .w(ui_px(44.))
                        .text_right()
                        .text_size(ui_px(11.))
                        .text_color(if bar.slowest { Theme::text() } else { Theme::text_muted() })
                        .child(bar.took()),
                )
                .on_click(cx.listener(move |t, _, _, cx| t.open_step(i, cx)))
        });
        let rows: Vec<_> = rows.collect();
        let empty = rows.is_empty();
        col.child(head)
            .children(rows)
            .when(empty, |d| d.child(div().px(px(12.)).text_size(ui_px(12.)).text_color(Theme::text_dim()).child(tr("The job has not started"))))
    }

    fn render_annotations(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(s) = &self.shown else { return div().into_any_element() };
        let mut all: Vec<(&str, &hub::runs::Annotation)> = Vec::new();
        for j in s.jobs.iter().flatten() {
            all.extend(s.annotations.get(&j.id).into_iter().flatten().map(|a| (j.name.as_str(), a)));
        }
        if all.is_empty() {
            return note(tr("No annotations").into());
        }
        all.sort_by_key(|a| std::cmp::Reverse(a.1.level.rank()));
        let rows = all.into_iter().enumerate().map(|(i, (job, a))| {
            let (icon, color) = match a.level {
                Level::Error => ("circle-x", Theme::error()),
                Level::Warning => ("triangle-alert", Theme::warning()),
                Level::Notice => ("circle-alert", Theme::text_muted()),
            };
            // Errors of the runner itself name `.github` as their file.
            let in_code = !a.path.is_empty() && a.path != ".github" && a.line > 0;
            let place = if in_code { format!("{}:{}", a.path, a.line) } else { job.to_string() };
            let (path, line) = (a.path.clone(), a.line);
            let text = crate::editor::secrets::masked_message(a.message.trim());
            div()
                .id(("run-note", i))
                .px(px(12.))
                .py(px(7.))
                .flex()
                .items_start()
                .gap(px(8.))
                .border_b_1()
                .border_color(Theme::divider().opacity(0.5))
                .text_size(ui_px(12.5))
                .child(div().flex_none().pt(px(1.)).child(crate::icons::ui_icon(icon, 14., color)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .when(!a.title.is_empty(), |d| d.child(div().text_color(Theme::text()).font_weight(gpui::FontWeight::SEMIBOLD).child(a.title.clone())))
                        .child(div().whitespace_normal().text_color(Theme::text()).child(text))
                        .child(
                            div()
                                .one_line()
                                .text_size(ui_px(11.5))
                                .when(in_code, |d| d.font_family(mono_font()).text_color(Theme::accent()))
                                .when(!in_code, |d| d.text_color(Theme::text_dim()))
                                .child(place),
                        ),
                )
                .when(in_code, |d| {
                    d.cursor_pointer().hover(|s| s.bg(Theme::hover_row())).on_click(cx.listener(move |t, _, _, cx| t.open_code(&path, line, 0, cx)))
                })
        });
        div().id("run-notes").flex_1().min_h_0().overflow_y_scroll().children(rows.collect::<Vec<_>>()).into_any_element()
    }

    /// Asks for a file at a line as the run's commit has it, with the run's annotations.
    pub(super) fn open_code(&self, path: &str, line: usize, col: usize, cx: &mut Context<Self>) {
        let Some(s) = &self.shown else { return };
        let notes = s.annotations.values().flatten().filter(|a| a.path == path && a.line > 0).cloned().collect();
        cx.emit(HubEvent::OpenCode { path: path.to_string(), sha: s.run.sha.clone(), line, col, notes });
    }

    fn render_artifacts(&self, cx: &mut Context<Self>) -> AnyElement {
        let list = match self.shown.as_ref().and_then(|s| s.artifacts.as_ref()) {
            None => return note(tr("Loading…").into()),
            Some(Err(e)) => return note(e.clone()),
            Some(Ok(a)) if a.is_empty() => return note(tr("The run has no artifacts").into()),
            Some(Ok(a)) => a,
        };
        let rows = list.iter().enumerate().map(|(i, a)| {
            let (id, name, busy) = (a.id, a.name.clone(), self.downloading.contains(&a.id));
            div()
                .id(("run-artifact", i))
                .h(ui_px(30.))
                .px(px(12.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(ui_px(12.5))
                .hover(|s| s.bg(Theme::hover_row()))
                .child(crate::icons::ui_icon("ft-archive", 15., if a.expired { Theme::text_dim() } else { Theme::text_muted() }))
                .child(div().flex_1().min_w_0().one_line().text_color(if a.expired { Theme::text_dim() } else { Theme::text() }).child(a.name.clone()))
                .child(div().flex_none().text_color(Theme::text_dim()).child(hub::runs::size(a.size)))
                .child(if a.expired {
                    div().flex_none().w(ui_px(84.)).text_right().text_color(Theme::text_dim()).child(tr("Expired")).into_any_element()
                } else if busy {
                    div().flex_none().w(ui_px(84.)).text_right().text_color(Theme::text_muted()).child(tr("Downloading…")).into_any_element()
                } else {
                    ui_kit::header_action(("run-artifact-get", i))
                        .child(crate::icons::ui_icon("download", 14., Theme::text_muted()))
                        .tooltip(tip(tr("Download…")))
                        .on_click(cx.listener(move |t, _, _, cx| t.save_artifact(id, &name, cx)))
                        .into_any_element()
                })
        });
        div().id("run-artifacts").flex_1().min_h_0().py(px(4.)).overflow_y_scroll().children(rows.collect::<Vec<_>>()).into_any_element()
    }

    /// Is the workflow getting slower, and how often does it fail.
    fn render_trend(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(s) = &self.shown else { return div().into_any_element() };
        let t = match self.trend.as_ref().filter(|t| t.0 == s.run.workflow) {
            None => return note(tr("Loading…").into()),
            Some((_, Err(e))) => return note(e.clone()),
            Some((_, Ok(t))) if t.points.is_empty() => return note(tr("No finished runs yet").into()),
            Some((_, Ok(t))) => t,
        };
        let fact = |value: String, color: gpui::Hsla, label: String| {
            div()
                .flex()
                .flex_col()
                .child(div().text_size(ui_px(17.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(color).child(value))
                .child(div().text_size(ui_px(11.5)).text_color(Theme::text_muted()).child(label))
        };
        let change = t.change();
        let (speed, color) = match change {
            Some(c) if c >= 10 => (trf("+{n}%", &[("n", &c.to_string())]), Theme::warning()),
            Some(c) if c <= -10 => (format!("−{}%", -c), Theme::run_passed()),
            Some(_) => (tr("Steady").to_string(), Theme::text()),
            None => ("–".into(), Theme::text_dim()),
        };
        let speed_note = match (t.before, t.now, change) {
            (Some(a), Some(b), Some(_)) => trf("{before} before, {now} now", &[("before", &duration(a)), ("now", &duration(b))]),
            _ => tr("Too few runs to compare").into(),
        };
        let facts = div()
            .flex()
            .gap(px(28.))
            .child(fact(t.now.map_or("–".into(), duration), Theme::text(), tr("Usual time").into()))
            .child(fact(speed, color, speed_note))
            .child(fact(
                t.failure_rate().map_or("–".into(), |r| format!("{r}%")),
                if t.failure_rate().is_some_and(|r| r >= 20) { Theme::error() } else { Theme::text() },
                trf("failed: {n} of {all} runs", &[("n", &t.failed.to_string()), ("all", &t.counted.to_string())]),
            ));
        // Whole pixels: a bar stands on the line, with no gap of a half one.
        let chart_h = (TREND_H * ui_scale()).round();
        let points = &t.points[t.points.len().saturating_sub(TREND_BARS)..];
        let top = points.iter().map(|p| p.seconds).max().unwrap_or(1).max(1) as f32;
        let current = s.run.id;
        let bars = points.iter().map(|p| {
            let (id, on) = (p.run, p.run == current);
            let color = if p.state.failed() { Theme::error() } else { Theme::hues().steel };
            div()
                .id(("trend", p.run as usize))
                .flex_1()
                .min_w(px(3.))
                .max_w(px(18.))
                .h_full()
                .flex()
                .items_end()
                .cursor_pointer()
                .hover(|s| s.bg(Theme::hover_row()))
                .child(
                    div()
                        .w_full()
                        .h(px(((chart_h - 1.) * p.seconds as f32 / top).round().max(2.)))
                        .rounded_t(px(2.))
                        .bg(if on { color } else { color.opacity(0.55) }),
                )
                .tooltip(tip(format!("#{} · {} · {}", p.number, tr(p.state.label()), duration(p.seconds))))
                .on_click(cx.listener(move |t, _, _, cx| t.show_run(id, cx)))
        });
        let mid = t.now.map(|n| n as f32 / top).filter(|r| *r <= 1.);
        let chart = div()
            .relative()
            .h(px(chart_h))
            .flex()
            .items_end()
            .gap(px(2.))
            .border_b_1()
            .border_color(Theme::divider())
            .children(bars.collect::<Vec<_>>())
            // The usual time, so an unusual run is seen without reading numbers.
            .when_some(mid, |d, r| d.child(div().absolute().left_0().right_0().bottom(gpui::relative(r)).h(px(1.)).bg(Theme::text_dim().opacity(0.6))));
        div()
            .id("run-trend")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(
                div()
                    .px(px(14.))
                    .py(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(facts)
                    .child(chart)
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .text_size(ui_px(11.))
                            .text_color(Theme::text_dim())
                            .child(trf("{workflow}, the last {n} finished runs", &[("workflow", &s.run.workflow_name), ("n", &points.len().to_string())]))
                            .child(trf("tallest: {time}", &[("time", &duration(top as u64))])),
                    ),
            )
            .into_any_element()
    }
}

impl Shown {
    fn rebuild(&mut self) {
        let jobs = self.jobs.as_deref().unwrap_or_default();
        self.nodes = graph::build(self.defs.as_deref().unwrap_or_default(), jobs, self.run.state.active());
    }

    /// The job to look at until the user picks one: failed first, then the one that runs,
    /// then the slowest.
    fn choose(&mut self) {
        if self.picked && self.job().is_some() {
            return;
        }
        self.job = worst(self.jobs.iter().flatten());
    }

    pub fn log_of_job(&mut self) -> Option<&mut LogView> {
        self.logs.get_mut(&self.job?)
    }
}

fn worst<'a>(jobs: impl Iterator<Item = &'a Job>) -> Option<u64> {
    jobs.max_by_key(|j| (j.state.failed(), j.state == State::Running, j.span(now()).map_or(0, |s| s.1 - s.0), std::cmp::Reverse(j.id))).map(|j| j.id)
}

fn axis_of(spans: impl Iterator<Item = (u64, u64)>) -> Option<(u64, u64)> {
    spans.reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
}

/// The one that took longest, when it stands out: with equals there is no slow one.
fn slowest(seconds: impl Iterator<Item = u64>) -> Option<usize> {
    let all: Vec<u64> = seconds.collect();
    let max = *all.iter().max()?;
    let second = all.iter().filter(|s| **s < max).max().copied().unwrap_or(0);
    (max >= 3 && all.iter().filter(|s| **s > 0).count() > 1 && all.iter().filter(|s| **s == max).count() == 1 && max > second).then(|| all.iter().position(|s| *s == max)).flatten()
}

/// When something ran, as a bar on the time of the whole.
#[derive(Clone, Copy)]
struct Bar {
    span: Option<(u64, u64)>,
    axis: Option<(u64, u64)>,
    state: State,
    slowest: bool,
}

impl Bar {
    fn took(&self) -> String {
        self.span.map(|s| duration(s.1 - s.0)).unwrap_or_default()
    }

    fn render(&self, h: f32) -> gpui::Div {
        let track = div().relative().h(ui_px(h)).rounded_full().bg(Theme::text_dim().opacity(0.14)).overflow_hidden();
        let (Some(s), Some(a)) = (self.span, self.axis) else { return track };
        let all = (a.1 - a.0).max(1) as f32;
        let color = match self.state {
            State::Failure | State::TimedOut => Theme::error(),
            State::Running => Theme::accent(),
            _ if self.slowest => Theme::warning(),
            _ => Theme::hues().steel,
        };
        let from = (s.0 - a.0) as f32 / all;
        // Something that took no time is still a dot, inside the track.
        let from = from.min(0.96);
        track.child(div().absolute().left(gpui::relative(from)).w(gpui::relative((s.1 - s.0) as f32 / all)).min_w(px(3.)).h_full().rounded_full().bg(color))
    }
}

pub(super) fn note(text: String) -> AnyElement {
    div().p(px(12.)).text_size(ui_px(12.5)).text_color(Theme::text_muted()).whitespace_normal().child(text).into_any_element()
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_slow_one_stands_out() {
        assert_eq!(slowest([1, 40, 2].into_iter()), Some(1));
        assert_eq!(slowest([40, 40].into_iter()), None);
        assert_eq!(slowest([90].into_iter()), None);
        assert_eq!(slowest([0, 90].into_iter()), None);
        assert_eq!(slowest([1, 2].into_iter()), None);
        assert_eq!(slowest([].into_iter()), None);
    }
}
