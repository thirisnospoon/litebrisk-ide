//! Forgotten Work: old branches, stashes, commits that are on no remote, left-over worktrees
//! and copies of pull requests, and what was not finished (`git::Repo::leftovers`). Quiet: a
//! row of the Branches popup and one line of the "Where you left off" card lead here, nothing
//! comes up by itself. Deleting asks, names what would be lost, and Undo Git Action brings
//! branches and stashes back.

use super::git_flow_ui::{small_button, FlowDialog};
use super::git_merge_ui::{button, dialog_frame};
use super::Workspace;
use crate::theme::{ui_px, Theme};
use crate::ui_kit::OneLine as _;
use git::{Leftovers, OldBranch, Repo, ReviewCopy, StashEntry};
use gpui::prelude::*;
use gpui::{div, px, Context, ScrollHandle, Window};
use i18n::{mark, tr, trf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Commits named before a branch with them is deleted.
const NAMED: usize = 6;

#[derive(Clone, Default)]
pub(crate) struct Forgotten {
    pub found: Leftovers,
    pub copies: Vec<ReviewCopy>,
}

impl Forgotten {
    pub fn read(repo: &Repo, cancel: &AtomicBool) -> git::Result<Self> {
        let mut found = repo.leftovers(update::now() as i64, cancel)?;
        let copies = repo.review_copies();
        // A copy of a request is told apart from other worktrees.
        found.worktrees.retain(|w| !copies.iter().any(|c| platform::fs::same_path(&c.path, &w.path)));
        Ok(Self { found, copies })
    }

    pub fn count(&self) -> usize {
        self.found.count() + self.copies.len()
    }

    /// "3 old branches, 1 stash"
    pub fn words(&self) -> String {
        let f = &self.found;
        let part = |n: usize, one: &'static str, many: &str| match n {
            0 => None,
            1 => Some(tr(one).to_string()),
            n => Some(trf(many, &[("n", &n.to_string())])),
        };
        [
            part(usize::from(f.operation.is_some() || f.rebase.is_some()), mark("1 operation not finished"), ""),
            part(f.unpushed.len(), mark("1 branch not pushed"), mark("{n} branches not pushed")),
            part(f.branches.len(), mark("1 old branch"), mark("{n} old branches")),
            part(f.stashes.len(), mark("1 old stash"), mark("{n} old stashes")),
            part(f.worktrees.len() + self.copies.len(), mark("1 worktree"), mark("{n} worktrees")),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(", ")
    }
}

#[derive(Clone)]
enum Clean {
    /// With the commits that go with it, the newest first.
    Branch(OldBranch, Vec<String>),
    Merged(Vec<OldBranch>),
    Stash(StashEntry, Vec<String>),
}

pub(super) struct LeftoversDialog {
    /// `None` while the repository is read.
    found: Option<Result<Forgotten, String>>,
    confirm: Option<Clean>,
    cancel: Arc<AtomicBool>,
    scroll: ScrollHandle,
}

impl Drop for LeftoversDialog {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// What the Branches popup says, kept while the branches are the same.
#[derive(Default)]
pub(super) struct LeftoversNote {
    /// The refs and the day it is of.
    of: Option<(u64, u64)>,
    pub words: String,
}

impl Workspace {
    fn leftovers_dialog(&mut self) -> Option<&mut LeftoversDialog> {
        match &mut self.flow.dialog {
            Some(FlowDialog::Leftovers(d)) => Some(d),
            _ => None,
        }
    }

    pub(super) fn open_leftovers(&mut self, cx: &mut Context<Self>) {
        let Some(repo) = self.git(cx).map(|g| g.repo.clone()) else { return };
        let cancel = Arc::new(AtomicBool::new(false));
        self.popup = None;
        self.flow.dialog = Some(FlowDialog::Leftovers(LeftoversDialog { found: None, confirm: None, cancel: cancel.clone(), scroll: ScrollHandle::new() }));
        let stop = cancel.clone();
        let task = cx.background_executor().spawn(async move { Forgotten::read(&repo, &stop) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(d) = this.leftovers_dialog().filter(|d| Arc::ptr_eq(&d.cancel, &cancel)) {
                    d.found = Some(res.map_err(|e| e.to_string()));
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// The Branches popup is open: works out its row about forgotten work, unless the refs are
    /// those it was worked out for.
    pub(super) fn note_leftovers(&mut self, cx: &mut Context<Self>) {
        let Some(repo) = self.git(cx).map(|g| g.repo.clone()) else { return };
        let before = self.flow.leftovers.of;
        let task = cx.background_executor().spawn(async move {
            let of = (repo.refs_stamp()?, update::now() / (24 * 60 * 60));
            if before == Some(of) {
                return None;
            }
            // Not shown is not an error here: the dialog says what is wrong.
            Forgotten::read(&repo, &AtomicBool::new(false)).ok().map(|f| (of, f.words()))
        });
        cx.spawn(async move |this, cx| {
            let Some((of, words)) = task.await else { return };
            let _ = this.update(cx, |this, cx| {
                this.flow.leftovers = LeftoversNote { of: Some(of), words };
                this.refresh_popup_in(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Asks before `what` goes, with what would be lost.
    fn leftovers_ask(&mut self, what: Clean, cx: &mut Context<Self>) {
        let Some(repo) = self.git(cx).map(|g| g.repo.clone()) else { return };
        let task = cx.background_executor().spawn(async move {
            Ok::<_, git::GitError>(match what {
                Clean::Branch(b, _) => {
                    let lost = repo.commits_only_on(&b.name, NAMED)?;
                    Clean::Branch(OldBranch { only_here: repo.only_on_branch(&b.name)?, ..b }, lost)
                }
                Clean::Stash(s, _) => {
                    let files = repo.stash_files(&s.hash)?.into_iter().map(|f| f.path).collect();
                    Clean::Stash(s, files)
                }
                merged => merged,
            })
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok(what) => {
                        if let Some(d) = this.leftovers_dialog() {
                            d.confirm = Some(what);
                        }
                    }
                    Err(e) => this.show_toast(trf("Cannot tell what would be lost: {error}", &[("error", &e.to_string())]), true, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn leftovers_clean(&mut self, cx: &mut Context<Self>) {
        let Some(what) = self.leftovers_dialog().and_then(|d| d.confirm.take()) else { return };
        let job = move |r: &Repo| (clean(r, &what), ());
        self.git_op_with(tr("Clean Up"), job, |this, _, _, cx| {
            if this.leftovers_dialog().is_some() {
                this.open_leftovers(cx);
            }
        }, cx);
    }

    pub(super) fn leftovers_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.leftovers_dialog() else { return false };
        match key {
            "escape" if d.confirm.is_some() => d.confirm = None,
            "escape" => self.close_flow(window, cx),
            // Deleting takes a click.
            _ => {}
        }
        true
    }

    pub(super) fn render_leftovers(&self, d: &LeftoversDialog, cx: &mut Context<Self>) -> gpui::AnyElement {
        let frame = dialog_frame("leftovers-dialog", 740., tr("Forgotten Work"));
        if let Some(what) = &d.confirm {
            return self.render_clean(frame, what, cx);
        }
        let note = |t: String| div().py(px(8.)).text_color(Theme::text_muted()).child(t).into_any_element();
        let body = match &d.found {
            None => note(tr("Looking through the repository…").into()),
            Some(Err(e)) => div().py(px(8.)).text_color(Theme::error()).child(e.clone()).into_any_element(),
            Some(Ok(f)) if f.count() == 0 => note(tr("Nothing is forgotten here: no old branches or stashes, and nothing unfinished").into()),
            Some(Ok(f)) => div()
                .id("leftovers-list")
                .max_h(ui_px(400.))
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&d.scroll)
                .flex()
                .flex_col()
                .children(self.leftover_rows(f, cx))
                .into_any_element(),
        };
        frame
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
                            .child(tr("Old: merged branches after a week, others after two months, stashes after two weeks.")),
                    )
                    .child(button("leftovers-close", tr("Close"), false).on_click(cx.listener(|this, _, w, cx| this.close_flow(w, cx)))),
            )
            .into_any_element()
    }

    fn leftover_rows(&self, f: &Forgotten, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let x = &f.found;
        let mut v: Vec<gpui::AnyElement> = Vec::new();
        let heading = |t: &'static str| div().px(px(8.)).pt(px(8.)).pb(px(2.)).flex().items_center().gap(px(8.)).text_size(ui_px(12.)).text_color(Theme::text_dim()).child(div().flex_1().child(t));
        let row = |text: String, detail: String, time: Option<i64>| {
            div()
                .w_full()
                .px(px(8.))
                .py(px(3.))
                .min_h(ui_px(28.))
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(8.))
                .rounded(px(4.))
                .hover(|s| s.bg(Theme::hover_row()))
                .child(div().max_w(gpui::relative(0.45)).flex_shrink_0().one_line().child(text))
                .child(div().flex_1().min_w_0().one_line().text_size(ui_px(12.)).text_color(Theme::text_muted()).child(detail))
                .children(time.map(|t| div().flex_shrink_0().text_size(ui_px(12.)).text_color(Theme::text_dim()).child(crate::ago::ago(t))))
        };
        if x.operation.is_some() || x.rebase.is_some() {
            v.push(heading(tr("Not finished")).into_any_element());
        }
        if let Some(op) = x.operation {
            v.push(row(trf("A {operation} is not finished", &[("operation", op)]), tr("commit it, or abort it in a terminal").into(), None).into_any_element());
        }
        if let Some(r) = &x.rebase {
            let on = r.branch.clone().map(|b| trf("of {branch}", &[("branch", &b)])).unwrap_or_default();
            let go = small_button("left-rebase", tr("Continue or Abort…"), false).on_click(cx.listener(|this, _, _, cx| {
                this.flow.dialog = None;
                this.open_popup(super::PopupKind::VcsOperations);
                cx.notify();
            }));
            v.push(row(tr("A rebase is not finished").into(), on, None).child(go).into_any_element());
        }
        let log = |id: (&'static str, usize), branch: &str, cx: &mut Context<Self>| {
            let branch = branch.to_string();
            small_button(id, tr("Show in Log"), false).on_click(cx.listener(move |this, _, _, cx| {
                this.flow.dialog = None;
                this.bottom = Some(super::BottomTool::Git);
                this.set_log_branch(Some(branch.clone()), cx);
            }))
        };
        if !x.unpushed.is_empty() {
            v.push(heading(tr("Commits that are on no remote")).into_any_element());
        }
        for (i, u) in x.unpushed.iter().enumerate() {
            let n = if u.commits == 1 { tr("1 commit").to_string() } else { trf("{n} commits", &[("n", &u.commits.to_string())]) };
            v.push(row(u.branch.clone(), n, Some(u.time)).child(log(("left-unpushed", i), &u.branch, cx)).into_any_element());
        }
        let merged: Vec<OldBranch> = x.branches.iter().filter(|b| b.merged).cloned().collect();
        if !x.branches.is_empty() {
            let all = (merged.len() > 1).then(|| {
                small_button("left-merged", tr("Delete All Merged…"), false).on_click(cx.listener(move |this, _, _, cx| this.leftovers_ask(Clean::Merged(merged.clone()), cx)))
            });
            v.push(heading(tr("Old branches")).children(all).into_any_element());
        }
        for (i, b) in x.branches.iter().enumerate() {
            let what = match (b.merged, b.only_here) {
                (true, _) => tr("merged").to_string(),
                (_, 0) => tr("its commits are on another branch too").into(),
                (_, 1) => tr("1 commit that is nowhere else").into(),
                (_, n) => trf("{n} commits that are nowhere else", &[("n", &n.to_string())]),
            };
            let del = {
                let b = b.clone();
                small_button(("left-del", i), tr("Delete…"), false).on_click(cx.listener(move |this, _, _, cx| this.leftovers_ask(Clean::Branch(b.clone(), Vec::new()), cx)))
            };
            v.push(row(b.name.clone(), format!("{what} · {}", b.subject), Some(b.time)).child(log(("left-log", i), &b.name, cx)).child(del).into_any_element());
        }
        if !x.stashes.is_empty() {
            v.push(heading(tr("Old stashes")).into_any_element());
        }
        for (i, s) in x.stashes.iter().enumerate() {
            let drop = {
                let s = s.clone();
                small_button(("left-drop", i), tr("Drop…"), false).on_click(cx.listener(move |this, _, _, cx| this.leftovers_ask(Clean::Stash(s.clone(), Vec::new()), cx)))
            };
            let show = small_button(("left-stash", i), tr("Stashes…"), false).on_click(cx.listener(|this, _, w, cx| {
                this.flow.dialog = None;
                this.run_action(keymap::Action::UnstashChanges, w, cx);
            }));
            v.push(row(s.message.clone(), String::new(), Some(s.time)).child(show).child(drop).into_any_element());
        }
        if !f.copies.is_empty() {
            v.push(heading(tr("Copies of pull requests")).into_any_element());
        }
        for (i, c) in f.copies.iter().enumerate() {
            let remove = {
                let c = c.clone();
                small_button(("left-copy", i), tr("Remove…"), false).on_click(cx.listener(move |this, _, _, cx| this.review_copy_ask_remove(c.clone(), cx)))
            };
            v.push(row(self.review_copy_name(c), c.path.display().to_string(), None).child(remove).into_any_element());
        }
        if !x.worktrees.is_empty() {
            v.push(heading(tr("Worktrees")).into_any_element());
        }
        for (i, w) in x.worktrees.iter().enumerate() {
            let name = w.branch.clone().unwrap_or_else(|| w.head.get(..8).unwrap_or_default().to_string());
            let detail = if w.gone { tr("its folder is gone").to_string() } else { w.path.display().to_string() };
            // Its window tells what would be lost, and removes it.
            let open = small_button(("left-tree", i), tr("Worktrees…"), false).on_click(cx.listener(|this, _, w, cx| this.open_worktrees(None, w, cx)));
            v.push(row(name, detail, None).child(open).into_any_element());
        }
        v
    }

    fn render_clean(&self, frame: gpui::Stateful<gpui::Div>, what: &Clean, cx: &mut Context<Self>) -> gpui::AnyElement {
        let list = |items: &[String], all: usize| {
            let more = all.saturating_sub(items.len());
            div()
                .pt(px(6.))
                .pl(px(10.))
                .flex()
                .flex_col()
                .text_size(ui_px(12.))
                .children(items.iter().map(|s| div().one_line().child(format!("• {s}"))))
                .when(more > 0, |d| d.child(trf("and {n} more", &[("n", &more.to_string())])))
        };
        let (ask, lost, go, items) = match what {
            Clean::Branch(b, commits) => {
                let lost = match b.only_here {
                    0 => None,
                    1 => Some(tr("This commit is on no other branch and goes with it:").to_string()),
                    n => Some(trf("These {n} commits are on no other branch and go with it:", &[("n", &n.to_string())])),
                };
                (trf("Delete the branch {branch}?", &[("branch", &b.name)]), lost, if b.only_here > 0 { tr("Delete Anyway") } else { tr("Delete") }, list(commits, b.only_here))
            }
            Clean::Merged(v) => {
                let names: Vec<String> = v.iter().take(12).map(|b| b.name.clone()).collect();
                (trf("Delete {n} merged branches? Their commits are in the main or the current branch.", &[("n", &v.len().to_string())]), None, tr("Delete"), list(&names, v.len()))
            }
            Clean::Stash(s, files) => {
                let shown: Vec<String> = files.iter().take(NAMED).cloned().collect();
                (trf("Drop the stash “{subject}”?", &[("subject", &s.message)]), Some(tr("Changes in these files go with it:").to_string()), tr("Drop"), list(&shown, files.len()))
            }
        };
        frame
            .child(div().child(ask))
            .children(lost.map(|t| div().pt(px(8.)).text_color(Theme::error()).child(t)))
            .child(items)
            .child(div().pt(px(10.)).text_size(ui_px(12.)).text_color(Theme::text_muted()).child(tr("Git › Undo Git Action brings it back, until Git cleans up what nothing points to (weeks later).")))
            .child(
                div()
                    .pt(px(14.))
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(button("leftovers-yes", go, true).on_click(cx.listener(|this, _, _, cx| this.leftovers_clean(cx))))
                    .child(button("leftovers-no", tr("Cancel"), false).on_click(cx.listener(|this, _, _, cx| {
                        if let Some(d) = this.leftovers_dialog() {
                            d.confirm = None;
                        }
                        cx.notify();
                    }))),
            )
            .into_any_element()
    }

    #[cfg(feature = "smoke")]
    pub(super) fn leftovers_smoke(&self) -> Option<Forgotten> {
        match &self.flow.dialog {
            Some(FlowDialog::Leftovers(d)) => d.found.clone()?.ok(),
            _ => None,
        }
    }

    /// Asks about the branch or the stash with this name, as its button does.
    #[cfg(feature = "smoke")]
    pub(super) fn leftovers_smoke_ask(&mut self, name: &str, cx: &mut Context<Self>) -> bool {
        let Some(f) = self.leftovers_smoke() else { return false };
        let branch = f.found.branches.iter().find(|b| b.name == name).map(|b| Clean::Branch(b.clone(), Vec::new()));
        let stash = f.found.stashes.iter().find(|s| s.message == name).map(|s| Clean::Stash(s.clone(), Vec::new()));
        let Some(what) = branch.or(stash) else { return false };
        self.leftovers_ask(what, cx);
        true
    }

    #[cfg(feature = "smoke")]
    pub(super) fn leftovers_smoke_asked(&self) -> bool {
        matches!(&self.flow.dialog, Some(FlowDialog::Leftovers(d)) if d.confirm.is_some())
    }

    /// What the open question says would be lost; `answer` presses its button.
    #[cfg(feature = "smoke")]
    pub(super) fn leftovers_smoke_lost(&mut self, answer: bool, cx: &mut Context<Self>) -> Option<Vec<String>> {
        let lost = match self.leftovers_dialog()?.confirm.as_ref()? {
            Clean::Branch(_, commits) => commits.clone(),
            Clean::Stash(_, files) => files.clone(),
            Clean::Merged(v) => v.iter().map(|b| b.name.clone()).collect(),
        };
        if answer {
            self.leftovers_clean(cx);
        }
        Some(lost)
    }
}

/// Refuses when more would be lost than the question said.
fn clean(r: &Repo, what: &Clean) -> git::Result<String> {
    let delete = |b: &OldBranch| {
        if r.only_on_branch(&b.name)? > b.only_here {
            return Err(git::GitError(trf("{branch} has new commits since: look at it again", &[("branch", &b.name)])));
        }
        r.delete_branch(&b.name, true)
    };
    match what {
        Clean::Branch(b, _) => delete(b).map(|_| trf("Deleted the branch {branch}", &[("branch", &b.name)])),
        Clean::Merged(v) => {
            for b in v {
                delete(b)?;
            }
            Ok(trf("Deleted {n} branches", &[("n", &v.len().to_string())]))
        }
        Clean::Stash(s, _) => r.stash_drop(&s.hash).map(|_| trf("Dropped the stash “{subject}”", &[("subject", &s.message)])),
    }
}
