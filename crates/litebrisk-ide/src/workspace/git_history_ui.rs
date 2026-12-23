//! Git > Show History (a file) and Show History for Selection (lines of it): the commits
//! that touched it, newest first, with the selected commit's patch on the right. Enter or a
//! double click opens the whole file's diff for that commit.

use super::git_merge_ui::{button, dialog_frame, GitDialog};
use super::git_ui::{file_name, fmt_time};
use super::menu_ui::Entry;
use super::Workspace;
use crate::editor::Editor;
use crate::theme::ui_px;
use crate::theme::Theme;
use git::{Commit, FileChange, FileStatus};
use gpui::prelude::*;
use gpui::{div, px, Context, Entity, KeyDownEvent, Window};
use i18n::{tr, trf};
use std::path::Path;
use std::rc::Rc;

const LIMIT: usize = 500;
/// Patch lines shown in the preview (the full diff is one Enter away).
const PATCH_LINES: usize = 3000;

pub struct HistoryDialog {
    pub rel: String,
    /// 1-based lines for Show History for Selection.
    pub lines: Option<(usize, usize)>,
    pub commits: Vec<Commit>,
    /// `git log -L` gives the patches with the commits.
    line_patches: Vec<String>,
    pub selected: usize,
    pub patch: String,
    pub loading: bool,
}

impl Workspace {
    fn history<'a>(&self, cx: &'a mut gpui::App) -> Option<super::vcs_model::VcsMut<'a, HistoryDialog>> {
        self.vcs_mut(
            cx,
            |m| match m.git.as_ref()?.dialog.as_ref()? {
                GitDialog::History(d) => Some(d),
                _ => None,
            },
            |m| match m.git.as_mut()?.dialog.as_mut()? {
                GitDialog::History(d) => Some(d),
                _ => None,
            },
        )
    }

    /// The editor's selected lines (1-based), when the selection spans text.
    pub(super) fn selected_lines(ed: &Entity<Editor>, cx: &Context<Self>) -> Option<(usize, usize)> {
        let b = &ed.read(cx).buffer;
        let r = b.primary().range();
        if r.is_empty() {
            return None;
        }
        let (l0, _) = b.pos_to_line_col(r.start);
        let (l1, c1) = b.pos_to_line_col(r.end);
        // A selection that ends at the start of a line does not include that line.
        let l1 = if c1 == 0 && l1 > l0 { l1 - 1 } else { l1 };
        Some((l0 + 1, l1 + 1))
    }

    /// The Git submenu of the tree and editor context menus, for a file of the repository.
    pub(super) fn git_menu_entry(&self, path: &Path, editor: Option<&Entity<Editor>>, cx: &Context<Self>) -> Option<Entry> {
        let g = self.git(cx)?;
        if path.is_dir() {
            // The repository's own folder has no path in it.
            if g.repo.rel(path).is_none() && !platform::fs::same_path(path, g.repo.root()) {
                return None;
            }
            let p = path.to_path_buf();
            let who = Entry::Item { label: tr("Who Knows This…").into(), shortcut: String::new(), enabled: true, run: Rc::new(move |this, _, cx| this.who_knows(&p, None, cx)) };
            return Some(Entry::Submenu { label: "Git".into(), entries: vec![who] });
        }
        g.repo.rel(path)?;
        let item = |label: String, enabled: bool, run: super::menu_ui::MenuFn| Entry::Item { label, shortcut: String::new(), enabled, run };
        let action = |a: keymap::Action, enabled: bool| self.action_entry(tr(self.action_title(a)), a, enabled, true);
        let changed = self.file_status(path, cx).is_some();
        let mut v = Vec::new();
        if editor.is_some() {
            v.extend([action(keymap::Action::ShowDiff, changed), action(keymap::Action::RollbackChanges, changed), Entry::Separator]);
        }
        let p = path.to_path_buf();
        v.push(item(
            tr("Compare with Branch…").into(),
            g.branches.iter().any(|b| !b.current),
            Rc::new(move |this, window, cx| {
                let pos = window.mouse_position();
                this.compare_with_branch_menu(&p, pos, cx)
            }),
        ));
        let p = path.to_path_buf();
        v.push(item(tr("Show History").into(), true, Rc::new(move |this, _, cx| this.show_history(&p, None, cx))));
        if let Some(lines) = editor.and_then(|ed| Self::selected_lines(ed, cx)) {
            let p = path.to_path_buf();
            let label = trf("Show History for Selection (lines {from}–{to})", &[("from", &lines.0.to_string()), ("to", &lines.1.to_string())]);
            v.push(item(label, true, Rc::new(move |this, _, cx| this.show_history(&p, Some(lines), cx))));
        }
        let p = path.to_path_buf();
        let lines = editor.and_then(|ed| Some((ed.clone(), Self::selected_lines(ed, cx)?)));
        v.push(item(tr("Who Knows This…").into(), true, Rc::new(move |this, _, cx| this.who_knows(&p, lines.clone(), cx))));
        if editor.is_some() {
            v.push(action(keymap::Action::Annotate, true));
            v.push(Entry::Separator);
            v.push(action(keymap::Action::CopyGitHubLink, true));
            if self.pulls.on_github() && settings::issues() {
                v.push(action(keymap::Action::CreateIssue, true));
            }
        }
        Some(Entry::Submenu { label: "Git".into(), entries: v })
    }

    /// Git > Show History: the active editor's file (its selection, if any).
    pub(super) fn show_file_history_action(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = self.active_editor().cloned() else {
            return self.show_toast(tr("Open a file to see its history").into(), false, cx);
        };
        let Some(path) = ed.read(cx).path.clone() else { return };
        let lines = Self::selected_lines(&ed, cx);
        self.show_history(&path, lines, cx);
    }

    /// Copy GitHub Link: the selected lines (or the caret's) of the active editor's file at the
    /// current commit, on the site of the repository's remote.
    pub(super) fn copy_github_link(&mut self, cx: &mut Context<Self>) {
        use git::LinkError as E;
        let Some(ed) = self.active_editor().cloned() else {
            self.status = tr("Copy GitHub Link: open a file first").into();
            return;
        };
        let repo = self.git(cx).map(|g| g.repo.clone());
        let e = ed.read(cx);
        let target = repo.and_then(|repo| {
            let (rel, rev) = match (&e.revision, &e.path) {
                (Some((rel, rev)), _) => (rel.clone(), Some(rev.clone())),
                (None, path) => (repo.rel(path.as_ref()?)?, None),
            };
            Some((repo, rel, rev))
        });
        let Some((repo, rel, rev)) = target else {
            return self.show_toast(tr("Copy GitHub Link: the file is not under Git").into(), true, cx);
        };
        let caret = e.caret_line_col().0 + 1;
        let lines = Self::selected_lines(&ed, cx).unwrap_or((caret, caret));
        let text = ed.read(cx).buffer.rope().clone();
        let task = cx.background_executor().spawn(async move { repo.permalink(&rel, rev.as_deref(), &text.to_string(), lines, &forge::gitlab_hosts()) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                let problem = match res {
                    Ok(link) => {
                        this.status = match (link.pushed, link.differs) {
                            (true, false) => trf("Copied {url}", &[("url", &link.url)]),
                            (true, true) => tr("Link copied. The file has changes that are not in the commit it shows").into(),
                            (false, false) => tr("Link copied. It works once the current commit is pushed").into(),
                            (false, true) => tr("Link copied. It works once the current commit is pushed, and the file has changes that are not in it").into(),
                        };
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(link.url));
                        cx.notify();
                        return;
                    }
                    Err(E::NoCommit) => tr("Copy GitHub Link: the repository has no commit yet").into(),
                    Err(E::NotInCommit) => tr("Copy GitHub Link: the file is not in the current commit").into(),
                    Err(E::NoRemote) => tr("Copy GitHub Link: the repository has no remote").into(),
                    Err(E::UnknownHost(Some(host))) => trf("Copy GitHub Link: how links to {host} look is not known", &[("host", &host)]),
                    Err(E::UnknownHost(None)) => tr("Copy GitHub Link: no remote is on a web site").into(),
                    Err(E::Git(e)) => trf("Copy GitHub Link: {e}", &[("e", &e.to_string())]),
                };
                this.show_toast(problem, true, cx);
            });
        })
        .detach();
    }

    pub(super) fn show_history(&mut self, path: &Path, lines: Option<(usize, usize)>, cx: &mut Context<Self>) {
        let Some(mut g) = self.git_mut(cx) else { return };
        let Some(rel) = g.repo.rel(path) else {
            drop(g);
            return self.show_toast(trf("{file} is not in the repository", &[("file", &path.display().to_string())]), true, cx);
        };
        g.dialog = Some(GitDialog::History(HistoryDialog {
            rel: rel.clone(),
            lines,
            commits: Vec::new(),
            line_patches: Vec::new(),
            selected: 0,
            patch: String::new(),
            loading: true,
        }));
        let repo = g.repo.clone();
        drop(g);
        let task = cx.background_executor().spawn(async move {
            match lines {
                Some((a, b)) => repo.line_log(&rel, a, b, LIMIT).map(|v| v.into_iter().unzip()),
                None => repo.file_log(&rel, LIMIT).map(|c| (c, Vec::new())),
            }
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(mut d) = this.history(cx) else { return };
                d.loading = false;
                match res {
                    Ok((commits, patches)) => {
                        d.commits = commits;
                        d.line_patches = patches;
                        drop(d);
                        this.history_select(0, cx);
                    }
                    Err(e) => {
                        drop(d);
                        this.show_toast(trf("Cannot read the history: {err}", &[("err", &e.to_string())]), true, cx)
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn history_select(&mut self, i: usize, cx: &mut Context<Self>) {
        let repo = self.git(cx).map(|g| g.repo.clone());
        let Some(mut d) = self.history(cx) else { return };
        let Some(hash) = d.commits.get(i.min(d.commits.len().saturating_sub(1))).map(|c| c.hash.clone()) else { return };
        d.selected = i.min(d.commits.len() - 1);
        let mut fetch = None;
        match (d.line_patches.get(d.selected).cloned(), repo) {
            (Some(p), _) => d.patch = p,
            (None, Some(repo)) => {
                fetch = Some((repo, hash, d.rel.clone(), d.selected));
                d.patch = tr("Loading…").into();
            }
            _ => d.patch = String::new(),
        }
        drop(d);
        // `git log --follow` + `git show` per row: off the UI thread, so holding ↓ in a long
        // history scrolls instead of freezing. A stale answer (the selection moved on
        // meanwhile) is dropped.
        if let Some((repo, hash, rel, sel)) = fetch {
            let task = cx.background_executor().spawn(async move {
                let path = repo.path_in_commit(&hash, &rel);
                repo.file_patch(&hash, &path).unwrap_or_else(|e| e.to_string())
            });
            cx.spawn(async move |this, cx| {
                let patch = task.await;
                let _ = this.update(cx, |this, cx| {
                    let Some(mut d) = this.history(cx).filter(|d| d.selected == sel) else { return };
                    d.patch = patch;
                    drop(d);
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// The whole file's diff for the selected commit (the dialog closes so the tab shows).
    pub(super) fn history_open_diff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.history(cx) else { return };
        let Some(c) = d.commits.get(d.selected) else { return };
        let (hash, rel) = (c.hash.clone(), d.rel.clone());
        let first = c.parents.is_empty();
        drop(d);
        let Some(mut g) = self.git_mut(cx) else { return };
        let repo = g.repo.clone();
        g.dialog = None;
        drop(g);
        let status = if first { FileStatus::Added } else { FileStatus::Modified };
        // The file's name in that commit (`git log --follow`) off the UI thread.
        let h = hash.clone();
        let task = cx.background_executor().spawn(async move { repo.path_in_commit(&h, &rel) });
        cx.spawn_in(window, async move |this, cx| {
            let path = task.await;
            let _ = this.update_in(cx, |this, window, cx| this.show_commit_diff(&hash, &FileChange { path, old_path: None, status }, window, cx));
        })
        .detach();
        cx.notify();
    }

    /// The selected commit's version against the local file (Show Diff with Working Tree).
    pub(super) fn history_compare_local(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.history(cx) else { return };
        let Some(c) = d.commits.get(d.selected) else { return };
        let (hash, rel) = (c.hash.clone(), d.rel.clone());
        drop(d);
        let Some(mut g) = self.git_mut(cx) else { return };
        let repo = g.repo.clone();
        g.dialog = None;
        drop(g);
        let short = hash[..hash.len().min(8)].to_string();
        let (h, r) = (hash.clone(), rel.clone());
        let task = cx.background_executor().spawn(async move { repo.path_in_commit(&h, &r) });
        cx.spawn_in(window, async move |this, cx| {
            let path = task.await;
            let _ = this.update_in(cx, |this, window, cx| this.compare_with_rev(&rel, &hash, &path, &short, window, cx));
        })
        .detach();
        cx.notify();
    }

    pub(super) fn history_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sel) = self.history(cx).map(|d| d.selected) else { return self.push_key(e, window, cx) };
        match e.keystroke.key.as_str() {
            "up" => self.history_select(sel.saturating_sub(1), cx),
            "down" => self.history_select(sel + 1, cx),
            "pageup" => self.history_select(sel.saturating_sub(15), cx),
            "pagedown" => self.history_select(sel + 15, cx),
            "enter" => self.history_open_diff(window, cx),
            "d" if e.keystroke.modifiers.control => self.history_open_diff(window, cx),
            _ => {}
        }
    }

    pub(super) fn render_history_dialog(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let d = match self.git(cx)?.dialog.as_ref()? {
            GitDialog::History(d) => d,
            _ => return self.render_push_dialog(cx),
        };
        let rows = d.commits.iter().enumerate().map(|(i, c)| {
            let on = i == d.selected;
            div()
                .id(("hist-row", i))
                .w_full()
                .h(ui_px(24.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(4.))
                .cursor_pointer()
                .when(on, |x| x.bg(Theme::selection_row()))
                .when(!on, |x| x.hover(|s| s.bg(Theme::hover_row())))
                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(c.subject.clone()))
                .child(div().text_color(Theme::text_muted()).text_size(ui_px(12.)).whitespace_nowrap().child(c.author.clone()))
                .child(div().w(px(90.)).text_color(Theme::text_dim()).text_size(ui_px(12.)).whitespace_nowrap().child(fmt_time(c.time)))
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |this, e: &gpui::MouseDownEvent, w, cx| {
                        this.history_select(i, cx);
                        if e.click_count == 2 {
                            this.history_open_diff(w, cx);
                        }
                    }),
                )
        });
        let patch_lines = d
            .patch
            .lines()
            .filter(|l| !(l.starts_with("diff --git") || l.starts_with("index ") || l.starts_with("--- ") || l.starts_with("+++ ")))
            .take(PATCH_LINES)
            .enumerate()
            .map(|(i, l)| {
                let (bg, fg) = if l.starts_with('+') {
                    (Some(Theme::diff_added_bg()), Theme::text())
                } else if l.starts_with('-') {
                    (Some(Theme::diff_deleted_bg()), Theme::text())
                } else if l.starts_with("@@") {
                    (None, Theme::accent())
                } else {
                    (None, Theme::text_muted())
                };
                div().id(("hist-patch", i)).px(px(6.)).h(ui_px(19.)).whitespace_nowrap().when_some(bg, |x, c| x.bg(c)).text_color(fg).child(if l.is_empty() {
                    " ".to_string()
                } else {
                    l.to_string()
                })
            });
        let selected = d.commits.get(d.selected);
        let what = match d.lines {
            Some((a, b)) => trf("History for {file} lines {from}–{to}", &[("file", file_name(&d.rel)), ("from", &a.to_string()), ("to", &b.to_string())]),
            None => trf("History for {file}", &[("file", file_name(&d.rel))]),
        };
        let info = if d.loading {
            tr("Loading…").to_string()
        } else if d.commits.is_empty() {
            tr("No commits: the file is not committed yet").to_string()
        } else {
            format!("{} · {}", trf("{n} commit(s)", &[("n", &d.commits.len().to_string())]), d.rel)
        };
        let more = self.git(cx).map(|g| g.repo.root().join(&d.rel)).map(|p| self.show_history_more(p, cx));
        Some(
            dialog_frame("history-dialog", 1100., &what)
                .h(ui_px(620.))
                .child(div().pb(px(8.)).flex().items_center().text_color(Theme::text_muted()).child(div().flex_1().min_w_0().truncate().child(info)).children(more))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .gap(px(10.))
                        .child(div().id("hist-list").w(gpui::relative(0.4)).max_w(px(430.)).flex_none().overflow_y_scroll().children(rows))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .children(selected.map(|c| {
                                    div().pb(px(6.)).text_size(ui_px(12.)).text_color(Theme::text_muted()).child(format!(
                                        "{} · {} <{}> · {}",
                                        c.short(),
                                        c.author,
                                        c.email,
                                        fmt_time(c.time)
                                    ))
                                }))
                                .child(
                                    div()
                                        .id("hist-patch")
                                        .flex_1()
                                        .min_h_0()
                                        .overflow_scroll()
                                        .border_1()
                                        .border_color(Theme::divider())
                                        .bg(Theme::editor_bg())
                                        .font_family(settings::editor_font())
                                        .text_size(ui_px(12.5))
                                        .children(patch_lines),
                                ),
                        ),
                )
                .child(
                    div()
                        .pt(px(10.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .text_size(ui_px(11.))
                                .text_color(Theme::text_dim())
                                .child(tr("↑↓ select · Enter, Ctrl+D or double click: full diff · Esc close")),
                        )
                        .child(button("hist-local", tr("Compare with Local"), false).on_click(cx.listener(|this, _, w, cx| this.history_compare_local(w, cx))))
                        .child(button("hist-diff", tr("Show Diff"), false).on_click(cx.listener(|this, _, w, cx| this.history_open_diff(w, cx))))
                        .child(button("hist-close", tr("Close"), true).on_click(cx.listener(|this, _, w, cx| {
                            if let Some(mut g) = this.git_mut(cx) {
                                g.dialog = None;
                            }
                            this.focus_editor(w, cx);
                            cx.notify();
                        }))),
                )
                .into_any_element(),
        )
    }
}
