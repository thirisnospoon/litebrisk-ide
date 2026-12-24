//! Split into Commits: a large change (what is checked in the Commit window, or a commit that
//! is not pushed) divided into several commits. `git::Repo::split_*` proposes the groups by
//! rules; here hunks are dragged between them, messages are written, and the sum is compared
//! with the original after every step. Nothing is committed until all of it adds up, and
//! Undo Git Action takes the result back at once.

use super::git_flow_ui::{field, FlowDialog};
use super::git_merge_ui::{button, dialog_frame};
use super::Workspace;
use crate::commit_guard;
use crate::editor::Editor;
use crate::theme::{mono_font, ui_px, Theme};
use crate::ui_kit::OneLine as _;
use git::{CommitError, CommitRun, FileChange, FileStatus, GitError, Split, SplitKind, SplitSource};
use gpui::prelude::*;
use gpui::{div, px, uniform_list, Context, Entity, Focusable, KeyDownEvent, ScrollStrategy, SharedString, UniformListScrollHandle, Window};
use i18n::{mark, tr, trf};
use std::collections::{BTreeSet, HashSet};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Lines of a hunk in the preview.
const PREVIEW: usize = 400;

struct Group {
    message: String,
    parts: Vec<usize>,
}

/// A row of the list on the left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    /// The commit of this number, or what stays out (the number after the last).
    Head(usize),
    Part { group: usize, part: usize },
}

impl Row {
    fn group(self) -> usize {
        match self {
            Row::Head(g) | Row::Part { group: g, .. } => g,
        }
    }
}

enum Check {
    Running,
    /// Everything together is the original.
    Same,
    Failed(String),
}

pub(super) struct SplitDialog {
    /// `None` while the change is read.
    split: Option<Arc<Split>>,
    files: Vec<FileChange>,
    groups: Vec<Group>,
    /// Parts that stay local changes.
    left: Vec<usize>,
    selected: Row,
    /// Hunks marked with Ctrl+click: they move together.
    marked: BTreeSet<usize>,
    message: Entity<Editor>,
    /// The commit whose message is in the field.
    editing: Option<usize>,
    check: Check,
    /// Bumped with every change of the groups: an older check is dropped.
    gen: u64,
    /// Stops what runs for this dialog.
    cancel: Arc<AtomicBool>,
    committing: bool,
    /// Keys and private files the commits would add: asked about once.
    danger: Option<String>,
    error: Option<String>,
    scroll: UniformListScrollHandle,
}

impl Drop for SplitDialog {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl SplitDialog {
    pub fn fields(&self) -> Vec<Entity<Editor>> {
        if self.editing.is_some() { vec![self.message.clone()] } else { Vec::new() }
    }

    /// What stays out exists for local changes only: a commit is divided as a whole.
    fn may_leave(&self) -> bool {
        self.split.as_ref().is_some_and(|s| s.source == SplitSource::Uncommitted)
    }

    fn rows(&self) -> Vec<Row> {
        let mut v = Vec::new();
        let all = self.groups.iter().map(|g| &g.parts).chain(self.may_leave().then_some(&self.left));
        for (group, parts) in all.enumerate() {
            v.push(Row::Head(group));
            v.extend(parts.iter().map(|&part| Row::Part { group, part }));
        }
        v
    }

    fn parts_of(&mut self, group: usize) -> &mut Vec<usize> {
        if group < self.groups.len() { &mut self.groups[group].parts } else { &mut self.left }
    }

    /// The hunks a move takes: the marked ones if `part` is among them.
    fn moving(&self, part: usize) -> Vec<usize> {
        if self.marked.contains(&part) { self.marked.iter().copied().collect() } else { vec![part] }
    }

    /// Takes the hunks out of their groups; `to` gets them, in the order of the change.
    fn move_parts(&mut self, parts: &[usize], to: usize) {
        for g in &mut self.groups {
            g.parts.retain(|p| !parts.contains(p));
        }
        self.left.retain(|p| !parts.contains(p));
        let target = self.parts_of(to);
        target.extend(parts);
        target.sort_unstable();
        self.marked.clear();
        if let Some(&part) = parts.first() {
            self.selected = Row::Part { group: to, part };
        }
    }

    /// Commits without hunks go away.
    fn tidy(&mut self) {
        let mut at = self.selected.group();
        for i in (0..self.groups.len()).rev() {
            if self.groups[i].parts.is_empty() {
                self.groups.remove(i);
                at -= usize::from(at > i);
            }
        }
        let last = self.groups.len() + usize::from(self.may_leave());
        at = at.min(last.saturating_sub(1));
        self.selected = match self.selected {
            Row::Part { part, .. } => Row::Part { group: at, part },
            Row::Head(_) => Row::Head(at),
        };
    }
}

/// Hunks under the mouse.
#[derive(Clone)]
struct DraggedParts {
    part: usize,
    label: SharedString,
}

impl gpui::Render for DraggedParts {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .h(ui_px(24.))
            .px(px(10.))
            .flex()
            .items_center()
            .rounded(px(5.))
            .bg(Theme::selection_row())
            .opacity(0.9)
            .font_family(crate::theme::ui_font())
            .text_size(ui_px(13.))
            .text_color(Theme::text())
            .map(crate::ui_kit::floating)
            .child(self.label.clone())
    }
}

fn kind_note(k: SplitKind) -> &'static str {
    match k {
        SplitKind::Formatting => mark("spacing and blank lines only"),
        SplitKind::Dependencies => mark("dependencies with their lock file"),
        SplitKind::Rename => mark("a rename with its uses"),
        SplitKind::Code => mark("files that belong together"),
        SplitKind::Settings => mark("settings"),
        SplitKind::Translations => mark("translations"),
        SplitKind::Docs => mark("documentation"),
    }
}

/// "orders.py:12" and its folder, "+3 −1".
fn part_label(s: &Split, part: usize) -> (String, String, String) {
    let (p, f) = (&s.parts[part], s.file(part));
    let (dir, name) = f.path.rsplit_once('/').unwrap_or(("", &f.path));
    let text = match (&p.hunk, f.status) {
        (Some(_), _) => format!("{name}:{}", p.new.start + 1),
        (None, Some(FileStatus::Added)) => trf("{file} (new)", &[("file", name)]),
        (None, Some(FileStatus::Deleted)) => trf("{file} (deleted)", &[("file", name)]),
        (None, Some(FileStatus::Renamed)) => trf("{file} (was {old})", &[("file", name), ("old", f.old_path.as_deref().unwrap_or_default())]),
        _ => trf("{file} (whole file)", &[("file", name)]),
    };
    let count = if f.binary { tr("binary").to_string() } else { format!("+{} −{}", p.new.len(), p.old.len()) };
    (text, dir.to_string(), count)
}

impl Workspace {
    fn split_dialog(&mut self) -> Option<&mut SplitDialog> {
        match &mut self.flow.dialog {
            Some(FlowDialog::Split(d)) => Some(d),
            _ => None,
        }
    }

    /// Git › Uncommitted Changes › Split into Commits…: what is checked in the Commit window.
    pub(super) fn open_split_changes(&mut self, cx: &mut Context<Self>) {
        self.save_all(cx);
        let Some((files, excluded, message)) = self.git(cx).map(|g| {
            let (files, excluded) = g.chosen_changes();
            (files, excluded, g.message.read(cx).text_string())
        }) else {
            return;
        };
        if files.is_empty() {
            return self.show_toast(tr("Check the changes to split in the Commit window first").into(), true, cx);
        }
        let read = files.clone();
        self.read_split(files, move |r, cancel| r.split_uncommitted(&read, &excluded, &message, cancel), cx);
    }

    /// Git log › Split Commit…
    pub(super) fn open_split_commit(&mut self, hash: String, cx: &mut Context<Self>) {
        self.read_split(Vec::new(), move |r, cancel| r.split_commit(&hash, cancel), cx);
    }

    fn read_split(&mut self, files: Vec<FileChange>, read: impl FnOnce(&git::Repo, &AtomicBool) -> git::Result<Split> + Send + 'static, cx: &mut Context<Self>) {
        let Some(repo) = self.git(cx).map(|g| g.repo.clone()) else { return };
        self.popup = None;
        let message = field("", cx);
        cx.observe(&message, |this, _, cx| this.split_message_typed(cx)).detach();
        let cancel = Arc::new(AtomicBool::new(false));
        self.flow.dialog = Some(FlowDialog::Split(SplitDialog {
            split: None,
            files,
            groups: Vec::new(),
            left: Vec::new(),
            selected: Row::Head(0),
            marked: BTreeSet::new(),
            message,
            editing: None,
            check: Check::Running,
            gen: 0,
            cancel: cancel.clone(),
            committing: false,
            danger: None,
            error: None,
            scroll: UniformListScrollHandle::new(),
        }));
        let stop = cancel.clone();
        let task = cx.background_executor().spawn(async move { read(&repo, &stop) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                // Closed, or another one opened meanwhile.
                let Some(d) = this.split_dialog().filter(|d| Arc::ptr_eq(&d.cancel, &cancel)) else { return };
                match res {
                    Ok(s) => {
                        d.groups = s.groups.iter().map(|g| Group { message: g.message.clone(), parts: g.parts.clone() }).collect();
                        d.left = s.left.clone();
                        d.split = Some(Arc::new(s));
                        this.split_changed(cx);
                    }
                    Err(e) => {
                        this.flow.dialog = None;
                        this.show_toast(trf("Cannot split it: {error}", &[("error", &e.to_string())]), true, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The groups are not what they were: their sum is worked out again.
    fn split_changed(&mut self, cx: &mut Context<Self>) {
        let Some(repo) = self.git(cx).map(|g| g.repo.clone()) else { return };
        let Some(d) = self.split_dialog() else { return };
        d.tidy();
        d.gen += 1;
        d.check = Check::Running;
        (d.danger, d.error) = (None, None);
        let Some(split) = d.split.clone() else { return };
        let (gen, cancel) = (d.gen, d.cancel.clone());
        let groups: Vec<Vec<usize>> = d.groups.iter().map(|g| g.parts.clone()).collect();
        self.split_show_message(cx);
        let stop = cancel.clone();
        let task = cx.background_executor().spawn(async move { repo.split_check(&split, &groups, &stop) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(d) = this.split_dialog().filter(|d| d.gen == gen && Arc::ptr_eq(&d.cancel, &cancel)) else { return };
                d.check = match res {
                    Ok(c) if c.same => Check::Same,
                    Ok(_) => Check::Failed(tr("The commits together are not the original change").into()),
                    Err(e) => Check::Failed(e.to_string()),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Puts the selected commit's message into the field.
    fn split_show_message(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.split_dialog() else { return };
        let group = Some(d.selected.group()).filter(|&g| g < d.groups.len());
        d.editing = group;
        let text = group.map(|g| d.groups[g].message.clone()).unwrap_or_default();
        let field = d.message.clone();
        if field.read(cx).text_string() != text {
            field.update(cx, |e, cx| e.replace_all_text(&text, cx));
        }
    }

    fn split_message_typed(&mut self, cx: &mut Context<Self>) {
        let Some(FlowDialog::Split(d)) = &self.flow.dialog else { return };
        let text = d.message.read(cx).text_string();
        if let Some(d) = self.split_dialog() {
            if let Some(g) = d.editing.and_then(|i| d.groups.get_mut(i)) {
                g.message = text;
            }
        }
        cx.notify();
    }

    fn split_select(&mut self, row: Row, mark: bool, cx: &mut Context<Self>) {
        let Some(d) = self.split_dialog() else { return };
        match row {
            Row::Part { part, .. } if mark => {
                if let Row::Part { part: first, .. } = d.selected {
                    if d.marked.is_empty() {
                        d.marked.insert(first);
                    }
                }
                if !d.marked.remove(&part) {
                    d.marked.insert(part);
                }
            }
            _ => d.marked.clear(),
        }
        d.selected = row;
        self.split_show_message(cx);
        cx.notify();
    }

    /// Hunks dropped on a commit, or on one of its hunks.
    fn split_drop(&mut self, part: usize, to: usize, cx: &mut Context<Self>) {
        let Some(d) = self.split_dialog().filter(|d| !d.committing) else { return };
        let parts = d.moving(part);
        d.move_parts(&parts, to);
        self.split_changed(cx);
    }

    /// The selected hunks into a commit of their own after the one they are in.
    fn split_new_group(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.split_dialog().filter(|d| !d.committing) else { return };
        let Row::Part { group, part } = d.selected else { return };
        let parts = d.moving(part);
        let Some(split) = &d.split else { return };
        let file = &split.file(part).path;
        let message = format!("Change {}", file.rsplit('/').next().unwrap_or(file));
        let at = (group + 1).min(d.groups.len());
        d.groups.insert(at, Group { message, parts: Vec::new() });
        d.move_parts(&parts, at);
        self.split_changed(cx);
    }

    /// The selected commit joins the one above; the messages are put together.
    fn split_join(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.split_dialog().filter(|d| !d.committing) else { return };
        let g = d.selected.group();
        if g == 0 || g >= d.groups.len() {
            return;
        }
        let from = d.groups.remove(g);
        let into = &mut d.groups[g - 1];
        into.parts.extend(from.parts);
        into.parts.sort_unstable();
        into.message = format!("{}\n\n{}", into.message.trim_end(), from.message.trim());
        d.selected = Row::Head(g - 1);
        self.split_changed(cx);
    }

    /// Alt+↑/↓: a commit changes its place, a hunk goes to the next commit.
    fn split_move(&mut self, up: bool, cx: &mut Context<Self>) {
        let Some(d) = self.split_dialog().filter(|d| !d.committing) else { return };
        let g = d.selected.group();
        let last = d.groups.len() + usize::from(d.may_leave());
        let to = if up { g.checked_sub(1) } else { Some(g + 1).filter(|t| *t < last) };
        let Some(to) = to else { return };
        match d.selected {
            Row::Head(_) if g < d.groups.len() && to < d.groups.len() => {
                d.groups.swap(g, to);
                d.selected = Row::Head(to);
            }
            Row::Head(_) => return,
            Row::Part { part, .. } => {
                let parts = d.moving(part);
                d.move_parts(&parts, to);
            }
        }
        self.split_changed(cx);
        self.split_scroll();
    }

    fn split_scroll(&mut self) {
        let Some(d) = self.split_dialog() else { return };
        if let Some(i) = d.rows().iter().position(|r| *r == d.selected) {
            d.scroll.scroll_to_item(i, ScrollStrategy::Center);
        }
    }

    pub(super) fn split_key(&mut self, e: &KeyDownEvent, typing: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let m = e.keystroke.modifiers;
        let key = e.keystroke.key.as_str();
        if key == "enter" && m.control {
            self.split_commit(cx);
            return true;
        }
        if typing {
            // Esc leaves the message, not the dialog with everything arranged in it.
            if key == "escape" {
                window.focus(&self.focus);
                cx.notify();
            }
            return key == "escape";
        }
        let Some(d) = self.split_dialog() else { return false };
        let rows = d.rows();
        let at = rows.iter().position(|r| *r == d.selected).unwrap_or(0);
        match key {
            "escape" => self.split_close(window, cx),
            "up" | "down" if m.alt => self.split_move(key == "up", cx),
            "up" | "down" | "home" | "end" => {
                let to = match key {
                    "up" => at.saturating_sub(1),
                    "down" => at + 1,
                    "home" => 0,
                    _ => usize::MAX,
                };
                if let Some(&row) = rows.get(to.min(rows.len().saturating_sub(1))) {
                    self.split_select(row, false, cx);
                    self.split_scroll();
                }
            }
            "n" if !m.modified() => self.split_new_group(cx),
            "j" if !m.modified() => self.split_join(cx),
            _ => {}
        }
        true
    }

    /// Esc and Cancel: stops the commits being made (the branch goes back), else closes.
    fn split_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.split_dialog() {
            Some(d) if d.committing => d.cancel.store(true, Ordering::Relaxed),
            _ => self.close_flow(window, cx),
        }
    }

    pub(super) fn split_commit(&mut self, cx: &mut Context<Self>) {
        let opts = self.commit_options(cx);
        let allowed = commit_guard::allowed(&self.root);
        let Some(d) = self.split_dialog().filter(|d| !d.committing && matches!(d.check, Check::Same) && !d.groups.is_empty()) else { return };
        let Some(split) = d.split.clone() else { return };
        if let Some(i) = d.groups.iter().position(|g| g.message.trim().is_empty()) {
            d.error = Some(trf("Commit {n} has no message", &[("n", &(i + 1).to_string())]));
            return cx.notify();
        }
        let groups: Vec<(String, Vec<usize>)> = d.groups.iter().map(|g| (g.message.clone(), g.parts.clone())).collect();
        let uncommitted = d.may_leave();
        // The same look for keys and private files as before any other commit; asked once.
        let guard = opts.guard && uncommitted && d.danger.is_none();
        let left: HashSet<usize> = d.left.iter().copied().collect();
        let files = d.files.clone();
        let cancel = d.cancel.clone();
        let job = move |r: &git::Repo| {
            if guard {
                let (files, partial) = committed_files(&split, &files, &left);
                match commit_guard::check(r, &files, &partial, opts.max_file_mb, &allowed) {
                    Ok(found) if !found.is_empty() => {
                        let first: Vec<String> = found.iter().take(3).map(|f| format!("{}: {}", f.path, f.message())).collect();
                        let text = trf("Not committed yet. This should not be in a commit: {what}", &[("what", &first.join("; "))]);
                        return (Err(GitError(text.clone())), Some(text));
                    }
                    Ok(_) => {}
                    Err(e) => return (Err(GitError(trf("The commit could not be checked for keys and passwords: {e}", &[("e", &e.to_string())]))), None),
                }
            }
            let res = r.split_run(&split, &groups, &CommitRun { hooks: opts.run_hooks, cancel: &cancel });
            let res = res.map_err(|e| match e {
                CommitError::Hook(h) => GitError(trf("the {hook} hook stopped it, and the branch is as it was. {output}", &[("hook", &h.hook), ("output", h.output.trim())])),
                CommitError::Git(e) => e,
            });
            (res, None)
        };
        let done = move |this: &mut Self, ok: bool, danger: Option<String>, cx: &mut Context<Self>| {
            if !ok {
                let said = this.toast.as_ref().map(|t| t.0.to_string());
                if let Some(d) = this.split_dialog() {
                    d.committing = false;
                    // Set if the user stopped it: what comes next needs a new one.
                    d.cancel = Arc::new(AtomicBool::new(false));
                    d.error = if danger.is_some() { None } else { said };
                    d.danger = danger;
                    this.toast = None;
                }
                return;
            }
            this.flow.dialog = None;
            if uncommitted {
                this.committed(false, cx);
            }
        };
        if self.git_op_with(tr("Split into Commits"), job, done, cx) {
            if let Some(d) = self.split_dialog() {
                d.committing = true;
                d.error = None;
            }
        }
        cx.notify();
    }

    pub(super) fn render_split(&self, d: &SplitDialog, window: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let of_commit = matches!(d.split.as_ref().map(|s| &s.source), Some(SplitSource::Commit(_)));
        let frame = dialog_frame("split-dialog", 980., if of_commit { tr("Split Commit") } else { tr("Split into Commits") });
        let Some(split) = &d.split else {
            return frame
                .child(div().py(px(8.)).text_color(Theme::text_muted()).child(tr("Reading the changes…")))
                .child(div().flex().justify_end().child(button("split-stop", tr("Cancel"), false).on_click(cx.listener(|this, _, w, cx| this.split_close(w, cx)))))
                .into_any_element();
        };
        let count = d.rows().len();
        let list = uniform_list("split-list", count, cx.processor(|this, range: Range<usize>, _, cx| this.split_rows(range, cx))).size_full().track_scroll(d.scroll.clone());
        let border = |x: gpui::Div| x.border_1().border_color(Theme::divider()).rounded(px(5.)).overflow_hidden();
        let typing = d.message.read(cx).focus_handle(cx).is_focused(window);
        let commits = d.groups.len();
        let in_commits: usize = d.groups.iter().map(|g| g.parts.len()).sum();
        let (note, color) = match &d.check {
            Check::Running => (tr("Adding the commits up…").to_string(), Theme::text_muted()),
            Check::Failed(e) => (e.clone(), Theme::error()),
            Check::Same => {
                let n = [("n", in_commits.to_string()), ("all", split.parts.len().to_string())];
                let n = [("n", n[0].1.as_str()), ("all", n[1].1.as_str())];
                let text = if d.left.is_empty() {
                    trf("{n} of {all} changes are in the commits: together they are the original exactly", &n)
                } else {
                    trf("{n} of {all} changes are in the commits, the others stay local: together they are the original exactly", &n)
                };
                (text, Theme::text_muted())
            }
        };
        let ready = matches!(d.check, Check::Same) && commits > 0 && !d.committing;
        let go = match (d.committing, commits, d.danger.is_some()) {
            (true, ..) => tr("Committing…"),
            (_, _, true) => tr("Commit Anyway"),
            _ => tr("Make the Commits"),
        };
        let tool = |id: &'static str, label: &'static str| button(id, tr(label), false).h(ui_px(24.)).px(px(9.));
        let is_part = matches!(d.selected, Row::Part { .. });
        let selected = d.selected.group();
        let text = |t: String, c: gpui::Hsla| div().pt(px(6.)).text_size(ui_px(12.)).text_color(c).child(t);
        frame
            .child(div().pb(px(8.)).text_size(ui_px(12.)).text_color(Theme::text_muted()).child(tr("Proposed by simple rules, from the first commit to the last. Drag a change to the commit it belongs to; Ctrl+click takes several.")))
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .h(ui_px(372.))
                    .min_h(ui_px(180.))
                    .flex_shrink()
                    .child(border(div()).w(gpui::relative(0.44)).flex_shrink_0().child(list))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .when_some(d.editing, |x, i| {
                                x.child(div().text_size(ui_px(12.)).text_color(Theme::text_muted()).child(trf("Message of commit {n}", &[("n", &(i + 1).to_string())]))).child(
                                    border(div())
                                        .when(typing, |x| x.border_color(Theme::accent()))
                                        .h(ui_px(74.))
                                        .flex_shrink_0()
                                        .bg(Theme::editor_bg())
                                        .font_family(mono_font())
                                        .child(d.message.clone()),
                                )
                            })
                            .child(border(div()).flex_1().min_h_0().bg(Theme::editor_bg()).child(split_preview(split, d.selected))),
                    ),
            )
            .child(
                div()
                    .pt(px(8.))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(4.))
                    .child(tool("split-new", mark("New Commit")).when(!is_part, |x| x.opacity(0.5)).on_click(cx.listener(|this, _, _, cx| this.split_new_group(cx))))
                    .child(tool("split-join", mark("Join with the One Above")).when(selected == 0 || selected >= commits, |x| x.opacity(0.5)).on_click(cx.listener(|this, _, _, cx| this.split_join(cx))))
                    .child(tool("split-up", mark("↑ Up")).on_click(cx.listener(|this, _, _, cx| this.split_move(true, cx))))
                    .child(tool("split-down", mark("↓ Down")).on_click(cx.listener(|this, _, _, cx| this.split_move(false, cx)))),
            )
            .child(text(note, color))
            .when(!split.later.is_empty(), |x| {
                x.child(text(trf("The commits after it are written again with the same content: {n}", &[("n", &split.later.len().to_string())]), Theme::text_muted()))
            })
            .when(split.signed, |x| x.child(text(tr("There are signed commits among them: the new ones will not be signed").into(), Theme::warning())))
            .children(d.danger.clone().map(|t| text(t, Theme::warning())))
            .children(d.error.clone().map(|t| div().id("split-error").max_h(ui_px(70.)).overflow_y_scroll().child(text(t, Theme::error()))))
            .child(
                div()
                    .pt(px(10.))
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().one_line().text_size(ui_px(11.)).text_color(Theme::text_dim()).child(tr("Alt+↑↓ move · N new commit · J join · Tab message · Ctrl+Enter commit · Esc close")))
                    .child(button("split-cancel", tr("Cancel"), false).on_click(cx.listener(|this, _, w, cx| this.split_close(w, cx))))
                    .child(button("split-go", go, true).when(!ready, |x| x.opacity(0.5)).on_click(cx.listener(|this, _, _, cx| this.split_commit(cx)))),
            )
            .into_any_element()
    }

    fn split_rows(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let Some(FlowDialog::Split(d)) = &self.flow.dialog else { return Vec::new() };
        let Some(split) = d.split.clone() else { return Vec::new() };
        let rows = d.rows();
        let small = |t: String| div().flex_shrink_0().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(t);
        range
            .filter_map(|i| Some((i, *rows.get(i)?)))
            .map(|(i, row)| {
                let to = row.group();
                let on = row == d.selected || matches!(row, Row::Part { part, .. } if d.marked.contains(&part));
                let base = div()
                    .id(("split-row", i))
                    .w_full()
                    .h(ui_px(25.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .cursor_pointer()
                    .when(on, |x| x.bg(Theme::selection_row()))
                    .when(!on, |x| x.hover(|s| s.bg(Theme::hover_row())))
                    .drag_over::<DraggedParts>(|s, _, _, _| s.bg(Theme::accent().opacity(0.3)))
                    .on_drop(cx.listener(move |this, p: &DraggedParts, _, cx| this.split_drop(p.part, to, cx)))
                    .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                        window.focus(&this.focus);
                        this.split_select(row, ev.modifiers().control, cx)
                    }));
                match row {
                    Row::Head(g) => {
                        let (title, note) = match d.groups.get(g) {
                            Some(x) => {
                                let subject = x.message.trim().lines().next().unwrap_or_default().to_string();
                                let kind = split.groups.iter().find(|p| p.parts == x.parts).map(|p| tr(kind_note(p.kind)).to_string());
                                (format!("{}  {}", g + 1, if subject.is_empty() { tr("(no message)").to_string() } else { subject }), kind.unwrap_or_else(|| x.parts.len().to_string()))
                            }
                            None => (tr("Stays as local changes").to_string(), d.left.len().to_string()),
                        };
                        base.when(g > 0, |x| x.border_t_1().border_color(Theme::divider()))
                            .child(div().flex_1().min_w_0().one_line().font_weight(gpui::FontWeight::SEMIBOLD).child(title))
                            .child(small(note))
                            .into_any_element()
                    }
                    Row::Part { part, .. } => {
                        let (label, dir, count) = part_label(&split, part);
                        let several = if d.marked.contains(&part) { d.marked.len() } else { 1 };
                        let shown = if several > 1 { trf("{n} changes", &[("n", &several.to_string())]) } else { label.clone() };
                        base.pl(px(22.))
                            .on_drag(DraggedParts { part, label: shown.into() }, |p, _, _, cx| cx.new(|_| p.clone()))
                            .child(div().flex_shrink_0().max_w(gpui::relative(0.7)).one_line().child(label))
                            .child(div().flex_1().min_w_0().one_line().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(dir))
                            .child(small(count))
                            .into_any_element()
                    }
                }
            })
            .collect()
    }
}

/// What the commits take, as a partial commit names it: the files, and in some of them what is
/// left out.
fn committed_files(split: &Split, files: &[FileChange], left: &HashSet<usize>) -> (Vec<FileChange>, Vec<(String, HashSet<String>)>) {
    let mut taken = Vec::new();
    let mut partial = Vec::new();
    for f in files {
        let of = |p: &usize| split.file(*p).path == f.path;
        let parts: Vec<usize> = (0..split.parts.len()).filter(of).collect();
        let out: HashSet<String> = parts.iter().filter(|p| left.contains(p)).filter_map(|&p| split.parts[p].hunk.clone()).collect();
        if !parts.is_empty() && parts.iter().all(|p| left.contains(p)) {
            continue;
        }
        if !out.is_empty() {
            partial.push((f.path.clone(), out));
        }
        taken.push(f.clone());
    }
    (taken, partial)
}

/// The selected hunk, or the files of the selected commit.
fn split_preview(split: &Split, selected: Row) -> gpui::AnyElement {
    let Row::Part { part, .. } = selected else {
        return div().p(px(10.)).text_size(ui_px(12.)).text_color(Theme::text_muted()).font_family(crate::theme::ui_font()).child(tr("Select a change to see it")).into_any_element();
    };
    let f = split.file(part);
    let line = |sign: &str, text: &str, bg: gpui::Hsla| div().px(px(8.)).h(ui_px(18.)).flex_shrink_0().whitespace_nowrap().bg(bg).child(format!("{sign} {}", text.replace('\t', "    ")));
    let (old, new) = split.lines(part);
    let shown = old.len().min(PREVIEW) + new.len().min(PREVIEW);
    let more = old.len() + new.len() - shown;
    let head = div().px(px(8.)).py(px(4.)).flex_shrink_0().font_family(crate::theme::ui_font()).text_size(ui_px(12.)).text_color(Theme::text_muted()).child(f.path.clone());
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(head)
        .child(
            div()
                .id("split-preview")
                .flex_1()
                .min_h_0()
                .overflow_scroll()
                .flex()
                .flex_col()
                .font_family(mono_font())
                .text_size(ui_px(12.))
                .when(f.binary, |x| x.child(div().p(px(8.)).text_color(Theme::text_muted()).child(tr("A binary file, or not UTF-8 text: it goes whole"))))
                .children(old.iter().take(PREVIEW).map(|l| line("−", l, Theme::diff_deleted_bg())))
                .children(new.iter().take(PREVIEW).map(|l| line("+", l, Theme::diff_added_bg())))
                .when(more > 0, |x| x.child(div().p(px(8.)).text_color(Theme::text_dim()).child(trf("… and {n} more lines", &[("n", &more.to_string())])))),
        )
        .into_any_element()
}

/// Smoke helpers: what the dialog shows, and the moves a user makes.
#[cfg(feature = "smoke")]
impl Workspace {
    /// (message, labels of the changes) per commit, then what stays out.
    pub(super) fn split_smoke_groups(&self) -> Option<Vec<(String, Vec<String>)>> {
        let Some(FlowDialog::Split(d)) = &self.flow.dialog else { return None };
        let s = d.split.as_ref()?;
        let labels = |parts: &[usize]| parts.iter().map(|&p| part_label(s, p).0).collect::<Vec<_>>();
        Some(d.groups.iter().map(|g| (g.message.clone(), labels(&g.parts))).chain([(String::new(), labels(&d.left))]).collect())
    }

    pub(super) fn split_smoke_ready(&self) -> bool {
        matches!(&self.flow.dialog, Some(FlowDialog::Split(d)) if matches!(d.check, Check::Same) && !d.committing)
    }

    pub(super) fn split_smoke_error(&self) -> Option<String> {
        match &self.flow.dialog {
            Some(FlowDialog::Split(d)) => d.error.clone().or_else(|| d.danger.clone()),
            _ => None,
        }
    }

    /// Drops the change with this label on commit `to`, as the mouse would.
    pub(super) fn split_smoke_drop(&mut self, label: &str, to: usize, cx: &mut Context<Self>) -> bool {
        let Some(FlowDialog::Split(d)) = &self.flow.dialog else { return false };
        let Some(s) = &d.split else { return false };
        let Some(part) = (0..s.parts.len()).find(|&p| part_label(s, p).0 == label) else { return false };
        self.split_drop(part, to, cx);
        true
    }

    pub(super) fn split_smoke_message(&mut self, group: usize, text: &str, cx: &mut Context<Self>) {
        self.split_select(Row::Head(group), false, cx);
        if let Some(d) = self.split_dialog() {
            d.message.clone().update(cx, |e, cx| e.replace_all_text(text, cx));
        }
    }
}
