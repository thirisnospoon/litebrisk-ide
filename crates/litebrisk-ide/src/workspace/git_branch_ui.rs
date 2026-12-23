//! Actions on one branch (→ on a row of the Branches popup, or a right click on a branch in
//! the Git log): Checkout, Merge into Current, Show in Log, Delete. Delete never touches the
//! current branch and asks before force-deleting a branch that is not merged.

use super::git_ui::Pending;
use super::menu_ui::Entry;
use super::{BottomTool, Popup, PopupItem, PopupKind, Target, Workspace};
use git::Branch;
use gpui::{AppContext, Context, Pixels, Point};
use i18n::{tr, trf};
use std::path::PathBuf;
use std::rc::Rc;

#[derive(Clone, Debug)]
pub enum BranchOp {
    Checkout(Branch),
    Merge(String),
    ShowInLog(String),
    Delete(String),
    ForceDelete(String),
    /// The Worktrees dialog with a new worktree for the branch.
    Worktree(Branch),
}

impl Workspace {
    fn branch_ops(&self, b: &Branch, cx: &gpui::App) -> Vec<(String, BranchOp)> {
        let cur = self.branch_label(cx);
        let mut v = Vec::new();
        if !b.current {
            let home = self.branch_home(b, cx).map(|p| p.display().to_string());
            let label = home.map_or_else(|| trf("Checkout {branch}", &[("branch", &b.name)]), |p| trf("Open the Worktree in {path}", &[("path", &p)]));
            v.push((label, BranchOp::Checkout(b.clone())));
            v.push((trf("Merge '{branch}' into '{current}'", &[("branch", &b.name), ("current", &cur)]), BranchOp::Merge(b.name.clone())));
        }
        if self.branch_home(b, cx).is_none() {
            v.push((trf("New Worktree from '{branch}'…", &[("branch", &b.name)]), BranchOp::Worktree(b.clone())));
        }
        v.push((tr("Show in Log").to_string(), BranchOp::ShowInLog(b.name.clone())));
        if !b.current && !b.remote {
            v.push((trf("Delete {branch}", &[("branch", &b.name)]), BranchOp::Delete(b.name.clone())));
        }
        v
    }

    /// The folder of the other worktree that has the branch checked out.
    pub(super) fn branch_home(&self, b: &Branch, cx: &gpui::App) -> Option<PathBuf> {
        self.git(cx)?.extras.home_of(git::local_name(b)).map(|w| w.path.clone())
    }

    /// → on a branch in the Branches popup: its actions as the next popup.
    pub(super) fn open_branch_actions(&mut self, b: &Branch, cx: &gpui::App) {
        let items = self
            .branch_ops(b, cx)
            .into_iter()
            .map(|(label, op)| PopupItem { label, detail: String::new(), hint: String::new(), target: Target::Confirm(Pending::Branch(op)) })
            .collect();
        self.popup = Some(Popup { kind: PopupKind::Confirm, query: String::new(), selected: 0, items });
    }

    /// Right click on a branch in the Git log's branch list.
    pub(super) fn branch_menu(&mut self, b: &Branch, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let entries = self
            .branch_ops(b, cx)
            .into_iter()
            .map(|(label, op)| Entry::Item {
                label,
                shortcut: String::new(),
                enabled: true,
                run: Rc::new(move |this, _, cx| this.run_branch_op(op.clone(), cx)),
            })
            .collect();
        self.open_menu(pos, entries, cx);
    }

    pub(super) fn run_branch_op(&mut self, op: BranchOp, cx: &mut Context<Self>) {
        let Some(g) = self.git(cx) else { return };
        match op {
            BranchOp::Checkout(b) => self.checkout(b, cx),
            BranchOp::Worktree(b) => {
                let handle = self.flow.window;
                // Its form takes the focus, which needs the window.
                cx.spawn(async move |this, cx| {
                    let _ = cx.update_window(handle, |_, window, cx| {
                        let _ = this.update(cx, |this, cx| this.open_worktrees(Some(&b), window, cx));
                    });
                })
                .detach();
            }
            BranchOp::Merge(name) => {
                self.save_all(cx);
                // A conflict fails the merge; refresh_git then opens the Conflicts dialog.
                self.git_op(tr("Merge"), move |r| r.merge_into_current(&name), |_, _| {}, cx);
            }
            BranchOp::ShowInLog(name) => {
                self.bottom = Some(BottomTool::Git);
                self.set_log_branch(Some(name), cx);
            }
            BranchOp::Delete(name) => {
                // `git branch --merged` and `git rev-list --count` off the UI thread.
                let repo = g.repo.clone();
                let task = cx.background_executor().spawn({
                    let name = name.clone();
                    async move {
                        if repo.is_merged(&name) {
                            None
                        } else {
                            Some(repo.git_count(&format!("HEAD..{name}")))
                        }
                    }
                });
                cx.spawn(async move |this, cx| {
                    let unmerged = task.await;
                    let _ = this.update(cx, |this, cx| {
                        let Some(n) = unmerged else {
                            return this.git_op(
                                tr("Delete Branch"),
                                move |r| r.delete_branch(&name, false).map(|_| trf("Deleted branch {name}", &[("name", &name)])),
                                |_, _| {},
                                cx,
                            );
                        };
                        let cur = this.branch_label(cx);
                        let detail = trf("not merged into {branch}: {n} commit(s) will be lost", &[("branch", &cur), ("n", &n.to_string())]);
                        let items = vec![
                            PopupItem {
                                label: trf("Force Delete {name}", &[("name", &name)]),
                                detail,
                                hint: "Enter".into(),
                                target: Target::Confirm(Pending::Branch(BranchOp::ForceDelete(name))),
                            },
                            PopupItem { label: tr("Cancel").into(), detail: String::new(), hint: "Esc".into(), target: Target::Cancel },
                        ];
                        this.popup = Some(Popup { kind: PopupKind::Confirm, query: String::new(), selected: 1, items });
                        cx.notify();
                    });
                })
                .detach();
            }
            BranchOp::ForceDelete(name) => {
                self.git_op(
                    tr("Delete Branch"),
                    move |r| r.delete_branch(&name, true).map(|_| trf("Deleted branch {name} (it was not merged)", &[("name", &name)])),
                    |_, _| {},
                    cx,
                );
            }
        }
        cx.notify();
    }
}
