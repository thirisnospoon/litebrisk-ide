//! Show Chain Steps: the chain of calls at the caret runs step by step where its values are, in
//! the notebook's kernel, the paused debugger or the Python Console, and opens in a tab.

use super::console_ui::Snippet;
use super::line_value_ui::ValueFor;
use super::problems_ui::Intent;
use super::{PopupItem, Tab, Target, Workspace};
use crate::chain_view::{self, ChainEvent, ChainView};
use crate::editor::Editor;
use gpui::prelude::*;
use gpui::{Context, Entity, Window};
use i18n::tr;
use keymap::Action;
use run::value::Answer;
use syntax::chain::Step;

/// The expression that runs `steps` with the names of the place it is evaluated in.
fn expression(steps: &[Step], every: bool) -> String {
    let steps: Vec<_> = steps.iter().map(|s| serde_json::json!([s.code, s.names])).collect();
    let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let every = if every { "True" } else { "False" };
    format!(
        "(lambda _g, _n: (exec(bytes.fromhex('{}').decode(), _g), _g['_litebrisk_chain'](__import__('json').loads(bytes.fromhex('{}').decode()), _n, {every}))[1])({{}}, {{**globals(), **locals()}})",
        hex(include_bytes!("../chain_steps.py")),
        hex(serde_json::Value::from(steps).to_string().as_bytes()),
    )
}

/// The steps that run without a question: those before the first that may change something.
fn unasked(steps: &[Step]) -> &[Step] {
    &steps[..steps.iter().position(|s| s.why.is_some()).unwrap_or(steps.len())]
}

impl Workspace {
    /// The Alt+Enter entry, in a chain whose values can be there.
    pub(super) fn chain_item(&self, ed: &Entity<Editor>, cx: &mut Context<Self>) -> Option<PopupItem> {
        if !ed.read(cx).is_python() {
            return None;
        }
        let place = self.chain_place(ed, cx)?;
        ed.update(cx, |e, _| e.chain_at_caret())?;
        Some(PopupItem {
            label: tr(Action::ShowChainSteps.info().title).into(),
            detail: place,
            hint: String::new(),
            target: Target::Intention(Box::new(Intent::ShowChain(ed.clone()))),
        })
    }

    /// What has live values for the code of `ed`.
    fn chain_place(&self, ed: &Entity<Editor>, cx: &gpui::App) -> Option<String> {
        if let Some(nb) = self.notebook_of(ed, cx) {
            return nb.read(cx).kernel_up().then(|| tr("Notebook's kernel").to_string());
        }
        if self.debug.read(cx).paused_frame().is_some() {
            return Some(tr("Debugger").into());
        }
        self.pyc.as_ref().is_some_and(|p| p.running()).then(|| tr("Python Console").to_string())
    }

    pub(super) fn show_chain_steps(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ed = self.focused_editor(window, cx).filter(|e| !e.read(cx).is_field).or_else(|| self.active_editor().cloned());
        match ed.filter(|e| e.read(cx).is_python()) {
            Some(ed) => self.show_chain_in(ed, window, cx),
            None => {
                self.status = tr("Steps are shown for Python code").into();
                cx.notify();
            }
        }
    }

    pub(super) fn show_chain_in(&mut self, ed: Entity<Editor>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(steps) = ed.update(cx, |e, _| e.chain_at_caret()) else {
            return self.show_toast(tr("There is no chain of calls on a table at the caret").into(), true, cx);
        };
        if self.chain_place(&ed, cx).is_none() {
            let why = if self.notebook_of(&ed, cx).is_some() {
                tr("The kernel is not running: run a cell first")
            } else {
                tr("Steps need live values: stop the debugger at this code, or run it in the Python Console")
            };
            return self.show_toast(why.into(), true, cx);
        }
        let v = cx.new(|cx| ChainView::new(ed.downgrade(), steps, window, cx));
        cx.subscribe(&v, |this, v, e: &ChainEvent, cx| match e {
            ChainEvent::Run(every) => this.run_chain(&v, *every, cx),
        })
        .detach();
        self.add_tab(Tab::Chain(v.clone()));
        window.focus(&gpui::Focusable::focus_handle(v.read(cx), cx));
        self.run_chain(&v, false, cx);
    }

    fn run_chain(&mut self, v: &Entity<ChainView>, every: bool, cx: &mut Context<Self>) {
        self.last_value += 1;
        let request = self.last_value;
        let steps = v.read(cx).steps.clone();
        let steps = if every { &steps[..] } else { unasked(&steps) };
        let editor = v.read(cx).editor.clone();
        let place = editor.upgrade().and_then(|ed| Some((self.chain_place(&ed, cx)?, ed)));
        v.update(cx, |v, cx| v.started(request, place.as_ref().map(|p| p.0.clone()).unwrap_or_default(), cx));
        let Some((_, ed)) = place else {
            return v.update(cx, |v, cx| v.answered(request, Err(tr("The values are not there any more").into()), cx));
        };
        if steps.is_empty() {
            return v.update(cx, |v, cx| v.answered(request, Ok(Vec::new()), cx));
        }
        let code = expression(steps, every);
        if let Some(nb) = self.notebook_of(&ed, cx) {
            self.chains.push((request, v.downgrade()));
            if !nb.update(cx, |n, _| n.evaluate(request, &code)) {
                self.chain_answer(request, Err(tr("The kernel stopped")), cx);
            }
            return;
        }
        if let Some((client, frame)) = self.debug.read(cx).paused_frame() {
            let args = serde_json::json!({"expression": code, "context": "clipboard", "frameId": frame});
            let v = v.downgrade();
            return cx
                .spawn(async move |_, cx| {
                    let r = client.request("evaluate", args).await;
                    let answer = match r {
                        Ok(Ok(a)) => chain_view::parse(a.get("result").and_then(|r| r.as_str()).unwrap_or("")),
                        Ok(Err(e)) => Err(e),
                        Err(_) => Err(tr("The debug session ended").into()),
                    };
                    let _ = v.update(cx, |v, cx| v.answered(request, answer, cx));
                })
                .detach();
        }
        let value = Some(ValueFor { editor, request, chain: Some(v.downgrade()) });
        self.python_console_queue(Snippet { code, file: "<console>".into(), line: 0, value }, cx);
    }

    /// The kernel's answer to `request`, one of `chains`.
    pub(super) fn chain_answer(&mut self, request: u64, answer: Result<Answer, &str>, cx: &mut Context<Self>) {
        let Some(i) = self.chains.iter().position(|c| c.0 == request) else { return };
        let (_, v) = self.chains.swap_remove(i);
        show(&v, request, answer, cx);
    }
}

/// Gives the view the answer of the console or the kernel.
pub(super) fn show(v: &gpui::WeakEntity<ChainView>, request: u64, answer: Result<Answer, &str>, cx: &mut Context<Workspace>) {
    let answer = match answer {
        Ok(Answer::Value { full, .. }) => chain_view::parse(&full),
        Ok(Answer::Error { full, .. }) => Err(full),
        Ok(Answer::None | Answer::Nothing) => Err(tr("The steps gave no answer").into()),
        Err(e) => Err(e.into()),
    };
    // An error: the tab is closed.
    let _ = v.update(cx, |v, cx| v.answered(request, answer, cx));
}
