//! A list of findings as a tree: rows that fold, with checkboxes, numbers in columns and
//! buttons on the row under the mouse. Inspect Code's reports and the Profiler's Slow Imports
//! and Slow Tests show theirs in it and answer its events, which name a row by its index.

use crate::theme::{ui_px, Theme};
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{div, px, uniform_list, ClickEvent, Context, EventEmitter, FocusHandle, Keystroke, ScrollStrategy, SharedString, UniformListScrollHandle, Window};

#[derive(Clone, Default)]
pub struct Line {
    pub depth: usize,
    /// It has rows of its own under it: whether they are shown.
    pub open: Option<bool>,
    pub checked: Option<bool>,
    pub heading: bool,
    pub dim: bool,
    /// A line that warns.
    pub warn: bool,
    pub text: SharedString,
    pub note: SharedString,
    /// The columns on the right.
    pub cells: Vec<SharedString>,
    pub buttons: Vec<&'static str>,
}

pub enum ReportEvent {
    /// Enter, a double click or Ctrl+click on a row.
    Open(usize),
    Fold(usize),
    Check(usize),
    /// A button of a row: (row, button).
    Press(usize, usize),
    FocusEditor,
}

pub struct ReportList {
    /// The tool window's.
    focus: FocusHandle,
    lines: Vec<Line>,
    /// The width of a column of [`Line::cells`].
    cell_w: f32,
    pub selected: usize,
    scroll: UniformListScrollHandle,
}

impl EventEmitter<ReportEvent> for ReportList {}

impl ReportList {
    pub fn new(focus: FocusHandle, cell_w: f32) -> Self {
        Self { focus, lines: Vec::new(), cell_w, selected: 0, scroll: UniformListScrollHandle::new() }
    }

    /// The same report with other rows (one folded, one gone): the selection and the scroll stay.
    pub fn update_lines(&mut self, lines: Vec<Line>, cx: &mut Context<Self>) {
        self.selected = self.selected.min(lines.len().saturating_sub(1));
        self.lines = lines;
        cx.notify();
    }

    /// Another report: from its top.
    pub fn show(&mut self, lines: Vec<Line>, cx: &mut Context<Self>) {
        self.selected = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.update_lines(lines, cx);
    }

    /// The text of row `i`.
    pub fn heading(&self, i: usize) -> Option<String> {
        self.lines.get(i).map(|l| l.text.to_string())
    }

    #[cfg(feature = "smoke")]
    pub fn lines(&self) -> &[Line] {
        &self.lines
    }

    /// Enter or a double click: opens the row, or folds one that leads nowhere else.
    fn enter(&self, i: usize, cx: &mut Context<Self>) {
        let Some(l) = self.lines.get(i) else { return };
        cx.emit(if l.open.is_some() { ReportEvent::Fold(i) } else { ReportEvent::Open(i) });
    }

    /// A key while the tool window has the focus; false when it is not the list's.
    pub fn key(&mut self, k: &Keystroke, cx: &mut Context<Self>) -> bool {
        const PAGE: usize = 10;
        if k.modifiers.modified() && k.key != "f4" {
            return false;
        }
        let last = self.lines.len().saturating_sub(1);
        let i = self.selected;
        let line = self.lines.get(i);
        match k.key.as_str() {
            "up" => self.selected = i.saturating_sub(1),
            "down" => self.selected = (i + 1).min(last),
            "pageup" => self.selected = i.saturating_sub(PAGE),
            "pagedown" => self.selected = (i + PAGE).min(last),
            "home" => self.selected = 0,
            "end" => self.selected = last,
            "enter" => {
                self.enter(i, cx);
                return true;
            }
            "f4" => {
                cx.emit(ReportEvent::Open(i));
                return true;
            }
            "space" if line.is_some_and(|l| l.checked.is_some()) => {
                cx.emit(ReportEvent::Check(i));
                return true;
            }
            "right" if line.is_some_and(|l| l.open == Some(false)) => {
                cx.emit(ReportEvent::Fold(i));
                return true;
            }
            "left" if line.is_some_and(|l| l.open == Some(true)) => {
                cx.emit(ReportEvent::Fold(i));
                return true;
            }
            // To the row it is under.
            "left" => {
                let depth = line.map_or(0, |l| l.depth);
                if let Some(up) = self.lines[..i.min(self.lines.len())].iter().rposition(|l| l.depth < depth) {
                    self.selected = up;
                }
            }
            "escape" => {
                cx.emit(ReportEvent::FocusEditor);
                return true;
            }
            _ => return false,
        }
        self.scroll.scroll_to_item(self.selected, ScrollStrategy::Center);
        cx.notify();
        true
    }

    fn row(&self, i: usize, focused: bool, cx: &mut Context<Self>) -> impl IntoElement {
        const ROW: &str = "report-row";
        let l = &self.lines[i];
        let selected = self.selected == i;
        let tip = if l.note.is_empty() { l.text.clone() } else { format!("{}\n{}", l.text, l.note).into() };
        let color = if l.warn { Theme::warning() } else if l.dim { Theme::text_dim() } else { Theme::text() };
        div()
            .id((ROW, i))
            .group(ROW)
            .h(ui_px(22.))
            .w_full()
            .pl(px(10. + 16. * l.depth as f32))
            .pr(px(8.))
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(ui_px(13.))
            .cursor_pointer()
            .when(selected, |d| d.bg(if focused { Theme::selection_row() } else { Theme::hover_row() }))
            .when(!selected, |d| d.hover(|s| s.bg(Theme::hover_row())))
            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                this.selected = i;
                window.focus(&this.focus);
                if e.modifiers().control {
                    cx.emit(ReportEvent::Open(i));
                } else if e.click_count() == 2 {
                    this.enter(i, cx);
                }
                cx.notify();
            }))
            .child(
                div().id(("report-fold", i)).w(ui_px(14.)).flex_none().when_some(l.open, |d, open| {
                    d.child(crate::icons::tree_arrow(true, open, Theme::text_muted())).on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.selected = i;
                        window.focus(&this.focus);
                        cx.emit(ReportEvent::Fold(i));
                    }))
                }),
            )
            .when_some(l.checked, |d, on| {
                d.child(crate::ui_kit::checkbox(("report-check", i), on, false, "", "").flex_none().on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.selected = i;
                    window.focus(&this.focus);
                    cx.emit(ReportEvent::Check(i));
                })))
            })
            .child(
                div()
                    .id(("report-text", i))
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().max_w_full().one_line().text_color(color).when(l.heading, |d| d.font_weight(gpui::FontWeight::SEMIBOLD)).child(l.text.clone()))
                    .child(div().flex_1().min_w_0().one_line().text_size(ui_px(12.)).text_color(Theme::text_dim()).child(l.note.clone()))
                    .tooltip(move |_, cx| cx.new(|_| super::Tip(tip.clone())).into()),
            )
            .children(l.buttons.iter().enumerate().map(|(b, label)| {
                div()
                    .id(("report-button", i * 8 + b))
                    .flex_none()
                    .px(px(6.))
                    .rounded(px(4.))
                    .text_size(ui_px(12.))
                    .text_color(Theme::accent())
                    .hover(|s| s.bg(Theme::press()))
                    .when(!selected, |d| d.invisible().group_hover(ROW, |s| s.visible()))
                    .child(*label)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.selected = i;
                        window.focus(&this.focus);
                        cx.emit(ReportEvent::Press(i, b));
                    }))
            }))
            .children(l.cells.iter().map(|c| {
                div().w(ui_px(self.cell_w)).flex_none().flex().justify_end().text_size(ui_px(12.)).text_color(Theme::text_muted()).whitespace_nowrap().child(c.clone())
            }))
    }
}

impl Render for ReportList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        uniform_list(
            "report-list",
            self.lines.len(),
            cx.processor(|this, range: std::ops::Range<usize>, window, cx| {
                let focused = this.focus.is_focused(window);
                range.map(|i| this.row(i, focused, cx).into_any_element()).collect::<Vec<_>>()
            }),
        )
        .track_scroll(self.scroll.clone())
        .size_full()
    }
}
