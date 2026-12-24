//! A pull request in a folder and a window of its own (`git::Repo::review_copy_*`): opened from
//! the Pull Requests window, always in restricted mode, so that nothing of it runs until its
//! window is told to trust it. A closed request offers to remove its copy.

use super::git_flow_ui::FlowDialog;
use super::git_merge_ui::{button, dialog_frame};
use super::Workspace;
use crate::theme::{ui_px, Theme};
use git::github::Service;
use git::{worktree_folder, ReviewCopy, WorktreeWork};
use gpui::prelude::*;
use gpui::{div, px, Context, Window};
use i18n::{tr, trf};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// A request to open, as the Pull Requests window knows it.
#[derive(Clone, Debug)]
pub struct ReviewRequest {
    pub service: Service,
    pub remote: String,
    pub number: u64,
    pub title: String,
}

/// The question before a copy is removed.
pub(super) struct RemoveCopy {
    copy: ReviewCopy,
    work: WorktreeWork,
}

fn open_copy(r: &git::Repo, q: &ReviewRequest) -> git::Result<(PathBuf, String)> {
    let cancel = AtomicBool::new(false);
    let opened = |path: &Path| trf("Opened {number} in {path}", &[("number", &format!("{}{}", q.service.sign(), q.number)), ("path", &path.display().to_string())]);
    if let Some(copy) = r.review_copies().into_iter().find(|c| c.number == q.number) {
        if copy.gone {
            r.review_copy_remove(&copy, false, &cancel)?;
        } else {
            let text = match r.review_copy_update(q.service, &copy, &cancel) {
                Ok(true) => opened(&copy.path),
                Ok(false) => tr("The copy has changes of yours, so it stays at the commit it was at").into(),
                // Without the network the copy can still be looked at.
                Err(e) => trf("Opened the copy as it was, it could not be brought up to date: {error}", &[("error", &e.to_string())]),
            };
            return Ok((copy.path, text));
        }
    }
    let main = r.worktrees()?.into_iter().next().map_or_else(|| r.root().to_path_buf(), |w| w.path);
    let folder = worktree_folder(&main, &format!("{}-{}", q.service.pick("pr", "mr"), q.number));
    let copy = r.review_copy_make(q.service, &q.remote, q.number, &q.title, &folder, &cancel)?;
    let text = opened(&copy.path);
    Ok((copy.path, text))
}

impl Workspace {
    pub(super) fn review_copy_open(&mut self, q: ReviewRequest, cx: &mut Context<Self>) {
        let inside = self.git(cx).and_then(|g| self.root.strip_prefix(g.repo.root()).ok().map(Path::to_path_buf));
        let job = move |r: &git::Repo| match open_copy(r, &q) {
            Ok((path, text)) => (Ok(text), Some(path)),
            Err(e) => (Err(e), None),
        };
        let done = move |this: &mut Self, _: bool, path: Option<PathBuf>, cx: &mut Context<Self>| {
            this.pull_copies_changed(cx);
            let Some(path) = path else { return };
            // The project's own folder in it, if it is not the repository's.
            let at = inside.map(|i| path.join(i)).filter(|p| p.is_dir()).unwrap_or(path);
            this.open_project(&at, true, cx);
        };
        self.git_op_with(tr("Open in New Window"), job, done, cx);
    }

    /// "#7 Add search", with GitLab's sign on it.
    pub(super) fn review_copy_name(&self, copy: &ReviewCopy) -> String {
        format!("{}{} {}", self.pulls.service.unwrap_or(Service::GitHub).sign(), copy.number, copy.title)
    }

    /// Asks before the copy goes, with what would be lost.
    pub(super) fn review_copy_ask_remove(&mut self, copy: ReviewCopy, cx: &mut Context<Self>) {
        let Some(repo) = self.git(cx).map(|g| g.repo.clone()) else { return };
        let task = cx.background_executor().spawn(async move { (repo.review_copy_work(&copy, &AtomicBool::new(false)), copy) });
        cx.spawn(async move |this, cx| {
            let (work, copy) = task.await;
            let _ = this.update(cx, |this, cx| {
                match work {
                    Ok(work) => {
                        this.popup = None;
                        this.flow.dialog = Some(FlowDialog::RemoveCopy(RemoveCopy { copy, work }));
                    }
                    Err(e) => this.show_toast(trf("Cannot check the copy for work of yours: {error}", &[("error", &e.to_string())]), true, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn review_copy_remove(&mut self, cx: &mut Context<Self>) {
        let Some(FlowDialog::RemoveCopy(d)) = self.flow.dialog.take() else { return };
        let job = move |r: &git::Repo| {
            let go = AtomicBool::new(false);
            let res = match r.review_copy_work(&d.copy, &go) {
                Err(e) => Err(e),
                // Work done there since the question was asked.
                Ok(now) if now != d.work => Err(git::GitError(tr("The copy has changed meanwhile: look at it again").into())),
                Ok(now) => r.review_copy_remove(&d.copy, !now.is_empty(), &go),
            };
            (res.map(|_| trf("Removed the copy {path}", &[("path", &d.copy.path.display().to_string())])), ())
        };
        self.git_op_with(tr("Remove Copy"), job, |this, _, _, cx| this.pull_copies_changed(cx), cx);
        cx.notify();
    }

    pub(super) fn review_copy_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // Removing takes a click.
        if key == "escape" {
            self.close_flow(window, cx);
        }
        true
    }

    pub(super) fn render_remove_copy(&self, d: &RemoveCopy, cx: &mut Context<Self>) -> gpui::AnyElement {
        let lost = super::git_worktrees_ui::lost(&d.work);
        dialog_frame("remove-copy", 640., tr("Remove Copy"))
            .child(div().child(trf("Remove the folder {path}?", &[("path", &d.copy.path.display().to_string())])))
            .child(div().pt(px(4.)).text_size(ui_px(12.)).text_color(Theme::text_muted()).child(self.review_copy_name(&d.copy)))
            .when(!d.work.is_empty(), |x| x.child(div().pt(px(8.)).text_color(Theme::error()).child(trf("This will be lost: {what}", &[("what", &lost)]))))
            .child(div().pt(px(8.)).text_size(ui_px(12.)).text_color(Theme::text_muted()).child(tr("Close its window first. Files Git ignores there, such as a virtual environment, go with it.")))
            .child(
                div()
                    .pt(px(14.))
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(button("copy-remove", if d.work.is_empty() { tr("Remove") } else { tr("Remove Anyway") }, true).on_click(cx.listener(|this, _, _, cx| this.review_copy_remove(cx))))
                    .child(button("copy-keep", tr("Cancel"), false).on_click(cx.listener(|this, _, w, cx| this.close_flow(w, cx)))),
            )
            .into_any_element()
    }

    /// The copy the open question is about and whether work would be lost.
    #[cfg(feature = "smoke")]
    pub(super) fn review_copy_smoke_asked(&self) -> Option<(u64, WorktreeWork)> {
        match &self.flow.dialog {
            Some(FlowDialog::RemoveCopy(d)) => Some((d.copy.number, d.work)),
            _ => None,
        }
    }
}
