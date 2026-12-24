//! Show Chain Steps: a chain of calls on a table with what it was after each step, its rows,
//! columns and time. The workspace runs the steps where the values are (`chain_steps.py`).

use crate::csv_view::{thousands, CsvView};
use crate::theme::{mono_font, ui_font, ui_px, Theme};
use crate::ui_kit;
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{div, px, App, Context, Entity, FocusHandle, Focusable, ScrollHandle, WeakEntity, Window};
use i18n::{tr, trf};
use serde_json::Value;
use syntax::chain::{Step, Why};

/// The rows `chain_steps.py` sends of each table.
const ROWS: usize = 200;
const LIST_W: f32 = 290.;

pub enum ChainEvent {
    /// Run the steps again; true: also those that may change something.
    Run(bool),
}

/// What the program answered about a step.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Gave {
    pub kind: String,
    /// Rows and columns, of what is a table.
    pub size: Option<(usize, usize)>,
    pub groups: Option<usize>,
    pub ms: f64,
    pub text: Option<String>,
    /// The value of what is not a table.
    pub value: Option<String>,
    pub error: Option<String>,
    /// A function of the user the step would call: it did not run.
    pub calls: Option<String>,
}

/// The answer of `_litebrisk_chain`.
pub fn parse(answer: &str) -> Result<Vec<Gave>, String> {
    let v = crate::data_view::reply(answer)?;
    let size = |s: &Value, k: &str| s.get(k).and_then(Value::as_u64).map(|n| n as usize);
    let text = |s: &Value, k: &str| s.get(k).and_then(Value::as_str).map(str::to_string);
    let one = |s: &Value| Gave {
        kind: text(s, "kind").unwrap_or_default(),
        size: size(s, "rows").zip(size(s, "cols")),
        groups: size(s, "groups"),
        ms: s.get("ms").and_then(Value::as_f64).unwrap_or(0.),
        text: text(s, "text"),
        value: text(s, "value"),
        error: text(s, "error"),
        calls: text(s, "calls"),
    };
    Ok(v.as_array().map(|a| a.iter().map(one).collect()).unwrap_or_default())
}

pub fn why_text(w: &Why) -> String {
    match w {
        Why::Calls(f) => trf("Not run: {name}() may change something", &[("name", f)]),
        Why::InPlace => tr("Not run: it changes the table in place").into(),
        Why::Code => tr("Not run: it sets a name or waits").into(),
    }
}

fn time(ms: f64) -> String {
    if ms < 1000. { trf("{n} ms", &[("n", &format!("{ms:.1}"))]) } else { trf("{n} s", &[("n", &format!("{:.2}", ms / 1000.))]) }
}

pub struct ChainView {
    pub title: String,
    pub editor: WeakEntity<crate::editor::Editor>,
    pub steps: Vec<Step>,
    /// The answer that is waited for.
    pub request: u64,
    /// Where the steps run: "Python Console".
    pub place: String,
    running: bool,
    gave: Vec<Gave>,
    failed: Option<String>,
    at: usize,
    table: Entity<CsvView>,
    focus: FocusHandle,
    scroll: ScrollHandle,
}

impl gpui::EventEmitter<ChainEvent> for ChainView {}

impl ChainView {
    pub fn new(editor: WeakEntity<crate::editor::Editor>, steps: Vec<Step>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let table = cx.new(|cx| {
            let mut v = CsvView::for_rows(window, cx);
            v.of_tree = true;
            v
        });
        let title = trf("Steps: {name}", &[("name", &steps.first().map(|s| flat(&s.code)).unwrap_or_default())]);
        ChainView {
            title,
            editor,
            steps,
            request: 0,
            place: String::new(),
            running: false,
            gave: Vec::new(),
            failed: None,
            at: 0,
            table,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
        }
    }

    pub fn table(&self) -> &Entity<CsvView> {
        &self.table
    }

    pub fn started(&mut self, request: u64, place: String, cx: &mut Context<Self>) {
        (self.request, self.place, self.running, self.failed) = (request, place, true, None);
        cx.notify();
    }

    pub fn answered(&mut self, request: u64, answer: Result<Vec<Gave>, String>, cx: &mut Context<Self>) {
        if request != self.request {
            return;
        }
        self.running = false;
        match answer {
            Ok(g) => {
                self.gave = g;
                // The last one that has something to show.
                self.at = self.gave.len().saturating_sub(1);
                self.show(cx);
            }
            Err(e) => self.failed = Some(e),
        }
        cx.notify();
    }

    fn show(&mut self, cx: &mut Context<Self>) {
        if let Some(t) = self.gave.get(self.at).and_then(|g| g.text.clone()) {
            self.table.update(cx, |v, cx| v.set_rows(t.into(), Some(true), false, cx));
        }
        self.scroll.scroll_to_item(self.at);
        cx.notify();
    }

    pub fn select(&mut self, i: usize, cx: &mut Context<Self>) {
        if i < self.steps.len() && i != self.at {
            self.at = i;
            self.show(cx);
        }
    }

    /// Whether a step waits for a yes.
    fn stopped(&self) -> bool {
        self.gave.len() < self.steps.len() && self.gave.last().is_none_or(|g| g.error.is_none()) || self.gave.last().is_some_and(|g| g.calls.is_some())
    }

    /// The line under a step: what it gave, or why it did not run.
    pub fn note(&self, i: usize) -> (String, bool) {
        let Some(g) = self.gave.get(i) else {
            let why = self.steps.get(i).and_then(|s| s.why.as_ref()).filter(|_| !self.running);
            return (why.map(why_text).unwrap_or_default(), false);
        };
        if let Some(e) = &g.error {
            return (flat(e), true);
        }
        if let Some(f) = &g.calls {
            return (why_text(&Why::Calls(f.clone())), false);
        }
        let mut out = match (g.size, g.groups) {
            (Some((r, c)), _) => trf("{rows} rows × {columns} columns", &[("rows", &thousands(r)), ("columns", &thousands(c))]),
            (_, Some(n)) => trf("{n} groups", &[("n", &thousands(n))]),
            _ => g.kind.clone(),
        };
        let before = i.checked_sub(1).and_then(|i| self.gave[i].size);
        if let (Some((was, _)), Some((is, _))) = (before, g.size) {
            if was != is {
                out = format!("{out} ({}{})", if is > was { "+" } else { "−" }, thousands(is.abs_diff(was)));
            }
        }
        (out, false)
    }

    #[cfg(feature = "smoke")]
    pub fn is_ready(&self, cx: &App) -> bool {
        !self.running && self.table.read(cx).is_ready()
    }

    #[cfg(feature = "smoke")]
    pub fn failure(&self) -> Option<&str> {
        self.failed.as_deref()
    }

    #[cfg(feature = "smoke")]
    pub fn gave(&self) -> &[Gave] {
        &self.gave
    }

    fn render_steps(&self, focused: bool, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("chain-steps")
            .w(ui_px(LIST_W))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .border_r_1()
            .border_color(Theme::divider())
            .py(px(4.))
            .children(self.steps.iter().enumerate().map(|(i, s)| {
                let (note, error) = self.note(i);
                let on = i == self.at;
                let ran = self.gave.get(i).is_some_and(|g| g.calls.is_none());
                div()
                    .id(("chain-step", i))
                    .mx(px(4.))
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(5.))
                    .cursor_pointer()
                    .when(on, |d| d.bg(if focused { Theme::selection_row() } else { Theme::hover_row() }))
                    .when(!on, |d| d.hover(|s| s.bg(Theme::hover_row())))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(div().flex_1().min_w_0().one_line().font_family(mono_font()).text_size(ui_px(12.)).when(!ran, |d| d.text_color(Theme::text_muted())).child(flat(&s.code)))
                            .when(ran && !error, |d| d.child(div().flex_none().text_size(ui_px(11.)).text_color(Theme::text_muted()).child(time(self.gave[i].ms)))),
                    )
                    .when(!note.is_empty(), |d| {
                        d.child(div().one_line().text_size(ui_px(11.5)).text_color(if error { Theme::error() } else { Theme::text_muted() }).child(note))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        window.focus(&this.focus);
                        this.select(i, cx);
                    }))
            }))
    }

    /// The table of the selected step, or what there is instead.
    fn render_value(&self) -> gpui::AnyElement {
        let text = |s: String, error: bool| {
            div()
                .id("chain-value")
                .size_full()
                .overflow_y_scroll()
                .p(px(12.))
                .font_family(mono_font())
                .text_size(ui_px(12.5))
                .text_color(if error { Theme::error() } else { Theme::text() })
                .children(s.lines().map(|l| div().child(l.to_string())).collect::<Vec<_>>())
                .into_any_element()
        };
        if let Some(e) = &self.failed {
            return text(e.clone(), true);
        }
        let Some(g) = self.gave.get(self.at) else {
            if self.running {
                return text(tr("Running…").into(), false);
            }
            let why = self.steps[self.at..].first().and_then(|s| s.why.as_ref()).map(why_text);
            return text(why.unwrap_or_else(|| tr("This step did not run").into()), false);
        };
        if let Some(e) = &g.error {
            return text(e.clone(), true);
        }
        if g.calls.is_some() {
            return text(self.note(self.at).0, false);
        }
        if g.text.is_none() {
            return text(g.value.clone().unwrap_or_default(), false);
        }
        let cut = g.size.map(|s| s.0).or(g.groups).is_some_and(|n| n > ROWS);
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().flex_1().min_h_0().child(self.table.clone()))
            .when(cut || g.groups.is_some(), |d| {
                let note = match (g.groups, cut) {
                    (Some(_), false) => tr("How many rows each group has").to_string(),
                    (Some(_), true) => trf("How many rows each group has; the first {n} groups", &[("n", &ROWS.to_string())]),
                    _ => trf("The first {n} rows are shown", &[("n", &ROWS.to_string())]),
                };
                d.child(div().flex_none().px(px(10.)).py(px(3.)).border_t_1().border_color(Theme::divider()).text_size(ui_px(11.5)).text_color(Theme::text_muted()).child(note))
            })
            .into_any_element()
    }
}

/// Code on one line, the comments between its lines left out.
fn flat(s: &str) -> String {
    let code = s.lines().filter(|l| !l.trim_start().starts_with('#'));
    code.flat_map(str::split_whitespace).collect::<Vec<_>>().join(" ")
}

impl Focusable for ChainView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for ChainView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        let ran: f64 = self.gave.iter().map(|g| g.ms).sum();
        let state = if self.running { trf("Running in {place}…", &[("place", &self.place)]) } else { trf("{place}, {time} in all", &[("place", &self.place), ("time", &time(ran))]) };
        div()
            .id("chain-view")
            .size_full()
            .flex()
            .flex_col()
            .bg(Theme::editor_bg())
            .text_color(Theme::text())
            .font_family(ui_font())
            .text_size(ui_px(12.))
            .child(
                div()
                    .flex_none()
                    .px(px(10.))
                    .py(px(5.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .border_b_1()
                    .border_color(Theme::divider())
                    .child(div().flex_1().min_w_0().one_line().text_color(Theme::text_muted()).child(state))
                    .when(!self.running && self.stopped(), |d| {
                        d.child(
                            ui_kit::button("chain-all", tr("Run All Steps"), true, false)
                                .tooltip(|_, cx| cx.new(|_| crate::workspace::Tip(tr("Also the steps that may write something or call your functions").into())).into())
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(ChainEvent::Run(true)))),
                        )
                    })
                    .child(ui_kit::button("chain-again", tr("Run Again"), !self.running, false).when(!self.running, |b| b.on_click(cx.listener(|_, _, _, cx| cx.emit(ChainEvent::Run(false)))))),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(
                        div().h_full().flex_none().track_focus(&self.focus).child(self.render_steps(focused, cx)).on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, _, cx| {
                            let last = this.steps.len().saturating_sub(1);
                            let to = match e.keystroke.key.as_str() {
                                "up" => this.at.saturating_sub(1),
                                "down" => (this.at + 1).min(last),
                                "home" => 0,
                                "end" => last,
                                _ => return,
                            };
                            this.select(to, cx);
                            cx.stop_propagation();
                        })),
                    )
                    .child(div().flex_1().min_w_0().h_full().child(self.render_value())),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_of_steps() {
        let json = r#"[{"kind":"DataFrame","rows":3,"cols":2,"ms":1.5,"text":"a\tb\n"},{"kind":"DataFrameGroupBy","groups":2,"ms":0.1,"text":""},{"error":"KeyError: 'я'"}]"#;
        let hex: String = json.bytes().map(|b| format!("{b:02x}")).collect();
        let g = parse(&format!("'{hex}'")).unwrap();
        assert_eq!((g.len(), g[0].size, g[1].groups, g[2].error.as_deref()), (3, Some((3, 2)), Some(2), Some("KeyError: 'я'")));
        assert_eq!(parse(&hex).unwrap(), g);
        assert!(parse("SyntaxError").is_err());
    }
}
