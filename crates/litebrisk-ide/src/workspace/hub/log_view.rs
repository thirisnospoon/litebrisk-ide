//! A job's log: a heading per step, groups folded, colours, times on demand, search, the way
//! from error to error, and paths and addresses that open.

use super::actions::{state_icon, tip, ActionsModel, Cmd};
use super::run_view::note;
use super::MenuItem;
use crate::editor::Editor;
use crate::theme::{mono_font, ui_px, Theme};
use crate::ui_kit::{self, OneLine};
use gpui::prelude::*;
use gpui::{
    combine_highlights, div, px, uniform_list, AnyElement, ClickEvent, ClipboardItem, Context, Entity, Focusable, FontStyle, FontWeight, Hsla, HighlightStyle,
    InteractiveText, ListHorizontalSizingBehavior, MouseButton, MouseDownEvent, ScrollStrategy, SharedString, StyledText, UnderlineStyle, UniformListScrollHandle,
    Window,
};
use hub::log::{Color, Kind, Log, Style};
use hub::runs::{duration, Step};
use i18n::{mark, tr, trf};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

const LINE_H: f32 = 19.;
const TIME_W: f32 = 92.;
/// Drawn lines that are remembered: some screens of them.
const DRAWN: usize = 600;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    Step(usize),
    Line(usize),
}

enum Text {
    Loading,
    /// The service gives a log when its job has ended.
    NotYet,
    Failed(String),
    Ready(Arc<Log>),
}

/// A line ready to draw.
struct Drawn {
    text: SharedString,
    styles: Vec<(Range<usize>, HighlightStyle)>,
    links: Vec<(Range<usize>, Link)>,
}

#[derive(Clone, Debug, PartialEq)]
enum Link {
    Code { path: String, line: usize, col: usize },
    Web(String),
}

pub(super) struct LogView {
    text: Text,
    steps: Vec<Step>,
    open_steps: HashSet<usize>,
    open_groups: HashSet<usize>,
    rows: Rc<Vec<Row>>,
    /// The row that is widest, for scrolling sideways.
    widest: usize,
    scroll: UniformListScrollHandle,
    errors: Vec<usize>,
    /// The line jumped to last: an error or a place found.
    at: Option<usize>,
    hits: Vec<usize>,
    /// Selected lines, first and last clicked.
    selection: Option<(usize, usize)>,
    drawn: RefCell<HashMap<usize, Rc<Drawn>>>,
    /// The theme `drawn` has its colours from.
    theme: RefCell<Hsla>,
}

pub(super) struct LogSearch {
    pub field: Entity<Editor>,
    text: String,
    generation: u64,
}

impl LogView {
    fn new(text: Text) -> Self {
        LogView {
            text,
            steps: Vec::new(),
            open_steps: HashSet::new(),
            open_groups: HashSet::new(),
            rows: Rc::default(),
            widest: 0,
            scroll: UniformListScrollHandle::new(),
            errors: Vec::new(),
            at: None,
            hits: Vec::new(),
            selection: None,
            drawn: RefCell::default(),
            theme: RefCell::new(Theme::console_bg()),
        }
    }

    fn ready(log: Log, steps: Vec<Step>) -> Self {
        let mut v = Self::new(Text::Loading);
        v.errors = log.errors();
        v.open_steps = steps.iter().enumerate().filter(|(_, s)| s.state.failed()).map(|(i, _)| i).collect();
        v.open_groups = v.errors.iter().filter_map(|e| log.group(*e)).collect();
        v.steps = steps;
        v.text = Text::Ready(Arc::new(log));
        v.layout();
        if let Some(e) = v.errors.first().copied() {
            v.go_to(e);
        }
        v
    }

    fn log(&self) -> Option<&Arc<Log>> {
        match &self.text {
            Text::Ready(l) => Some(l),
            _ => None,
        }
    }

    pub fn is_ready(&self) -> bool {
        self.log().is_some()
    }

    #[cfg(feature = "smoke")]
    pub fn shown_rows(&self) -> usize {
        self.rows.len()
    }

    #[cfg(feature = "smoke")]
    pub fn hit_count(&self) -> usize {
        self.hits.len()
    }

    /// The line jumped to last.
    #[cfg(feature = "smoke")]
    pub fn current_text(&self) -> Option<String> {
        Some(self.log()?.line(self.at?).to_string())
    }

    /// The rows for what is open.
    fn layout(&mut self) {
        let Some(log) = self.log() else { return };
        let rows = rows(log, self.steps.len(), &self.open_steps, &self.open_groups);
        let width = |r: &Row| match r {
            Row::Line(n) => log.line(*n).len(),
            Row::Step(_) => 0,
        };
        self.widest = (0..rows.len()).max_by_key(|i| width(&rows[*i])).unwrap_or(0);
        self.rows = Rc::new(rows);
    }

    /// Opens what hides the line and brings it to the middle.
    fn go_to(&mut self, line: usize) {
        let Some(log) = self.log().cloned() else { return };
        let mut changed = self.open_steps.insert(log.step(line));
        if let Some(g) = log.group(line) {
            changed |= self.open_groups.insert(g);
        }
        if changed {
            self.layout();
        }
        self.at = Some(line);
        if let Some(row) = self.rows.iter().position(|r| *r == Row::Line(line)) {
            self.scroll.scroll_to_item(row, ScrollStrategy::Center);
        }
    }

    /// The next (or previous) of `lines` from the line jumped to last, around the end.
    fn step_through(&mut self, lines: &[usize], back: bool) {
        if lines.is_empty() {
            return;
        }
        let next = match (self.at, back) {
            (None, false) => 0,
            (None, true) => lines.len() - 1,
            (Some(at), false) => lines.iter().position(|l| *l > at).unwrap_or(0),
            (Some(at), true) => lines.iter().rposition(|l| *l < at).unwrap_or(lines.len() - 1),
        };
        self.go_to(lines[next]);
    }

    fn toggle(&mut self, row: Row) {
        let set = match row {
            Row::Step(i) => (&mut self.open_steps, i),
            Row::Line(n) => (&mut self.open_groups, n),
        };
        if !set.0.remove(&set.1) {
            set.0.insert(set.1);
        }
        self.layout();
    }

    fn set_all_open(&mut self, open: bool) {
        self.open_steps.clear();
        self.open_groups.clear();
        if let Some(log) = self.log().cloned().filter(|_| open) {
            self.open_steps.extend(0..self.steps.len());
            self.open_groups.extend((0..log.len()).filter(|l| log.kind(*l) == Kind::Group));
        }
        self.layout();
    }

    /// The selected lines as text.
    pub fn selected_text(&self) -> Option<String> {
        let (log, (a, b)) = (self.log()?, self.selection?);
        let lines: Vec<String> = (a.min(b)..=a.max(b)).map(|l| crate::editor::secrets::masked_message(log.line(l))).collect();
        Some(lines.join("\n"))
    }

    fn draw(&self, n: usize, root: &Path) -> Rc<Drawn> {
        let mut drawn = self.drawn.borrow_mut();
        if self.theme.replace(Theme::console_bg()) != Theme::console_bg() || drawn.len() > DRAWN {
            drawn.clear();
        }
        let log = self.log();
        drawn.entry(n).or_insert_with(|| Rc::new(log.map_or_else(|| Drawn { text: "".into(), styles: Vec::new(), links: Vec::new() }, |l| draw_line(l, n, root)))).clone()
    }
}

/// Steps with their lines; the lines of closed steps and groups are left out.
fn rows(log: &Log, steps: usize, open_steps: &HashSet<usize>, open_groups: &HashSet<usize>) -> Vec<Row> {
    let shown = |n: &usize| log.group(*n).is_none_or(|g| open_groups.contains(&g));
    if steps == 0 {
        return (0..log.len()).filter(shown).map(Row::Line).collect();
    }
    let mut out = Vec::new();
    let mut line = 0;
    for step in 0..steps {
        out.push(Row::Step(step));
        let from = line;
        while line < log.len() && log.step(line) <= step {
            line += 1;
        }
        if open_steps.contains(&step) {
            out.extend((from..line).filter(shown).map(Row::Line));
        }
    }
    out
}

fn color(c: Color) -> Hsla {
    let rgb = |v: u32| gpui::rgb(v).into();
    match c {
        Color::Rgb(r, g, b) => rgb(u32::from_be_bytes([0, r, g, b])),
        Color::Index(i @ 0..=15) => rgb(themes::active().ansi[i as usize]),
        Color::Index(i @ 16..=231) => {
            let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            let i = i - 16;
            rgb(u32::from_be_bytes([0, level(i / 36), level(i / 6 % 6), level(i % 6)]))
        }
        Color::Index(i) => {
            let v = 8 + (i - 232) * 10;
            rgb(u32::from_be_bytes([0, v, v, v]))
        }
    }
}

fn highlight(s: Style) -> HighlightStyle {
    HighlightStyle {
        color: s.color.map(color),
        background_color: s.background.map(color),
        font_weight: s.bold.then_some(FontWeight::BOLD),
        font_style: s.italic.then_some(FontStyle::Italic),
        underline: s.underline.then(|| UnderlineStyle { thickness: px(1.), ..Default::default() }),
        fade_out: s.dim.then_some(0.35),
        ..Default::default()
    }
}

fn draw_line(log: &Log, n: usize, root: &Path) -> Drawn {
    let plain = log.line(n);
    let text = crate::editor::secrets::masked_message(plain);
    // The places in a line with a hidden secret are others.
    let styles = if text == plain { log.styles(n).map(|(r, s)| (r, highlight(s))).collect() } else { Vec::new() };
    let mut links: Vec<(Range<usize>, Link)> = Vec::new();
    // Data on one long line has no places worth a click.
    if text.len() < 1000 {
        let bytes: Vec<usize> = text.char_indices().map(|c| c.0).chain([text.len()]).collect();
        let range = |cols: &Range<usize>| Some(*bytes.get(cols.start)?..*bytes.get(cols.end)?);
        links.extend(run::find_urls(&text).into_iter().filter_map(|(c, u)| Some((range(&c)?, Link::Web(u)))));
        for l in run::find_links(&text) {
            let (Some(r), Some(path)) = (range(&l.cols), repo_path(&l.path)) else { continue };
            let free = links.iter().all(|(o, _)| o.end <= r.start || r.end <= o.start);
            if free && root.join(&path).is_file() {
                links.push((r, Link::Code { path, line: l.line, col: l.col }));
            }
        }
        links.sort_by_key(|l| l.0.start);
    }
    Drawn { text: text.into(), styles, links }
}

/// The path in the repository of one a job printed: relative, or under the folder the runner
/// checked the repository out to (`/home/runner/work/app/app/…`, `D:\a\app\app\…`).
fn repo_path(p: &str) -> Option<String> {
    let p = p.replace('\\', "/");
    let checkout = |rest: &str| rest.split_once('/').and_then(|(name, r)| r.strip_prefix(name)?.strip_prefix('/').map(str::to_string));
    let rel = if let Some(r) = ["/home/runner/work/", "/Users/runner/work/", "/__w/"].iter().find_map(|b| p.strip_prefix(b)) {
        checkout(r)?
    } else if p.as_bytes().get(1) == Some(&b':') {
        checkout(p.get(2..)?.strip_prefix("/a/")?)?
    } else {
        p.trim_start_matches("./").to_string()
    };
    let inside = !rel.starts_with('/') && !rel.contains(':') && rel.split('/').all(|c| !matches!(c, "" | "." | ".."));
    inside.then_some(rel)
}

impl ActionsModel {
    /// Reads the log of the chosen job, once; one that goes on has none yet.
    pub(super) fn load_log(&mut self, cx: &mut Context<Self>) {
        let (Some(service), gen) = (self.service.clone(), self.shown_gen) else { return };
        let Some(s) = self.shown.as_mut() else { return };
        let Some(job) = s.job().cloned() else { return };
        if job.state.active() {
            s.logs.insert(job.id, LogView::new(Text::NotYet));
            return;
        }
        if s.logs.get(&job.id).is_some_and(|l| !matches!(l.text, Text::NotYet)) {
            return;
        }
        s.logs.insert(job.id, LogView::new(Text::Loading));
        let (id, steps) = (job.id, job.steps);
        let task = cx.background_executor().spawn(async move { service.log(id).map(|raw| (Log::parse(&raw, &steps), steps)) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |t, cx| {
                let Some(s) = t.shown.as_mut().filter(|_| t.shown_gen == gen) else { return };
                let view = match res {
                    Ok((log, steps)) => LogView::ready(log, steps),
                    Err(e) => LogView::new(Text::Failed(e.text)),
                };
                s.logs.insert(id, view);
                t.search_log(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// A click on a step in the Jobs tab: its part of the log.
    pub(super) fn open_step(&mut self, step: usize, cx: &mut Context<Self>) {
        self.set_tab(super::actions::RunTab::Log, cx);
        if let Some(v) = self.shown.as_mut().and_then(|s| s.log_of_job()) {
            if v.is_ready() {
                v.open_steps.insert(step);
                v.layout();
                let error = v.errors.iter().copied().find(|e| v.log().is_some_and(|l| l.step(*e) == step));
                match error {
                    Some(e) => v.go_to(e),
                    None => {
                        let row = v.rows.iter().position(|r| *r == Row::Step(step)).unwrap_or(0);
                        v.scroll.scroll_to_item(row, ScrollStrategy::Top);
                    }
                }
            }
        }
        cx.notify();
    }

    fn with_log(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut LogView)) {
        if let Some(v) = self.shown.as_mut().and_then(|s| s.log_of_job()) {
            f(v);
            cx.notify();
        }
    }

    pub(super) fn next_error(&mut self, back: bool, cx: &mut Context<Self>) {
        self.with_log(cx, |v| {
            let errors = v.errors.clone();
            v.step_through(&errors, back);
        });
    }

    pub(super) fn next_hit(&mut self, back: bool, cx: &mut Context<Self>) {
        self.with_log(cx, |v| {
            let hits = v.hits.clone();
            v.step_through(&hits, back);
        });
    }

    pub(super) fn copy_log(&mut self, cx: &mut Context<Self>) -> bool {
        let text = self.shown.as_mut().and_then(|s| s.log_of_job()).and_then(|v| v.selected_text());
        let some = text.is_some();
        if let Some(t) = text {
            cx.write_to_clipboard(ClipboardItem::new_string(t));
        }
        some
    }

    /// Opens the search field, or goes back to it.
    pub(super) fn open_log_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.log_search.is_none() {
            let field = super::field("", cx);
            cx.observe(&field, |t, field, cx| {
                let text = field.read(cx).text_string();
                if let Some(s) = t.log_search.as_mut().filter(|s| s.text != text) {
                    s.text = text;
                    t.search_log(cx);
                }
            })
            .detach();
            self.log_search = Some(LogSearch { field, text: String::new(), generation: 0 });
        }
        if let Some(s) = &self.log_search {
            window.focus(&s.field.read(cx).focus_handle(cx));
        }
        cx.notify();
    }

    pub(super) fn close_log_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.log_search = None;
        window.focus(&self.focus);
        self.with_log(cx, |v| v.hits.clear());
        cx.notify();
    }

    /// Looks for the searched text off the UI thread: a log can have a million lines.
    pub(super) fn search_log(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.log_search.as_mut() else { return };
        s.generation += 1;
        let (gen, text) = (s.generation, s.text.clone());
        let Some(shown) = self.shown.as_mut() else { return };
        let job = shown.job;
        let Some(log) = shown.log_of_job().and_then(|v| v.log().cloned()) else { return };
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            bg.timer(Duration::from_millis(120)).await;
            if !this.update(cx, |t, _| t.log_search.as_ref().is_some_and(|s| s.generation == gen)).unwrap_or(false) {
                return;
            }
            let hits = bg.spawn(async move { log.find(&text) }).await;
            let _ = this.update(cx, |t, cx| {
                let current = t.log_search.as_ref().is_some_and(|s| s.generation == gen) && t.shown.as_ref().is_some_and(|s| s.job == job);
                if !current {
                    return;
                }
                t.with_log(cx, |v| {
                    v.hits = hits;
                    if let Some(first) = v.hits.first().copied() {
                        v.at = None;
                        v.go_to(first);
                    }
                });
            });
        })
        .detach();
    }

    fn job_items(&self) -> Vec<MenuItem> {
        let Some(s) = &self.shown else { return Vec::new() };
        s.jobs.iter().flatten().map(|j| MenuItem::choice(&j.name, s.job == Some(j.id), Cmd::Job(j.id))).collect()
    }

    // --- Rendering -------------------------------------------------------------------------

    pub(super) fn render_log(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(s) = &self.shown else { return div().into_any_element() };
        let Some(job) = s.job() else { return note(tr("Select a job to see its log").into()) };
        let view = s.logs.get(&job.id);
        let errors = view.map_or(0, |v| v.errors.len());
        let tool = |id: &'static str, icon: &'static str, text: &'static str| {
            ui_kit::header_action(id).child(crate::icons::ui_icon(icon, 14., Theme::text_muted())).tooltip(tip(text))
        };
        let search = self.log_search.as_ref().map(|f| {
            let focused = f.field.read(cx).focus_handle(cx).is_focused(window);
            let count = match view.map_or(0, |v| v.hits.len()) {
                0 if f.text.is_empty() => String::new(),
                0 => tr("Nothing found").to_string(),
                n => view.and_then(|v| v.hits.iter().position(|h| Some(*h) == v.at)).map_or_else(|| n.to_string(), |i| format!("{}/{n}", i + 1)),
            };
            div()
                .flex()
                .items_center()
                .gap(px(5.))
                .child(ui_kit::editor_field(&f.field, tr("Search the log"), focused, false, ui_kit::COMPACT_H - 2., cx).w(ui_px(170.)))
                .child(div().flex_none().text_color(Theme::text_dim()).child(count))
                .child(tool("log-search-close", "x", tr("Close the search")).on_click(cx.listener(|t, _, w, cx| t.close_log_search(w, cx))))
        });
        let bar = div()
            .flex_none()
            .h(ui_px(30.))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(4.))
            .text_size(ui_px(12.))
            .child(
                div()
                    .id("log-job")
                    .min_w_0()
                    .h(ui_px(22.))
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.bg(Theme::hover_row()))
                    .child(state_icon("log-job-icon", job.state, 13.))
                    .child(div().min_w_0().one_line().text_color(Theme::text()).child(job.name.clone()))
                    .child(crate::icons::ui_icon("chevron-down", 12., Theme::text_dim()))
                    .on_click(cx.listener(|t, e: &ClickEvent, _, cx| cx.emit(super::HubEvent::Menu { at: e.position(), items: t.job_items() }))),
            )
            .when(errors > 0, |d| {
                d.child(
                    div()
                        .id("log-errors")
                        .h(ui_px(20.))
                        .flex_none()
                        .px(px(7.))
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .rounded_full()
                        .cursor_pointer()
                        .bg(Theme::error().opacity(0.14))
                        .hover(|s| s.bg(Theme::error().opacity(0.22)))
                        .text_color(Theme::error())
                        .child(trf(if errors == 1 { mark("{n} error") } else { mark("{n} errors") }, &[("n", &errors.to_string())]))
                        .child(crate::icons::ui_icon("arrow-down", 11., Theme::error()))
                        .tooltip(tip(tr("Next error (F2)")))
                        .on_click(cx.listener(|t, _, _, cx| t.next_error(false, cx))),
                )
            })
            .child(div().flex_1())
            .children(search)
            .when(self.log_search.is_none(), |d| {
                d.child(tool("log-search", "search", tr("Search the log (Ctrl+F)")).on_click(cx.listener(|t, _, w, cx| t.open_log_search(w, cx))))
            })
            .child(tool("log-times", "timer", tr("Show times")).when(self.log_times, |d| d.bg(Theme::selection_row())).on_click(cx.listener(|t, _, _, cx| {
                t.log_times = !t.log_times;
                cx.notify();
            })))
            .child(tool("log-open", "unfold-vertical", tr("Expand all")).on_click(cx.listener(|t, _, _, cx| t.with_log(cx, |v| v.set_all_open(true)))))
            .child(tool("log-close", "fold-vertical", tr("Collapse all")).on_click(cx.listener(|t, _, _, cx| t.with_log(cx, |v| v.set_all_open(false)))));
        let body = match view.map(|v| &v.text) {
            None | Some(Text::Loading) => note(tr("Loading the log…").into()),
            Some(Text::NotYet) => note(tr("GitHub gives the log of a job when it has ended. The steps in Jobs are live.").into()),
            Some(Text::Failed(e)) => note(e.clone()),
            Some(Text::Ready(log)) => self.render_lines(view.expect("matched"), log, cx),
        };
        div().flex_1().min_h_0().flex().flex_col().child(bar).child(div().flex_1().min_h_0().bg(Theme::console_bg()).child(body)).into_any_element()
    }

    fn render_lines(&self, v: &LogView, log: &Arc<Log>, cx: &mut Context<Self>) -> AnyElement {
        let (log, rows) = (log.clone(), v.rows.clone());
        let list = uniform_list(
            "log-rows",
            rows.len(),
            cx.processor(move |t, range: Range<usize>, _, cx| {
                let Some(v) = t.shown.as_ref().and_then(|s| s.logs.get(&s.job?)) else { return Vec::new() };
                range.filter_map(|i| rows.get(i)).map(|r| t.log_row(v, &log, *r, cx)).collect()
            }),
        )
        .size_full()
        .with_width_from_item(Some(v.widest))
        .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
        .track_scroll(v.scroll.clone());
        div().size_full().font_family(mono_font()).text_size(ui_px(12.)).child(list).into_any_element()
    }

    fn log_row(&self, v: &LogView, log: &Log, row: Row, cx: &mut Context<Self>) -> AnyElement {
        let arrow = |open: bool| crate::icons::ui_icon(if open { "chevron-down" } else { "chevron-right" }, 12., Theme::text_dim());
        let base = div().h(ui_px(LINE_H)).min_w_full().flex().items_center().whitespace_nowrap();
        let n = match row {
            Row::Step(i) => {
                let Some(s) = v.steps.get(i) else { return base.into_any_element() };
                let took = s.span(0).map(|s| duration(s.1 - s.0)).unwrap_or_default();
                return base
                    .id(("log-step", i))
                    .px(px(8.))
                    .gap(px(6.))
                    .font_family(crate::theme::ui_font())
                    .text_size(ui_px(12.))
                    .cursor_pointer()
                    .hover(|s| s.bg(Theme::hover_row()))
                    .child(arrow(v.open_steps.contains(&i)))
                    .child(state_icon(("log-step-icon", i), s.state, 12.))
                    .child(div().text_color(Theme::text()).child(s.name.clone()))
                    .child(div().text_size(ui_px(11.)).text_color(Theme::text_dim()).child(took))
                    .on_click(cx.listener(move |t, _, _, cx| t.with_log(cx, |v| v.toggle(Row::Step(i)))))
                    .into_any_element();
            }
            Row::Line(n) => n,
        };
        let kind = log.kind(n);
        let selected = v.selection.is_some_and(|(a, b)| (a.min(b)..=a.max(b)).contains(&n));
        let (tint, text) = match kind {
            Kind::Error => (Some(Theme::error().opacity(0.13)), Theme::text()),
            Kind::Warning => (Some(Theme::warning().opacity(0.11)), Theme::text()),
            Kind::Debug => (None, Theme::text_dim()),
            Kind::Command => (None, Theme::accent()),
            Kind::Group => (None, Theme::text_muted()),
            Kind::Notice | Kind::Text => (None, Theme::text()),
        };
        let bg = if selected { Some(Theme::selection_row()) } else { tint };
        base.id(("log-line", n))
            .pl(px(if log.group(n).is_some() { 40. } else { 26. }))
            .pr(px(12.))
            .when_some(bg, |d, c| d.bg(c))
            .when(v.at == Some(n), |d| d.border_l_2().border_color(Theme::accent()))
            .text_color(text)
            .when(self.log_times, |d| d.child(div().flex_none().w(ui_px(TIME_W)).text_size(ui_px(11.)).text_color(Theme::text_dim()).child(log.clock(n))))
            .when(kind == Kind::Group, |d| d.ml(px(-16.)).gap(px(4.)).cursor_pointer().child(arrow(v.open_groups.contains(&n))))
            .child(self.line_text(v, n, cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |t, e: &MouseDownEvent, w, cx| {
                    w.focus(&t.focus);
                    let extend = e.modifiers.shift;
                    t.with_log(cx, |v| {
                        if kind == Kind::Group && !extend {
                            v.toggle(Row::Line(n));
                        }
                        v.selection = Some((v.selection.filter(|_| extend).map_or(n, |s| s.0), n));
                    });
                }),
            )
            .into_any_element()
    }

    fn line_text(&self, v: &LogView, n: usize, cx: &mut Context<Self>) -> AnyElement {
        let d = v.draw(n, &self.root);
        let link = HighlightStyle { underline: Some(UnderlineStyle { thickness: px(1.), color: Some(Theme::accent().opacity(0.7)), wavy: false }), ..Default::default() };
        let mut styles = d.styles.clone();
        if !d.links.is_empty() {
            styles = combine_highlights(styles, d.links.iter().map(|(r, _)| (r.clone(), link))).collect();
        }
        let needle = self.log_search.as_ref().map(|s| s.text.as_str()).unwrap_or_default();
        if !needle.is_empty() && v.hits.binary_search(&n).is_ok() {
            let hit = HighlightStyle { background_color: Some(if v.at == Some(n) { Theme::search_current() } else { Theme::search_hit() }), ..Default::default() };
            styles = combine_highlights(styles, matches(&d.text, needle).into_iter().map(|r| (r, hit))).collect();
        }
        let text = StyledText::new(d.text.clone()).with_highlights(styles);
        if d.links.is_empty() {
            return text.into_any_element();
        }
        let this = cx.entity().downgrade();
        let ranges = d.links.iter().map(|l| l.0.clone()).collect();
        InteractiveText::new(("log-text", n), text)
            .on_click(ranges, move |i, _, cx| {
                let Some((_, link)) = d.links.get(i) else { return };
                match link {
                    Link::Web(url) => {
                        let _ = crate::links::open_url(cx, url);
                    }
                    Link::Code { path, line, col } => {
                        let _ = this.update(cx, |t, cx| t.open_code(path, *line, *col, cx));
                    }
                }
            })
            .into_any_element()
    }
}

/// Where `needle` stands in `text`, letter case aside, in bytes of `text`.
fn matches(text: &str, needle: &str) -> Vec<Range<usize>> {
    let needle: Vec<char> = needle.to_lowercase().chars().collect();
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let same = |c: char, n: char| c == n || c.to_lowercase().eq(std::iter::once(n));
    let mut out = Vec::new();
    let mut i = 0;
    while !needle.is_empty() && i + needle.len() <= chars.len() {
        if needle.iter().enumerate().all(|(k, n)| same(chars[i + k].1, *n)) {
            let end = chars.get(i + needle.len()).map_or(text.len(), |c| c.0);
            out.push(chars[i].0..end);
            i += needle.len();
        } else {
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_of_the_runners() {
        for (p, want) in [
            ("src/a.py", Some("src/a.py")),
            ("./src/a.py", Some("src/a.py")),
            ("/home/runner/work/app/app/src/a.py", Some("src/a.py")),
            ("D:\\a\\app\\app\\src\\a.py", Some("src/a.py")),
            ("/__w/app/app/a.py", Some("a.py")),
            ("/usr/lib/python3/x.py", None),
            ("C:\\Windows\\x.ini", None),
            ("../../etc/x.cfg", None),
            ("a/../../x.py", None),
            ("//host/share/x.py", None),
            ("/home/runner/work/app/other/x.py", None),
            ("", None),
        ] {
            assert_eq!(repo_path(p).as_deref(), want, "{p}");
        }
    }

    #[test]
    fn rows_of_what_is_open() {
        let step = |t: &str| Step { state: hub::runs::State::Success, started: format!("2026-12-01T10:00:{t}Z"), completed: format!("2026-12-01T10:00:{t}Z"), ..Step::default() };
        let raw = "2026-12-01T10:00:01Z a\n2026-12-01T10:00:02Z ##[group]Run x\n2026-12-01T10:00:02Z in\n2026-12-01T10:00:02Z ##[endgroup]\n2026-12-01T10:00:02Z out\n";
        let log = Log::parse(raw, &[step("01"), step("02")]);
        let set = |v: &[usize]| v.iter().copied().collect::<HashSet<usize>>();
        assert_eq!(rows(&log, 2, &set(&[]), &set(&[])), [Row::Step(0), Row::Step(1)]);
        assert_eq!(rows(&log, 2, &set(&[1]), &set(&[])), [Row::Step(0), Row::Step(1), Row::Line(1), Row::Line(3)]);
        assert_eq!(rows(&log, 2, &set(&[1]), &set(&[1])).len(), 5);
        assert_eq!(rows(&log, 0, &set(&[]), &set(&[])).len(), 3);
    }

    #[test]
    fn found_places() {
        assert_eq!(matches("Error: error", "ERROR"), [0..5, 7..12]);
        assert_eq!(matches("Їжак їжак", "їж"), [0..4, 9..13]);
        assert!(matches("x", "").is_empty() && matches("", "x").is_empty());
    }
}
