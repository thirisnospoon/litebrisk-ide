//! Debugging notebook cells: a cell runs in its kernel under a file name of its own, and the
//! debugger attached to the kernel knows the cell by it. Here those names meet the cells'
//! editors, so breakpoints, the execution line and values work as in a file.

use super::*;
use crate::notebook_view::NotebookView;
use i18n::{tr, trf};

impl Workspace {
    /// The cell that ran as `path`.
    pub(in crate::workspace) fn cell_of(&self, path: &Path, cx: &gpui::App) -> Option<(Entity<NotebookView>, Entity<Editor>)> {
        self.notebooks().find_map(|nb| nb.read(cx).debugged_cells().find(|(p, ..)| *p == path).map(|(_, _, e)| (nb.clone(), e.clone())))
    }

    /// The open editor the debugger calls `path`: a file's or a cell's.
    pub(super) fn debug_editor(&self, path: &Path, cx: &gpui::App) -> Option<Entity<Editor>> {
        self.editors().find(|e| e.read(cx).path.as_deref() == Some(path)).cloned().or_else(|| self.cell_of(path, cx).map(|(_, e)| e))
    }

    /// Every editor that can show the debugger's marks.
    pub(super) fn debug_editors(&self, cx: &gpui::App) -> Vec<Entity<Editor>> {
        let cells = self.notebooks().flat_map(|nb| nb.read(cx).debugged_cells().map(|(_, _, e)| e.clone()));
        self.editors().cloned().chain(cells).collect()
    }

    /// What the debugger calls this editor's text.
    pub(super) fn debug_path(&self, ed: &Entity<Editor>, cx: &gpui::App) -> Option<PathBuf> {
        ed.read(cx).path.clone().or_else(|| self.notebooks().find_map(|nb| nb.read(cx).debugged_cells().find(|(_, _, e)| *e == ed).map(|(p, ..)| p.clone())))
    }

    /// The breakpoints of files and of the cells the debugger knows.
    pub(super) fn debug_breakpoints(&self, cx: &gpui::App) -> Vec<(PathBuf, Vec<(usize, Breakpoint)>)> {
        let cells = self.notebooks().flat_map(|nb| nb.read(cx).debugged_cells().map(|(p, _, e)| (p.clone(), e.read(cx).breakpoint_list())));
        let mut all = self.all_breakpoints(cx);
        all.extend(cells.filter(|(_, l)| !l.is_empty()));
        all
    }

    /// The kernel of `nb` waits for a debugger on `port`: attach, then the cell runs.
    pub(in crate::workspace) fn attach_to_cell(&mut self, nb: Entity<NotebookView>, uid: u64, port: u16, window: &mut Window, cx: &mut Context<Self>) {
        let same = |d: &DebugModel| d.cell.as_ref().is_some_and(|c| c.notebook.entity_id() == nb.entity_id());
        let session = self.debug_tab(&DebugHow::default(), same, window, cx);
        let (names, title, dir) = {
            let v = nb.read(cx);
            let names: Vec<(PathBuf, String)> = v.debugged_cells().map(|(p, n, _)| (p.clone(), trf("Cell {n}", &[("n", &n.to_string())]))).collect();
            (names, v.title.clone(), v.path.parent().map(Path::to_path_buf))
        };
        self.status = trf("Debugging '{name}'", &[("name", &title)]);
        session.update(cx, |d, cx| {
            d.last = None;
            d.last_attach = None;
            d.last_repeat = None;
            d.hunted = None;
            d.cell = Some(DebuggedCell { notebook: nb.downgrade(), uid });
            d.cell_names = names;
            d.cwd = dir.unwrap_or_else(|| d.root.clone());
            let intro = trf("Debugging '{name}'", &[("name", &title)]);
            d.start(Adapter::Kernel(port), None, title, intro, ("attach", dap::attach_listening_args(true)), None, cx);
        });
        cx.notify();
    }

    /// A debugged cell is over.
    pub(in crate::workspace) fn cell_debugged(&mut self, nb: &Entity<NotebookView>, uid: u64, cx: &mut Context<Self>) {
        let mine = |d: &DebugModel| d.is_live() && d.cell.as_ref().is_some_and(|c| c.uid == uid && c.notebook.entity_id() == nb.entity_id());
        if let Some(session) = self.debugs.list.iter().find(|d| mine(d.read(cx))).cloned() {
            self.status = tr("The cell finished").into();
            session.update(cx, |d, cx| d.cell_finished(cx));
        }
    }
}

impl DebugModel {
    /// What the Frames list calls a frame's file: its name, or the notebook's cell.
    pub(super) fn frame_file(&self, f: &Frame) -> String {
        let Some(p) = &f.path else { return String::new() };
        match self.cell_names.iter().find(|(c, _)| c == p) {
            Some((_, name)) => name.clone(),
            None => p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
        }
    }
}

/// Names IPython itself keeps in a notebook's namespace: `In`, `Out`, `_`, `_i3`, `exit`.
pub(super) fn is_ipython_name(name: &str) -> bool {
    if matches!(name, "In" | "Out" | "exit" | "quit" | "get_ipython" | "_" | "__" | "___" | "_i" | "_ii" | "_iii" | "_dh" | "_ih" | "_oh") {
        return true;
    }
    let n = name.strip_prefix("_i").or_else(|| name.strip_prefix('_')).unwrap_or("");
    !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::is_ipython_name;

    #[test]
    fn ipython_names() {
        for n in ["In", "_", "_i", "_i12", "_3", "_dh"] {
            assert!(is_ipython_name(n), "{n}");
        }
        for n in ["i", "_x", "_id", "_i1a", "Out2", "__name__"] {
            assert!(!is_ipython_name(n), "{n}");
        }
    }
}
