//! The likely cause of an error in the Run window ([`run::explain`]), found off the UI thread
//! from the traceback and the project's own files.

use super::menu_ui::Entry;
use super::Workspace;
use crate::terminal_view::ErrorSource;
use gpui::{Context, Pixels, Point};
use i18n::tr;
use keymap::Action;
use run::traceback::Traceback;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

/// A longer file is not read.
const MAX_SOURCE: u64 = 2 << 20;

/// The text of a file of the project; `None` for any other file, and for one of a library.
pub(super) fn project_source(root: &Path, file: &Path) -> Option<String> {
    let name = file.to_string_lossy();
    if !crate::links::local_path(&name) || !run::traceback::in_project(root, &name) || file.components().any(|c| c == std::path::Component::ParentDir) {
        return None;
    }
    std::fs::metadata(file).ok().filter(|m| m.is_file() && m.len() <= MAX_SOURCE)?;
    std::fs::read_to_string(file).ok()
}

/// The error with its files as this machine names them: those of a run on a host, and those of
/// a pasted stack trace.
pub(super) fn local_trace(source: &ErrorSource) -> Traceback {
    let mut trace = source.trace.clone();
    for f in &mut trace.frames {
        let pasted = source.paths.as_ref().and_then(|p| p.get(&f.file).cloned());
        if let Some(p) = pasted.or_else(|| run::ssh::to_local(&source.cmd.env, &f.file)) {
            f.file = p.display().to_string();
        }
    }
    trace
}

impl Workspace {
    /// A right click in the Run console, or (`more`) the `⋮` of its toolbar.
    pub(super) fn open_console_menu(&mut self, at: Point<Pixels>, more: bool, cx: &mut Context<Self>) {
        let Some(panel) = self.runs.panel.clone() else { return };
        let error = panel.read(cx).error_source(None).is_some();
        let share = self.action_entry(tr("Share Error…"), Action::ShareError, error, false);
        let entries = if more {
            vec![share, self.action_entry(tr("Analyze Stack Trace…"), Action::AnalyzeStackTrace, true, false)]
        } else {
            let copy = Entry::Item {
                label: tr("Copy").into(),
                shortcut: String::new(),
                enabled: panel.read(cx).has_selection(),
                run: Rc::new(move |_, _, cx| panel.update(cx, |p, cx| p.copy_selection(cx))),
            };
            vec![copy, Entry::Separator, share]
        };
        self.open_menu(at, entries, cx);
    }

    /// Open in Browser: the address the program of the active Run tab printed.
    pub(super) fn open_run_server(&mut self, cx: &mut Context<Self>) {
        match self.runs.panel.as_ref().and_then(|p| p.read(cx).server_url()) {
            Some(url) => self.open_web_link(&url, cx),
            None => self.show_toast(tr("No running program has printed the address of a server").into(), false, cx),
        }
    }

    /// The Run window shows another error in tab `tab`.
    pub(super) fn explain_run_error(&mut self, tab: u64, cx: &mut Context<Self>) {
        let Some(panel) = self.runs.panel.clone() else { return };
        let Some(source) = panel.read(cx).error_source(Some(tab)) else { return };
        let (root, cwd): (PathBuf, PathBuf) = (self.root.clone(), source.cmd.cwd.clone());
        let files = self.files.clone();
        let local = local_trace(&source);
        let task = cx.background_executor().spawn(async move {
            let files = files.unwrap_or_else(|| Arc::new(project::FileList::scan(&root)));
            let read = |p: &Path| project_source(&root, p);
            let facts = run::explain::Facts { root: &root, cwd: &cwd, files: &files.files, read: &read, is_stdlib: &index::imports::is_stdlib };
            run::explain::explain(&local, &facts).iter().map(|s| s.text()).collect::<Vec<String>>()
        });
        cx.spawn(async move |_, cx| {
            let sentences = task.await;
            if !sentences.is_empty() {
                let _ = panel.update(cx, |p, cx| p.explain_error(tab, &source.trace, &sentences, cx));
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_projects_own_files_are_read() {
        let dir = std::env::temp_dir().join(format!("litebrisk-notes-{}", std::process::id()));
        let root = dir.join("мій проєкт");
        std::fs::create_dir_all(root.join(".venv/lib/site-packages")).unwrap();
        for f in ["a.py", ".venv/lib/site-packages/b.py", "../out.py"] {
            std::fs::write(root.join(f), "x = 1\n").unwrap();
        }
        assert_eq!(project_source(&root, &root.join("a.py")).as_deref(), Some("x = 1\n"));
        for no in ["missing.py", ".venv/lib/site-packages/b.py", "../out.py"] {
            assert_eq!(project_source(&root, &root.join(no)), None, "{no}");
        }
        assert_eq!(project_source(&root, &dir.join("out.py")), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
