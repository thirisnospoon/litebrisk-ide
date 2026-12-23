//! Run the query of a Python string: Alt+Enter on it sends it to the project's data source and
//! shows the result in Services. Parameters and the values of an f-string are asked for
//! first, and a statement that may change data runs only after it was confirmed.

use super::git_merge_ui::{button, dialog_frame};
use super::problems_ui::Intent;
use super::{PopupItem, Target, Workspace};
use crate::editor::{masked_message, Editor, SqlAt};
use crate::theme::{mono_font, ui_px, Theme};
use crate::ui_kit;
use crate::ui_kit::OneLine as _;
use db::{Blank, Driver};
use gpui::prelude::*;
use gpui::{div, px, Context, Entity, FocusHandle, Focusable, KeyDownEvent, Window};
use i18n::{tr, trf};
use std::collections::HashMap;

/// Lines and characters of the query the dialog shows.
const PREVIEW_LINES: usize = 200;
const PREVIEW_CHARS: usize = 10_000;

#[derive(Default)]
pub(super) struct SqlRuns {
    dialog: Option<Dialog>,
    /// The last value of each parameter, by its label: a query is usually run again.
    values: HashMap<String, String>,
}

struct Dialog {
    di: usize,
    source: String,
    driver: Driver,
    sql: String,
    blanks: Vec<Blank>,
    fields: Vec<Entity<Editor>>,
    preview: Vec<String>,
    /// The dialog says that the statement may change data: Run confirms it.
    warned: bool,
    run: FocusHandle,
    cancel: FocusHandle,
}

impl SqlRuns {
    pub(super) fn fields(&self) -> Vec<Entity<Editor>> {
        self.dialog.as_ref().map(|d| d.fields.clone()).unwrap_or_default()
    }

    #[cfg(feature = "smoke")]
    pub(super) fn state_for_smoke(&self) -> Option<(Vec<String>, bool)> {
        self.dialog.as_ref().map(|d| (d.blanks.iter().map(|b| b.label.clone()).collect(), d.warned))
    }
}

/// Whether a script has a statement that is more than a read.
fn may_change(sql: &str, driver: Driver) -> bool {
    db::split_statements(sql, driver).into_iter().any(|r| !db::safe_to_rerun(&sql[r], driver))
}

/// The query as the dialog shows it: `{name}` where the program puts a value.
fn preview(s: &syntax::SqlString) -> Vec<String> {
    let mut holes = s.holes.iter();
    let mut text = String::new();
    for c in s.sql.trim().chars().take(PREVIEW_CHARS) {
        match c {
            syntax::SQL_HOLE => text.push_str(&format!("{{{}}}", holes.next().map_or("", |h| h.name.as_str()))),
            c => text.push(c),
        }
    }
    let lines: Vec<String> = masked_message(&text).lines().take(PREVIEW_LINES).map(|l| l.replace('\t', "    ")).collect();
    // The indent of the code around the string says nothing here.
    let indent = |l: &String| l.len() - l.trim_start_matches(' ').len();
    let common = lines.iter().skip(1).filter(|l| !l.trim().is_empty()).map(indent).min().unwrap_or(0);
    lines.into_iter().enumerate().map(|(i, l)| if i == 0 { l } else { l.get(common..).unwrap_or("").to_string() }).collect()
}

impl Workspace {
    /// Alt+Enter: Run Query in Console when the caret is in one.
    pub(super) fn sql_items(&mut self, ed: &Entity<Editor>, cx: &mut Context<Self>) -> Vec<PopupItem> {
        match ed.update(cx, |e, _| e.sql_at_caret()) {
            Some(SqlAt::Python(s, _)) if s.sure => vec![PopupItem {
                label: tr("Run Query in Console").into(),
                detail: String::new(),
                hint: String::new(),
                target: Target::Intention(Box::new(Intent::RunSql)),
            }],
            _ => Vec::new(),
        }
    }

    pub(super) fn run_sql_string(&mut self, ed: &Entity<Editor>, window: &mut Window, cx: &mut Context<Self>) {
        // The query is the project's code.
        if !self.require_trust(cx) {
            return;
        }
        let Some(SqlAt::Python(s, _)) = ed.update(cx, |e, _| e.sql_at_caret()) else { return };
        let m = self.db_model(window, cx);
        let path = ed.read(cx).path.clone().unwrap_or_else(|| self.root.clone());
        let found = m.read(cx).source_for_file(&path).and_then(|di| Some((di, m.read(cx).driver(di)?, m.read(cx).source_name(di))));
        let Some((di, driver, source)) = found else {
            self.show_toast(tr("No data source for this file. Add one in the Database tool window (Alt+Insert).").into(), true, cx);
            return;
        };
        let holes: Vec<(usize, String)> = s.holes.iter().map(|h| (h.at, h.name.clone())).collect();
        let blanks = db::blanks(&s.sql, driver, &holes);
        let warned = may_change(&s.sql, driver);
        if blanks.is_empty() && !warned {
            m.update(cx, |m, cx| m.run_console(di, s.sql.trim().to_string(), None, cx));
            return;
        }
        let fields: Vec<Entity<Editor>> = blanks.iter().map(|b| super::clone_ui::field(self.sql_runs.values.get(&b.label).map_or("", String::as_str), cx)).collect();
        let d = Dialog { di, source, driver, preview: preview(&s), sql: s.sql, blanks, fields, warned, run: cx.focus_handle(), cancel: cx.focus_handle() };
        // Enter must not confirm a change by accident: Cancel has the focus first.
        window.focus(&d.fields.first().map_or_else(|| d.cancel.clone(), |f| f.read(cx).focus_handle(cx)));
        self.popup = None;
        self.sql_runs.dialog = Some(d);
        cx.notify();
    }

    fn close_sql_run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sql_runs.dialog = None;
        self.focus_editor(window, cx);
        cx.notify();
    }

    pub(super) fn sql_run_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = &mut self.sql_runs.dialog else { return };
        let values: Vec<String> = d.fields.iter().map(|f| f.read(cx).text_string()).collect();
        let sql = db::fill(&d.sql, d.driver, &d.blanks, &values).trim().to_string();
        // A piece of SQL typed into a field can turn a read into a change.
        if !d.warned && may_change(&sql, d.driver) {
            d.warned = true;
            window.focus(&d.cancel);
            return cx.notify();
        }
        let di = d.di;
        let labels: Vec<String> = d.blanks.iter().map(|b| b.label.clone()).collect();
        self.sql_runs.values.extend(labels.into_iter().zip(values));
        self.sql_runs.dialog = None;
        self.focus_editor(window, cx);
        let m = self.db_model(window, cx);
        m.update(cx, |m, cx| m.run_console(di, sql, None, cx));
        cx.notify();
    }

    /// Keys of the dialog. False lets a key typed in one of its fields reach the field.
    pub(super) fn sql_run_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(d) = &self.sql_runs.dialog else { return false };
        let k = &e.keystroke;
        let mut stops: Vec<FocusHandle> = d.fields.iter().map(|f| f.read(cx).focus_handle(cx)).collect();
        let fields = stops.len();
        stops.extend([d.run.clone(), d.cancel.clone()]);
        let at = stops.iter().position(|f| f.is_focused(window));
        let n = stops.len();
        match k.key.as_str() {
            "escape" => self.close_sql_run(window, cx),
            // From field to field, then Run; a change needs Enter on Run itself.
            "enter" => match at {
                Some(i) if i + 1 < fields => window.focus(&stops[i + 1]),
                Some(i) if i + 1 == fields && d.warned => window.focus(&stops[fields]),
                Some(i) if i == n - 1 => self.close_sql_run(window, cx),
                _ => self.sql_run_start(window, cx),
            },
            "tab" if !k.modifiers.control && !k.modifiers.alt => {
                let next = match at {
                    Some(i) if k.modifiers.shift => (i + n - 1) % n,
                    Some(i) => (i + 1) % n,
                    None => 0,
                };
                window.focus(&stops[next]);
            }
            _ if at.is_some_and(|i| i < fields) => return false,
            _ => {}
        }
        cx.notify();
        true
    }

    pub(super) fn render_sql_run(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let d = self.sql_runs.dialog.as_ref()?;
        let rows = d.blanks.iter().zip(&d.fields).enumerate().map(|(i, (b, f))| {
            let focused = f.read(cx).focus_handle(cx).is_focused(window);
            let hint = if b.raw { tr("put into the query as it is") } else { tr("text, number or null") };
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().id(("sql-run-label", i)).w(ui_px(130.)).flex_shrink_0().one_line().text_color(Theme::text_muted()).child(b.label.clone()))
                .child(ui_kit::editor_field(f, hint, focused, false, ui_kit::CONTROL_H, cx).flex_1().min_w_0())
        });
        let buttons = div()
            .pt(px(14.))
            .flex()
            .justify_end()
            .gap(px(8.))
            .child(
                button("sql-run-cancel", tr("Cancel"), false)
                    .relative()
                    .track_focus(&d.cancel)
                    .when(d.cancel.is_focused(window), |b| b.child(ui_kit::focus_ring(5., 0.)))
                    .on_click(cx.listener(|this, _, window, cx| this.close_sql_run(window, cx))),
            )
            .child(
                button("sql-run-ok", tr("Run"), true)
                    .relative()
                    .track_focus(&d.run)
                    .when(d.run.is_focused(window), |b| b.child(ui_kit::focus_ring(5., 3.)))
                    .on_click(cx.listener(|this, _, window, cx| this.sql_run_start(window, cx))),
            );
        let body = dialog_frame("sql-run-dialog", 560., &trf("Run Query in {source}", &[("source", &d.source)]))
            .occlude()
            .child(
                div()
                    .id("sql-run-text")
                    .max_h(ui_px(170.))
                    .overflow_y_scroll()
                    .p(px(8.))
                    .rounded(px(ui_kit::RADIUS))
                    .bg(Theme::editor_bg())
                    .font_family(mono_font())
                    .text_size(ui_px(12.))
                    .children(d.preview.iter().map(|l| div().min_h(ui_px(16.)).child(l.clone()))),
            )
            .child(div().id("sql-run-fields").pt(px(10.)).flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap(px(8.)).children(rows))
            .when(d.warned, |x| x.child(div().pt(px(10.)).text_color(Theme::warning()).child(tr("This query can change data. Run it?"))))
            .child(buttons);
        Some(div().absolute().inset_0().occlude().flex().items_center().justify_center().child(body).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_changes_data() {
        for (sql, want) in [
            ("select * from t", false),
            ("with a as (select 1) select * from a", false),
            ("select 1; delete from t", true),
            ("with d as (delete from t returning id) select * from d", true),
            ("update t set a = 1", true),
            ("drop table t", true),
            ("-- select\ntruncate t", true),
        ] {
            assert_eq!(may_change(sql, Driver::Postgres), want, "{sql}");
        }
    }
}
