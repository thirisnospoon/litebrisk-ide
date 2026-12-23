//! What the Git features beside the everyday ones share: their dialogs (Undo Git Action,
//! Worktrees, the search for a broken commit, Split into Commits, Who Knows This, Forgotten Work,
//! a copy of a pull request), the state a refresh reads for them, the Undo link
//! of a notification, and showing one commit in the log.

use super::git_bisect_ui::{BisectDialog, BisectUi};
use super::git_experts_ui::ExpertsDialog;
use super::git_leftovers_ui::{LeftoversDialog, LeftoversNote};
use super::git_split_ui::SplitDialog;
use super::git_undo_ui::UndoDialog;
use super::git_worktrees_ui::WorktreesDialog;
use super::review_copy_ui::RemoveCopy;
use super::{BottomTool, Workspace};
use crate::editor::Editor;
use crate::theme::{ui_px, Theme};
use git::{Bisect, GitAction, Repo, Worktree};
use gpui::prelude::*;
use gpui::{div, px, AnyWindowHandle, Context, Entity, Focusable, KeyDownEvent, Window};
use i18n::tr;
use keymap::Action;
use run::hooks::ConfigMark;
use std::time::Duration;

/// A notification with an Undo link stays this long.
const UNDO_SHOWN: Duration = Duration::from_secs(10);

pub(super) enum FlowDialog {
    Undo(UndoDialog),
    Worktrees(WorktreesDialog),
    Bisect(BisectDialog),
    Split(SplitDialog),
    Experts(ExpertsDialog),
    Leftovers(LeftoversDialog),
    RemoveCopy(RemoveCopy),
}

pub(super) struct GitFlow {
    /// Tabs come back without a window at hand.
    pub window: AnyWindowHandle,
    pub dialog: Option<FlowDialog>,
    /// What the Undo link undoes, and the notification (`toast_gen`) it stands in.
    undo: Option<(u64, GitAction)>,
    pub bisect: BisectUi,
    pub tabs: super::branch_tabs_ui::BranchTabs,
    /// The commit to select once the log is read.
    reveal: Option<String>,
    /// What the Branches popup says about forgotten work.
    pub leftovers: LeftoversNote,
}

impl GitFlow {
    pub fn new(window: &Window) -> Self {
        Self { window: window.window_handle(), dialog: None, undo: None, bisect: Default::default(), tabs: Default::default(), reveal: None, leftovers: Default::default() }
    }
}

/// Read with every status refresh. A repository without worktrees and searches pays for looking
/// at a folder and two files.
#[derive(Clone, Default)]
pub(super) struct Extras {
    /// All working trees; empty when there is only this one.
    pub worktrees: Vec<Worktree>,
    pub bisect: Option<Bisect>,
    /// Changes stashed by a search that ended elsewhere wait to be put back.
    pub stash_waits: bool,
}

impl Extras {
    pub fn read(repo: &Repo) -> Self {
        Extras {
            worktrees: if repo.has_worktrees() { repo.worktrees().unwrap_or_default() } else { Vec::new() },
            bisect: repo.bisect_state().unwrap_or_default(),
            stash_waits: repo.bisect_stash_waits(),
        }
    }

    /// The other worktree that has the local branch `name` checked out.
    pub fn home_of(&self, name: &str) -> Option<&Worktree> {
        self.worktrees.iter().find(|w| !w.current && !w.gone && w.branch.as_deref() == Some(name))
    }
}

pub(super) fn field(text: &str, cx: &mut Context<Workspace>) -> Entity<Editor> {
    cx.new(|cx| {
        let mut e = Editor::scratch(text, cx);
        e.buffer.auto_pairs = false;
        e.is_field = true;
        e
    })
}

/// A small text button in a row or a bar.
pub(super) fn small_button(id: impl Into<gpui::ElementId>, label: &'static str, primary: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_shrink_0()
        .h(ui_px(22.))
        .px(px(8.))
        .flex()
        .items_center()
        .rounded(px(4.))
        .cursor_pointer()
        .text_size(ui_px(12.))
        .when(primary, |d| d.bg(Theme::accent()).text_color(Theme::on_accent()))
        .when(!primary, |d| d.border_1().border_color(Theme::divider()))
        .map(|d| crate::ui_kit::button_states(d, primary))
        .child(label)
}

impl Workspace {
    /// The Git actions with a dialog or a view of their own. True when `action` is one of them.
    pub(super) fn git_flow_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) -> bool {
        use Action as A;
        let ours = [A::UndoGitAction, A::Worktrees, A::FindBrokenCommit, A::OthersCommits, A::InstallGitHooks, A::RunGitHooks, A::SplitChanges, A::WhoKnows, A::ForgottenWork];
        if !ours.contains(&action) {
            return false;
        }
        if self.git(cx).is_none() {
            self.show_toast(tr("Version control is not enabled for this project").into(), true, cx);
            return true;
        }
        match action {
            A::UndoGitAction => self.open_undo(cx),
            A::Worktrees => self.open_worktrees(None, window, cx),
            A::FindBrokenCommit => self.open_bisect(None, window, cx),
            A::OthersCommits => self.show_others_commits(cx),
            A::SplitChanges => self.open_split_changes(cx),
            A::WhoKnows => self.who_knows_action(cx),
            A::ForgottenWork => self.open_leftovers(cx),
            A::InstallGitHooks => self.install_git_hooks(window, cx),
            _ => self.run_git_hooks(ConfigMark::All, window, cx),
        }
        true
    }

    /// The project configures hooks of pre-commit.
    pub(super) fn has_git_hooks(&self, cx: &gpui::App) -> bool {
        self.git(cx).is_some_and(|g| g.repo.abs(run::hooks::CONFIG).is_file())
    }

    /// The rows these features add to VCS Operations.
    pub(super) fn flow_popup_actions(&self, cx: &gpui::App) -> Vec<Action> {
        let mut v = vec![Action::SplitChanges, Action::WhoKnows, Action::UndoGitAction, Action::Worktrees, Action::ForgottenWork, Action::FindBrokenCommit];
        if settings::current().team_news {
            v.push(Action::OthersCommits);
        }
        if self.has_git_hooks(cx) {
            v.extend([Action::InstallGitHooks, Action::RunGitHooks]);
        }
        v
    }

    pub(super) fn close_flow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flow.dialog = None;
        self.focus_editor(window, cx);
        cx.notify();
    }

    /// The text fields of the open dialog: keys typed there belong to them.
    pub(super) fn flow_fields(&self) -> Vec<Entity<Editor>> {
        match &self.flow.dialog {
            Some(FlowDialog::Worktrees(d)) => d.fields(),
            Some(FlowDialog::Bisect(d)) => d.fields(),
            Some(FlowDialog::Split(d)) => d.fields(),
            _ => Vec::new(),
        }
    }

    /// Keys of the open dialog. False lets a key typed in one of its fields reach the field.
    pub(super) fn flow_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // A popup or the folder picker over the dialog has the keys.
        if self.popup.is_some() || self.folder_picker.is_some() {
            return false;
        }
        let m = e.keystroke.modifiers;
        let key = e.keystroke.key.as_str();
        let fields = self.flow_fields();
        let focused = fields.iter().position(|f| f.read(cx).focus_handle(cx).is_focused(window));
        if key == "tab" && !m.control && !m.alt && !fields.is_empty() {
            let n = fields.len();
            let next = focused.map_or(0, |i| if m.shift { (i + n - 1) % n } else { (i + 1) % n });
            window.focus(&fields[next].read(cx).focus_handle(cx));
            cx.notify();
            return true;
        }
        let taken = match &self.flow.dialog {
            None => return false,
            Some(FlowDialog::Undo(_)) => self.undo_key(key, window, cx),
            Some(FlowDialog::Worktrees(_)) => self.worktrees_key(key, focused.is_some(), window, cx),
            Some(FlowDialog::Bisect(_)) => self.bisect_key(key, window, cx),
            Some(FlowDialog::Split(_)) => self.split_key(e, focused.is_some(), window, cx),
            Some(FlowDialog::Experts(_)) => {
                if matches!(key, "escape" | "enter") {
                    self.close_flow(window, cx);
                }
                true
            }
            Some(FlowDialog::Leftovers(_)) => self.leftovers_key(key, window, cx),
            Some(FlowDialog::RemoveCopy(_)) => self.review_copy_key(key, window, cx),
        };
        cx.notify();
        taken || focused.is_none()
    }

    pub(super) fn render_flow_dialog(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        // The folder picker sits in its place while a folder is chosen.
        if self.folder_picker.is_some() {
            return None;
        }
        let body = match self.flow.dialog.as_ref()? {
            FlowDialog::Undo(d) => self.render_undo(d, cx),
            FlowDialog::Worktrees(d) => self.render_worktrees(d, window, cx),
            FlowDialog::Bisect(d) => self.render_bisect_dialog(d, window, cx),
            FlowDialog::Split(d) => self.render_split(d, window, cx),
            FlowDialog::Experts(d) => self.render_experts(d, cx),
            FlowDialog::Leftovers(d) => self.render_leftovers(d, cx),
            FlowDialog::RemoveCopy(d) => self.render_remove_copy(d, cx),
        };
        Some(div().absolute().top_0().left_0().size_full().flex().justify_center().items_start().pt(px(50.)).occlude().child(body).into_any_element())
    }

    // --- The Undo link --------------------------------------------------------------------

    /// After a Git operation: if it did something that can be undone, the notification it left
    /// gets an Undo link.
    pub(super) fn offer_undo(&mut self, started: i64, cx: &mut Context<Self>) {
        if !settings::current().undo_link || self.toast.is_none() {
            return;
        }
        let Some(repo) = self.git(cx).map(|g| g.repo.clone()) else { return };
        let gen = self.toast_gen;
        let task = cx.background_executor().spawn(async move { repo.last_action().filter(|a| a.time >= started) });
        cx.spawn(async move |this, cx| {
            let Some(action) = task.await else { return };
            let shown = this.update(cx, |this, cx| {
                if this.toast_gen != gen || this.toast.is_none() {
                    return None;
                }
                this.toast_gen += 1;
                this.flow.undo = Some((this.toast_gen, action));
                cx.notify();
                Some(this.toast_gen)
            });
            let Some(gen) = shown.ok().flatten() else { return };
            cx.background_executor().timer(UNDO_SHOWN).await;
            let _ = this.update(cx, |this, cx| {
                if this.toast_gen == gen {
                    this.toast = None;
                    this.flow.undo = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// What the notification on screen offers to undo.
    pub(super) fn toast_undo(&self) -> Option<&GitAction> {
        self.flow.undo.as_ref().filter(|u| u.0 == self.toast_gen).map(|u| &u.1)
    }

    pub(super) fn toast_undo_clicked(&mut self, cx: &mut Context<Self>) {
        let Some(a) = self.toast_undo().cloned() else { return };
        self.toast = None;
        self.flow.undo = None;
        self.undo_git_action(a, cx);
    }

    // --- One commit in the log ------------------------------------------------------------

    /// Shows the commit `hash` in the Git log, selected with its details.
    pub(super) fn reveal_commit(&mut self, hash: String, cx: &mut Context<Self>) {
        self.bottom = Some(BottomTool::Git);
        self.flow.reveal = Some(hash);
        self.reveal_pending(cx);
        // The log is read only while the window is open.
        self.refresh_git_now(cx);
        cx.notify();
    }

    /// Selects the commit asked for, if the log has it by now. One the filters leave out is
    /// looked for by its hash.
    pub(super) fn reveal_pending(&mut self, cx: &mut Context<Self>) {
        let Some(hash) = self.flow.reveal.clone() else { return };
        let Some(g) = self.git(cx).filter(|g| g.log_read()) else { return };
        let short = hash[..hash.len().min(12)].to_string();
        match g.log.iter().position(|c| c.hash == hash) {
            Some(i) => {
                g.scroll_log_to(i);
                self.flow.reveal = None;
                self.select_log(i, cx);
            }
            // Asked for already, and it is not there: nothing to show.
            None if g.filter.query.text == short => self.flow.reveal = None,
            None => self.set_log_text(&short, cx),
        }
    }
}
