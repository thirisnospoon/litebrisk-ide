//! Explain Plan and Explain Analyze, and the place they are shown: Services › Database has the
//! output of the consoles, the last plan and the last comparison on tabs. Also the buttons in
//! the corner of a query console.

use super::db_compare_ui::Comparison;
use super::db_form_ui::Form;
use super::db_ui::After;
use super::report_list::{Line, ReportEvent, ReportList};
use super::{BottomTool, Workspace};
use crate::editor::{masked_message, Editor};
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use crate::ui_kit::OneLine as _;
use db::plan::{Plan, Warning};
use gpui::prelude::*;
use gpui::{div, px, Context, Entity, FocusHandle, KeyDownEvent, Window};
use i18n::{tr, trf};
use keymap::Action;
use std::collections::HashSet;

const CELL_W: f32 = 86.;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) enum Shown {
    #[default]
    Output,
    Plan,
    Comparison,
}

/// What the database tools found, for Services.
#[derive(Default)]
pub(super) struct DbReports {
    pub shown: Shown,
    plan: Option<PlanView>,
    pub comparison: Option<Comparison>,
}

struct PlanView {
    title: String,
    state: State,
    folded: HashSet<usize>,
    /// The step of each line; None for what is said about the step above.
    steps: Vec<Option<usize>>,
    /// The database's own text instead of the tree.
    raw: bool,
    list: Entity<ReportList>,
    focus: FocusHandle,
}

enum State {
    Waiting,
    Ready(Plan),
    Failed(String),
}

/// `1 234 567`, and small numbers with a digit after the point.
fn number(v: f64) -> String {
    if v < 100.0 && v.fract() != 0.0 {
        return format!("{v:.1}");
    }
    let digits = format!("{v:.0}");
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

/// What is suspicious, in plain words. Only what the plan itself says.
fn words(w: &Warning) -> String {
    let n = |v: &f64| number(*v);
    match w {
        Warning::FullScan { table, rows } => trf("Reads the whole table {table}, about {n} rows. An index on the columns of the condition could avoid it.", &[("table", table), ("n", &n(rows))]),
        Warning::ScanOfUnknown { table } => trf("Reads the whole table {table}. The plan does not say how many rows it has.", &[("table", table)]),
        Warning::Estimate { expected, actual } => {
            trf("Expected {expected} rows and got {actual}. The statistics of the table may be out of date, and the plan chosen by them a bad one.", &[("expected", &n(expected)), ("actual", &n(actual))])
        }
        Warning::Discards { removed, kept } => trf("Read {removed} rows only to drop them, and kept {kept}.", &[("removed", &n(removed)), ("kept", &n(kept))]),
        Warning::OnDisk => tr("Did not fit in memory and was written to disk.").into(),
        Warning::Sorts => tr("Rows are sorted apart: no index gives them in this order.").into(),
        Warning::MissingIndex { table, columns, percent } => {
            trf("The server suggests an index on {table} ({columns}); it expects {percent}% less cost with it.", &[("table", table), ("columns", columns), ("percent", &n(percent))])
        }
    }
}

/// The lines of a plan with the step of each.
fn lines(p: &Plan, folded: &HashSet<usize>) -> (Vec<Line>, Vec<Option<usize>>) {
    let (mut out, mut steps) = (Vec::new(), Vec::new());
    let mut hidden: Option<usize> = None;
    for (i, s) in p.steps.iter().enumerate() {
        if hidden.is_some_and(|d| s.depth > d) {
            continue;
        }
        let closed = folded.contains(&i);
        hidden = closed.then_some(s.depth);
        let parent = p.steps.get(i + 1).is_some_and(|n| n.depth > s.depth);
        let cell = |v: Option<f64>| v.map(number).unwrap_or_default().into();
        let mut cells = vec![cell(s.cost), cell(s.rows)];
        if p.analyzed {
            cells.extend([cell(s.actual), cell(s.ms)]);
        }
        let share = if s.expensive() { trf("{percent}% of the whole", &[("percent", &format!("{:.0}", s.share * 100.0))]) } else { String::new() };
        let note = [share.as_str(), s.detail.as_str()].iter().filter(|t| !t.is_empty()).copied().collect::<Vec<_>>().join(" · ");
        out.push(Line {
            depth: s.depth,
            open: (parent || !s.warnings.is_empty()).then_some(!closed),
            heading: s.expensive(),
            text: format!("{} {}", s.what, s.on).trim().to_string().into(),
            note: masked_message(&note).into(),
            cells,
            ..Default::default()
        });
        steps.push(Some(i));
        if !closed {
            for w in &s.warnings {
                out.push(Line { depth: s.depth + 1, warn: true, text: words(w).into(), ..Default::default() });
                steps.push(None);
            }
        }
    }
    (out, steps)
}

impl PlanView {
    fn refresh(&mut self, fresh: bool, cx: &mut Context<Workspace>) {
        let State::Ready(p) = &self.state else { return };
        let (l, steps) = lines(p, &self.folded);
        self.steps = steps;
        self.list.update(cx, |v, cx| if fresh { v.show(l, cx) } else { v.update_lines(l, cx) });
    }
}

impl Workspace {
    pub(super) fn explain_plan(&mut self, analyze: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((di, sql, _)) = self.statement_to_run(window, cx) else { return };
        let m = self.db_model(window, cx);
        let Some(driver) = m.read(cx).driver(di) else { return };
        let spec = driver.spec();
        if !(if analyze { spec.analyze } else { spec.plan }) {
            return self.show_toast(trf("{database} does not give such a plan", &[("database", spec.title)]), true, cx);
        }
        if analyze && !db::safe_to_rerun(&sql, driver) {
            let (source, shown) = (m.read(cx).source_name(di), masked_message(sql.trim()).chars().take(2000).collect());
            let go = move |this: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>| {
                this.close_form(window, cx);
                this.db_model(window, cx).update(cx, |m, cx| m.connect(di, After::Explain { sql: sql.clone(), analyze }, cx));
            };
            let mut f = Form::new(trf("Explain Analyze in {source}", &[("source", &source)]), tr("Run and Explain"), Vec::new(), go, cx);
            f.code = shown;
            f.warning = Some(tr("Explain Analyze really runs the statement, and this one can change data.").into());
            f.careful = true;
            self.open_form(f, window, cx);
            return self.warn_of_production(di, cx);
        }
        m.update(cx, |m, cx| m.connect(di, After::Explain { sql, analyze }, cx));
    }

    /// Asks the connected data source `di` for the plan.
    pub(super) fn explain_now(&mut self, di: usize, sql: String, analyze: bool, cx: &mut Context<Self>) {
        let Some(m) = self.db_if_open() else { return };
        let Some((conn, cancel)) = m.read(cx).connection(di) else { return };
        let source = m.read(cx).source_name(di);
        let title = if analyze { trf("Explain Analyze · {source}", &[("source", &source)]) } else { trf("Explain Plan · {source}", &[("source", &source)]) };
        let focus = cx.focus_handle();
        let list = cx.new(|_| ReportList::new(focus.clone(), CELL_W));
        cx.subscribe(&list, |this, _, e: &ReportEvent, cx| {
            let Some(p) = &mut this.db_reports.plan else { return };
            if let ReportEvent::Fold(i) = e {
                if let Some(Some(step)) = p.steps.get(*i).copied() {
                    if !p.folded.remove(&step) {
                        p.folded.insert(step);
                    }
                    p.refresh(false, cx);
                }
            }
            cx.notify();
        })
        .detach();
        self.db_reports.plan = Some(PlanView { title, state: State::Waiting, folded: HashSet::new(), steps: Vec::new(), raw: false, list: list.clone(), focus });
        self.show_db_report(Shown::Plan, cx);
        m.update(cx, |m, cx| m.set_running(Some(cancel), cx));
        let task = cx.background_executor().spawn(async move {
            let mut c = conn.lock().unwrap_or_else(|p| p.into_inner());
            db::plan::explain(c.as_mut(), &sql, analyze)
        });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(m) = this.db_if_open() {
                    m.update(cx, |m, cx| m.set_running(None, cx));
                }
                // Another plan was asked for meanwhile.
                if let Some(p) = this.db_reports.plan.as_mut().filter(|p| p.list == list) {
                    p.state = r.map_or_else(State::Failed, State::Ready);
                    p.refresh(true, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens Services on a report of the database tools.
    pub(super) fn show_db_report(&mut self, what: Shown, cx: &mut Context<Self>) {
        self.db_reports.shown = what;
        self.bottom = Some(BottomTool::Services);
        self.services.selected = Some(super::services_ui::Item::Database);
        cx.notify();
    }

    /// Services has something of the databases to show, under this name.
    pub(super) fn db_services_title(&self, cx: &gpui::App) -> Option<String> {
        let r = &self.db_reports;
        if let Some(g) = self.db.results(cx) {
            return Some(format!("{} · {}", g.read(cx).title, tr("console")));
        }
        r.plan.as_ref().map(|p| p.title.clone()).or_else(|| r.comparison.as_ref().map(|c| c.title.clone()))
    }

    fn plan_focused(&self, window: &Window) -> bool {
        self.db_reports.plan.as_ref().is_some_and(|p| p.focus.is_focused(window))
    }

    /// Keys while a report has the focus.
    pub(super) fn db_report_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let list = if self.plan_focused(window) {
            self.db_reports.plan.as_ref().map(|p| p.list.clone())
        } else {
            self.db_reports.comparison.as_ref().filter(|c| c.focus.is_focused(window)).map(|c| c.list.clone())
        };
        let Some(list) = list else { return false };
        if e.keystroke.key == "escape" {
            self.focus_editor(window, cx);
            return true;
        }
        if e.keystroke.key == "enter" && e.keystroke.modifiers.control && !self.plan_focused(window) {
            self.write_comparison(window, cx);
            return true;
        }
        list.update(cx, |l, cx| l.key(&e.keystroke, cx))
    }

    /// Services › Database: the tabs, and what the chosen one shows.
    pub(super) fn render_db_results(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let r = &self.db_reports;
        let has = [(Shown::Output, tr("Output"), self.db.results(cx).is_some()), (Shown::Plan, tr("Plan"), r.plan.is_some()), (Shown::Comparison, tr("Comparison"), r.comparison.is_some())];
        let tabs: Vec<_> = has.iter().filter(|t| t.2).collect();
        let shown = if tabs.iter().any(|t| t.0 == r.shown) { r.shown } else { tabs.first().map_or(Shown::Output, |t| t.0) };
        let bar = (tabs.len() > 1).then(|| {
            div().h(ui_px(30.)).flex_none().flex().items_center().gap(px(4.)).px(px(8.)).border_b_1().border_color(Theme::divider()).children(tabs.iter().map(|(s, title, _)| {
                let s = *s;
                ui_kit::chip(("db-report", s as usize), title.to_string(), s == shown, false).h(ui_px(22.)).text_size(ui_px(12.)).on_click(cx.listener(move |this, _, _, cx| {
                    this.db_reports.shown = s;
                    cx.notify();
                }))
            }))
        });
        let body = match shown {
            Shown::Output => self.render_db_output(cx),
            Shown::Plan => self.render_plan(cx),
            Shown::Comparison => self.render_comparison(cx),
        };
        div().flex_1().min_w_0().h_full().flex().flex_col().children(bar).child(div().flex_1().min_h_0().flex().child(body)).into_any_element()
    }

    fn render_plan(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(p) = &self.db_reports.plan else { return div().into_any_element() };
        let message = |t: String, color| div().id("plan-message").size_full().p(px(14.)).overflow_y_scroll().text_size(ui_px(13.)).text_color(color).child(t).into_any_element();
        let mut names = vec![tr("Cost"), tr("Rows")];
        let mut columns = false;
        let body = match &p.state {
            State::Waiting => message(tr("Asking for the plan…").into(), Theme::text_muted()),
            State::Failed(e) => message(e.clone(), Theme::error()),
            State::Ready(plan) if p.raw => div()
                .id("plan-raw")
                .size_full()
                .overflow_scroll()
                .p(px(10.))
                .font_family(crate::theme::mono_font())
                .text_size(ui_px(12.))
                .children(plan.raw.lines().take(5000).map(|l| div().whitespace_nowrap().min_h(ui_px(16.)).child(masked_message(l))))
                .into_any_element(),
            State::Ready(plan) => {
                columns = true;
                if plan.analyzed {
                    names.extend([tr("Real rows"), tr("Time, ms")]);
                }
                p.list.clone().into_any_element()
            }
        };
        let ready = matches!(p.state, State::Ready(_));
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .track_focus(&p.focus)
            .child(
                div()
                    .h(ui_px(28.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .pl(px(10.))
                    .pr(px(8.))
                    .text_size(ui_px(12.))
                    .text_color(Theme::text_muted())
                    .child(div().flex_1().min_w_0().one_line().child(p.title.clone()))
                    .when(ready, |d| {
                        d.child(ui_kit::chip("plan-raw-switch", tr("As text").into(), p.raw, false).h(ui_px(20.)).on_click(cx.listener(|this, _, _, cx| {
                            if let Some(p) = &mut this.db_reports.plan {
                                p.raw = !p.raw;
                            }
                            cx.notify();
                        })))
                    })
                    .when(columns, |d| d.children(names.into_iter().map(|n| div().w(ui_px(CELL_W - 6.)).flex_none().flex().justify_end().child(n)))),
            )
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }

    /// A query console with its buttons in the corner.
    pub(super) fn with_console_bar(&self, ed: &Entity<Editor>, body: gpui::AnyElement, cx: &mut Context<Self>) -> gpui::AnyElement {
        let source = ed.read(cx).path.as_deref().filter(|_| settings::current().db_console_bar && ed.read(cx).is_sql()).zip(self.db.model_ref(cx)).and_then(|(p, m)| m.driver(m.source_for_file(p)?));
        let Some(driver) = source else { return body };
        let spec = driver.spec();
        let id = ed.entity_id().as_u64();
        let button = |icon: &'static str, a: Action, cx: &mut Context<Self>| {
            ui_kit::view_button((icon, id), icon, tr(a.info().title), false).on_click(cx.listener(move |this, _, window, cx| {
                this.focus_editor(window, cx);
                this.dispatch_clicked(a, window, cx);
            }))
        };
        let bar = ui_kit::view_buttons()
            .absolute()
            .top(px(4.))
            .right(px(22.))
            .child(button("play", Action::ExecuteQuery, cx))
            .when(spec.plan, |d| d.child(button("diagram", Action::ExplainPlan, cx)))
            .child(button("history", Action::QueryHistory, cx));
        div().relative().size_full().child(body).child(bar).into_any_element()
    }

    #[cfg(feature = "smoke")]
    pub(super) fn plan_for_smoke(&self, cx: &gpui::App) -> Option<Result<Vec<String>, String>> {
        let p = self.db_reports.plan.as_ref()?;
        match &p.state {
            State::Waiting => None,
            State::Failed(e) => Some(Err(e.clone())),
            State::Ready(_) => Some(Ok(p.list.read(cx).lines().iter().map(|l| format!("{}{} | {}", "  ".repeat(l.depth), l.text, l.note)).collect())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use db::plan::Step;

    #[test]
    fn numbers() {
        assert_eq!([0.0, 12.5, 999.0, 1000.0, 1234567.0].map(number), ["0", "12.5", "999", "1 000", "1 234 567"]);
    }

    #[test]
    fn folds_steps_and_their_warnings() {
        let step = |depth, warnings| Step { depth, what: "Scan".into(), on: "t".into(), warnings, ..Default::default() };
        let p = Plan { steps: vec![step(0, vec![]), step(1, vec![Warning::Sorts]), step(0, vec![])], ..Default::default() };
        let (l, steps) = lines(&p, &HashSet::new());
        assert_eq!(steps, [Some(0), Some(1), None, Some(2)]);
        assert!(l[2].warn && l[2].depth == 2 && l[3].open.is_none() && l[0].open == Some(true));
        assert_eq!(lines(&p, &HashSet::from([0])).1, [Some(0), Some(2)]);
        assert_eq!(lines(&p, &HashSet::from([1])).1, [Some(0), Some(1), Some(2)]);
    }
}
