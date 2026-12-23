//! Compare Directories: two folders selected in the Project view (Ctrl+D or the right-click menu),
//! or chosen with the folder dialog, open a comparison in a tab (`folder_view.rs`). Copying to
//! the other side shows what it overwrites first and can be undone through Local History.

use super::file_job_ui::{FileLine, Question};
use super::folder_picker_ui::Purpose;
use super::{Tab, Workspace};
use crate::folder_view::{Ask, CompareFn, Compared, FolderEvent, FolderView, Sides};
use compare::{transfer, Ignore, Options, Row};
use gpui::prelude::*;
use gpui::{Context, Entity, Window};
use i18n::{tr, trf};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(super) fn folder_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
}

/// Up to this many folders of a job are reloaded in the tree one by one.
const MAX_RELOADS: usize = 200;

fn compare_local(a: &Path, b: &Path, root: &Path, ask: Ask, progress: &compare::Progress) -> Result<Compared, String> {
    let ignore = if ask.everything { Ignore::default() } else { Ignore::excluded_in(&[a, b], root) };
    let o = Options { ignore_line_ends: ask.ignore_line_ends, whole_seconds: false, ignore_case: platform::fs::IGNORES_CASE };
    let (left, right) = (compare::scan(a, &ignore, progress)?, compare::scan(b, &ignore, progress)?);
    let mut rows = compare::pair(left.entries, right.entries, o);
    if !compare::decide_local(&mut rows, a, b, o, progress) {
        return Err(tr("Cancelled").into());
    }
    let mut unreadable = left.unreadable;
    unreadable.extend(right.unreadable);
    Ok(Compared { rows, unreadable })
}

impl Workspace {
    /// Compare Directories without a selection: the folder dialog, once for each side.
    pub(super) fn choose_folders(&mut self, first: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let start = first.as_deref().and_then(Path::parent).map(Path::to_path_buf).unwrap_or_else(|| self.root.clone());
        let purpose = if first.is_none() { Purpose::CompareFirst } else { Purpose::CompareWith };
        self.compare.folder = first;
        self.choose_folder(purpose, Some(start), window, cx);
    }

    pub(super) fn compare_folder_chosen(&mut self, dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        match self.compare.folder.take() {
            None => self.choose_folders(Some(dir), window, cx),
            Some(first) => self.compare_folders(first, dir, window, cx),
        }
    }

    pub(super) fn compare_folders(&mut self, a: PathBuf, b: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if a == b {
            self.status = tr("This is the same folder: choose another one to compare with").into();
            return;
        }
        // The folders are compared as they are on the disk.
        self.save_all(cx);
        self.compare.multi.clear();
        let root = self.root.clone();
        let (x, y) = (a.clone(), b.clone());
        let compare: CompareFn = Arc::new(move |ask, p| compare_local(&x, &y, &root, ask, p));
        let title = format!("{} ↔ {}", folder_name(&a), folder_name(&b));
        let names = [self.rel(&a), self.rel(&b)];
        self.open_folder_view(title, Sides::Local(a, b), names, compare, window, cx);
    }

    /// Opens a comparison in its tab; one of the same folders is shown again and refreshed.
    pub(super) fn open_folder_view(&mut self, title: String, sides: Sides, names: [String; 2], compare: CompareFn, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.tabs.iter().position(|t| matches!(t, Tab::Folders(v) if v.read(cx).sides == sides)) {
            self.active = Some(i);
            if let Tab::Folders(v) = &self.tabs[i] {
                v.update(cx, |v, cx| v.refresh(cx));
            }
        } else {
            let view = cx.new(|cx| FolderView::new(title, sides, names, compare, cx));
            cx.subscribe_in(&view, window, Self::folder_event).detach();
            self.add_tab(Tab::Folders(view));
        }
        self.focus_editor(window, cx);
        cx.notify();
    }

    fn folder_event(&mut self, view: &Entity<FolderView>, ev: &FolderEvent, window: &mut Window, cx: &mut Context<Self>) {
        let sides = view.read(cx).sides.clone();
        match (ev, sides) {
            (FolderEvent::Open(row), Sides::Local(a, b)) => {
                let (left, right) = (a.join(&row.path), b.join(row.on_right()));
                match (&row.left, &row.right) {
                    _ if !row.is_file() => self.status = tr("Only files can be opened").into(),
                    (Some(_), Some(_)) => self.compare_files(left, right, window, cx),
                    (Some(_), None) => self.open_file(&left, window, cx),
                    _ => self.open_file(&right, window, cx),
                }
                cx.notify();
            }
            (FolderEvent::Open(row), Sides::Server { place, sub }) => self.deploy_open_row(&place, &sub, row, window, cx),
            (FolderEvent::Copy { to_right, rows }, Sides::Local(a, b)) => self.copy_across(view, &a, &b, *to_right, rows, cx),
            (FolderEvent::Copy { to_right, rows }, Sides::Server { place, sub }) => self.deploy_copy_rows(&place, &sub, *to_right, rows, window, cx),
            (FolderEvent::Delete(rows), Sides::Server { place, sub }) => self.deploy_delete_rows(&place, &sub, rows, window, cx),
            (FolderEvent::Delete(_), Sides::Local(..)) => {}
            (FolderEvent::UndoCopy, _) => self.undo_copy(view, cx),
        }
    }

    /// Looks at what the copy would overwrite, asks, copies.
    fn copy_across(&mut self, view: &Entity<FolderView>, a: &Path, b: &Path, to_right: bool, rows: &[Row], cx: &mut Context<Self>) {
        let Some(_) = self.file_job_start(tr("Preparing to copy").into(), 0, true, cx) else { return };
        self.save_all(cx);
        let target = self.rel(if to_right { b } else { a });
        let jobs: Vec<(String, transfer::Copy)> = rows
            .iter()
            .map(|r| {
                let (left, right) = (a.join(&r.path), b.join(r.on_right()));
                let copy = if to_right { transfer::Copy { from: left, to: right } } else { transfer::Copy { from: right, to: left } };
                (r.path.clone(), copy)
            })
            .collect();
        let view = view.clone();
        let task = cx.background_executor().spawn(async move {
            let looked: Vec<(bool, bool)> = jobs.iter().map(|(_, c)| (c.to.exists(), transfer::undoable(&c.to))).collect();
            (jobs, looked)
        });
        cx.spawn(async move |this, cx| {
            let (jobs, looked) = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.file_job_cancelled() {
                    return this.file_job_fail(String::new(), cx);
                }
                let files = jobs
                    .iter()
                    .zip(&looked)
                    .map(|((path, _), (there, undoable))| FileLine {
                        path: path.clone(),
                        note: match (there, undoable) {
                            (false, _) => tr("New").into(),
                            (true, true) => tr("Overwrites the file there").into(),
                            (true, false) => tr("Overwrites the file there for good").into(),
                        },
                        warn: *there && !undoable,
                    })
                    .collect();
                let over = looked.iter().filter(|l| l.0).count();
                let lost = looked.iter().filter(|l| l.0 && !l.1).count();
                let args = [("n", jobs.len().to_string()), ("over", over.to_string()), ("folder", target)];
                let args: Vec<(&str, &str)> = args.iter().map(|(k, v)| (*k, v.as_str())).collect();
                let q = Question {
                    title: tr("Copy to the Other Folder").into(),
                    text: trf("Files to copy to {folder}: {n}, of them overwritten there: {over}.", &args),
                    warning: (lost > 0).then(|| {
                        trf("Cannot be brought back afterwards: {n}. Local History keeps only text of up to 2 MB.", &[("n", &lost.to_string())])
                    }),
                    files,
                    button: tr("Copy"),
                    danger: false,
                };
                let copies = jobs.into_iter().map(|j| j.1).collect();
                this.file_job_ask(q, move |this, cx| this.run_copy(view, copies, cx), cx);
            });
        })
        .detach();
    }

    fn run_copy(&mut self, view: Entity<FolderView>, copies: Vec<transfer::Copy>, cx: &mut Context<Self>) {
        let Some(progress) = self.file_job_start(tr("Copying").into(), copies.len(), true, cx) else { return };
        let task = cx.background_executor().spawn(async move { transfer::copy(&copies, &progress) });
        cx.spawn(async move |this, cx| {
            let out = task.await;
            let _ = this.update(cx, |this, cx| {
                let touched: Vec<PathBuf> = out.done.iter().map(|d| d.path.clone()).collect();
                let n = out.done.len();
                view.update(cx, |v, cx| v.set_undo(out.done, cx));
                this.files_changed_on_disk(&touched, cx);
                let failed = out.failed.into_iter().map(|(p, e)| (this.rel(&p), e)).collect();
                this.file_job_end(trf("Files copied: {n}", &[("n", &n.to_string())]), failed, cx);
            });
        })
        .detach();
    }

    fn undo_copy(&mut self, view: &Entity<FolderView>, cx: &mut Context<Self>) {
        let Some(_) = self.file_job_start(tr("Undoing the copy").into(), 0, false, cx) else { return };
        self.save_all(cx);
        let done = view.update(cx, |v, _| v.take_undo()).unwrap_or_default();
        let touched: Vec<PathBuf> = done.iter().map(|d| d.path.clone()).collect();
        let task = cx.background_executor().spawn(async move { transfer::undo(done) });
        cx.spawn(async move |this, cx| {
            let (n, failed) = task.await;
            let _ = this.update(cx, |this, cx| {
                this.files_changed_on_disk(&touched, cx);
                let failed = failed.into_iter().map(|(p, e)| (this.rel(&p), e)).collect();
                this.file_job_end(trf("Files as they were before the copy: {n}", &[("n", &n.to_string())]), failed, cx);
            });
        })
        .detach();
    }

    /// Files were written by a job: the editors, the tree, Git and the comparisons follow.
    pub(super) fn files_changed_on_disk(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        if !paths.is_empty() {
            self.reload_editors(cx);
            let dirs: std::collections::BTreeSet<&Path> = paths.iter().filter_map(|p| p.parent()).filter(|d| d.starts_with(&self.root)).collect();
            for d in dirs.into_iter().take(MAX_RELOADS) {
                self.reload_tree_near(d);
            }
            self.reindex_files(cx);
            self.refresh_git(cx);
        }
        self.refresh_folder_views(cx);
    }

    pub(super) fn refresh_folder_views(&mut self, cx: &mut Context<Self>) {
        let views: Vec<Entity<FolderView>> = self.all_tabs().filter_map(|t| if let Tab::Folders(v) = t { Some(v.clone()) } else { None }).collect();
        for v in views {
            v.update(cx, |v, cx| v.refresh(cx));
        }
    }
}
