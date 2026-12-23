//! What the Actions tab sends: the question before each request, and the form of a workflow
//! that is run by hand.

use super::actions::{ActionsModel, Cmd};
use super::run_view::note;
use super::{field, HubEvent, MenuItem};
use crate::editor::Editor;
use crate::theme::{ui_px, Theme};
use crate::ui_kit::{self, OneLine, CONTROL_H};
use gpui::prelude::*;
use gpui::{div, px, AnyElement, ClickEvent, Context, Entity, Focusable, Window};
use hub::runs::{Act, Workflow};
use hub::workflow::{Definition, Input, InputKind};
use i18n::{tr, trf};
use std::time::Duration;

pub(super) enum Value {
    Text(Entity<Editor>),
    Bool(bool),
    Choice(String),
}

pub(super) struct StartForm {
    workflow: Workflow,
    pub branch: Entity<Editor>,
    /// None while the file is read; an error, or a workflow that cannot be run by hand.
    inputs: Option<Result<Vec<(Input, Value)>, String>>,
}

impl StartForm {
    /// The text fields, in the order of the form.
    pub fn fields(&self) -> Vec<Entity<Editor>> {
        let mut v = vec![self.branch.clone()];
        v.extend(self.inputs.iter().flatten().flatten().filter_map(|(_, v)| match v {
            Value::Text(e) => Some(e.clone()),
            _ => None,
        }));
        v
    }

    /// Name and value of every input, or the first that is wrong.
    fn values(&self, cx: &gpui::App) -> Result<Vec<(String, String)>, String> {
        let Some(Ok(inputs)) = &self.inputs else { return Err(String::new()) };
        let mut out = Vec::new();
        for (i, v) in inputs {
            let value = match v {
                Value::Text(e) => e.read(cx).text_string().trim().to_string(),
                Value::Bool(b) => b.to_string(),
                Value::Choice(c) => c.clone(),
            };
            if let Some(p) = i.problem(&value) {
                return Err(format!("{}: {}", i.name, tr(p)));
            }
            out.push((i.name.clone(), value));
        }
        Ok(out)
    }
}

impl ActionsModel {
    pub(super) fn open_form(&mut self, workflow: u64, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(service), Some(w)) = (self.service.clone(), self.workflows.iter().find(|w| w.id == workflow).cloned()) else { return };
        let branch = field(&self.branch, cx);
        window.focus(&branch.read(cx).focus_handle(cx));
        self.confirm = None;
        let (path, rev) = (w.path.clone(), self.branch.clone());
        self.form = Some(StartForm { workflow: w, branch, inputs: None });
        let task = cx.background_executor().spawn(async move { service.file(&path, &rev) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |t, cx| {
                let Some(f) = t.form.as_mut().filter(|f| f.workflow.id == workflow) else { return };
                f.inputs = Some(match res.map(|t| Definition::parse(&t).inputs) {
                    Ok(Some(inputs)) => Ok(inputs
                        .into_iter()
                        .map(|i| {
                            let v = match &i.kind {
                                InputKind::Bool => Value::Bool(i.default == "true"),
                                InputKind::Choice(_) => Value::Choice(i.default.clone()),
                                InputKind::Text | InputKind::Number => Value::Text(field(&i.default, cx)),
                            };
                            (i, v)
                        })
                        .collect()),
                    Ok(None) => Err(tr("This workflow cannot be run by hand: its file has no workflow_dispatch").into()),
                    Err(e) => Err(trf("Cannot read the workflow on this branch: {error}", &[("error", &e.text)])),
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn close_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.form = None;
        self.confirm = None;
        window.focus(&self.focus);
        cx.notify();
    }

    /// The Run button of the form: the question.
    pub(super) fn submit_form(&mut self, cx: &mut Context<Self>) {
        let Some(f) = &self.form else { return };
        let branch = f.branch.read(cx).text_string().trim().to_string();
        match f.values(cx) {
            Ok(inputs) if !branch.is_empty() => {
                self.confirm = Some(Act::Start { workflow: f.workflow.id, name: f.workflow.name.clone(), branch, inputs });
            }
            Ok(_) => cx.emit(HubEvent::Toast(tr("Name the branch to run on").into(), true)),
            Err(e) if !e.is_empty() => cx.emit(HubEvent::Toast(e, true)),
            Err(_) => {}
        }
        cx.notify();
    }

    pub(super) fn set_choice(&mut self, input: &str, value: String, cx: &mut Context<Self>) {
        let inputs = self.form.as_mut().and_then(|f| f.inputs.as_mut()).and_then(|i| i.as_mut().ok());
        if let Some((_, v)) = inputs.into_iter().flatten().find(|(i, _)| i.name == input) {
            *v = Value::Choice(value);
        }
        cx.notify();
    }

    /// Yes to the question: only here something is sent.
    pub(super) fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(service), Some(act)) = (self.service.clone(), self.confirm.clone()) else { return };
        if std::mem::replace(&mut self.sending, true) {
            return;
        }
        let started = matches!(act, Act::Start { .. });
        let sent = act.clone();
        let task = cx.background_executor().spawn(async move { service.act(&sent) });
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let ok = res.is_ok();
            let _ = this.update_in(cx, |t, window, cx| {
                t.sending = false;
                t.confirm = None;
                match res {
                    Ok(()) => {
                        if started {
                            t.close_form(window, cx);
                        }
                        cx.emit(HubEvent::Toast(act.done(), false));
                    }
                    Err(e) => cx.emit(HubEvent::Toast(e.text, true)),
                }
                cx.notify();
            });
            // The new state is not in the answers at once.
            cx.background_executor().timer(Duration::from_millis(1500)).await;
            if ok {
                let _ = this.update(cx, |t, cx| t.look(cx));
            }
        })
        .detach();
        cx.notify();
    }

    /// The question, across the bottom of the tab.
    pub(super) fn render_question(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let act = self.confirm.as_ref()?;
        let on = !self.sending;
        let label = if self.sending { tr("Sending…") } else { act.button() };
        Some(
            div()
                .flex_none()
                .h(ui_px(40.))
                .px(px(12.))
                .flex()
                .items_center()
                .gap(px(8.))
                .border_t_1()
                .border_color(Theme::divider())
                .bg(Theme::panel_alt())
                .text_size(ui_px(13.))
                .child(div().flex_1().min_w_0().one_line().text_color(Theme::text()).child(act.question()))
                .child(ui_kit::button("act-send", label, on, true).h(ui_px(26.)).when(on, |d| d.on_click(cx.listener(|t, _, w, cx| t.send(w, cx)))))
                .child(ui_kit::button("act-no", tr("Not Now"), on, false).h(ui_px(26.)).when(on, |d| {
                    d.on_click(cx.listener(|t, _, _, cx| {
                        t.confirm = None;
                        cx.notify();
                    }))
                }))
                .into_any_element(),
        )
    }

    pub(super) fn render_form(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(f) = &self.form else { return div().into_any_element() };
        let focused = |e: &Entity<Editor>| e.read(cx).focus_handle(cx).is_focused(window);
        let ready = matches!(f.inputs, Some(Ok(_)));
        let label = |name: String, needed: bool| {
            div()
                .flex_none()
                .w(ui_px(130.))
                .min_h(ui_px(CONTROL_H))
                .flex()
                .items_center()
                .gap(px(3.))
                .text_size(ui_px(12.5))
                .text_color(Theme::text_muted())
                .child(div().min_w_0().one_line().child(name))
                .when(needed, |d| d.child(div().text_color(Theme::error()).child("*")))
        };
        let row = |l: gpui::Div, control: AnyElement, about: &str| {
            let about = Some(about.trim()).filter(|a| !a.is_empty()).map(|a| div().max_w(ui_px(420.)).text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(a.to_string()));
            let control = div().flex_1().min_w_0().flex().flex_col().gap(px(3.)).child(control).children(about);
            div().flex().items_start().gap(px(10.)).child(l).child(control)
        };
        let text_field = |e: &Entity<Editor>| ui_kit::editor_field(e, "", focused(e), false, CONTROL_H, cx).w(ui_px(240.)).into_any_element();
        let inputs: Vec<AnyElement> = match &f.inputs {
            None => vec![note(tr("Reading the workflow…").into())],
            Some(Err(e)) => vec![note(e.clone())],
            Some(Ok(v)) => v
                .iter()
                .enumerate()
                .map(|(i, (input, value))| {
                    let control = match value {
                        Value::Text(e) => text_field(e),
                        Value::Bool(on) => div()
                            .h(ui_px(CONTROL_H))
                            .flex()
                            .items_center()
                            .child(ui_kit::checkbox(("form-bool", i), *on, false, "", "").on_click(cx.listener(move |t, _, _, cx| {
                                if let Some(Ok(v)) = t.form.as_mut().and_then(|f| f.inputs.as_mut()) {
                                    if let Some((_, Value::Bool(b))) = v.get_mut(i) {
                                        *b = !*b;
                                    }
                                }
                                cx.notify();
                            })))
                            .into_any_element(),
                        Value::Choice(c) => {
                            let (name, current) = (input.name.clone(), c.clone());
                            let options = match &input.kind {
                                InputKind::Choice(o) => o.clone(),
                                _ => Vec::new(),
                            };
                            ui_kit::chip(("form-choice", i), String::new(), false, false)
                                .w(ui_px(240.))
                                .child(div().flex_1().min_w_0().one_line().child(c.clone()))
                                .child(crate::icons::ui_icon("chevron-down", 12., Theme::text_dim()))
                                .on_click(cx.listener(move |_, e: &ClickEvent, _, cx| {
                                    let items =
                                        options.iter().map(|o| MenuItem::choice(o, *o == current, Cmd::Choose(name.clone(), o.clone()))).collect();
                                    cx.emit(HubEvent::Menu { at: e.position(), items });
                                }))
                                .into_any_element()
                        }
                    };
                    row(label(input.name.clone(), input.required), control, &input.description).into_any_element()
                })
                .collect(),
        };
        div()
            .id("run-form")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .px(px(12.))
            .py(px(8.))
            .flex()
            .flex_col()
            .gap(px(7.))
            .text_size(ui_px(12.5))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .one_line()
                            .text_size(ui_px(14.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(Theme::text())
                            .child(trf("Run {workflow}", &[("workflow", &f.workflow.name)])),
                    )
                    .child(ui_kit::button("form-run", tr("Run…"), ready, true).h(ui_px(24.)).when(ready, |d| d.on_click(cx.listener(|t, _, _, cx| t.submit_form(cx)))))
                    .child(ui_kit::button("form-cancel", tr("Cancel"), true, false).h(ui_px(24.)).on_click(cx.listener(|t, _, w, cx| t.close_form(w, cx)))),
            )
            .child(row(label(tr("Branch or tag").into(), true), text_field(&f.branch), ""))
            .children(inputs)
            .into_any_element()
    }
}
