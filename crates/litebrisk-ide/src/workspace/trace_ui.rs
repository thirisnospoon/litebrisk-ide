//! Run › Analyze Stack Trace: a trace from the clipboard (a server's log, a colleague's
//! message) in a tab of the Run window, its places linked to the project's files.

use super::{BottomTool, Workspace};
use crate::terminal_view::TracePaths;
use gpui::{Context, Window};
use i18n::{tr, trf};
use std::path::{Path, PathBuf};

/// The files `text` names: those on this machine as they are, the rest as files of the
/// project by the end of their paths.
pub(super) fn resolve(text: &str, root: &Path, files: &[String]) -> TracePaths {
    let mut found = TracePaths::new();
    let mut elsewhere = Vec::new();
    for path in run::trace::paths(text) {
        // A network path is not looked at: that alone connects to the host it names.
        let local = crate::links::local_path(&path);
        if local && Path::new(&path).is_absolute() && Path::new(&path).is_file() {
            let file = PathBuf::from(&path);
            found.insert(path, file);
        } else {
            elsewhere.push(path);
        }
    }
    found.extend(run::trace::match_files(&elsewhere, files).into_iter().map(|(path, file)| (path, root.join(file))));
    found
}

impl Workspace {
    pub(super) fn analyze_stack_trace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = cx.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default();
        self.open_stack_trace(text, window, cx);
    }

    /// Shows `text` in the Stack Trace tab; without a place in a file in it, the tab asks for
    /// a trace to be pasted there.
    pub(super) fn open_stack_trace(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let (files, root) = (self.files.clone(), self.root.clone());
        let task = cx.background_executor().spawn(async move {
            if run::trace::paths(&text).is_empty() {
                return None;
            }
            let paths = match files {
                Some(f) => resolve(&text, &root, &f.files),
                None => resolve(&text, &root, &project::FileList::scan(&root).files),
            };
            Some((text, paths))
        });
        cx.spawn_in(window, async move |this, cx| {
            let trace = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let (text, paths) = match trace {
                    Some((text, paths)) => {
                        this.status = match paths.len() {
                            0 => tr("The stack trace names no file of this project").into(),
                            n => trf("Files found for the stack trace: {n}", &[("n", &n.to_string())]),
                        };
                        (text, paths)
                    }
                    None => (tr("There is no stack trace in the clipboard. Copy one, then press Ctrl+V here.").to_string(), TracePaths::new()),
                };
                let panel = this.ensure_run_panel(window, cx);
                panel.update(cx, |p, cx| {
                    p.open_trace(text.trim_end(), paths, cx);
                    cx.notify();
                });
                this.bottom = Some(BottomTool::Run);
                window.focus(&gpui::Focusable::focus_handle(&panel, cx));
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_machines_files_as_they_are_the_rest_by_their_ends() {
        let root = Path::new("proj");
        let here = std::env::current_exe().unwrap().with_file_name(format!("litebrisk-trace-{}.py", std::process::id()));
        std::fs::write(&here, "").unwrap();
        let text = format!("  File \"/app/shop/cart.py\", line 3, in f\n  File \"{}\", line 1, in g\n  File \"//host/share/x.py\", line 1, in h\n", here.display());
        let found = resolve(&text, root, &["shop/cart.py".into(), "main.py".into()]);
        let _ = std::fs::remove_file(&here);
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!(found["/app/shop/cart.py"], root.join("shop/cart.py"));
        assert_eq!(found[&here.display().to_string()], here);
    }
}
