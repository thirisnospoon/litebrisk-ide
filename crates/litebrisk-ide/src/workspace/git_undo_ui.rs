//! Git › Undo Git Action…: the last actions in plain words, each with what undoing it does.
//! Uncommitted changes are never lost (see `git::Repo::undo`), nothing is pushed, and commits
//! that are on a remote already are asked about first.

use super::git_flow_ui::{small_button, FlowDialog};
use super::git_merge_ui::{button, dialog_frame};
use super::Workspace;
use crate::theme::{ui_px, Theme};
use crate::ui_kit::OneLine as _;
use git::{ActionKind, GitAction};
use gpui::prelude::*;
use gpui::{div, px, Context, ScrollHandle, Window};
use i18n::{mark, tr, trf};

#[derive(Default)]
pub(super) struct UndoDialog {
    /// `None` while the list is read.
    pub actions: Option<Vec<GitAction>>,
    selected: usize,
    /// An action whose commits are pushed, and how many are: asked about.
    pub confirm: Option<(GitAction, usize)>,
    scroll: ScrollHandle,
}

impl Workspace {
    pub(super) fn open_undo(&mut self, cx: &mut Context<Self>) {
        self.show_undo_list(None, cx);
    }

    fn show_undo_list(&mut self, confirm: Option<(GitAction, usize)>, cx: &mut Context<Self>) {
        let Some(repo) = self.git(cx).map(|g| g.repo.clone()) else { return };
        self.popup = None;
        self.flow.dialog = Some(FlowDialog::Undo(UndoDialog { confirm, ..Default::default() }));
        let task = cx.background_executor().spawn(async move { repo.actions() });
        cx.spawn(async move |this, cx| {
            let actions = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(FlowDialog::Undo(d)) = &mut this.flow.dialog {
                    d.selected = actions.iter().position(|a| a.old.is_some()).unwrap_or(0);
                    d.actions = Some(actions);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Undoes `a`, asking first if some of its commits are pushed.
    pub(super) fn undo_git_action(&mut self, a: GitAction, cx: &mut Context<Self>) {
        let Some(repo) = self.git(cx).map(|g| g.repo.clone()) else { return };
        let check = a.clone();
        let task = cx.background_executor().spawn(async move { repo.undo_check(&check).pushed });
        cx.spawn(async move |this, cx| {
            let pushed = task.await;
            let _ = this.update(cx, |this, cx| {
                if pushed == 0 {
                    return this.undo_now(a, cx);
                }
                match &mut this.flow.dialog {
                    Some(FlowDialog::Undo(d)) => d.confirm = Some((a, pushed)),
                    _ => this.show_undo_list(Some((a, pushed)), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn undo_now(&mut self, a: GitAction, cx: &mut Context<Self>) {
        if matches!(self.flow.dialog, Some(FlowDialog::Undo(_))) {
            self.flow.dialog = None;
        }
        self.save_all(cx);
        let job = move |r: &git::Repo| {
            // A commit's message goes back to the Commit window with its changes.
            let message = if a.kind == ActionKind::Commit && a.newer == 0 { r.commit_message(&a.new).ok() } else { None };
            (r.undo(&a), message)
        };
        let done = |this: &mut Self, ok: bool, message: Option<String>, cx: &mut Context<Self>| {
            if let Some(m) = message.filter(|_| ok) {
                this.put_message(&m, true, cx);
            }
        };
        self.git_op_with(tr("Undo"), job, done, cx);
    }

    fn undo_selected(&mut self, cx: &mut Context<Self>) {
        let Some(FlowDialog::Undo(d)) = &self.flow.dialog else { return };
        if let Some((a, _)) = d.confirm.clone() {
            return self.undo_now(a, cx);
        }
        if let Some(a) = d.actions.as_ref().and_then(|v| v.get(d.selected)).filter(|a| a.old.is_some()).cloned() {
            self.undo_git_action(a, cx);
        }
    }

    pub(super) fn undo_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(FlowDialog::Undo(d)) = &mut self.flow.dialog else { return false };
        let last = d.actions.as_ref().map_or(0, |v| v.len().saturating_sub(1));
        match key {
            "escape" if d.confirm.is_some() => d.confirm = None,
            "escape" => self.close_flow(window, cx),
            "enter" => self.undo_selected(cx),
            "up" | "down" if d.confirm.is_none() => {
                d.selected = if key == "up" { d.selected.saturating_sub(1) } else { (d.selected + 1).min(last) };
                d.scroll.scroll_to_item(d.selected);
            }
            _ => {}
        }
        true
    }

    pub(super) fn render_undo(&self, d: &UndoDialog, cx: &mut Context<Self>) -> gpui::AnyElement {
        let frame = dialog_frame("undo-dialog", 680., tr("Undo Git Action"));
        if let Some((a, pushed)) = &d.confirm {
            let text = if *pushed == 1 {
                tr("One of its commits is on the remote already.").to_string()
            } else {
                trf("{n} of its commits are on the remote already.", &[("n", &pushed.to_string())])
            };
            return frame
                .child(div().child(a.title()))
                .child(div().pt(px(4.)).text_color(Theme::text_muted()).children(a.effect()))
                .child(
                    div()
                        .pt(px(10.))
                        .child(format!("{text} {}", tr("Only your local branch changes: they stay there, and the next Update Project brings them back. To take back a pushed commit for everyone, use Revert Commit in the log."))),
                )
                .child(
                    div()
                        .pt(px(14.))
                        .flex()
                        .justify_end()
                        .gap(px(8.))
                        .child(button("undo-confirm", tr("Undo Locally"), true).on_click(cx.listener(|this, _, _, cx| this.undo_selected(cx))))
                        .child(button("undo-back", tr("Cancel"), false).on_click(cx.listener(|this, _, _, cx| {
                            if let Some(FlowDialog::Undo(d)) = &mut this.flow.dialog {
                                d.confirm = None;
                            }
                            cx.notify();
                        }))),
                )
                .into_any_element();
        }
        let note = |t: &'static str| div().p(px(8.)).text_color(Theme::text_muted()).child(tr(t)).into_any_element();
        let list = match &d.actions {
            None => note(mark("Loading…")),
            Some(v) if v.is_empty() => note(mark("Nothing was done in this repository yet")),
            Some(v) => div()
                .id("undo-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&d.scroll)
                .children(v.iter().enumerate().map(|(i, a)| {
                    let on = i == d.selected;
                    let effect = a.effect();
                    let can = effect.is_some();
                    div()
                        .id(("undo-row", i))
                        .w_full()
                        .px(px(8.))
                        .py(px(5.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .rounded(px(4.))
                        .when(on, |x| x.bg(Theme::selection_row()))
                        .when(!on, |x| x.hover(|s| s.bg(Theme::hover_row())))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(div().one_line().child(a.title()))
                                .child(
                                    div()
                                        .text_size(ui_px(12.))
                                        .text_color(Theme::text_muted())
                                        .child(effect.unwrap_or_else(|| tr("The first commit: it can't be undone").into())),
                                ),
                        )
                        .child(div().flex_shrink_0().text_size(ui_px(12.)).text_color(Theme::text_dim()).child(crate::ago::ago(a.time)))
                        .when(can, |x| {
                            let a = a.clone();
                            x.child(small_button(("undo-do", i), tr("Undo"), false).on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.undo_git_action(a.clone(), cx)
                            })))
                        })
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                if let Some(FlowDialog::Undo(d)) = &mut this.flow.dialog {
                                    d.selected = i;
                                }
                                cx.notify();
                            }),
                        )
                }))
                .into_any_element(),
        };
        frame
            .child(div().pb(px(8.)).text_color(Theme::text_muted()).child(tr("The last actions on this branch, the newest first. Uncommitted changes stay, and nothing is pushed.")))
            .child(div().flex().flex_col().min_h(ui_px(60.)).max_h(ui_px(360.)).child(list))
            .child(
                div()
                    .pt(px(12.))
                    .flex()
                    .items_center()
                    .child(div().flex_1().text_size(ui_px(11.)).text_color(Theme::text_dim()).child(tr("↑↓ select · Enter undo · Esc close")))
                    .child(button("undo-close", tr("Close"), false).on_click(cx.listener(|this, _, w, cx| this.close_flow(w, cx)))),
            )
            .into_any_element()
    }
}
