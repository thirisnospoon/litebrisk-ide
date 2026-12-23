//! Query History: what was run in the consoles of a data source, with its time, rows and
//! error. Ctrl+Alt+E in a console, or the clock in its corner. Enter puts a statement into the
//! console, Ctrl+Enter runs it again.

use super::git_merge_ui::{button, dialog_frame};
use super::Workspace;
use crate::editor::{masked_message, Editor};
use crate::theme::{mono_font, ui_px, Theme};
use crate::ui_kit;
use crate::ui_kit::OneLine as _;
use db::log::Entry;
use db::{Driver, QueryOutput};
use gpui::prelude::*;
use gpui::{div, px, uniform_list, Context, Entity, Focusable, KeyDownEvent, ScrollStrategy, UniformListScrollHandle, Window};
use i18n::{tr, trf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub(super) struct History {
    source: String,
    name: String,
    entries: Vec<Entry>,
    /// The ones that have what is typed in the search field.
    shown: Vec<usize>,
    selected: usize,
    search: Entity<Editor>,
    typed: String,
    scroll: UniformListScrollHandle,
    /// Clear was pressed once.
    clearing: bool,
}

impl History {
    pub(super) fn field(&self) -> Entity<Editor> {
        self.search.clone()
    }

    #[cfg(feature = "smoke")]
    pub(super) fn shown_for_smoke(&self) -> Vec<&Entry> {
        self.shown.iter().map(|&i| &self.entries[i]).collect()
    }

    fn filter(&mut self) {
        let words: Vec<String> = self.typed.to_lowercase().split_whitespace().map(str::to_string).collect();
        let has = |e: &Entry| {
            let text = format!("{} {}", e.sql, e.error.as_deref().unwrap_or_default()).to_lowercase();
            words.iter().all(|w| text.contains(w))
        };
        self.shown = (0..self.entries.len()).filter(|&i| has(&self.entries[i])).collect();
        self.selected = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
    }
}

/// Writes what a script of the console did to the history. Runs with the statement, off the
/// UI thread.
pub(super) fn record(source: &str, script: &str, driver: Driver, result: &(Vec<QueryOutput>, Option<String>), whole: Duration) {
    let at = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    let entry = |sql: &str, ms: Duration, rows: Option<u64>, error: Option<String>| Entry { at, sql: sql.trim().into(), ms: ms.as_millis() as u64, rows, error, cut: false };
    let (outs, error) = result;
    let mut entries: Vec<Entry> = outs.iter().map(|o| entry(&o.statement, o.elapsed, if o.has_rows() { Some(o.rows.len() as u64) } else { o.affected }, None)).collect();
    if let Some(e) = error {
        // The one that failed comes after those that did not.
        let failed = db::split_statements(script, driver).into_iter().nth(outs.len());
        let spent = outs.iter().map(|o| o.elapsed).sum();
        entries.push(entry(failed.map_or(script, |r| &script[r]), whole.saturating_sub(spent), None, Some(e.clone())));
    }
    for e in entries {
        if let Err(e) = db::log::add(source, e, masked_message) {
            eprintln!("query history: {e}");
        }
    }
}

/// "14:05:09" today, else "2026-12-23".
fn when(at: u64) -> String {
    let local = |ms: u64| (ms / 1000) as i64 + platform::clock::local_offset_secs();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    let (t, now) = (local(at), local(now));
    if t.div_euclid(86_400) != now.div_euclid(86_400) {
        return crate::editor::annotate::date(t);
    }
    let s = t.rem_euclid(86_400);
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

impl Workspace {
    pub(super) fn open_query_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let m = self.db_model(window, cx);
        let path = self.focused_editor(window, cx).and_then(|e| e.read(cx).path.clone());
        let di = path.and_then(|p| m.read(cx).source_for_file(&p)).or_else(|| m.read(cx).selected_source());
        let Some(di) = di else {
            return self.show_toast(tr("No data sources. Add one in the Database tool window (Alt+Insert).").into(), true, cx);
        };
        let (source, name) = (m.read(cx).sources()[di].id.clone(), m.read(cx).source_name(di));
        let search = super::clone_ui::field("", cx);
        cx.observe(&search, |this: &mut Self, e, cx| {
            let Some(h) = &mut this.query_history else { return };
            let now = e.read(cx).text_string();
            if h.typed != now {
                h.typed = now;
                h.filter();
                cx.notify();
            }
        })
        .detach();
        window.focus(&search.read(cx).focus_handle(cx));
        self.popup = None;
        self.query_history = Some(History {
            source: source.clone(),
            name,
            entries: Vec::new(),
            shown: Vec::new(),
            selected: 0,
            search,
            typed: String::new(),
            scroll: UniformListScrollHandle::new(),
            clearing: false,
        });
        let id = source.clone();
        let task = cx.background_executor().spawn(async move { db::log::load(&id) });
        cx.spawn(async move |this, cx| {
            let entries = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(h) = this.query_history.as_mut().filter(|h| h.source == source) {
                    h.entries = entries;
                    h.filter();
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn close_query_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.query_history = None;
        self.focus_editor(window, cx);
        cx.notify();
    }

    /// Puts the selected statement at the end of the data source's console, and runs it.
    pub(super) fn history_use(&mut self, run: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(h) = &self.query_history else { return };
        let Some(e) = h.shown.get(h.selected).map(|&i| h.entries[i].clone()) else { return };
        let source = h.source.clone();
        let m = self.db_model(window, cx);
        let Some(di) = m.read(cx).index_of(&source) else { return };
        if run && !e.whole() {
            let why = tr("This statement was too long to keep, or a secret in it was hidden: insert it and complete it first");
            return self.show_toast(why.into(), true, cx);
        }
        self.query_history = None;
        if run {
            // A console that is open stays as it is.
            self.focus_editor(window, cx);
            return m.update(cx, |m, cx| m.run_console(di, e.sql, None, cx));
        }
        let here = self.active_editor().filter(|ed| ed.read(cx).is_sql() && ed.read(cx).path.as_deref().and_then(|p| m.read(cx).source_for_file(p)) == Some(di)).cloned();
        if here.is_none() {
            self.open_console(di, window, cx);
        }
        self.focus_editor(window, cx);
        self.insert_statement(&e.sql, m.read(cx).driver(di), cx);
    }

    /// Adds a statement on lines of its own at the end of the open console, the caret in it.
    pub(super) fn insert_statement(&mut self, sql: &str, driver: Option<Driver>, cx: &mut Context<Self>) {
        let Some(ed) = self.active_editor().cloned() else { return };
        let sql = sql.trim_end();
        let end = if driver.is_some_and(|d| d.spec().sql) && !sql.ends_with(';') && !sql.ends_with("GO") { ";" } else { "" };
        ed.update(cx, |e, cx| e.append_statement(sql, end, cx));
    }

    fn history_clear(&mut self, cx: &mut Context<Self>) {
        let Some(h) = &mut self.query_history else { return };
        if !std::mem::replace(&mut h.clearing, true) {
            return cx.notify();
        }
        match db::log::clear(&h.source) {
            Ok(()) => {
                h.entries.clear();
                h.clearing = false;
                h.filter();
            }
            Err(e) => self.show_toast(trf("Cannot delete the query history: {e}", &[("e", &e.to_string())]), true, cx),
        }
        cx.notify();
    }

    /// Keys of the dialog. False lets a typed key reach the search field.
    pub(super) fn query_history_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(h) = &mut self.query_history else { return false };
        let k = &e.keystroke;
        let last = h.shown.len().saturating_sub(1);
        let to = match k.key.as_str() {
            "up" => h.selected.saturating_sub(1),
            "down" => (h.selected + 1).min(last),
            "pageup" => h.selected.saturating_sub(10),
            "pagedown" => (h.selected + 10).min(last),
            "escape" => {
                self.close_query_history(window, cx);
                return true;
            }
            "enter" => {
                self.history_use(k.modifiers.control, window, cx);
                return true;
            }
            "delete" if k.modifiers.control => {
                self.history_clear(cx);
                return true;
            }
            "tab" => return true,
            _ => {
                h.clearing = false;
                return false;
            }
        };
        h.selected = to;
        h.scroll.scroll_to_item(to, ScrollStrategy::Center);
        cx.notify();
        true
    }

    pub(super) fn render_query_history(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let h = self.query_history.as_ref()?;
        let focused = h.search.read(cx).focus_handle(cx).is_focused(window);
        let chosen = h.shown.get(h.selected).map(|&i| &h.entries[i]);
        let rows = uniform_list(
            "history-list",
            h.shown.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                let Some(h) = &this.query_history else { return Vec::new() };
                range
                    .filter_map(|i| Some((i, h.entries.get(*h.shown.get(i)?)?)))
                    .map(|(i, e)| {
                        let sql = e.sql.lines().map(str::trim).collect::<Vec<_>>().join(" ").chars().take(200).collect::<String>();
                        let rows = match (&e.error, e.rows) {
                            (Some(_), _) => tr("failed").to_string(),
                            (None, Some(n)) => trf("{n} rows", &[("n", &n.to_string())]),
                            (None, None) => String::new(),
                        };
                        let right = |t: String, w: f32| div().w(ui_px(w)).flex_none().flex().justify_end().text_size(ui_px(12.)).whitespace_nowrap().child(t);
                        div()
                            .id(("history-row", i))
                            .h(ui_px(24.))
                            .w_full()
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .cursor_pointer()
                            .when(i == h.selected, |d| d.bg(Theme::selection_row()))
                            .when(i != h.selected, |d| d.hover(|s| s.bg(Theme::hover_row())))
                            .on_click(cx.listener(move |this, e: &gpui::ClickEvent, window, cx| {
                                if let Some(h) = &mut this.query_history {
                                    h.selected = i;
                                }
                                if e.click_count() == 2 {
                                    this.history_use(false, window, cx);
                                }
                                cx.notify();
                            }))
                            .child(div().w(ui_px(84.)).flex_none().text_size(ui_px(12.)).text_color(Theme::text_dim()).child(when(e.at)))
                            .child(div().flex_1().min_w_0().one_line().font_family(mono_font()).text_size(ui_px(12.)).child(sql))
                            .child(right(rows, 80.).text_color(if e.error.is_some() { Theme::error() } else { Theme::text_muted() }))
                            .child(right(format!("{} ms", e.ms), 70.).text_color(Theme::text_dim()))
                            .into_any_element()
                    })
                    .collect()
            }),
        )
        .track_scroll(h.scroll.clone())
        .h(ui_px(230.));
        let list = if h.shown.is_empty() {
            let text = if h.entries.is_empty() { tr("Nothing has run in the consoles of this data source yet") } else { tr("Nothing found") };
            div().h(ui_px(230.)).flex().items_center().justify_center().text_color(Theme::text_muted()).child(text).into_any_element()
        } else {
            rows.into_any_element()
        };
        let whole = chosen.map(|e| {
            div()
                .id("history-sql")
                .mt(px(8.))
                .h(ui_px(120.))
                .overflow_y_scroll()
                .p(px(8.))
                .rounded(px(ui_kit::RADIUS))
                .bg(Theme::editor_bg())
                .font_family(mono_font())
                .text_size(ui_px(12.))
                .children(e.error.clone().map(|e| div().pb(px(6.)).text_color(Theme::error()).child(e)))
                .children(e.sql.lines().take(300).map(|l| div().min_h(ui_px(16.)).child(l.replace('\t', "    "))))
        });
        let clear = if h.clearing { tr("Clear: press again") } else { tr("Clear History") };
        let body = dialog_frame("history-dialog", 860., &trf("Query History: {source}", &[("source", &h.name)]))
            .occlude()
            .child(ui_kit::editor_field(&h.search, tr("Search in statements and errors"), focused, false, ui_kit::CONTROL_H, cx).w_full())
            .child(div().pt(px(8.)).child(list))
            .children(whole)
            .child(
                div()
                    .pt(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(button("history-clear", clear, false).on_click(cx.listener(|this, _, _, cx| this.history_clear(cx))))
                    .child(div().flex_1().min_w_0().one_line().text_size(ui_px(11.)).text_color(Theme::text_dim()).child(tr("Enter: insert · Ctrl+Enter: run again · Ctrl+Delete: clear")))
                    .child(button("history-close", tr("Close"), false).on_click(cx.listener(|this, _, window, cx| this.close_query_history(window, cx))))
                    .child(button("history-run", tr("Run Again"), false).on_click(cx.listener(|this, _, window, cx| this.history_use(true, window, cx))))
                    .child(button("history-insert", tr("Insert into Console"), true).on_click(cx.listener(|this, _, window, cx| this.history_use(false, window, cx)))),
            );
        Some(div().absolute().inset_0().occlude().flex().items_center().justify_center().child(body).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64;
        assert_eq!(when(now).len(), 8);
        assert_eq!(when(now - 40 * 86_400_000).len(), 10);
    }
}
