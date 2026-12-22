//! Git > Stash Changes… (a message, keep untracked files) and Unstash Changes… (the stash
//! list with Apply / Pop / Drop and the files of the selected stash; a file opens its diff).
//! Shelve Changes… and Unshelve Changes… use the same dialogs for the IDE's own shelf
//! (`git::Repo::shelve`): any set of files, kept in the project's settings folder.

use super::git_merge_ui::{button, dialog_frame, GitDialog};
use super::git_ui::{dir_name, file_name, fmt_time, status_color};
use super::Workspace;
use crate::diff_view::DiffView;
use crate::theme::ui_px;
use crate::theme::Theme;
use git::{FileChange, FileStatus, StashEntry};
use gpui::prelude::*;
use gpui::{div, px, Context, KeyDownEvent, Window};
use i18n::{tr, trf};

#[derive(Clone)]
pub enum StashDialog {
    /// `shelf`: Shelve Changes of these files instead of a stash.
    Push { message: String, untracked: bool, shelf: Option<Vec<FileChange>> },
    /// `confirm_drop`: Drop was asked for; the dialog shows its confirmation (Enter / Esc).
    List {
        entries: Vec<StashEntry>,
        selected: usize,
        files: Vec<FileChange>,
        confirm_drop: bool,
        /// The shelf's lists rather than the stashes.
        shelf: bool,
    },
}

/// Where the project's shelved changes are kept.
pub(super) fn shelf_dir(root: &std::path::Path) -> std::path::PathBuf {
    platform::dirs::project_state_dir(root).join("shelf")
}

impl Workspace {
    fn stash_dialog<'a>(&self, cx: &'a mut gpui::App) -> Option<super::vcs_model::VcsMut<'a, StashDialog>> {
        self.vcs_mut(
            cx,
            |m| match m.git.as_ref()?.dialog.as_ref()? {
                GitDialog::Stash(d) => Some(d),
                _ => None,
            },
            |m| match m.git.as_mut()?.dialog.as_mut()? {
                GitDialog::Stash(d) => Some(d),
                _ => None,
            },
        )
    }

    fn set_stash_dialog(&mut self, d: Option<StashDialog>, cx: &mut Context<Self>) {
        if let Some(mut g) = self.git_mut(cx) {
            g.dialog = d.map(GitDialog::Stash);
        }
        cx.notify();
    }

    pub(super) fn git_more_action(&mut self, action: keymap::Action, window: &mut Window, cx: &mut Context<Self>) {
        use keymap::Action as A;
        if self.git(cx).is_none() {
            return self.show_toast(tr("Version control is not enabled for this project").into(), true, cx);
        }
        match action {
            A::StashChanges => self.open_stash_push(cx),
            A::UnstashChanges => self.open_unstash(cx),
            A::ShelveChanges => self.open_shelve(window, cx),
            A::UnshelveChanges => self.open_unshelve_at(0, cx),
            A::CreatePatch => self.open_create_patch(window, cx),
            A::ApplyPatch => self.open_apply_patch(),
            A::ShowFileHistory => self.show_file_history_action(cx),
            A::CompareWithBranch => self.compare_with_branch_action(window, cx),
            _ => {}
        }
    }

    /// Stash Changes…: nothing to stash → a toast.
    pub(super) fn open_stash_push(&mut self, cx: &mut Context<Self>) {
        let Some(g) = self.git(cx) else { return };
        if g.status.changes.is_empty() {
            return self.show_toast(tr("No local changes to stash").into(), false, cx);
        }
        // Only unversioned files changed: without them the stash would be empty.
        let untracked = g.status.changes.iter().all(|c| c.status == FileStatus::Untracked);
        self.set_stash_dialog(Some(StashDialog::Push { message: String::new(), untracked, shelf: None }), cx);
    }

    /// Shelve Changes…: the checked files of the Commit window (else the selected one; from
    /// elsewhere every change).
    pub(super) fn open_shelve(&mut self, window: &Window, cx: &mut Context<Self>) {
        let files = self.picked_changes(window, cx);
        if files.is_empty() {
            return self.show_toast(tr("No local changes to shelve").into(), false, cx);
        }
        self.set_stash_dialog(Some(StashDialog::Push { message: String::new(), untracked: false, shelf: Some(files) }), cx);
    }

    /// Unshelve Changes…: the shelved lists, row `keep` selected.
    fn open_unshelve_at(&mut self, keep: usize, cx: &mut Context<Self>) {
        let Some(repo) = self.git(cx).map(|g| g.repo.clone()) else { return };
        let dir = shelf_dir(&self.root);
        let task = cx.background_executor().spawn(async move {
            let _ = repo;
            let entries = git::Repo::shelf_list(&dir);
            let keep = keep.min(entries.len().saturating_sub(1));
            let files = entries.get(keep).map(|e| git::Repo::shelf_files(&dir, &e.name)).unwrap_or_default();
            (entries, keep, files)
        });
        cx.spawn(async move |this, cx| {
            let (entries, selected, files) = task.await;
            let _ = this.update(cx, |this, cx| {
                if entries.is_empty() {
                    this.set_stash_dialog(None, cx);
                    return this.show_toast(tr("There are no shelved changes").into(), false, cx);
                }
                this.set_stash_dialog(Some(StashDialog::List { entries, selected, files, confirm_drop: false, shelf: true }), cx);
            });
        })
        .detach();
    }

    fn shelf_open(&self, cx: &mut gpui::App) -> bool {
        matches!(self.stash_dialog(cx).as_deref(), Some(StashDialog::List { shelf: true, .. }) | Some(StashDialog::Push { shelf: Some(_), .. }))
    }

    /// Unstash Changes…: the stash list, the newest selected.
    pub(super) fn open_unstash(&mut self, cx: &mut Context<Self>) {
        self.open_unstash_at(0, cx);
    }

    /// The stash list with row `keep` selected. The git calls run off the UI thread.
    fn open_unstash_at(&mut self, keep: usize, cx: &mut Context<Self>) {
        let Some(repo) = self.git(cx).map(|g| g.repo.clone()) else { return };
        let task = cx.background_executor().spawn(async move {
            let entries = repo.stash_list().unwrap_or_default();
            let keep = keep.min(entries.len().saturating_sub(1));
            let files = entries.get(keep).map(|e| repo.stash_files(&e.name).unwrap_or_default()).unwrap_or_default();
            (entries, keep, files)
        });
        cx.spawn(async move |this, cx| {
            let (entries, selected, files) = task.await;
            let _ = this.update(cx, |this, cx| {
                if entries.is_empty() {
                    this.set_stash_dialog(None, cx);
                    return this.show_toast(tr("There are no stashes").into(), false, cx);
                }
                this.set_stash_dialog(Some(StashDialog::List { entries, selected, files, confirm_drop: false, shelf: false }), cx);
            });
        })
        .detach();
    }

    fn stash_select(&mut self, i: usize, cx: &mut Context<Self>) {
        let repo = self.git(cx).map(|g| g.repo.clone());
        let mut fetch = None;
        let dir = shelf_dir(&self.root);
        if let (Some(repo), Some(mut dialog)) = (repo, self.stash_dialog(cx)) {
            if let StashDialog::List { entries, selected, files, confirm_drop, shelf } = &mut *dialog {
                *confirm_drop = false;
                let i = i.min(entries.len().saturating_sub(1));
                if *selected != i || files.is_empty() {
                    *selected = i;
                    files.clear();
                    fetch = Some((repo, entries[i].name.clone(), i, *shelf));
                }
            }
        }
        if let Some((repo, name, i, shelf)) = fetch {
            let task = cx.background_executor().spawn(async move {
                if shelf {
                    git::Repo::shelf_files(&dir, &name)
                } else {
                    repo.stash_files(&name).unwrap_or_default()
                }
            });
            cx.spawn(async move |this, cx| {
                let got = task.await;
                let _ = this.update(cx, |this, cx| {
                    let Some(mut dialog) = this.stash_dialog(cx) else { return };
                    let StashDialog::List { selected, files, .. } = &mut *dialog else { return };
                    if *selected == i {
                        *files = got;
                        drop(dialog);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// Create the stash: open files are saved first so their edits go into it.
    pub(super) fn stash_push(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.stash_dialog(cx) else { return };
        let StashDialog::Push { message, untracked, shelf } = &*dialog else { return };
        let (message, untracked, shelf) = (message.trim().to_string(), *untracked, shelf.clone());
        drop(dialog);
        self.save_all(cx);
        self.set_stash_dialog(None, cx);
        if let Some(files) = shelf {
            let dir = shelf_dir(&self.root);
            let n = files.len();
            self.git_op(
                tr("Shelve"),
                move |r| {
                    r.shelve(&dir, &files, &message)
                        .map(|_| trf(if n == 1 { "Shelved {n} file" } else { "Shelved {n} files" }, &[("n", &n.to_string())]))
                },
                |_, _| {},
                cx,
            );
            return;
        }
        self.git_op(tr("Stash"), move |r| r.stash_push(&message, untracked).map(|_| tr("Changes stashed").to_string()), |_, _| {}, cx);
    }

    fn selected_stash(&self, cx: &mut gpui::App) -> Option<String> {
        self.selected_stash_entry(cx).map(|e| e.name)
    }

    fn selected_stash_entry(&self, cx: &mut gpui::App) -> Option<StashEntry> {
        match &*self.stash_dialog(cx)? {
            StashDialog::List { entries, selected, .. } => entries.get(*selected).cloned(),
            _ => None,
        }
    }

    /// Apply / Pop: the dialog closes; a conflict opens the Conflicts dialog through refresh_git.
    pub(super) fn stash_apply(&mut self, pop: bool, cx: &mut Context<Self>) {
        // By its commit: `stash@{N}` may have shifted since the list was read.
        let Some(e) = self.selected_stash_entry(cx) else { return };
        let shelf = self.shelf_open(cx);
        self.save_all(cx);
        self.set_stash_dialog(None, cx);
        if shelf {
            // Enter unshelves and removes the list when it went back cleanly; Shift+Enter
            // keeps it.
            let dir = shelf_dir(&self.root);
            let keep = pop;
            self.git_op(tr("Unshelve"), move |r| r.unshelve(&dir, &e.name, keep), |_, _| {}, cx);
            return;
        }
        let title = if pop { tr("Pop Stash") } else { tr("Apply Stash") };
        let name = e.name;
        self.git_op(
            title,
            move |r| r.stash_apply(&e.hash, pop).map(|_| trf(if pop { "{name} popped" } else { "{name} applied" }, &[("name", &name)])),
            |_, _| {},
            cx,
        );
    }

    /// Drop asks first (it cannot be undone), like Rollback.
    pub(super) fn stash_drop(&mut self, cx: &mut Context<Self>) {
        if let Some(mut dialog) = self.stash_dialog(cx) {
            if let StashDialog::List { entries, confirm_drop, .. } = &mut *dialog {
                *confirm_drop = !entries.is_empty();
            }
        }
        cx.notify();
    }

    /// Esc on the Drop confirmation cancels just that; true when there was one.
    pub(super) fn stash_cancel_drop(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(mut dialog) = self.stash_dialog(cx) else { return false };
        let StashDialog::List { confirm_drop, .. } = &mut *dialog else { return false };
        if !*confirm_drop {
            return false;
        }
        *confirm_drop = false;
        drop(dialog);
        cx.notify();
        true
    }

    /// The confirmed Drop, through `git_op` (one git operation at a time). The stash is
    /// addressed by its commit: `stash@{N}` may have shifted since the list was read.
    fn stash_drop_confirmed(&mut self, cx: &mut Context<Self>) {
        let Some(mut dialog) = self.stash_dialog(cx) else { return };
        let StashDialog::List { entries, selected, confirm_drop, shelf, .. } = &mut *dialog else { return };
        *confirm_drop = false;
        let Some(e) = entries.get(*selected).cloned() else { return };
        // The list stays open on the next stash (or closes when none is left).
        let keep = *selected;
        let shelf = *shelf;
        drop(dialog);
        if shelf {
            let dir = shelf_dir(&self.root);
            let what = e.message.clone();
            match git::Repo::shelf_delete(&dir, &e.name) {
                Ok(()) => self.status = trf("Deleted the shelved changes “{message}”", &[("message", &what)]),
                Err(err) => self.show_toast(err.0, true, cx),
            }
            return self.open_unshelve_at(keep, cx);
        }
        let name = e.name.clone();
        self.git_op(
            tr("Drop Stash"),
            move |r| r.stash_drop(&e.hash).map(|_| trf("Dropped {name}", &[("name", &name)])),
            move |this, cx| this.open_unstash_at(keep, cx),
            cx,
        );
    }

    /// The diff of one file of the selected stash: the commit it was made on vs the stash.
    pub(super) fn stash_file_diff(&mut self, fi: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.selected_stash(cx) else { return };
        let Some((c, shelf, label)) = self.stash_dialog(cx).and_then(|d| match &*d {
            StashDialog::List { files, shelf, entries, selected, .. } => {
                files.get(fi).cloned().map(|c| (c, *shelf, entries.get(*selected).map(|e| e.message.clone()).unwrap_or_default()))
            }
            StashDialog::Push { .. } => None,
        }) else {
            return;
        };
        let Some(repo) = self.git(cx).map(|g| g.repo.clone()) else { return };
        let abs = repo.abs(&c.path);
        let shown = if shelf { trf("shelf: {name}", &[("name", &label)]) } else { name.clone() };
        let title = format!("{} ({shown})", file_name(&c.path));
        // The tab shows behind the modal otherwise.
        self.set_stash_dialog(None, cx);
        let n = name.clone();
        let dir = shelf_dir(&self.root);
        let task = cx.background_executor().spawn(async move {
            if shelf {
                repo.shelf_file_versions(&dir, &n, &c)
            } else {
                repo.stash_file_versions(&n, &c)
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let (left, right) = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let (l, r) = if shelf { (tr("Base").to_string(), tr("Shelved").to_string()) } else { (format!("{name}^"), name.clone()) };
                let view = cx.new(|cx| DiffView::new(title, Some(abs), l, &left, r, &right, cx));
                this.open_diff(view, window, cx);
            });
        })
        .detach();
    }

    pub(super) fn stash_dialog_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let m = &k.modifiers;
        let key = k.key.as_str();
        enum Open {
            Push,
            ConfirmDrop,
            List(usize),
        }
        let open = match self.stash_dialog(cx).as_deref() {
            Some(StashDialog::Push { .. }) => Some(Open::Push),
            Some(StashDialog::List { confirm_drop: true, .. }) => Some(Open::ConfirmDrop),
            Some(StashDialog::List { selected, .. }) => Some(Open::List(*selected)),
            None => None,
        };
        match open {
            Some(Open::Push) if key == "enter" => self.stash_push(cx),
            Some(Open::Push) => {
                let pasted = if key == "v" && m.control { cx.read_from_clipboard().and_then(|c| c.text()) } else { None };
                if let Some(mut dialog) = self.stash_dialog(cx) {
                    if let StashDialog::Push { message, untracked, shelf } = &mut *dialog {
                        match key {
                            "backspace" => {
                                if m.control {
                                    let t = message.trim_end().len();
                                    let cut = message[..t].rfind(' ').map(|i| i + 1).unwrap_or(0);
                                    message.truncate(cut);
                                } else {
                                    message.pop();
                                }
                            }
                            "u" if m.alt && shelf.is_none() => *untracked = !*untracked,
                            "v" if m.control => {
                                if let Some(t) = pasted {
                                    message.push_str(t.lines().next().unwrap_or(""));
                                }
                            }
                            _ => {
                                if !(m.control || m.alt || m.platform) {
                                    if let Some(ch) = crate::keys::typed_text(k) {
                                        if !ch.chars().any(|c| c.is_control()) {
                                            message.push_str(ch);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            Some(Open::ConfirmDrop) => {
                if key == "enter" {
                    self.stash_drop_confirmed(cx);
                }
            }
            Some(Open::List(sel)) => match key {
                "up" => self.stash_select(sel.saturating_sub(1), cx),
                "down" => self.stash_select(sel + 1, cx),
                "enter" => self.stash_apply(m.shift, cx),
                "delete" => self.stash_drop(cx),
                "d" if m.control => self.stash_file_diff(0, window, cx),
                _ => {}
            },
            None => self.history_key(e, window, cx),
        }
        cx.notify();
    }

    pub(super) fn render_stash_dialog(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let d = match self.git(cx)?.dialog.as_ref()? {
            GitDialog::Stash(d) => d.clone(),
            _ => return self.render_history_dialog(cx),
        };
        Some(match &d {
            StashDialog::Push { message, untracked, shelf } => self.render_stash_push(message, *untracked, shelf.as_ref().map(Vec::len), cx),
            StashDialog::List { entries, selected, files, confirm_drop, shelf } => self.render_unstash(entries, *selected, files, *confirm_drop, *shelf, cx),
        })
    }

    /// `shelf`: Shelve Changes of that many files.
    fn render_stash_push(&self, message: &str, untracked: bool, shelf: Option<usize>, cx: &mut Context<Self>) -> gpui::AnyElement {
        let branch = self.git(cx).and_then(|g| g.status.branch.clone()).unwrap_or_else(|| "HEAD".into());
        let n = shelf.unwrap_or_else(|| self.git(cx).map(|g| g.status.changes.len()).unwrap_or(0));
        let field = div()
            .id("stash-message")
            .h(ui_px(30.))
            .px(px(8.))
            .flex()
            .items_center()
            .rounded(px(5.))
            .border_1()
            .border_color(Theme::accent())
            .bg(Theme::editor_bg())
            .when(message.is_empty(), |x| {
                x.child(div().text_color(Theme::text_dim()).child(if shelf.is_some() { trf("{n} file(s)", &[("n", &n.to_string())]) } else { format!("WIP on {branch}") }))
            })
            .when(!message.is_empty(), |x| x.child(message.to_string()))
            .child(div().w(px(1.5)).h(ui_px(16.)).bg(Theme::accent()));
        let check = div()
            .id("stash-untracked")
            .pt(px(10.))
            .flex()
            .items_center()
            .gap(px(6.))
            .cursor_pointer()
            .child(
                div()
                    .size(ui_px(14.))
                    .rounded(px(3.))
                    .border_1()
                    .border_color(if untracked { Theme::accent() } else { Theme::divider() })
                    .when(untracked, |x| x.bg(Theme::accent()))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(ui_px(10.))
                    .text_color(Theme::on_accent())
                    .when(untracked, |x| x.child(crate::icons::ui_icon("check-bold", 10., Theme::on_accent()))),
            )
            .child(tr("Include untracked files"))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if let Some(StashDialog::Push { untracked, .. }) = this.stash_dialog(cx).as_deref_mut() {
                        *untracked = !*untracked;
                    }
                    cx.notify();
                }),
            );
        let (title, intro, keys, create) = match shelf {
            Some(_) => (
                tr("Shelve Changes"),
                trf("{n} changed file(s) go to the shelf and are rolled back. Message:", &[("n", &n.to_string())]),
                tr("Enter shelve · Esc cancel"),
                tr("Shelve"),
            ),
            None => (
                tr("Stash Changes"),
                trf("{n} changed file(s) on {branch} go to a new stash. Message:", &[("n", &n.to_string()), ("branch", &branch)]),
                tr("Enter create · Alt+U untracked · Esc cancel"),
                tr("Create Stash"),
            ),
        };
        dialog_frame("stash-dialog", 480., title)
            .child(div().pb(px(6.)).text_color(Theme::text_muted()).child(intro))
            .child(field)
            .when(shelf.is_none(), |x| x.child(check))
            .child(
                div()
                    .pt(px(14.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().text_size(ui_px(11.)).text_color(Theme::text_dim()).child(keys))
                    .child(button("stash-cancel", tr("Cancel"), false).on_click(cx.listener(|this, _, w, cx| {
                        this.set_stash_dialog(None, cx);
                        this.focus_editor(w, cx);
                    })))
                    .child(button("stash-create", create, true).on_click(cx.listener(|this, _, _, cx| this.stash_push(cx)))),
            )
            .into_any_element()
    }

    fn render_unstash(
        &self,
        entries: &[StashEntry],
        selected: usize,
        files: &[FileChange],
        confirm_drop: bool,
        shelf: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let rows = entries.iter().enumerate().map(|(i, e)| {
            let on = i == selected;
            div()
                .id(("stash-row", i))
                .w_full()
                .h(ui_px(26.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(4.))
                .cursor_pointer()
                .when(on, |x| x.bg(Theme::selection_row()))
                .when(!on, |x| x.hover(|s| s.bg(Theme::hover_row())))
                .when(!shelf, |x| x.child(div().text_color(Theme::text_dim()).text_size(ui_px(12.)).child(e.name.clone())))
                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(e.message.clone()))
                .child(div().text_color(Theme::text_dim()).text_size(ui_px(12.)).child(fmt_time(e.time)))
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                        this.stash_select(i, cx);
                        if e.click_count == 2 {
                            this.stash_apply(false, cx);
                        }
                    }),
                )
        });
        let file_rows = files.iter().enumerate().map(|(i, c)| {
            div()
                .id(("stash-file", i))
                .w_full()
                .h(ui_px(24.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(4.))
                .cursor_pointer()
                .hover(|s| s.bg(Theme::hover_row()))
                .child(div().text_color(status_color(c.status)).child(file_name(&c.path).to_string()))
                .child(div().text_color(Theme::text_dim()).text_size(ui_px(12.)).child(dir_name(&c.path).to_string()))
                .when(c.status == FileStatus::Added, |x| x.child(div().text_color(Theme::text_dim()).text_size(ui_px(11.)).child(tr("new"))))
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _, w, cx| this.stash_file_diff(i, w, cx)))
        });
        let side = div()
            .w(px(120.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(button("st-apply", if shelf { tr("Unshelve") } else { tr("Apply") }, true).on_click(cx.listener(|this, _, _, cx| this.stash_apply(false, cx))))
            .child(button("st-pop", if shelf { tr("Apply, keep") } else { tr("Pop") }, false).on_click(cx.listener(|this, _, _, cx| this.stash_apply(true, cx))))
            .child(button("st-drop", if shelf { tr("Delete") } else { tr("Drop") }, false).on_click(cx.listener(|this, _, _, cx| this.stash_drop(cx))));
        let branch = self.git(cx).and_then(|g| g.status.branch.clone()).unwrap_or_else(|| "HEAD".into());
        let (title, intro) = if shelf {
            (tr("Unshelve Changes"), trf("{n} shelved list(s) · changes go to {branch}", &[("n", &entries.len().to_string()), ("branch", &branch)]))
        } else {
            (tr("Unstash Changes"), trf("{n} stash(es) · changes go to {branch}", &[("n", &entries.len().to_string()), ("branch", &branch)]))
        };
        let label = |e: &StashEntry| if shelf { format!("“{}”", e.message) } else { e.name.clone() };
        dialog_frame("unstash-dialog", 720., title)
            .child(div().pb(px(8.)).text_color(Theme::text_muted()).child(intro))
            .child(div().flex().gap(px(12.)).child(div().id("stash-list").flex_1().max_h(ui_px(220.)).overflow_y_scroll().children(rows)).child(side))
            .child(
                div()
                    .pt(px(12.))
                    .pb(px(4.))
                    .text_color(Theme::text_muted())
                    .child(trf("Files in {name} (click: diff)", &[("name", &entries.get(selected).map(label).unwrap_or_default())])),
            )
            .child(
                div()
                    .id("stash-files")
                    .max_h(ui_px(200.))
                    .overflow_y_scroll()
                    .border_1()
                    .border_color(Theme::divider())
                    .rounded(px(5.))
                    .p(px(4.))
                    .children(file_rows),
            )
            .when(confirm_drop, |x| {
                let what = entries
                    .get(selected)
                    .map(|e| {
                        if shelf {
                            trf("Delete the shelved “{message}”? This cannot be undone.", &[("message", &e.message)])
                        } else {
                            trf("Drop {name} “{message}”? This cannot be undone.", &[("name", &e.name), ("message", &e.message)])
                        }
                    })
                    .unwrap_or_default();
                x.child(
                    div()
                        .mt(px(12.))
                        .p(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .rounded(px(5.))
                        .border_1()
                        .border_color(Theme::divider())
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .child(what),
                        )
                        .child(button("st-drop-no", tr("Cancel"), false).on_click(cx.listener(|this, _, _, cx| {
                            this.stash_cancel_drop(cx);
                        })))
                        .child(
                            button("st-drop-yes", if shelf { tr("Delete") } else { tr("Drop") }, true)
                                .on_click(cx.listener(|this, _, _, cx| this.stash_drop_confirmed(cx))),
                        ),
                )
            })
            .child(
                div()
                    .pt(px(12.))
                    .flex()
                    .items_center()
                    .child(div().flex_1().text_size(ui_px(11.)).text_color(Theme::text_dim()).child(if shelf {
                        tr("↑↓ select · Enter Unshelve · Shift+Enter apply and keep · Delete · Ctrl+D diff · Esc close")
                    } else {
                        tr("↑↓ select · Enter Apply · Shift+Enter Pop · Delete Drop · Ctrl+D diff · Esc close")
                    }))
                    .child(button("st-close", tr("Close"), false).on_click(cx.listener(|this, _, w, cx| {
                        this.set_stash_dialog(None, cx);
                        this.focus_editor(w, cx);
                    }))),
            )
            .into_any_element()
    }
}
