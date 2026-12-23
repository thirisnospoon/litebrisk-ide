//! Help › My Productivity: today's lines written, tests passed, commits and time in the editor, and
//! the last four weeks of the chosen one as bars. `my_day.rs` counts.

use super::Workspace;
use crate::my_day::{self, Day, Days, Stats};
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use gpui::prelude::*;
use gpui::{div, px, Context, KeyDownEvent, Window};
use i18n::{tr, trf};

/// Days of the chart.
const DAYS: i64 = 28;
const CHART_H: f32 = 120.;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Metric {
    Lines,
    Tests,
    Commits,
    Time,
}

impl Metric {
    const ALL: [Metric; 4] = [Metric::Lines, Metric::Tests, Metric::Commits, Metric::Time];

    fn title(self) -> &'static str {
        match self {
            Metric::Lines => tr("Lines written"),
            Metric::Tests => tr("Tests passed"),
            Metric::Commits => tr("Commits"),
            Metric::Time => tr("Time in the editor"),
        }
    }

    fn of(self, s: &Stats) -> u64 {
        match self {
            Metric::Lines => s.lines,
            Metric::Tests => s.tests,
            Metric::Commits => s.commits,
            Metric::Time => s.time_ms / 60_000,
        }
    }

    fn text(self, n: u64) -> String {
        match self {
            Metric::Time if n >= 60 => trf("{h} h {m} min", &[("h", &(n / 60).to_string()), ("m", &(n % 60).to_string())]),
            Metric::Time => trf("{m} min", &[("m", &n.to_string())]),
            _ => n.to_string(),
        }
    }
}

pub(super) struct MyDay {
    /// None while the file is read.
    days: Option<Result<Days, String>>,
    today: Day,
    metric: Metric,
    /// Clear was pressed once: the next press clears.
    clear_armed: bool,
}

/// "Tue, 2026-12-22".
fn day_name(day: Day) -> String {
    let week = [tr("Mon"), tr("Tue"), tr("Wed"), tr("Thu"), tr("Fri"), tr("Sat"), tr("Sun")];
    // 1970-01-01 was a Thursday.
    format!("{}, {}", week[(day + 3).rem_euclid(7) as usize], crate::editor::annotate::date(day * 86_400))
}

/// The top of the chart: the least round number that holds `max`.
fn round_up(max: u64) -> u64 {
    let mut step = 1;
    loop {
        for k in [1, 2, 5] {
            if k * step >= max {
                return k * step;
            }
        }
        step *= 10;
    }
}

impl Workspace {
    pub(super) fn open_my_day(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.popup = None;
        self.look.my_day = Some(MyDay { days: None, today: my_day::today(), metric: Metric::Lines, clear_armed: false });
        window.focus(&self.focus);
        self.read_my_day(cx);
        cx.notify();
    }

    fn read_my_day(&self, cx: &mut Context<Self>) {
        let read = cx.background_executor().spawn(async { my_day::read() });
        cx.spawn(async move |this, cx| {
            let days = read.await.map_err(|e| e.to_string());
            let _ = this.update(cx, |this, cx| {
                if let Some(d) = this.look.my_day.as_mut() {
                    d.days = Some(days);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn close_my_day(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.look.my_day = None;
        self.focus_editor(window, cx);
        cx.notify();
    }

    fn clear_my_day(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.look.my_day.as_mut() else { return };
        if !std::mem::replace(&mut d.clear_armed, true) {
            return cx.notify();
        }
        d.clear_armed = false;
        d.days = Some(my_day::clear().map(|()| Days::new()).map_err(|e| e.to_string()));
        cx.notify();
    }

    fn switch_my_day(&mut self, cx: &mut Context<Self>) {
        let s = settings::current();
        let s = settings::Settings { my_day: !s.my_day, ..s };
        settings::apply(&s);
        if let Err(e) = settings::save(&s) {
            self.status = trf("Cannot save settings: {err}", &[("err", &e.to_string())]);
        }
        cx.notify();
    }

    pub(super) fn my_day_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.look.my_day.as_mut() else { return };
        let at = Metric::ALL.iter().position(|m| *m == d.metric).unwrap_or(0);
        match e.keystroke.key.as_str() {
            "escape" | "enter" => return self.close_my_day(window, cx),
            "left" => d.metric = Metric::ALL[(at + 3) % 4],
            "right" | "tab" => d.metric = Metric::ALL[(at + 1) % 4],
            _ => return,
        }
        cx.notify();
    }

    /// The window was used: time goes on. Called for keys and the mouse.
    pub(super) fn count_action(&self, cx: &mut Context<Self>) {
        if self.window_active && my_day::action() {
            cx.background_executor().spawn(async { my_day::save() }).detach();
        }
    }

    pub(super) fn render_my_day(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let d = self.look.my_day.as_ref()?;
        let on = settings::my_day();
        let content = match &d.days {
            None => div().h(ui_px(220.)).text_color(Theme::text_dim()).child(tr("Loading…")),
            Some(Err(e)) => div().text_color(Theme::error()).child(trf("Cannot read what was counted: {error}", &[("error", e)])),
            Some(Ok(days)) => {
                let today = days.get(&d.today).copied().unwrap_or_default();
                let tiles = Metric::ALL.map(|m| {
                    let chosen = m == d.metric;
                    div()
                        .id(("my-day-tile", m as usize))
                        .flex_1()
                        .min_w_0()
                        .px(px(12.))
                        .py(px(9.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(if chosen { Theme::accent() } else { Theme::divider() })
                        .when(chosen, |t| t.bg(Theme::selection_row()))
                        .when(!chosen, |t| t.hover(|s| s.bg(Theme::hover_row())))
                        .cursor_pointer()
                        .child(div().text_size(ui_px(19.)).font_weight(gpui::FontWeight::SEMIBOLD).whitespace_nowrap().child(m.text(m.of(&today))))
                        .child(div().truncate().text_size(ui_px(11.5)).text_color(Theme::text_muted()).child(m.title()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(d) = this.look.my_day.as_mut() {
                                d.metric = m;
                                cx.notify();
                            }
                        }))
                });
                div()
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .child(div().flex().gap(px(8.)).children(tiles))
                    .child(chart(days, d.today, d.metric))
            }
        };
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(60.))
                .occlude()
                .child(
                    div()
                        .id("my-day")
                        .w(ui_px(600.))
                        .max_w(gpui::relative(0.95))
                        .max_h(gpui::relative(0.9))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .p(px(18.))
                        .bg(Theme::panel())
                        .border_1()
                        .border_color(Theme::divider())
                        .rounded(px(10.))
                        .map(ui_kit::floating)
                        .text_size(ui_px(13.))
                        .text_color(Theme::text())
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .gap(px(10.))
                                .child(div().text_size(ui_px(15.)).font_weight(gpui::FontWeight::SEMIBOLD).child(tr("My Productivity")))
                                .child(div().text_color(Theme::text_dim()).child(day_name(d.today))),
                        )
                        .child(content)
                        .child(
                            div()
                                .text_size(ui_px(11.5))
                                .text_color(Theme::text_dim())
                                .child(tr("Counted and kept only on this computer. A line counts when you type on it, a paste does not; pauses are not time in the editor.")),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(ui_kit::checkbox("my-day-on", on, false, tr("Count"), if on { "" } else { tr("(off: nothing is counted)") }).on_click(cx.listener(|this, _, _, cx| this.switch_my_day(cx))))
                                .child(div().flex_1())
                                .child(
                                    ui_kit::button("my-day-clear", if d.clear_armed { tr("Clear Everything?") } else { tr("Clear") }, true, false)
                                        .on_click(cx.listener(|this, _, _, cx| this.clear_my_day(cx))),
                                )
                                .child(ui_kit::button("my-day-close", tr("Close"), true, true).on_click(cx.listener(|this, _, window, cx| this.close_my_day(window, cx)))),
                        ),
                )
                .into_any_element(),
        )
    }

    /// Smokes: today's numbers, once the file is read.
    #[cfg(feature = "smoke")]
    pub(super) fn my_day_for_smoke(&self) -> Option<Stats> {
        let d = self.look.my_day.as_ref()?;
        Some(d.days.as_ref()?.as_ref().ok()?.get(&d.today).copied().unwrap_or_default())
    }
}

/// One bar a day, today at the right. Pointing at a day names it and its number.
fn chart(days: &Days, today: Day, metric: Metric) -> gpui::Div {
    let values: Vec<(Day, u64)> = (today - DAYS + 1..=today).map(|day| (day, days.get(&day).map_or(0, |s| metric.of(s)))).collect();
    let most = values.iter().map(|v| v.1).max().unwrap_or(0);
    let total: u64 = values.iter().map(|v| v.1).sum();
    let top = round_up(most);
    let bars = values.iter().map(|&(day, n)| {
        // A day with little is still seen.
        let h = if n == 0 { 0. } else { (n as f32 / top as f32 * CHART_H).max(2.) };
        let tip = format!("{}: {}", day_name(day), metric.text(n));
        div()
            .id(("my-day-bar", day as usize))
            .flex_1()
            .h_full()
            .flex()
            .flex_col()
            .justify_end()
            .px(px(1.))
            .rounded_t(px(4.))
            .hover(|s| s.bg(Theme::hover_row()))
            .tooltip(move |_, cx| cx.new(|_| super::Tip(tip.clone().into())).into())
            .child(div().h(ui_px(h)).rounded_t(px(3.)).bg(if day == today { Theme::accent() } else { Theme::accent().opacity(0.55) }))
    });
    let grid = |at: f32| div().absolute().left_0().right_0().top(ui_px(CHART_H * (1. - at))).h(px(1.)).bg(Theme::divider());
    let scale = |at: f32, n: u64| div().absolute().right_0().top(ui_px(CHART_H * (1. - at) - 7.)).child(metric.text(n));
    let dates = values.iter().map(|&(day, _)| {
        // Every seventh day, counted from today, has its date.
        let name = ((today - day) % 7 == 0).then(|| crate::editor::annotate::date(day * 86_400)[5..].to_string());
        div().relative().flex_1().h_full().children(name.map(|n| div().absolute().right_0().whitespace_nowrap().child(n)))
    });
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .flex()
                .justify_between()
                .child(div().child(trf("{what}, last 4 weeks", &[("what", metric.title())])))
                .child(div().text_color(Theme::text_muted()).child(trf("Total: {n}", &[("n", &metric.text(total))]))),
        )
        .child(
            div()
                .flex()
                .gap(px(8.))
                .pt(ui_px(6.))
                .text_size(ui_px(10.5))
                .text_color(Theme::text_dim())
                .child(div().relative().w(ui_px(58.)).h(ui_px(CHART_H)).flex_none().child(scale(0., 0)).when(most > 0, |d| d.child(scale(1., top))))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(5.))
                        .child(div().relative().h(ui_px(CHART_H)).child(grid(1.)).child(grid(0.5)).child(grid(0.)).child(div().size_full().flex().children(bars)))
                        .child(div().h(ui_px(14.)).flex().children(dates)),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_scales() {
        let tops: Vec<u64> = [0, 1, 3, 5, 6, 11, 21, 180, 1001].map(round_up).to_vec();
        assert_eq!(tops, [1, 1, 5, 5, 10, 20, 50, 200, 2000]);
    }

    #[test]
    fn days_and_times() {
        assert_eq!(day_name(0), "Thu, 1970-01-01");
        assert_eq!(day_name(20_809), "Tue, 2026-12-22");
        assert_eq!(Metric::Time.text(Metric::Time.of(&Stats { time_ms: 3_725_000, ..Default::default() })), "1 h 2 min");
        assert_eq!(Metric::Time.text(0), "0 min");
    }
}
