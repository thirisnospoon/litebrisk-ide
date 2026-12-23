//! What the Issues tab sends: a comment, a new issue, a changed state, each after its
//! question; and the branch name that work on an issue starts with.

use super::actions::tip;
use super::issues::{label_chip, IssueCmd, IssuesModel};
use super::{field, is_focused, HubEvent, MenuItem};
use crate::editor::Editor;
use crate::theme::{ui_px, Theme};
use crate::ui_kit::{self, OneLine, CONTROL_H};
use gpui::prelude::*;
use gpui::{div, px, AnyElement, ClickEvent, Context, Entity, Focusable, Modifiers, Window};
use hub::issues::{branch_name, IssueWrite};
use i18n::{tr, trf};

pub(super) struct IssueForm {
    pub title: Entity<Editor>,
    pub body: Entity<Editor>,
    labels: Vec<String>,
}

/// The name of the branch, before work on the shown issue starts.
pub(super) struct StartBar {
    pub branch: Entity<Editor>,
}

fn text_of(e: &Entity<Editor>, cx: &gpui::App) -> String {
    e.read(cx).text_string()
}

impl IssuesModel {
    pub fn open_new(&mut self, title: String, body: String, window: &mut Window, cx: &mut Context<Self>) {
        // A draft is not thrown away for an empty form.
        if self.form.is_none() || !(title.is_empty() && body.is_empty()) {
            self.form = Some(IssueForm { title: field(&title, cx), body: cx.new(|cx| Editor::scratch(&body, cx)), labels: Vec::new() });
        }
        if let Some(f) = &self.form {
            window.focus(&f.title.read(cx).focus_handle(cx));
        }
        self.confirm = None;
        cx.notify();
    }

    pub(super) fn toggle_form_label(&mut self, label: String, cx: &mut Context<Self>) {
        if let Some(f) = self.form.as_mut() {
            match f.labels.iter().position(|l| *l == label) {
                Some(i) => {
                    f.labels.remove(i);
                }
                None => f.labels.push(label),
            }
        }
        cx.notify();
    }

    fn submit_new(&mut self, cx: &mut Context<Self>) {
        let Some(f) = &self.form else { return };
        let title = text_of(&f.title, cx).trim().to_string();
        if title.is_empty() {
            cx.emit(HubEvent::Toast(tr("Enter a title").into(), true));
            return;
        }
        self.confirm = Some(IssueWrite::Create { title, body: text_of(&f.body, cx).trim().to_string(), labels: f.labels.clone() });
        cx.notify();
    }

    pub(super) fn open_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let e = self.comment.get_or_insert_with(|| cx.new(|cx| Editor::scratch("", cx))).clone();
        window.focus(&e.read(cx).focus_handle(cx));
        self.start = None;
        cx.notify();
    }

    fn submit_comment(&mut self, cx: &mut Context<Self>) {
        let (Some(e), Some(number)) = (&self.comment, self.issue().map(|i| i.number)) else { return };
        let body = text_of(e, cx).trim().to_string();
        if !body.is_empty() {
            self.confirm = Some(IssueWrite::Comment { number, body });
            cx.notify();
        }
    }

    pub(super) fn open_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.issue() else { return };
        let name = branch_name(&settings::issue_branch(), i.number, &i.title, self.me.as_deref().unwrap_or_default());
        let branch = field(&name, cx);
        window.focus(&branch.read(cx).focus_handle(cx));
        self.start = Some(StartBar { branch });
        self.confirm = None;
        cx.notify();
    }

    fn submit_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(s), Some(issue)) = (&self.start, self.issue().cloned()) else { return };
        let branch = text_of(&s.branch, cx).trim().to_string();
        if branch.is_empty() {
            return;
        }
        self.start = None;
        window.focus(&self.focus);
        cx.emit(HubEvent::StartWork { issue, branch });
        cx.notify();
    }

    /// Escape or Cancel: back from the question to the text, then to the list.
    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirm.take().is_none() {
            (self.form, self.comment, self.start) = (None, None, None);
        }
        window.focus(&self.focus);
        cx.notify();
    }

    /// A key in one of the fields; false when it is not one of theirs.
    pub(super) fn write_key(&mut self, k: &str, mods: &Modifiers, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let on = |e: Option<&Entity<Editor>>| e.is_some_and(|e| is_focused(e, window, cx));
        let in_title = on(self.form.as_ref().map(|f| &f.title));
        let in_body = on(self.form.as_ref().map(|f| &f.body));
        let in_comment = on(self.comment.as_ref());
        let in_start = on(self.start.as_ref().map(|s| &s.branch));
        if !(in_title || in_body || in_comment || in_start) {
            return false;
        }
        let plain = !mods.control && !mods.alt && !mods.platform;
        match k {
            "enter" if mods.control && in_comment => self.submit_comment(cx),
            "enter" if mods.control && !in_start => self.submit_new(cx),
            "enter" if in_start => self.submit_start(window, cx),
            "enter" | "tab" if plain && in_title => {
                if let Some(f) = &self.form {
                    window.focus(&f.body.read(cx).focus_handle(cx));
                    cx.notify();
                }
            }
            "tab" if mods.shift && in_body => {
                if let Some(f) = &self.form {
                    window.focus(&f.title.read(cx).focus_handle(cx));
                    cx.notify();
                }
            }
            "escape" if plain => self.leave(window, cx),
            _ => return false,
        }
        true
    }

    /// Yes to the question: only here something is sent.
    fn send(&mut self, cx: &mut Context<Self>) {
        let (Some(service), Some(write)) = (self.service.clone(), self.confirm.clone()) else { return };
        if std::mem::replace(&mut self.sending, true) {
            return;
        }
        let sent = write.clone();
        let task = cx.background_executor().spawn(async move { service.write(&sent) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |t, cx| {
                t.sending = false;
                t.confirm = None;
                match res {
                    Ok(url) => {
                        match &write {
                            IssueWrite::Create { .. } => {
                                t.form = None;
                                // The address ends with the number.
                                if let Some(n) = url.rsplit('/').next().and_then(|n| n.parse().ok()) {
                                    t.show(n, cx);
                                }
                            }
                            IssueWrite::Comment { .. } => t.comment = None,
                            _ => {}
                        }
                        cx.emit(HubEvent::Toast(write.done(), false));
                        t.refresh(cx);
                    }
                    // What was typed stays for another try.
                    Err(e) => cx.emit(HubEvent::Toast(e.text, true)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_question(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let w = self.confirm.as_ref()?;
        let on = !self.sending;
        let label = if self.sending { tr("Sending…") } else { tr("Send") };
        Some(
            bar()
                .child(div().flex_1().min_w_0().one_line().text_color(Theme::text()).child(w.question()))
                .child(ui_kit::button("issue-send", label, on, true).h(ui_px(26.)).when(on, |d| d.on_click(cx.listener(|t, _, _, cx| t.send(cx)))))
                .child(ui_kit::button("issue-no", tr("Not Now"), on, false).h(ui_px(26.)).when(on, |d| {
                    d.on_click(cx.listener(|t, _, _, cx| {
                        t.confirm = None;
                        cx.notify();
                    }))
                }))
                .into_any_element(),
        )
    }

    pub(super) fn render_start(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let s = self.start.as_ref()?;
        Some(
            bar()
                .child(div().flex_none().text_color(Theme::text_muted()).child(tr("Branch")))
                .child(ui_kit::editor_field(&s.branch, "", is_focused(&s.branch, window, cx), false, 26., cx).flex_1())
                .child(
                    ui_kit::button("start-go", tr("Start"), true, true)
                        .h(ui_px(26.))
                        .tooltip(tip(tr("Creates the branch and remembers the open files, so that Open Task brings them back. Nothing is sent")))
                        .on_click(cx.listener(|t, _, w, cx| t.submit_start(w, cx))),
                )
                .child(ui_kit::button("start-no", tr("Cancel"), true, false).h(ui_px(26.)).on_click(cx.listener(|t, _, w, cx| t.leave(w, cx))))
                .into_any_element(),
        )
    }

    pub(super) fn render_comment(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let e = self.comment.as_ref()?;
        Some(
            div()
                .flex_none()
                .p(px(10.))
                .flex()
                .gap(px(8.))
                .border_t_1()
                .border_color(Theme::divider())
                .child(ui_kit::editor_field(e, tr("Comment (Markdown)"), is_focused(e, window, cx), false, 78., cx).flex_1())
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            ui_kit::button("comment-go", tr("Post…"), true, true)
                                .h(ui_px(26.))
                                .tooltip(tip(tr("Ctrl+Enter")))
                                .on_click(cx.listener(|t, _, _, cx| t.submit_comment(cx))),
                        )
                        .child(ui_kit::button("comment-no", tr("Cancel"), true, false).h(ui_px(26.)).on_click(cx.listener(|t, _, w, cx| t.leave(w, cx)))),
                )
                .into_any_element(),
        )
    }

    fn form_label_items(&self) -> Vec<MenuItem> {
        let on = |l: &str| self.form.as_ref().is_some_and(|f| f.labels.iter().any(|x| x == l));
        if self.labels.is_empty() {
            return vec![MenuItem::new(tr("No labels"), false, IssueCmd::Label(None))];
        }
        self.labels.iter().map(|l| MenuItem::choice(&l.name, on(&l.name), IssueCmd::FormLabel(l.name.clone()))).collect()
    }

    pub(super) fn render_new(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(f) = &self.form else { return div().into_any_element() };
        let chosen = self.labels.iter().filter(|l| f.labels.contains(&l.name)).map(label_chip);
        div()
            .id("issue-form")
            .flex_1()
            .min_w_0()
            .h_full()
            .px(px(12.))
            .py(px(8.))
            .flex()
            .flex_col()
            .gap(px(7.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_none()
                            .text_size(ui_px(14.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(Theme::text())
                            .child(tr("New Issue")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .one_line()
                            .text_size(ui_px(12.))
                            .text_color(Theme::text_dim())
                            .child(trf("{key} asks before it is sent", &[("key", "Ctrl+Enter")])),
                    )
                    .child(ui_kit::button("new-go", tr("Create…"), true, true).h(ui_px(24.)).on_click(cx.listener(|t, _, _, cx| t.submit_new(cx))))
                    .child(ui_kit::button("new-no", tr("Cancel"), true, false).h(ui_px(24.)).on_click(cx.listener(|t, _, w, cx| t.leave(w, cx)))),
            )
            .child(ui_kit::editor_field(&f.title, tr("Title"), is_focused(&f.title, window, cx), false, CONTROL_H, cx))
            .child(
                // The body takes the height that is left.
                div()
                    .flex_1()
                    .min_h(ui_px(60.))
                    .rounded(px(5.))
                    .border_1()
                    .border_color(if is_focused(&f.body, window, cx) { Theme::focus_ring() } else { Theme::divider() })
                    .overflow_hidden()
                    .child(f.body.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        ui_kit::button("new-labels", tr("Labels"), true, false)
                            .h(ui_px(22.))
                            .on_click(cx.listener(|t, e: &ClickEvent, _, cx| cx.emit(HubEvent::Menu { at: e.position(), items: t.form_label_items() }))),
                    )
                    .children(chosen),
            )
            .into_any_element()
    }
}

fn bar() -> gpui::Div {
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
}
