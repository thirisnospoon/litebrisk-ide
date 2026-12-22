//! What the code gave, after its lines: a value asked for with Show Value Beside the Line, and
//! the live results of a scratch file. `line_end.rs` draws them before the line's problem and
//! author. The workspace runs the code (`workspace/line_value_ui.rs`, `workspace/live_ui.rs`).

use super::{Anchor, Editor, EditorEvent};
use crate::theme::Theme;
use gpui::prelude::*;
use gpui::{div, px, Context, Hsla, Pixels, Point, SharedString};
use i18n::{tr, trf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResultKind {
    Value,
    Error,
    /// Not known yet: the code runs.
    Running,
    /// Why there is no value.
    Note,
}

/// A result as the workspace gives it.
#[derive(Clone, Debug)]
pub struct LineResult {
    pub kind: ResultKind,
    /// On one line, and in full.
    pub text: String,
    pub full: String,
}

struct Item {
    /// A char position on the line, in the text version `LineResults::version`.
    at: usize,
    /// The request it answers; 0 for live results.
    request: u64,
    kind: ResultKind,
    text: SharedString,
    full: String,
}

/// The state of a live scratch, for the strip above the text.
#[derive(Clone, Debug, PartialEq)]
pub enum LiveState {
    /// Runs now; the 0-based line, once it is known.
    Running(Option<usize>),
    /// Milliseconds.
    Done(u64),
    /// The code does not parse at this line; the results shown are of the text before.
    Syntax(usize),
    /// Stopped, and why. It runs again after the next edit.
    Stopped(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveCmd {
    Run,
    TurnOff,
}

#[derive(Default)]
pub(super) struct LineResults {
    /// Asked for: an edit or Esc removes them.
    asked: Vec<Item>,
    /// By position. They follow the edits until the next run replaces them.
    live: Vec<Item>,
    version: u64,
    /// The result under the pointer: its line, and whether it is a live one.
    pub(super) hover: Option<(usize, bool)>,
    mode: Option<LiveState>,
}

impl LineResults {
    fn is_empty(&self) -> bool {
        self.asked.is_empty() && self.live.is_empty()
    }
}

impl ResultKind {
    pub(super) fn color(self) -> Hsla {
        match self {
            ResultKind::Value => Theme::line_result(),
            ResultKind::Error => Theme::error(),
            ResultKind::Running | ResultKind::Note => Theme::text_dim(),
        }
    }
}

impl Editor {
    /// Before a frame: live results move with the text, the ones asked for go with an edit.
    pub(super) fn update_results(&mut self, cx: &mut Context<Self>) {
        let version = self.buffer.version();
        if self.results.version == version {
            return;
        }
        if !self.results.live.is_empty() {
            match self.buffer.changes_since(self.results.version) {
                Some(changes) => self.results.live.iter_mut().for_each(|i| i.at = text::map_through(i.at, &changes)),
                None => self.results.live.clear(),
            }
        }
        self.results.version = version;
        self.clear_asked_results(cx);
    }

    /// Esc or an edit: the results asked for go, and code that still runs for one is stopped.
    /// False when there were none.
    pub(super) fn clear_asked_results(&mut self, cx: &mut Context<Self>) -> bool {
        if self.results.asked.is_empty() {
            return false;
        }
        let running = self.results.asked.iter().any(|i| i.kind == ResultKind::Running);
        self.results.asked.clear();
        self.results.hover = None;
        if running {
            cx.emit(EditorEvent::ResultDropped);
        }
        cx.notify();
        true
    }

    fn result_item(&self, line: usize, request: u64, r: LineResult) -> Item {
        let hide = |s: String| if settings::hide_secrets() { super::secrets::masked_result(&self.buffer.line(line), &s) } else { s };
        Item { at: self.buffer.line_start(line), request, kind: r.kind, text: hide(r.text).into(), full: hide(r.full) }
    }

    /// The result of `request` after `line`, in the place of the one there.
    pub fn show_result(&mut self, line: usize, request: u64, result: LineResult, cx: &mut Context<Self>) {
        self.update_results(cx);
        let item = self.result_item(line, request, result);
        self.results.asked.retain(|i| i.at != item.at);
        self.results.asked.push(item);
        cx.notify();
    }

    /// The answer to `request`; dropped when an edit or Esc came first.
    pub fn answer_result(&mut self, request: u64, result: LineResult, cx: &mut Context<Self>) {
        self.update_results(cx);
        let Some(i) = self.results.asked.iter().position(|i| i.request == request) else { return };
        let line = self.buffer.pos_to_line_col(self.results.asked[i].at).0;
        self.results.asked[i] = self.result_item(line, request, result);
        cx.notify();
    }

    /// Whether `request` still has its place.
    pub fn waits_for_result(&self, request: u64) -> bool {
        self.results.asked.iter().any(|i| i.request == request)
    }

    /// The live results of the text at `version`, by line, instead of the ones shown. Dropped
    /// when the text has changed since: the next run is on its way.
    pub fn set_live_results(&mut self, version: u64, lines: Vec<(usize, LineResult)>, cx: &mut Context<Self>) {
        self.update_results(cx);
        if version != self.buffer.version() {
            return;
        }
        let last = self.buffer.len_lines();
        self.results.live = lines.into_iter().filter(|(line, _)| *line < last).map(|(line, r)| self.result_item(line, 0, r)).collect();
        self.results.live.sort_by_key(|i| i.at);
        self.results.hover = None;
        cx.notify();
    }

    pub fn live_state(&self) -> Option<&LiveState> {
        self.results.mode.as_ref()
    }

    /// `None` turns live results off here, and removes them.
    pub fn set_live_state(&mut self, state: Option<LiveState>, cx: &mut Context<Self>) {
        if state.is_none() {
            self.results.live.clear();
            self.results.hover = None;
        }
        self.results.mode = state;
        cx.notify();
    }

    /// The results after `line`, each with whether it is a live one.
    pub(super) fn line_results(&self, line: usize) -> Vec<(bool, ResultKind, SharedString)> {
        let r = &self.results;
        if r.is_empty() {
            return Vec::new();
        }
        let on_line = self.buffer.line_start(line)..=self.buffer.line_end(line);
        let asked = r.asked.iter().filter(|i| on_line.contains(&i.at)).map(|i| (false, i));
        let from = r.live.partition_point(|i| i.at < *on_line.start());
        let live = r.live[from..].iter().take_while(|i| on_line.contains(&i.at)).map(|i| (true, i));
        asked.chain(live).map(|(is_live, i)| (is_live, i.kind, i.text.clone())).collect()
    }

    /// The pointer moved; true over a result.
    pub(super) fn result_hover(&mut self, p: Option<Point<Pixels>>, cx: &mut Context<Self>) -> bool {
        let hover = p.and_then(|p| self.result_at_point(p));
        if hover != self.results.hover {
            self.results.hover = hover;
            cx.notify();
        }
        hover.is_some()
    }

    /// A click on a result shows all of it.
    pub(super) fn result_click(&mut self, p: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let Some((line, live)) = self.result_at_point(p) else { return false };
        let on_line = self.buffer.line_start(line)..=self.buffer.line_end(line);
        let items = if live { &self.results.live } else { &self.results.asked };
        let full: Vec<&str> = items.iter().filter(|i| on_line.contains(&i.at)).map(|i| i.full.as_str()).filter(|s| !s.is_empty()).collect();
        if !full.is_empty() {
            self.show_value(full.join("\n"), Anchor::Mouse(*on_line.start(), p), cx);
        }
        true
    }

    /// The strip above the text while live results are on: the code runs, and that has to be
    /// said where one types.
    pub(super) fn render_live_strip(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let state = self.results.mode.as_ref()?;
        let line = |l: usize| (l + 1).to_string();
        let (text, color) = match state {
            LiveState::Running(Some(l)) => (trf("Running line {line}…", &[("line", &line(*l))]), Theme::text_muted()),
            LiveState::Running(None) => (tr("Running…").to_string(), Theme::text_muted()),
            LiveState::Done(ms) => (trf("Ran in {ms} ms", &[("ms", &ms.to_string())]), Theme::text_muted()),
            LiveState::Syntax(l) => (trf("Syntax error in line {line}", &[("line", &line(*l))]), Theme::error()),
            LiveState::Stopped(why) => (why.clone(), Theme::error()),
        };
        let button = |id: &'static str, label: &'static str, cmd: LiveCmd, cx: &mut Context<Self>| {
            div()
                .id(id)
                .flex_none()
                .px(px(8.))
                .h(px(20.))
                .flex()
                .items_center()
                .rounded(px(4.))
                .border_1()
                .border_color(Theme::divider())
                .cursor_pointer()
                .hover(|s| s.bg(Theme::hover_row()))
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(EditorEvent::Live(cmd))))
                .child(label)
        };
        Some(
            div()
                .id("live-strip")
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(12.))
                .py(px(4.))
                .bg(Theme::warning_bg())
                .font_family(crate::theme::ui_font())
                .border_b_1()
                .border_color(Theme::divider())
                .text_size(px(12.5))
                .text_color(Theme::text())
                .cursor(gpui::CursorStyle::Arrow)
                .child(crate::icons::icon("play", 13., Theme::run_icon()))
                .child(div().flex_1().min_w(px(0.)).truncate().child(tr("Live results: this code really runs as you type")))
                .child(div().flex_none().max_w(px(420.)).truncate().text_color(color).child(text))
                .child(button("live-run", tr("Run Again"), LiveCmd::Run, cx))
                .child(button("live-off", tr("Turn Off"), LiveCmd::TurnOff, cx))
                .into_any_element(),
        )
    }

    /// Smokes: the full text of the results after `line`.
    #[cfg(feature = "smoke")]
    pub fn full_results_for_smoke(&self, line: usize) -> Vec<String> {
        let on_line = self.buffer.line_start(line)..=self.buffer.line_end(line);
        self.results.asked.iter().chain(&self.results.live).filter(|i| on_line.contains(&i.at)).map(|i| i.full.clone()).collect()
    }
}
