//! Failed tests in the code: after a run, the line that failed says why ("expected 5, got 4"),
//! with the whole message and "Rerun Test" on hover. A line that was edited since loses it.

use super::line_end::Kind;
use super::{line_height, Editor, EditorEvent};
use crate::theme::{mono_font, ui_font, Theme};
use gpui::prelude::*;
use gpui::{div, font, px, Context, MouseButton, Pixels, Point, SharedString};
use i18n::{tr, trf};
use run::test_error::Reason;
use std::time::Duration;

/// A line of a file and the tests that failed there.
#[derive(Clone)]
pub struct FailedLine {
    /// 0-based, in the file as it was when the tests ran.
    pub line: usize,
    /// The line's text then, trimmed; empty when the runner could not read it.
    pub code: String,
    pub tests: Vec<FailedTest>,
}

#[derive(Clone)]
pub struct FailedTest {
    /// Its node id, for running it again.
    pub id: String,
    /// The test's name, or only its parameters: `[2-5]`.
    pub label: String,
    pub reason: Reason,
    pub message: SharedString,
}

struct Shown {
    /// The first character of the line's code, at `Failures::version`.
    at: usize,
    code: String,
    text: SharedString,
    tests: Vec<FailedTest>,
}

#[derive(Default)]
pub(super) struct Failures {
    items: Vec<Shown>,
    version: u64,
    /// The item (its `at`) whose details are open.
    open: Option<usize>,
    /// The pointer is on the text, or on the details: they stay. Moving from one to the
    /// other, it can enter the second before it leaves the first.
    on_text: bool,
    on_tip: bool,
}

/// How far from its old place a line is looked for in a text that changed since the run.
const NEAR: usize = 200;
/// The details stay this long after the pointer leaves, so that it can travel to them.
const LEAVE: Duration = Duration::from_millis(400);
/// Tests listed in the details of one line.
const MAX_LISTED: usize = 10;
const TIP_W: f32 = 520.;
const TIP_H: f32 = 280.;
/// Characters of a line of code the runner reports.
const MAX_CODE: usize = 500;

/// The short reason, as it stands after the line.
pub fn words(reason: &Reason) -> String {
    match reason {
        Reason::Expected { expected, actual } => trf("expected {expected}, got {actual}", &[("expected", expected), ("actual", actual)]),
        Reason::NotEqual { left, right } => format!("{left} != {right}"),
        Reason::Is { call, value } => trf("{call} is {value}", &[("call", call), ("value", value)]),
        Reason::False(condition) => trf("not true: {condition}", &[("condition", condition)]),
        Reason::Message { text, because: Some(why) } => format!("{text} ({})", words(why)),
        Reason::Message { text, because: None } | Reason::Raised(text) => text.clone(),
        Reason::Assertion => tr("the assertion failed").into(),
    }
}

/// What stands after the line: the first test's reason, with its parameters when it has some.
fn line_text(tests: &[FailedTest]) -> SharedString {
    let Some(first) = tests.first() else { return SharedString::default() };
    let mut text = words(&first.reason);
    if first.label.starts_with(['[', '(']) {
        text = format!("{} {text}", first.label);
    }
    if tests.len() > 1 {
        text = trf("{reason} (and {n} more)", &[("reason", &text), ("n", &(tests.len() - 1).to_string())]);
    }
    super::secrets::masked_message(&text).into()
}

impl Editor {
    fn failed_code_at(&self, line: usize, code: &str) -> Option<usize> {
        let text = self.buffer.line(line);
        let trimmed = text.trim();
        let same = if code.chars().count() < MAX_CODE { trimmed == code } else { trimmed.starts_with(code) };
        (same && !trimmed.is_empty()).then(|| self.buffer.line_start(line) + text.chars().take_while(|c| c.is_whitespace()).count())
    }

    /// The failures of this file; replaces the ones shown.
    pub fn set_test_failures(&mut self, lines: Vec<FailedLine>, cx: &mut Context<Self>) {
        if lines.is_empty() && self.test_failures.items.is_empty() {
            return;
        }
        let count = self.buffer.len_lines();
        let mut items: Vec<Shown> = Vec::new();
        for FailedLine { line, code, tests } in lines {
            let code = if code.is_empty() && line < count { self.buffer.line(line).trim().to_string() } else { code };
            let here = (line < count).then(|| self.failed_code_at(line, &code)).flatten();
            // The text moved while the tests ran: the only line like it nearby.
            let at = here.or_else(|| {
                let mut near = (line.saturating_sub(NEAR)..(line + NEAR).min(count)).filter_map(|l| self.failed_code_at(l, &code));
                near.next().filter(|_| near.next().is_none())
            });
            if let Some(at) = at {
                items.push(Shown { at, code, text: line_text(&tests), tests });
            }
        }
        items.sort_by_key(|i| i.at);
        self.test_failures = Failures { items, version: self.buffer.version(), ..Default::default() };
        cx.notify();
    }

    /// Before a frame: the failures at the current positions, without the ones on edited lines.
    pub(super) fn update_test_failures(&mut self) {
        let version = self.buffer.version();
        if self.test_failures.version == version || self.test_failures.items.is_empty() {
            self.test_failures.version = version;
            return;
        }
        let mut f = std::mem::take(&mut self.test_failures);
        match self.buffer.changes_since(f.version) {
            Some(changes) => f.items.retain_mut(|i| {
                i.at = text::map_through(i.at, &changes);
                let line = self.buffer.pos_to_line_col(i.at.min(self.buffer.len_chars())).0;
                self.failed_code_at(line, &i.code) == Some(i.at)
            }),
            None => f.items.clear(),
        }
        (f.version, f.open, f.on_text, f.on_tip) = (version, None, false, false);
        self.test_failures = f;
    }

    fn failure_on(&self, line: usize) -> Option<&Shown> {
        let items = &self.test_failures.items;
        if items.is_empty() || !settings::test_failures() {
            return None;
        }
        let start = self.buffer.line_start(line);
        let first = items.get(items.partition_point(|i| i.at < start))?;
        (first.at <= self.buffer.line_end(line)).then_some(first)
    }

    /// The text after `line`.
    pub(super) fn failure_text(&self, line: usize) -> Option<SharedString> {
        self.failure_on(line).map(|f| f.text.clone())
    }

    /// The pointer moved; true over the reason of a failure.
    pub(super) fn failure_hover(&mut self, p: Option<Point<Pixels>>, cx: &mut Context<Self>) -> bool {
        if self.test_failures.items.is_empty() {
            return false;
        }
        let line = p.and_then(|p| self.line_end_texts.borrow().iter().find(|t| t.kind == Kind::Failure && t.bounds.contains(&p)).map(|t| t.line));
        let over = line.and_then(|l| self.failure_on(l)).map(|f| f.at);
        match over {
            Some(at) => {
                self.test_failures.on_text = true;
                if self.test_failures.open != Some(at) {
                    self.test_failures.open = Some(at);
                    cx.notify();
                }
            }
            None if std::mem::take(&mut self.test_failures.on_text) => self.leave_failure(cx),
            None => {}
        }
        over.is_some()
    }

    fn leave_failure(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LEAVE).await;
            let _ = this.update(cx, |e, cx| {
                if !e.test_failures.on_text && !e.test_failures.on_tip && e.test_failures.open.take().is_some() {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The whole message of the failure under the pointer.
    pub(super) fn render_failure_tip(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let open = self.test_failures.open?;
        let item = self.test_failures.items.iter().find(|i| i.at == open)?;
        let line = self.buffer.pos_to_line_col(item.at.min(self.buffer.len_chars())).0;
        let area = self.layout.as_ref()?.bounds;
        let text = self.line_end_texts.borrow().iter().find(|t| t.kind == Kind::Failure && t.line == line).map(|t| t.bounds)?;
        let (top, bottom) = (text.top() - area.top(), text.bottom() - area.top());
        let below = area.size.height - bottom;
        let w = px(TIP_W).min(area.size.width - px(16.));
        let left = (text.left() - area.left()).min(area.size.width - w - px(12.)).max(px(4.));
        let many = item.tests.len() > 1;
        let tests = item.tests.iter().take(MAX_LISTED).enumerate().map(|(i, t)| {
            let id = t.id.clone();
            div()
                .when(i > 0, |d| d.pt(px(8.)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(14.))
                        .pb(px(2.))
                        .child(div().min_w_0().overflow_hidden().text_ellipsis().text_color(Theme::text_muted()).child(t.label.clone()))
                        .child(
                            div()
                                .id(("failure-rerun", i))
                                .flex_none()
                                .text_color(Theme::accent())
                                .cursor_pointer()
                                .hover(|s| s.underline())
                                .child(tr("Rerun Test"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    (this.test_failures.open, this.test_failures.on_tip) = (None, false);
                                    cx.emit(EditorEvent::RerunTest(id.clone()));
                                    cx.notify();
                                })),
                        ),
                )
                .children(t.message.lines().map(|l| {
                    // pytest and unittest mark what was expected with `-` and what came with `+`.
                    let color = match l.trim_start() {
                        l if l.starts_with("- ") => Theme::hues().red,
                        l if l.starts_with("+ ") && !l.starts_with("+  where") => Theme::hues().green,
                        _ => Theme::text(),
                    };
                    div().min_h(px(16.)).font(font(mono_font())).text_color(color).child(super::secrets::masked_message(l))
                }))
        });
        let more = item.tests.len().saturating_sub(MAX_LISTED);
        Some(
            div()
                .id("failure-tip")
                .occlude()
                .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                    this.test_failures.on_tip = *inside;
                    if !*inside {
                        this.leave_failure(cx);
                    }
                }))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                .absolute()
                .left(left)
                .w(w)
                .map(|d| {
                    // Where there is more room: a small editor over an open tool window has little.
                    if below >= top || below >= px(TIP_H) {
                        d.top(bottom).max_h(px(TIP_H).min(below - px(4.)).max(px(line_height() * 3.)))
                    } else {
                        d.bottom(area.size.height - top).max_h(px(TIP_H).min(top - px(4.)))
                    }
                })
                .overflow_y_scroll()
                .px(px(10.))
                .py(px(6.))
                .rounded(px(6.))
                .border_1()
                .border_color(Theme::divider())
                .bg(Theme::panel())
                .shadow_md()
                .font_family(ui_font())
                .text_size(px(12.5))
                .cursor(gpui::CursorStyle::Arrow)
                .when(many, |d| d.child(div().pb(px(4.)).text_color(Theme::text()).child(trf("{n} tests failed here", &[("n", &item.tests.len().to_string())]))))
                .children(tests)
                .when(more > 0, |d| d.child(div().pt(px(6.)).text_color(Theme::text_muted()).child(trf("and {n} more in the Run window", &[("n", &more.to_string())]))))
                .into_any_element(),
        )
    }

    /// Smokes: the failures shown, by line.
    #[cfg(feature = "smoke")]
    pub fn failures_for_smoke(&self) -> Vec<(usize, String)> {
        self.test_failures.items.iter().map(|i| (self.buffer.pos_to_line_col(i.at).0, i.text.to_string())).collect()
    }

    /// Smokes: the pointer on the reason after `line` as painted last; the message it opens.
    #[cfg(feature = "smoke")]
    pub fn hover_failure_for_smoke(&mut self, line: usize, cx: &mut Context<Self>) -> Option<String> {
        let at = self.line_end_texts.borrow().iter().find(|t| t.kind == Kind::Failure && t.line == line).map(|t| t.bounds.center())?;
        self.failure_hover(Some(at), cx);
        let open = self.test_failures.open?;
        self.test_failures.items.iter().find(|i| i.at == open).map(|i| i.tests.iter().map(|t| t.message.to_string()).collect::<Vec<_>>().join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test(label: &str, reason: Reason) -> FailedTest {
        FailedTest { id: String::new(), label: label.into(), reason, message: SharedString::default() }
    }

    #[test]
    fn the_text_after_a_line() {
        let expected = Reason::Expected { expected: "5".into(), actual: "4".into() };
        assert_eq!(line_text(&[test("test_add", expected.clone())]), "expected 5, got 4");
        assert_eq!(line_text(&[test("[2-5]", expected.clone())]), "[2-5] expected 5, got 4");
        let two = [test("[2-5]", expected.clone()), test("[1-1]", Reason::Assertion)];
        assert_eq!(line_text(&two), "[2-5] expected 5, got 4 (and 1 more)");
        let message = Reason::Message { text: "wrong sum".into(), because: Some(Box::new(expected)) };
        assert_eq!(line_text(&[test("test_add", message)]), "wrong sum (expected 5, got 4)");
        assert_eq!(line_text(&[]), "");
    }
}
