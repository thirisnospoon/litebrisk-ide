//! Draft Description in the New Pull Request form: a description from the branch's commits, its
//! files, the issues they name and the repository's template (`git::Repo::describe_request`).
//! It fills an empty field, or one that still holds what was filled in; typed text stays.

use super::{text_of, PrEvent, PrModel};
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use gpui::prelude::*;
use gpui::{div, px, Context};
use i18n::{tr, trf};
use std::sync::atomic::AtomicBool;

impl PrModel {
    /// Whether the description is empty or as it was filled in.
    fn description_is_ours(&self, cx: &gpui::App) -> bool {
        self.create.as_ref().is_some_and(|f| {
            let text = text_of(&f.body, cx);
            text.trim().is_empty() || text.trim() == f.filled.trim()
        })
    }

    pub(super) fn draft_description(&mut self, cx: &mut Context<Self>) {
        if !self.description_is_ours(cx) {
            return;
        }
        let service = self.service;
        let remote = self.found.as_ref().map_or_else(|| "origin".to_string(), |f| f.remote.clone());
        let Some(f) = self.create.as_mut().filter(|f| !f.drafting) else { return };
        f.drafting = true;
        let (base, form, root) = (text_of(&f.base, cx).trim().to_string(), f.body.clone(), self.root.clone());
        let task = cx.background_executor().spawn(async move {
            let repo = git::Repo::discover(&root).ok_or_else(|| tr("The project is not a Git repository").to_string())?;
            repo.describe_request(&remote, &base, service, &AtomicBool::new(false)).map_err(|e| e.to_string())
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |t, cx| {
                // Another form by now, or words typed while the history was read.
                let same = t.create.as_ref().is_some_and(|f| f.body == form);
                let ours = t.description_is_ours(cx);
                let Some(f) = t.create.as_mut().filter(|_| same) else { return };
                f.drafting = false;
                match res {
                    Ok(d) if ours => {
                        f.filled = d.text.clone();
                        form.update(cx, |e, cx| e.replace_all_text(&d.text, cx));
                    }
                    Ok(_) => {}
                    Err(e) => cx.emit(PrEvent::Toast(trf("Cannot draft a description: {error}", &[("error", &e)]), true)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The line over the description.
    pub(super) fn render_describe(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let drafting = self.create.as_ref().is_some_and(|f| f.drafting);
        let ours = self.description_is_ours(cx);
        let can = ours && !drafting;
        let tip = tr("From the commits, the changed files, the issues they name and the repository's template");
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().text_size(ui_px(12.5)).text_color(Theme::text_muted()).child(tr("Description")))
            .child(
                ui_kit::button("pr-describe", if drafting { tr("Reading the commits…") } else { tr("Draft Description") }, can, false)
                    .h(ui_px(22.))
                    .tooltip(move |_, cx| cx.new(|_| crate::workspace::Tip(tip.into())).into())
                    .when(can, |d| d.on_click(cx.listener(|t, _, _, cx| t.draft_description(cx)))),
            )
            .when(!ours, |d| d.child(div().flex_1().min_w_0().text_size(ui_px(12.)).text_color(Theme::text_dim()).child(tr("Your text stays: empty the field to draft it"))))
            .into_any_element()
    }
}

#[cfg(feature = "smoke")]
impl crate::workspace::Workspace {
    /// The description in the form, and whether one is being drafted.
    pub(in crate::workspace) fn describe_smoke(&self, cx: &gpui::App) -> Option<(String, bool)> {
        let m = self.pulls.model.as_ref()?.read(cx);
        m.create.as_ref().map(|f| (text_of(&f.body, cx), f.drafting))
    }

    /// Presses the button, after `typed` went into the field.
    pub(in crate::workspace) fn describe_smoke_press(&mut self, typed: Option<&str>, cx: &mut Context<Self>) {
        let Some(m) = self.pulls.model.clone() else { return };
        m.update(cx, |m, cx| {
            if let (Some(f), Some(t)) = (&m.create, typed) {
                f.body.clone().update(cx, |e, cx| e.replace_all_text(t, cx));
            }
            m.draft_description(cx);
        });
    }
}
