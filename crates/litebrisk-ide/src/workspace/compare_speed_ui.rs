//! Compare Speed…: two pieces of code measured in turns in the project's Python
//! (`quality::speed`), with an answer only when the difference is larger than the noise. The
//! code comes from two selections or two functions of the editor, or from the last two
//! inputs of the Python Console, and can be changed in the dialog; nothing runs before
//! Compare is pressed.

use super::git_merge_ui::dialog_frame;
use super::problems_ui::Intent;
use super::script_cells_ui::dedent;
use super::{BottomTool, PopupItem, Target, Workspace};
use crate::editor::Editor;
use crate::theme::{mono_font, ui_px, Theme};
use crate::ui_kit;
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{div, px, AnyElement, Context, Entity, FocusHandle, Focusable, KeyDownEvent, Window};
use i18n::{tr, trf};
use quality::speed::{self, Comparison, Job, Side, Verdict};
use quality::variants;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub(super) struct SpeedDialog {
    setup: Entity<Editor>,
    a: Entity<Editor>,
    b: Entity<Editor>,
    /// A comparison going on; true stops it.
    running: Option<Arc<AtomicBool>>,
    result: Option<Result<Comparison, String>>,
    /// Where the focus goes back to.
    back: Option<FocusHandle>,
}

impl Drop for SpeedDialog {
    fn drop(&mut self) {
        if let Some(c) = &self.running {
            c.store(true, Ordering::Relaxed);
        }
    }
}

impl SpeedDialog {
    pub(super) fn fields(&self) -> [Entity<Editor>; 3] {
        [self.setup.clone(), self.a.clone(), self.b.clone()]
    }

    #[cfg(feature = "smoke")]
    pub(super) fn busy(&self) -> bool {
        self.running.is_some()
    }
}

/// The selections of an editor without their shared indentation.
fn selected(e: &Editor) -> Vec<String> {
    let mut all: Vec<_> = e.buffer.selections.iter().map(|s| s.range()).filter(|r| !r.is_empty()).collect();
    all.sort_by_key(|r| r.start);
    all.into_iter()
        .map(|r| {
            let (line, col) = e.buffer.pos_to_line_col(r.start);
            // A selection from the first word of a line has its indentation back.
            let indent: String = e.buffer.line(line).chars().take(col).collect();
            let indent = if indent.trim().is_empty() { indent } else { String::new() };
            dedent(&(indent + &e.buffer.slice(r))).trim_end().to_string()
        })
        .collect()
}

pub(super) fn memory(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / (1u64 << 20) as f64),
        b if b >= 1 << 10 => format!("{:.1} KB", b as f64 / 1024.0),
        b => format!("{b} B"),
    }
}

fn verdict(v: Verdict) -> String {
    match v {
        Verdict::Same => tr("No difference: what there is may be only noise").into(),
        Verdict::Faster { b, times, low, high } => {
            let digits = |x: f64| if x >= 10.0 { format!("{x:.0}") } else { format!("{x:.2}") };
            let args = [("name", if b { "B" } else { "A" }.to_string()), ("times", digits(times)), ("low", digits(low)), ("high", digits(high))];
            trf("{name} is {times} times as fast (between {low} and {high})", &args.each_ref().map(|(k, v)| (*k, v.as_str())))
        }
    }
}

fn side(s: &Side) -> String {
    let args = [("time", speed::seconds(s.median)), ("low", speed::seconds(s.low)), ("high", speed::seconds(s.high)), ("n", s.rounds.to_string())];
    let time = trf("{time}, half of {n} rounds between {low} and {high}", &args.each_ref().map(|(k, v)| (*k, v.as_str())));
    match s.memory {
        Some(m) => format!("{time}  ·  {}", trf("up to {size} of memory", &[("size", &memory(m))])),
        None => time,
    }
}

impl Workspace {
    /// Alt+Enter on two selections, or on one with two functions.
    pub(super) fn speed_item(&self, ed: &Entity<Editor>, cx: &gpui::App) -> Option<PopupItem> {
        let e = ed.read(cx);
        variants::job(&selected(e), "")?;
        Some(PopupItem { label: tr("Compare the speed…").into(), detail: String::new(), hint: String::new(), target: Target::Intention(Box::new(Intent::CompareSpeed)) })
    }

    /// Compare Speed…: what is selected, the console's last two inputs when it has the focus,
    /// else empty fields.
    pub(super) fn compare_speed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let inputs = |p: &super::console_ui::PyConsole| match &p.history[..] {
            [before @ .., a, b] => variants::job(&[a.clone(), b.clone()], &before.join("\n")),
            _ => None,
        };
        let in_console = self.pyc.as_ref().is_some_and(|p| p.input.read(cx).focus_handle(cx).is_focused(window));
        let in_editor = self.python_editor(window, cx).filter(|_| !in_console).and_then(|ed| {
            let e = ed.read(cx);
            variants::job(&selected(e), &e.text_string())
        });
        // The console's button does not give it the focus.
        let console = self.pyc.as_ref().filter(|_| in_console || self.bottom == Some(BottomTool::PythonConsole));
        let job = in_editor.or_else(|| inputs(console?)).unwrap_or_default();
        self.open_speed(job, window, cx);
    }

    fn open_speed(&mut self, job: Job, window: &mut Window, cx: &mut Context<Self>) {
        let mut field = |text: &str| {
            cx.new(|cx| {
                let mut e = Editor::scratch(text, cx);
                e.set_language(Some(syntax::Lang::Python));
                e
            })
        };
        let dialog = SpeedDialog { setup: field(&job.setup), a: field(&job.a), b: field(&job.b), running: None, result: None, back: window.focused(cx) };
        window.focus(&dialog.a.read(cx).focus_handle(cx));
        self.speed = Some(dialog);
        cx.notify();
    }

    fn close_speed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.speed.take() else { return };
        match &d.back {
            Some(f) => window.focus(f),
            None => self.focus_editor(window, cx),
        }
        cx.notify();
    }

    /// Compare: runs the code, so only in a trusted project.
    pub(super) fn run_speed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.speed.as_ref().is_none_or(|d| d.running.is_some()) {
            return;
        }
        if !self.require_trust(cx) {
            return;
        }
        let python = if self.env.read(cx).ssh().is_some() {
            Err(tr("Compare Speed works with a local interpreter only"))
        } else {
            self.interpreter(cx).map(|i| i.path).ok_or(tr("No Python interpreter configured: create a .venv or install Python"))
        };
        let Some(d) = self.speed.as_mut() else { return };
        let python = match python {
            Ok(p) => p,
            Err(e) => {
                d.result = Some(Err(e.into()));
                return cx.notify();
            }
        };
        let text = |e: &Entity<Editor>| e.read(cx).text_string();
        let job = Job { setup: text(&d.setup), a: text(&d.a), b: text(&d.b) };
        if job.a.trim().is_empty() || job.b.trim().is_empty() {
            d.result = Some(Err(tr("Write both variants first").into()));
            return cx.notify();
        }
        let cancel = Arc::new(AtomicBool::new(false));
        d.running = Some(cancel.clone());
        d.result = None;
        let (root, stop) = (self.root.clone(), cancel.clone());
        let task = cx.background_executor().spawn(async move { speed::compare(&python, &root, &job, &stop) });
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                // Another dialog may be open by now.
                if let Some(d) = this.speed.as_mut().filter(|d| d.running.as_ref().is_some_and(|c| Arc::ptr_eq(c, &cancel))) {
                    d.running = None;
                    d.result = Some(res);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Keys while the dialog is open; the rest go to the focused field.
    pub(super) fn speed_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.speed.as_ref() else { return false };
        let k = &e.keystroke;
        let fields = d.fields();
        let at = fields.iter().position(|f| f.read(cx).focus_handle(cx).is_focused(window));
        match k.key.as_str() {
            "enter" if k.modifiers.control => self.run_speed(window, cx),
            "escape" if d.running.is_some() => {
                if let Some(c) = &d.running {
                    c.store(true, Ordering::Relaxed);
                }
            }
            "escape" => self.close_speed(window, cx),
            // Tab alone indents the code.
            "tab" if k.modifiers.control => {
                let step = if k.modifiers.shift { fields.len() - 1 } else { 1 };
                window.focus(&fields[at.map_or(0, |i| (i + step) % fields.len())].read(cx).focus_handle(cx));
                cx.notify();
            }
            _ => return at.is_none(),
        }
        true
    }

    #[cfg(feature = "smoke")]
    pub(super) fn compare_speed_of(&mut self, a: &str, b: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_speed(Job { setup: String::new(), a: a.into(), b: b.into() }, window, cx);
    }

    #[cfg(feature = "smoke")]
    pub(super) fn speed_result(&self) -> Option<Result<Comparison, String>> {
        self.speed.as_ref()?.result.clone()
    }

    pub(super) fn render_speed(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let d = self.speed.as_ref()?;
        let field = |label: &'static str, e: &Entity<Editor>, h: f32| {
            let focused = e.read(cx).focus_handle(cx).is_focused(window);
            div()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(div().text_size(ui_px(12.)).text_color(Theme::text_muted()).child(label))
                .child(
                    div()
                        .h(ui_px(h))
                        .relative()
                        .border_1()
                        .border_color(if focused { Theme::accent() } else { Theme::divider() })
                        .rounded(px(ui_kit::RADIUS))
                        .overflow_hidden()
                        .child(e.clone()),
                )
        };
        let line = |text: String, color: gpui::Hsla| div().text_color(color).child(text);
        let result = match (&d.running, &d.result) {
            (Some(_), _) => div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(super::packages_ui::spinner("speed-spin"))
                .child(line(tr("Measuring both in turns…").into(), Theme::text_muted())),
            (None, Some(Ok(c))) => {
                let (color, side) = (Theme::text(), |name: &str, s: &Side| line(format!("{name}: {}", side(s)), Theme::text_muted()));
                div().flex().flex_col().gap(px(3.)).child(line(verdict(c.verdict), color).font_weight(gpui::FontWeight::SEMIBOLD)).child(side("A", &c.a)).child(side("B", &c.b))
            }
            (None, Some(Err(e))) => div().child(line(e.clone(), Theme::error()).font_family(mono_font()).text_size(ui_px(12.))),
            (None, None) => div().child(line(tr("Names a variant needs go to the setup code, which is not measured").into(), Theme::text_dim())),
        };
        let running = d.running.is_some();
        let stop = cx.listener(|this, _, window, cx| match this.speed.as_ref().and_then(|d| d.running.clone()) {
            Some(c) => c.store(true, Ordering::Relaxed),
            None => this.close_speed(window, cx),
        });
        let body = dialog_frame("compare-speed", 720., tr("Compare Speed"))
            .child(
                div()
                    .id("compare-speed-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(field(tr("Setup code"), &d.setup, 84.))
                    .child(field(tr("Variant A"), &d.a, 84.))
                    .child(field(tr("Variant B"), &d.b, 84.))
                    .child(div().min_h(ui_px(58.)).text_size(ui_px(12.5)).child(result)),
            )
            .child(
                div()
                    .pt(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().one_line().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(tr("Ctrl+Enter compare · Ctrl+Tab next field · Esc close")))
                    .child(ui_kit::button("speed-cancel", if running { tr("Stop") } else { tr("Close") }, true, false).on_click(stop))
                    .child(ui_kit::button("speed-run", tr("Compare"), !running, true).when(!running, |b| b.on_click(cx.listener(|this, _, w, cx| this.run_speed(w, cx))))),
            );
        Some(div().absolute().top_0().left_0().size_full().flex().justify_center().items_start().pt(px(30.)).occlude().child(body).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_in_words() {
        assert!(verdict(Verdict::Same).starts_with("No difference"));
        assert_eq!(verdict(Verdict::Faster { b: true, times: 2.104, low: 1.9, high: 12.6 }), "B is 2.10 times as fast (between 1.90 and 13)");
        assert_eq!([12, 2048, 3 << 20].map(memory), ["12 B", "2.0 KB", "3.0 MB"]);
        let s = Side { median: 0.002, low: 0.0019, high: 0.0021, rounds: 40, memory: Some(10) };
        assert_eq!(side(&s), "2.00 ms, half of 40 rounds between 1.90 ms and 2.10 ms  ·  up to 10 B of memory");
    }
}
