//! A load check: how it goes, the times of the answers over the check, and what came back.

use super::{action, bar, NetEvent, NetTool, State};
use crate::editor::Editor;
use crate::theme::{ui_px, Theme};
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{canvas, div, fill, point, px, size, Bounds, Context, Entity, EventEmitter, Hsla, MouseMoveEvent, PathBuilder, Pixels, Task, Window};
use http_client::load::{buckets, summary, Bucket, Check, Plan, Sample, Summary, Target};
use http_client::Prepared;
use i18n::{tr, trf};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

/// Steps of the time chart.
const STEPS: usize = 60;
/// How often the view looks at a running check.
const LOOK: Duration = Duration::from_millis(150);

pub struct LoadView {
    title: String,
    about: String,
    req: Prepared,
    target: Target,
    plan: Plan,
    confirmed: bool,
    check: Option<Check>,
    error: Option<String>,
    samples: Vec<Sample>,
    elapsed: Duration,
    pub over: bool,
    pub summary: Summary,
    steps: Vec<Bucket>,
    /// The step of the chart under the mouse.
    hover: Option<usize>,
    chart: Rc<Cell<Bounds<Pixels>>>,
    _look: Task<()>,
}

impl EventEmitter<NetEvent> for LoadView {}

/// `0.4 ms`, `85 ms`, `1.24 s`.
fn time(d: Duration) -> String {
    match d.as_secs_f64() * 1000.0 {
        ms if ms > 0.0 && ms < 10.0 => format!("{ms:.1} ms"),
        ms => http_client::body::took(ms as u64),
    }
}

/// A round number not below `d` for the top of the chart.
fn top_of(d: Duration) -> Duration {
    let us = d.as_micros().max(1) as f64;
    let unit = 10f64.powf(us.log10().floor());
    let step = [1.0, 2.0, 5.0, 10.0].into_iter().find(|s| s * unit >= us).unwrap_or(10.0);
    Duration::from_micros((step * unit) as u64)
}

impl LoadView {
    /// `about`: `GET http://…`, without its secrets.
    pub fn new(title: String, about: String, req: Prepared, target: Target, plan: Plan, confirmed: bool, cx: &mut Context<Self>) -> LoadView {
        let mut v = LoadView {
            title,
            about,
            req,
            target,
            plan,
            confirmed,
            check: None,
            error: None,
            samples: Vec::new(),
            elapsed: Duration::ZERO,
            over: false,
            summary: Summary::default(),
            steps: Vec::new(),
            hover: None,
            chart: Rc::default(),
            _look: Task::ready(()),
        };
        v.start(cx);
        v
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        (self.samples, self.steps, self.summary) = Default::default();
        (self.elapsed, self.over, self.error, self.hover) = (Duration::ZERO, false, None, None);
        match Check::start(self.req.clone(), self.target.clone(), self.plan, self.confirmed) {
            Ok(c) => {
                self.plan = c.plan;
                self.check = Some(c);
            }
            Err(e) => (self.error, self.over) = (Some(e), true),
        }
        let bg = cx.background_executor().clone();
        self._look = cx.spawn(async move |this, cx| loop {
            bg.timer(LOOK).await;
            match this.update(cx, |v, cx| v.look(cx)) {
                Ok(false) => {}
                _ => break,
            }
        });
        cx.notify();
    }

    /// Take the new answers; true when the check is over.
    fn look(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(c) = &self.check else { return true };
        let (new, elapsed, over) = c.since(self.samples.len());
        self.samples.extend(new);
        (self.elapsed, self.over) = (elapsed, over);
        self.summary = summary(&self.samples, elapsed);
        self.steps = buckets(&self.samples, elapsed, STEPS);
        cx.notify();
        over
    }

    fn chart(&self, cx: &mut Context<Self>) -> gpui::Div {
        let top = top_of(self.steps.iter().map(|b| b.longest).max().unwrap_or_default());
        let (steps, hover, place) = (self.steps.clone(), self.hover, self.chart.clone());
        let plot = canvas(
            move |b, _, _| place.set(b),
            move |b: Bounds<Pixels>, _, window: &mut Window, _| {
                let n = steps.len().max(1) as f32;
                let x = |i: usize| b.left() + b.size.width * ((i as f32 + 0.5) / n);
                let y = |d: Duration| b.bottom() - b.size.height * (d.as_secs_f32() / top.as_secs_f32()).min(1.0);
                for part in [0.0, 0.5, 1.0] {
                    let at = b.top() + b.size.height * part;
                    window.paint_quad(fill(Bounds::new(point(b.left(), at), size(b.size.width, px(1.))), Theme::divider()));
                }
                if let Some(i) = hover {
                    window.paint_quad(fill(Bounds::new(point(x(i), b.top()), size(px(1.), b.size.height)), Theme::text_dim()));
                }
                // The steps with failed requests: marks at the bottom.
                for (i, _) in steps.iter().enumerate().filter(|(_, s)| s.failed > 0) {
                    let w = (b.size.width / n - px(2.)).max(px(2.));
                    window.paint_quad(fill(Bounds::new(point(x(i) - w / 2., b.bottom() - px(5.)), size(w, px(5.))), Theme::error()));
                }
                let mut line = |of: fn(&Bucket) -> Duration, color: Hsla| {
                    let mut p = PathBuilder::stroke(px(2.));
                    let mut points = 0;
                    // A step without answers has no time: the line goes on to the next one.
                    for (i, s) in steps.iter().enumerate().filter(|(_, s)| s.answered > 0) {
                        let to = point(x(i), y(of(s)));
                        if points == 0 {
                            p.move_to(to);
                        } else {
                            p.line_to(to);
                        }
                        points += 1;
                        if steps.iter().filter(|s| s.answered > 0).count() == 1 {
                            window.paint_quad(fill(Bounds::new(point(to.x - px(4.), to.y - px(4.)), size(px(8.), px(8.))), color).corner_radii(px(4.)));
                        }
                    }
                    if let Some(path) = (points > 1).then(|| p.build().ok()).flatten() {
                        window.paint_path(path, color);
                    }
                };
                line(|s| s.longest, longest_color());
                line(|s| s.median, Theme::accent());
            },
        )
        .size_full();
        let label = |t: String| div().flex_none().text_size(ui_px(11.)).text_color(Theme::text_dim()).child(t);
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .h(ui_px(90.))
                    .flex()
                    .gap(px(6.))
                    .child(div().flex_none().w(ui_px(52.)).h_full().flex().flex_col().justify_between().items_end().child(label(time(top))).child(label("0".into())))
                    .child(
                        div()
                            .id("load-chart")
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(plot)
                            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                                let b = this.chart.get();
                                let part = (e.position.x - b.left()) / b.size.width.max(px(1.));
                                let step = (part * STEPS as f32).clamp(0.0, STEPS as f32 - 1.0) as usize;
                                if this.hover != Some(step) {
                                    this.hover = Some(step);
                                    cx.notify();
                                }
                            }))
                            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                                if !over {
                                    this.hover = None;
                                    cx.notify();
                                }
                            })),
                    ),
            )
            .child(div().pl(ui_px(58.)).flex().justify_between().child(label("0 s".into())).child(label(format!("{:.1} s", self.elapsed.as_secs_f64()))))
    }

    /// What the step under the mouse had, else what the colors mean.
    fn legend(&self) -> gpui::Div {
        let row = div().pl(ui_px(58.)).h(ui_px(20.)).flex().items_center().gap(px(14.)).text_size(ui_px(12.)).text_color(Theme::text_muted());
        if let Some((i, b)) = self.hover.and_then(|i| Some((i, self.steps.get(i)?))) {
            let from = self.elapsed.as_secs_f64() * i as f64 / STEPS as f64;
            let text = trf(
                "{time} s: {n} answers, {failed} failed, median {median}, longest {longest}",
                &[
                    ("time", &format!("{from:.1}")),
                    ("n", &b.answered.to_string()),
                    ("failed", &b.failed.to_string()),
                    ("median", &time(b.median)),
                    ("longest", &time(b.longest)),
                ],
            );
            return row.child(text);
        }
        let key = |color: Hsla, text: &'static str| div().flex().items_center().gap(px(5.)).child(div().w(px(12.)).h(px(3.)).rounded(px(1.)).bg(color)).child(text);
        row.child(key(Theme::accent(), tr("median time"))).child(key(longest_color(), tr("longest time"))).child(key(Theme::error(), tr("failed requests")))
    }

    #[cfg(feature = "smoke")]
    pub fn plan(&self) -> Plan {
        self.plan
    }
}

fn longest_color() -> Hsla {
    Theme::hues().orange
}

impl NetTool for LoadView {
    fn title(&self) -> String {
        self.title.clone()
    }

    fn state(&self) -> State {
        let done = format!("{} / {}", self.summary.done, self.plan.total);
        if self.error.is_some() {
            return State { glyph: "✗", color: Theme::error(), detail: tr("Failed").into() };
        }
        if !self.over {
            return State { glyph: "▶", color: Theme::file_added(), detail: done };
        }
        let stopped = self.check.as_ref().is_some_and(|c| c.stopped());
        match self.summary.failed {
            0 if stopped => State { glyph: "■", color: Theme::text_muted(), detail: trf("Stopped at {done}", &[("done", &done)]) },
            0 => State { glyph: "✓", color: Theme::file_added(), detail: done },
            n => State { glyph: "✗", color: Theme::error(), detail: trf("{done}, {n} failed", &[("done", &done), ("n", &n.to_string())]) },
        }
    }

    fn running(&self) -> bool {
        !self.over
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = &self.check {
            c.stop();
        }
        cx.notify();
    }

    fn fields(&self) -> Vec<Entity<Editor>> {
        Vec::new()
    }
}

impl Render for LoadView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let header = bar(self.state(), self.about.clone()).child(if self.over {
            action("load-again", "rotate-cw", Theme::file_added(), tr("Check again")).on_click(cx.listener(|this, _, _, cx| this.start(cx)))
        } else {
            action("load-stop", "stop-solid", Theme::error(), tr("Stop the check")).on_click(cx.listener(|this, _, _, cx| this.stop(cx)))
        });
        let tile = |name: String, value: String| {
            div()
                .flex()
                .flex_col()
                .min_w(ui_px(40.))
                .child(div().text_size(ui_px(11.)).text_color(Theme::text_muted()).child(name))
                .child(div().text_size(ui_px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).child(value))
        };
        let s = &self.summary;
        let mut tiles = vec![
            tile(tr("Per second").into(), format!("{:.0}", s.per_second)),
            tile(tr("Failed").into(), if s.done == 0 { "0%".into() } else { format!("{:.1}%", s.failed as f64 * 100.0 / s.done as f64) }),
        ];
        tiles.extend(s.percentiles.iter().map(|(n, d)| tile((*n).into(), time(*d))));
        let results = s.results.iter().take(20).enumerate().map(|(i, (what, n, bad))| {
            div()
                .id(("load-result", i))
                .h(ui_px(22.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(ui_px(12.5))
                .child(crate::icons::glyph(if *bad { "✗" } else { "✓" }, 12., if *bad { Theme::error() } else { Theme::file_added() }))
                .child(div().flex_none().w(ui_px(50.)).child(n.to_string()))
                .child(div().min_w_0().one_line().overflow_hidden().text_color(Theme::text_muted()).child(what.clone()))
        });
        let body = div()
            .id("load-body")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(12.))
            .py(px(8.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .when_some(self.error.clone(), |d, e| d.child(div().text_color(Theme::error()).child(e)))
            .when(self.error.is_none(), |d| {
                d.child(div().flex().flex_wrap().gap_x(px(10.)).gap_y(px(4.)).children(tiles)).child(self.chart(cx)).child(self.legend()).child(div().children(results))
            });
        div().size_full().flex().flex_col().font_family(crate::theme::ui_font()).text_size(ui_px(13.)).child(header).child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_the_scale() {
        let ms = Duration::from_millis;
        assert_eq!([Duration::ZERO, Duration::from_micros(420), ms(85), ms(1240)].map(time), ["0 ms", "0.4 ms", "85 ms", "1.24 s"]);
        assert_eq!([ms(0), ms(3), ms(10), ms(11), ms(730)].map(|d| top_of(d).as_micros()), [1, 5_000, 10_000, 20_000, 1_000_000]);
    }
}
