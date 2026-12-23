//! Run › Share Error…: the last error of the Run window as a Markdown message ([`run::share`])
//! in a field to look through and edit. It leaves the window only by Copy: nothing is sent.

use super::git_merge_ui::dialog_frame;
use super::run_notes_ui::{local_trace, project_source};
use super::Workspace;
use crate::editor::{secrets, Editor};
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{div, px, AnyElement, ClipboardItem, Context, Entity, Focusable, KeyDownEvent, Window};
use i18n::tr;
use std::path::Path;

pub(super) struct ShareDialog {
    pub(super) message: Entity<Editor>,
}

impl Workspace {
    pub(super) fn share_error(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(source) = self.runs.panel.as_ref().and_then(|p| p.read(cx).error_source(None)) else {
            return self.show_toast(tr("The Run window shows no error to share").into(), false, cx);
        };
        let python = self.run_python(&source.cfg, &source.cmd, cx);
        // Of a Python on another machine only the traceback is known.
        let python = python.filter(|p| p.remote.is_none()).map(|p| p.path);
        let version = python.as_ref().map(|p| self.env.read(cx).lookup(p).version);
        let root = self.root.clone();
        let (trace, cwd) = (local_trace(&source), source.cmd.cwd);
        let task = cx.background_executor().spawn(async move {
            let read = |p: &Path| project_source(&root, p);
            // Always hidden here, even where the editor shows them.
            let mask = |line: &str, path: Option<&Path>, pem: bool| secrets::masked(line, path, pem);
            let home = platform::dirs::home();
            run::share::message(&run::share::Input {
                trace: &trace,
                root: &root,
                cwd: &cwd,
                home: home.as_deref(),
                read: &read,
                mask: &mask,
                python: version.as_deref(),
                dists: &python.and_then(|p| run::env::installed::dists(&p)).unwrap_or_default(),
                system: &platform::os::description(),
            })
        });
        cx.spawn_in(window, async move |this, cx| {
            let text = task.await;
            let _ = this.update_in(cx, |this, window, cx| this.show_share_error(&text, window, cx));
        })
        .detach();
    }

    fn show_share_error(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let message = cx.new(|cx| {
            let mut e = Editor::scratch(text, cx);
            e.buffer.auto_pairs = false;
            e
        });
        window.focus(&message.read(cx).focus_handle(cx));
        self.share_dialog = Some(ShareDialog { message });
        cx.notify();
    }

    fn close_share_error(&mut self, copy: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.share_dialog.take() else { return };
        if copy {
            cx.write_to_clipboard(ClipboardItem::new_string(d.message.read(cx).text_string()));
            self.status = tr("Copied the error to the clipboard").into();
        }
        self.focus_editor(window, cx);
        cx.notify();
    }

    /// Keys while the dialog is open; the rest go to the message.
    pub(super) fn share_error_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.share_dialog.as_ref() else { return false };
        let k = &e.keystroke;
        match k.key.as_str() {
            "escape" => self.close_share_error(false, window, cx),
            "enter" if k.modifiers.secondary() => self.close_share_error(true, window, cx),
            _ => return !d.message.read(cx).focus_handle(cx).is_focused(window),
        }
        true
    }

    pub(super) fn render_share_error(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let d = self.share_dialog.as_ref()?;
        let body = dialog_frame("share-error", 760., tr("Share Error"))
            .child(
                div()
                    .h(ui_px(400.))
                    .min_h(ui_px(80.))
                    .relative()
                    .border_1()
                    .border_color(Theme::divider())
                    .rounded(px(ui_kit::RADIUS))
                    .overflow_hidden()
                    .child(d.message.clone()),
            )
            .child(
                div()
                    .pt(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .one_line()
                            .text_size(ui_px(11.5))
                            .text_color(Theme::text_dim())
                            .child(tr("Look it through before you share it: only secrets that are recognized are hidden")),
                    )
                    .child(ui_kit::button("share-close", tr("Close"), true, false).on_click(cx.listener(|this, _, w, cx| this.close_share_error(false, w, cx))))
                    .child(ui_kit::button("share-copy", tr("Copy"), true, true).on_click(cx.listener(|this, _, w, cx| this.close_share_error(true, w, cx)))),
            );
        Some(div().absolute().top_0().left_0().size_full().flex().justify_center().items_start().pt(px(24.)).occlude().child(body).into_any_element())
    }
}
