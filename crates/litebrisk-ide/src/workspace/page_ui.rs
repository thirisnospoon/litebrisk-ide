//! A tab with a view that is neither a file nor a table: a report with places to go to
//! ([`ReportPage`]), an error snapshot. [`Page`] is all that the tab strip knows of it.

use super::lsp_ui::NavPos;
use super::report_list::{Line, ReportEvent, ReportList};
use super::{Tab, Workspace};
use crate::theme::{ui_px, Theme};
use gpui::prelude::*;
use gpui::{canvas, div, point, px, App, Bounds, Context, Entity, FocusHandle, Focusable, PathBuilder, Pixels, Render, SharedString, Window};
use std::path::PathBuf;

#[derive(Clone)]
pub struct Page {
    pub title: SharedString,
    pub icon: &'static str,
    pub view: gpui::AnyView,
    pub focus: FocusHandle,
}

impl Page {
    pub fn new<V: Render + Focusable>(title: impl Into<SharedString>, icon: &'static str, view: Entity<V>, cx: &App) -> Self {
        Self { title: title.into(), icon, focus: view.read(cx).focus_handle(cx), view: view.into() }
    }
}

/// A heading, a graph when there are numbers, and rows that lead to lines of files.
pub struct ReportPage {
    focus: FocusHandle,
    pub head: SharedString,
    pub note: SharedString,
    pub graph: Vec<f64>,
    pub list: Entity<ReportList>,
    /// Where each row leads, a file and its line (1-based).
    pub places: Vec<Option<(PathBuf, usize)>>,
}

/// What a [`ReportPage`] shows.
#[derive(Default)]
pub struct Report {
    pub head: SharedString,
    pub note: SharedString,
    pub graph: Vec<f64>,
    pub rows: Vec<(Line, Option<(PathBuf, usize)>)>,
}

impl ReportPage {
    pub fn set(&mut self, r: Report, cx: &mut Context<Self>) {
        (self.head, self.note, self.graph) = (r.head, r.note, r.graph);
        let (lines, places) = r.rows.into_iter().unzip();
        self.places = places;
        self.list.update(cx, |l, cx| l.update_lines(lines, cx));
        cx.notify();
    }
}

impl Focusable for ReportPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// The points of a line through `values`, `w` by `h`: with more values than pixels, the lowest
/// and the highest of each pixel, so that no peak is lost.
fn graph_points(values: &[f64], w: f32, h: f32) -> Vec<(f32, f32)> {
    let (low, high) = values.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), v| (l.min(*v), h.max(*v)));
    // Halves: the difference of two huge numbers can be beyond an f64.
    let span = high / 2. - low / 2.;
    let y = |v: f64| if span > 0. { h - ((v / 2. - low / 2.) / span) as f32 * h } else { h / 2. };
    let columns = (w.max(1.) as usize).min(values.len());
    let x = |i: usize| if columns < 2 { 0. } else { i as f32 * w / (columns - 1) as f32 };
    if columns == values.len() {
        return values.iter().enumerate().map(|(i, v)| (x(i), y(*v))).collect();
    }
    let part = |i: usize| &values[i * values.len() / columns..(i + 1) * values.len() / columns];
    let ends = |p: &[f64]| p.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), v| (l.min(*v), h.max(*v)));
    (0..columns).flat_map(|i| <[f64; 2]>::from(ends(part(i))).map(|v| (x(i), y(v)))).collect()
}

fn number(n: f64) -> String {
    if n != 0. && !(1e-4..1e9).contains(&n.abs()) { format!("{n:.3e}") } else { format!("{:.6}", n).trim_end_matches('0').trim_end_matches('.').to_string() }
}

/// The line, with the lowest and the highest value at its left.
fn graph(values: Vec<f64>) -> impl IntoElement {
    let (low, high) = values.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), v| (l.min(*v), h.max(*v)));
    let line = canvas(|_, _, _| {}, move |b: Bounds<Pixels>, _, window, _| {
        let points = graph_points(&values, f32::from(b.size.width), f32::from(b.size.height));
        let mut path = PathBuilder::stroke(px(1.5));
        for (i, (x, y)) in points.iter().enumerate() {
            let p = b.origin + point(px(*x), px(*y));
            if i == 0 { path.move_to(p) } else { path.line_to(p) }
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, Theme::accent());
        }
    });
    div()
        .flex_none()
        .h(ui_px(84.))
        .px(px(12.))
        .py(px(8.))
        .flex()
        .gap(px(8.))
        .border_b_1()
        .border_color(Theme::divider())
        .child(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .justify_between()
                .items_end()
                .text_size(ui_px(11.))
                .text_color(Theme::text_dim())
                .child(number(high))
                .when(low != high, |d| d.child(number(low))),
        )
        .child(line.flex_1().h_full())
}

impl Render for ReportPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("report-page")
            .size_full()
            .flex()
            .flex_col()
            .bg(Theme::editor_bg())
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, _, cx| {
                if this.list.update(cx, |l, cx| l.key(&e.keystroke, cx)) {
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex_none()
                    .px(px(12.))
                    .py(px(8.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .border_b_1()
                    .border_color(Theme::divider())
                    .text_color(Theme::text())
                    .text_size(ui_px(13.))
                    .child(self.head.clone())
                    .when(!self.note.is_empty(), |d| d.child(div().text_size(ui_px(12.)).text_color(Theme::text_muted()).child(self.note.clone()))),
            )
            .when(self.graph.len() > 1, |d| d.child(graph(self.graph.clone())))
            .child(div().flex_1().min_h_0().child(self.list.clone()))
    }
}

impl Workspace {
    /// Opens a report in a tab of its own. Enter on a row goes to its place.
    pub(super) fn open_report_page(&mut self, title: String, icon: &'static str, report: Report, cell_w: f32, window: &mut Window, cx: &mut Context<Self>) -> Entity<ReportPage> {
        let view = cx.new(|cx| {
            let focus = cx.focus_handle();
            let list = cx.new(|_| ReportList::new(focus.clone(), cell_w));
            let mut page = ReportPage { focus, head: Default::default(), note: Default::default(), graph: Vec::new(), list, places: Vec::new() };
            page.set(report, cx);
            page
        });
        let (list, page) = (view.read(cx).list.clone(), view.downgrade());
        cx.subscribe_in(&list, window, move |this, _, ev, window, cx| match ev {
            ReportEvent::Open(i) => {
                let place = page.upgrade().and_then(|p| p.read(cx).places.get(*i).cloned().flatten());
                if let Some((path, line)) = place {
                    this.navigate_to(NavPos { path, line: line.saturating_sub(1), col: 0 }, window, cx);
                }
            }
            ReportEvent::FocusEditor => this.focus_editor(window, cx),
            ReportEvent::Fold(_) | ReportEvent::Check(_) | ReportEvent::Press(..) => {}
        })
        .detach();
        self.show_page(Page::new(title, icon, view.clone(), cx), window, cx);
        view
    }

    /// The tab of a page, opened if it is not.
    pub(super) fn show_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        let id = page.view.entity_id();
        let is_it = |t: &Tab| matches!(t, Tab::Page(p) if p.view.entity_id() == id);
        if let Some(second) = self.split.as_ref().filter(|s| s.other.tabs.iter().any(is_it)).map(|s| !s.second) {
            self.focus_pane(second, window, cx);
        }
        window.focus(&page.focus);
        match self.tabs.iter().position(is_it) {
            Some(i) => self.active = Some(i),
            None => {
                self.add_tab(Tab::Page(page));
                self.enforce_tab_limit(window, cx);
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peaks_stay_on_the_graph() {
        assert_eq!(graph_points(&[1., 3., 2.], 100., 10.), [(0., 10.), (50., 0.), (100., 5.)]);
        assert_eq!(graph_points(&[7.], 100., 10.), [(0., 5.)]);
        let mut many = vec![0.; 10_000];
        many[5_555] = 9.;
        let points = graph_points(&many, 50., 10.);
        assert_eq!(points.len(), 100);
        assert_eq!(points.iter().filter(|p| p.1 == 0.).count(), 1);
        let wide = graph_points(&[f64::MIN, f64::MAX], 10., 10.);
        assert_eq!(wide, [(0., 10.), (10., 0.)]);
    }

    #[test]
    fn numbers_are_short() {
        assert_eq!([0., 1.5, -3., 1e12, 0.00001].map(number), ["0", "1.5", "-3", "1.000e12", "1.000e-5"]);
    }
}
