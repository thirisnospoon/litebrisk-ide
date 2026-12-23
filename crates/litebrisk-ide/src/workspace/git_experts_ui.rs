//! Git › Who Knows This…: whose the present text of a file, a folder or the selected lines is,
//! who worked on it lately, and when each of them touched it last. Only the local history is
//! read (`git::Repo::experts`); addresses are shown in part, and only where two people have one
//! name.

use super::git_flow_ui::FlowDialog;
use super::git_merge_ui::{button, dialog_frame};
use super::Workspace;
use crate::editor::Editor;
use crate::theme::{ui_px, Theme};
use crate::ui_kit::OneLine as _;
use git::{Experts, Subject};
use gpui::prelude::*;
use gpui::{div, px, Context, Entity, ScrollHandle};
use i18n::{tr, trf};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// What counts as lately.
const RECENT_DAYS: i64 = 365;
/// People listed; the rest have a word or two in the file.
const SHOWN: usize = 50;

pub(super) struct ExpertsDialog {
    title: String,
    /// `None` while the history is read.
    found: Option<Result<Experts, String>>,
    cancel: Arc<AtomicBool>,
    scroll: ScrollHandle,
}

impl Drop for ExpertsDialog {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Workspace {
    /// The action: the selected lines of the open file, else the file.
    pub(super) fn who_knows_action(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = self.active_editor().cloned() else {
            return self.show_toast(tr("Open a file to see who knows it").into(), false, cx);
        };
        let Some(path) = ed.read(cx).path.clone() else { return };
        let lines = Self::selected_lines(&ed, cx);
        self.who_knows(&path, lines.map(|l| (ed, l)), cx);
    }

    /// `lines`: only these of the editor, counted from 1.
    pub(super) fn who_knows(&mut self, path: &Path, lines: Option<(Entity<Editor>, (usize, usize))>, cx: &mut Context<Self>) {
        let Some(repo) = self.git(cx).map(|g| g.repo.clone()) else { return };
        let folder = path.is_dir();
        let rel = match repo.rel(path) {
            Some(rel) => rel,
            None if folder => String::new(),
            None => return self.show_toast(tr("The file is not in the project's Git repository").into(), true, cx),
        };
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let (subject, title) = match lines {
            Some((ed, (from, to))) => {
                let text = ed.read(cx).text_string();
                let title = trf("Who Knows Lines {from}–{to} of {file}", &[("from", &from.to_string()), ("to", &to.to_string()), ("file", &name)]);
                (Subject::Lines { path: rel, range: from..=to, text }, title)
            }
            None if folder => (Subject::Folder(rel), trf("Who Knows {file}", &[("file", &name)])),
            None => (Subject::File(rel), trf("Who Knows {file}", &[("file", &name)])),
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.popup = None;
        self.flow.dialog = Some(FlowDialog::Experts(ExpertsDialog { title, found: None, cancel: cancel.clone(), scroll: ScrollHandle::new() }));
        let since = update::now() as i64 - RECENT_DAYS * 24 * 60 * 60;
        let stop = cancel.clone();
        let task = cx.background_executor().spawn(async move { repo.experts(&subject, since, &stop) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(FlowDialog::Experts(d)) = this.flow.dialog.as_mut() {
                    // Another file asked about meanwhile.
                    if Arc::ptr_eq(&d.cancel, &cancel) {
                        d.found = Some(res.map_err(|e| e.to_string()));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_experts(&self, d: &ExpertsDialog, cx: &mut Context<Self>) -> gpui::AnyElement {
        let note = |t: String| div().py(px(8.)).text_color(Theme::text_muted()).child(t).into_any_element();
        let small = |t: String| div().text_size(ui_px(12.)).text_color(Theme::text_muted()).child(t);
        let body = match &d.found {
            None => note(tr("Reading the history…").into()),
            Some(Err(e)) => div().py(px(8.)).text_color(Theme::error()).child(e.clone()).into_any_element(),
            Some(Ok(x)) if x.people.is_empty() => note(tr("Nobody yet: this is in no commit").into()),
            Some(Ok(x)) => {
                let cell = |w: f32| div().w(ui_px(w)).flex_shrink_0().one_line();
                let bar = |share: u32| {
                    div()
                        .w(ui_px(70.))
                        .h(ui_px(6.))
                        .rounded(px(3.))
                        .bg(Theme::divider())
                        .child(div().h_full().w(gpui::relative(share as f32 / 100.)).rounded(px(3.)).bg(Theme::accent()))
                };
                let head = div()
                    .px(px(8.))
                    .pb(px(4.))
                    .flex()
                    .gap(px(10.))
                    .text_size(ui_px(12.))
                    .text_color(Theme::text_dim())
                    .child(div().flex_1().child(tr("Name")))
                    .child(cell(130.).child(tr("Present text")))
                    .child(cell(130.).child(tr("Commits in a year")))
                    .child(cell(110.).child(tr("Last touched")));
                let rows = x.people.iter().take(SHOWN).enumerate().map(|(i, p)| {
                    let (text, recent) = x.shares(p);
                    let twin = x.people.iter().filter(|o| o.name == p.name).count() > 1;
                    let share = |n: u32, count: usize| {
                        cell(130.).flex().items_center().gap(px(8.)).child(bar(n)).child(if n == 0 && count > 0 { "<1%".to_string() } else { format!("{n}%") })
                    };
                    div()
                        .id(("expert", i))
                        .px(px(8.))
                        .h(ui_px(28.))
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .gap(px(10.))
                        .rounded(px(4.))
                        .hover(|s| s.bg(Theme::hover_row()))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .gap(px(8.))
                                .child(div().min_w_0().one_line().child(p.name.clone()))
                                .when(twin, |d| d.child(small(p.masked_email()))),
                        )
                        .child(share(text, p.lines))
                        .child(share(recent, p.recent))
                        .child(cell(110.).text_color(Theme::text_muted()).child(crate::ago::ago(p.last)))
                });
                let more = x.people.len().saturating_sub(SHOWN);
                div()
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .child(head)
                    .child(div().id("experts-list").max_h(ui_px(310.)).overflow_y_scroll().track_scroll(&d.scroll).flex().flex_col().children(rows))
                    .when(more > 0, |b| b.child(small(trf("and {n} more", &[("n", &more.to_string())])).pt(px(4.))))
                    .when(x.read < x.files, |b| {
                        b.child(small(trf("The text of the {n} longest of {all} files was read", &[("n", &x.read.to_string()), ("all", &x.files.to_string())])).pt(px(6.)))
                    })
                    .when(x.uncommitted > 0, |b| b.child(small(trf("Lines not committed yet: {n}", &[("n", &x.uncommitted.to_string())])).pt(px(6.))))
                    .into_any_element()
            }
        };
        let running = d.found.is_none();
        dialog_frame("experts-dialog", 720., &d.title)
            .child(body)
            .child(
                div()
                    .pt(px(12.))
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(ui_px(11.))
                            .text_color(Theme::text_dim())
                            .child(tr("From the local history only. A .mailmap file joins the addresses of one person.")),
                    )
                    .child(button("experts-close", if running { tr("Cancel") } else { tr("Close") }, false).on_click(cx.listener(|this, _, w, cx| this.close_flow(w, cx)))),
            )
            .into_any_element()
    }

    #[cfg(feature = "smoke")]
    pub(super) fn experts_smoke(&self) -> Option<Result<Experts, String>> {
        match &self.flow.dialog {
            Some(FlowDialog::Experts(d)) => d.found.clone(),
            _ => None,
        }
    }
}
