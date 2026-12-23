//! Two tables compared, in a tab: the rows that changed, came and went, with the old and the new
//! value in a changed cell. The rows are drawn by the table of CSV files (`csv_view.rs`), so they
//! can be sorted, filtered and copied like any other.

use crate::csv_view::{thousands, CsvView};
use crate::theme::{ui_font, ui_px, Theme};
use crate::ui_kit;
use gpui::prelude::*;
use gpui::{div, px, App, Context, Entity, FocusHandle, Focusable, Pixels, Point, Task, Window};
use i18n::{tr, trf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tabular::compare::{self, Column, Comparison, Side};
use tabular::Table;

/// Rows that are shown; the numbers above count all.
const MAX_ROWS: usize = 200_000;
/// Columns named in the line of columns only one table has.
const NAMED: usize = 6;

/// One of the two tables.
#[derive(Clone)]
pub struct Input {
    pub name: String,
    pub table: Arc<Table>,
    pub header: bool,
    /// Rows that are not here.
    pub cut: bool,
}

impl Input {
    fn side(&self) -> Side<'_> {
        Side { table: &self.table, header: self.header }
    }
}

pub enum CompareEvent {
    /// A click on the key: choose its columns at this place.
    KeyMenu(Point<Pixels>),
}

/// What a pass in the background gives.
struct Made {
    key: Vec<usize>,
    comparison: Comparison,
    text: String,
    marks: Vec<compare::Mark>,
    more: bool,
}

pub struct CompareView {
    pub title: String,
    a: Input,
    b: Input,
    rows: Entity<CsvView>,
    columns: Vec<Column>,
    /// None until one is found or chosen.
    key: Option<Vec<usize>>,
    by_value: bool,
    all: bool,
    result: Option<Comparison>,
    more: bool,
    work: Option<Task<()>>,
    stop: Arc<AtomicBool>,
}

impl gpui::EventEmitter<CompareEvent> for CompareView {}

impl Drop for CompareView {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl CompareView {
    pub fn new(a: Input, b: Input, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let rows = cx.new(|cx| {
            let mut v = CsvView::for_rows(window, cx);
            v.of_tree = true;
            v
        });
        let mut v = CompareView {
            title: format!("{} ↔ {}", a.name, b.name),
            columns: compare::columns(a.side(), b.side()),
            a,
            b,
            rows,
            key: None,
            by_value: false,
            all: false,
            result: None,
            more: false,
            work: None,
            stop: Arc::default(),
        };
        v.refresh(true, cx);
        v
    }

    pub fn table(&self) -> &Entity<CsvView> {
        &self.rows
    }

    /// The columns both tables have, and whether each is in the key.
    pub fn key_columns(&self) -> Vec<(usize, String, bool)> {
        let on = |i: usize| self.key.as_ref().is_some_and(|k| k.contains(&i));
        self.columns.iter().enumerate().filter(|(_, c)| c.a.is_some() && c.b.is_some()).map(|(i, c)| (i, self.column_name(i, c), on(i))).collect()
    }

    fn column_name(&self, i: usize, c: &Column) -> String {
        if c.name.is_empty() { trf("Column {n}", &[("n", &(i + 1).to_string())]) } else { c.name.clone() }
    }

    /// Puts a column into the key or takes it out; None: rows by their order.
    pub fn toggle_key(&mut self, column: Option<usize>, cx: &mut Context<Self>) {
        let mut key = self.key.take().unwrap_or_default();
        match column {
            None => key.clear(),
            Some(c) if key.contains(&c) => key.retain(|k| *k != c),
            Some(c) => key.push(c),
        }
        self.key = Some(key);
        self.refresh(false, cx);
    }

    pub fn set_options(&mut self, all: bool, by_value: bool, cx: &mut Context<Self>) {
        (self.all, self.by_value) = (all, by_value);
        self.refresh(false, cx);
    }

    fn refresh(&mut self, fresh: bool, cx: &mut Context<Self>) {
        self.stop.store(true, Ordering::Relaxed);
        self.stop = Arc::default();
        let (a, b, columns, key, stop) = (self.a.clone(), self.b.clone(), self.columns.clone(), self.key.clone(), self.stop.clone());
        let (by_value, all) = (self.by_value, self.all);
        let task = cx.background_executor().spawn(async move {
            let (x, y) = (a.side(), b.side());
            let key = key.unwrap_or_else(|| compare::guess_key(x, y, &columns, &stop));
            let comparison = compare::compare(x, y, columns, &key, by_value, &stop)?;
            let (text, marks, more) = comparison.text(x, y, all, MAX_ROWS);
            Some(Made { key, comparison, text, marks, more })
        });
        // A newer one replaces it, and this one is told to stop.
        self.work = Some(cx.spawn(async move |this, cx| {
            let Some(made) = task.await else { return };
            let _ = this.update(cx, |v, cx| {
                v.work = None;
                v.key = Some(made.key);
                v.more = made.more;
                v.result = Some(made.comparison);
                v.rows.update(cx, |r, cx| {
                    r.set_marks(Some(Arc::new(made.marks)));
                    r.set_rows(made.text.into(), Some(true), !fresh, cx);
                });
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// "3 changed, 1 added, 2 removed, 940 the same".
    pub fn summary(&self) -> String {
        let Some(r) = &self.result else { return tr("Comparing…").into() };
        let c = &r.counts;
        if c.changed + c.added + c.removed == 0 {
            return trf("No differences in {n} row(s)", &[("n", &thousands(c.same))]);
        }
        let of = [c.changed, c.added, c.removed, c.same].map(thousands);
        trf("{changed} changed, {added} added, {removed} removed, {same} the same", &[("changed", &of[0]), ("added", &of[1]), ("removed", &of[2]), ("same", &of[3])])
    }

    /// What else has to be known: columns only one has, repeated keys, rows left out.
    pub fn notes(&self) -> Vec<String> {
        let mut out = Vec::new();
        let list = |side: fn(&Column) -> bool| {
            let names: Vec<String> = self.columns.iter().enumerate().filter(|(_, c)| side(c)).map(|(i, c)| self.column_name(i, c)).collect();
            let mut text = names.iter().take(NAMED).cloned().collect::<Vec<_>>().join(", ");
            if names.len() > NAMED {
                text = format!("{text}, +{}", names.len() - NAMED);
            }
            text
        };
        for (names, input) in [(list(|c| c.b.is_none()), &self.a), (list(|c| c.a.is_none()), &self.b)] {
            if !names.is_empty() {
                out.push(trf("Only in {table}: {columns}", &[("table", &input.name), ("columns", &names)]));
            }
        }
        for i in [&self.a, &self.b].into_iter().filter(|i| i.cut) {
            out.push(trf("{table}: only its first {n} rows are compared", &[("table", &i.name), ("n", &thousands(i.table.len().saturating_sub(i.header as usize)))]));
        }
        if let Some(n) = self.result.as_ref().map(|r| r.counts.repeated).filter(|n| *n > 0) {
            out.push(trf("{n} row(s) repeat a key: they are paired in their order", &[("n", &thousands(n))]));
        }
        if self.more {
            out.push(trf("The first {n} rows are shown", &[("n", &thousands(MAX_ROWS))]));
        }
        out
    }

    fn key_text(&self) -> String {
        match &self.key {
            None => "…".into(),
            Some(k) if k.is_empty() => tr("order of the rows").into(),
            Some(k) => k.iter().filter_map(|&i| Some(self.column_name(i, self.columns.get(i)?))).collect::<Vec<_>>().join(", "),
        }
    }

    #[cfg(feature = "smoke")]
    pub fn is_ready(&self, cx: &App) -> bool {
        self.work.is_none() && self.rows.read(cx).is_ready()
    }

    fn render_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let check = |id: &'static str, on: bool, label: &'static str, tip: &'static str| ui_kit::checkbox(id, on, false, label, "").flex_none().tooltip(move |_, cx| cx.new(|_| crate::workspace::Tip(tip.into())).into());
        div()
            .flex_none()
            .px(px(10.))
            .py(px(6.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(12.))
            .border_b_1()
            .border_color(Theme::divider())
            .font_family(ui_font())
            .text_size(ui_px(12.))
            .child(div().flex_none().font_weight(gpui::FontWeight::SEMIBOLD).child(ui_kit::shortened(&self.title)))
            .child(
                div()
                    .id("compare-key")
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .px(px(8.))
                    .h(ui_px(24.))
                    .rounded(px(5.))
                    .border_1()
                    .border_color(Theme::border())
                    .cursor_pointer()
                    .hover(|s| s.bg(Theme::hover_row()))
                    .tooltip(|_, cx| cx.new(|_| crate::workspace::Tip(tr("The columns a row is found by in the other table").into())).into())
                    .child(div().flex_none().text_color(Theme::text_muted()).child(tr("Rows by")))
                    .child(div().flex_none().child(ui_kit::shortened(&self.key_text())))
                    .child(crate::icons::ui_icon("chevron-down", 12., Theme::text_muted()))
                    .on_click(cx.listener(|_, e: &gpui::ClickEvent, _, cx| cx.emit(CompareEvent::KeyMenu(e.position())))),
            )
            .child(
                check("compare-all", self.all, tr("Equal rows"), tr("Show the rows that are the same too"))
                    .on_click(cx.listener(|this, _, _, cx| this.set_options(!this.all, this.by_value, cx))),
            )
            .child(
                check("compare-by-value", self.by_value, tr("Numbers by value"), tr("1, 1.0 and 1e0 are the same"))
                    .on_click(cx.listener(|this, _, _, cx| this.set_options(this.all, !this.by_value, cx))),
            )
            .child(div().flex_none().text_color(Theme::text_muted()).child(self.summary()))
    }
}

impl Focusable for CompareView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.rows.read(cx).grid().read(cx).focus_handle(cx)
    }
}

impl Render for CompareView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let notes = self.notes();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(Theme::editor_bg())
            .text_color(Theme::text())
            .child(self.render_bar(cx))
            .when(!notes.is_empty(), |d| {
                d.child(
                    div()
                        .flex_none()
                        .px(px(10.))
                        .py(px(4.))
                        .border_b_1()
                        .border_color(Theme::divider())
                        .font_family(ui_font())
                        .text_size(ui_px(12.))
                        .text_color(Theme::text_muted())
                        .children(notes.into_iter().map(|n| div().child(n))),
                )
            })
            .child(div().flex_1().min_h_0().child(self.rows.clone()))
    }
}
