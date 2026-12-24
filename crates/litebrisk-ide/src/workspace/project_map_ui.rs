//! Diagrams › Show Diagram… of the Project tree: which files and folders of the project import which, as a picture in a tab
//! (`graph_view.rs`). `index::import_graph` reads the imports in the background when the map
//! is opened or refreshed. A big project starts with its folders; import cycles are marked.

use super::menu_ui::Entry;
use super::Workspace;
use crate::graph_view::{Data, GraphEvent, GraphView, Item, Link, Tool};
use gpui::prelude::*;
use gpui::{Context, Task, WeakEntity, Window};
use i18n::{tr, trf};
use index::import_graph::{cycles, import_graph, is_code, ImportGraph};
use keymap::Action;
use mermaid::BoxRow;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Up to this many files are drawn one by one at first.
const FILES: usize = 60;

pub(super) struct ProjectMap {
    view: WeakEntity<GraphView>,
    graph: Arc<ImportGraph>,
    /// What is drawn: a folder of the project ("" for all of it), as files or as folders.
    folder: String,
    files: bool,
    /// What was asked for while the imports are read.
    start: Option<Start>,
    /// Stops the reading when the map is closed or read anew.
    cancel: Arc<AtomicBool>,
    reading: Option<Task<()>>,
}

/// What to show first, by its path in the project.
enum Start {
    Folder(String),
    /// With its neighbours only.
    File(String),
}

impl Drop for ProjectMap {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

fn data(graph: &ImportGraph, folder: &str, files: bool) -> Data {
    let level = if files { graph.files_level(folder) } else { graph.folder_level(folder) };
    // An import for types or inside a function does not run when the file is imported: it
    // closes no cycle.
    let edges: Vec<(usize, usize)> = level.links.iter().filter(|l| !l.3).map(|l| (l.0, l.1)).collect();
    let cycle = cycles(level.nodes.len(), &edges);
    let skip = if folder.is_empty() { 0 } else { folder.len() + 1 };
    let items: Vec<Item> = level
        .nodes
        .iter()
        .zip(&cycle)
        .map(|(n, cycle)| {
            let rel = &n.path[skip..];
            let (group, name) = rel.rsplit_once('/').unwrap_or(("", rel));
            let rows = match n.files {
                0 => Vec::new(),
                k => vec![BoxRow { text: trf("{n} files", &[("n", &k.to_string())]), ..Default::default() }],
            };
            Item {
                id: n.path.clone(),
                title: if n.files > 0 { format!("{name}/") } else { name.to_string() },
                group: group.to_string(),
                rows,
                alert: cycle.is_some(),
            }
        })
        .collect();
    let links: Vec<Link> = level
        .links
        .iter()
        .map(|&(from, to, _, late)| Link { from, to, alert: !late && cycle[from].is_some() && cycle[from] == cycle[to], dotted: late, ..Default::default() })
        .collect();
    let loops = cycle.iter().flatten().max().map_or(0, |m| m + 1);
    let count: usize = level.links.iter().map(|l| l.2).sum();
    let mut summary = trf("Files: {n}, imports: {m}", &[("n", &graph.count(folder).to_string()), ("m", &count.to_string())]);
    if loops > 0 {
        summary = format!("{summary} · {}", trf("Import cycles: {n}", &[("n", &loops.to_string())]));
    }
    Data {
        items,
        links,
        frames: true,
        detail: false,
        uses: tr("imports"),
        used_by: tr("imported by"),
        summary,
        empty: tr("There are no Python, JavaScript or TypeScript files here").into(),
    }
}

/// The folder above `folder` that holds more than it; None when nothing else is in the project.
fn above(graph: &ImportGraph, folder: &str) -> Option<String> {
    let mut up = folder;
    while !up.is_empty() {
        up = up.rsplit_once('/').map_or("", |d| d.0);
        if graph.count(up) > graph.count(folder) {
            return Some(up.to_string());
        }
    }
    None
}

impl Workspace {
    /// The Diagrams entry in the context menu of the Project tree, where there is code.
    pub(super) fn diagram_entries(&self, path: &Path) -> Option<Entry> {
        let rel = project::rel_path(&self.root, path)?;
        let files = &self.files.as_ref()?.files;
        let has_code = if path.is_dir() { files.iter().any(|f| is_code(f) && Path::new(f).starts_with(&rel)) } else { is_code(&rel) };
        let entry = self.action_entry(tr("Show Diagram…"), Action::ShowProjectDiagram, true, false);
        has_code.then(|| Entry::Submenu { label: tr("Diagrams").into(), entries: vec![entry] })
    }

    /// Diagrams › Show Diagram…: of the folder or file selected in the Project tree; of the
    /// whole project from elsewhere. An open one reads the imports again.
    pub(super) fn show_project_diagram(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.selected_path().filter(|_| self.tree_focus.is_focused(window));
        let start = selected.and_then(|(_, path, is_dir)| {
            let rel = project::rel_path(&self.root, &path)?;
            Some(if is_dir || !is_code(&rel) { Start::Folder(if is_dir { rel } else { String::new() }) } else { Start::File(rel) })
        });
        let open = self.project_map.as_ref().and_then(|m| m.view.upgrade());
        let view = open.unwrap_or_else(|| {
            let dir = self.root.clone();
            let title = trf("Diagram: {name}", &[("name", &self.project_name())]);
            let v = cx.new(|cx| GraphView::new(title, dir, cx));
            cx.subscribe_in(&v, window, Self::on_map).detach();
            // The graph goes with the tab.
            cx.observe_release(&v, |t, _, _| t.project_map = None).detach();
            self.project_map =
                Some(ProjectMap { view: v.downgrade(), graph: Arc::default(), folder: String::new(), files: true, start: None, cancel: Arc::default(), reading: None });
            v
        });
        if let Some(m) = &mut self.project_map {
            m.start = Some(start.unwrap_or(Start::Folder(String::new())));
        }
        self.read_map(cx);
        self.show_graph(view, window, cx);
    }

    fn read_map(&mut self, cx: &mut Context<Self>) {
        let list = self.files.clone();
        let root = self.root.clone();
        let Some(map) = &mut self.project_map else { return };
        map.cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        map.cancel = cancel.clone();
        if let Some(v) = map.view.upgrade() {
            v.update(cx, |v, cx| v.set_busy(true, cx));
        }
        let task = cx.background_executor().spawn(async move {
            let list = list.unwrap_or_else(|| Arc::new(project::FileList::scan(&root)));
            let roots: Vec<String> = project::Structure::load(&root)
                .import_roots(&root)
                .iter()
                .filter_map(|p| Some(p.strip_prefix(&root).ok()?.to_string_lossy().replace('\\', "/")))
                .collect();
            import_graph(&list, &roots, &cancel)
        });
        map.reading = Some(cx.spawn(async move |this, cx| {
            let graph = task.await;
            let _ = this.update(cx, |t, cx| {
                let Some(m) = &mut t.project_map else { return };
                m.reading = None;
                m.graph = Arc::new(graph);
                let start = match m.start.take() {
                    // The folder may be gone since it was drawn.
                    None if m.graph.count(&m.folder) == 0 => Some(Start::Folder(String::new())),
                    start => start,
                };
                let file = match &start {
                    Some(Start::File(f)) => Some(f.clone()),
                    _ => None,
                };
                if let Some(start) = &start {
                    m.folder = m.graph.descend(if let Start::Folder(f) = start { f } else { "" });
                    m.files = file.is_some() || m.graph.count(&m.folder) <= FILES;
                }
                let view = m.view.upgrade();
                t.draw_map(start.is_some(), cx);
                if let Some((f, v)) = file.zip(view) {
                    v.update(cx, |v, cx| v.show_item(&f, true, cx));
                }
            });
        }));
    }

    fn draw_map(&mut self, fresh: bool, cx: &mut Context<Self>) {
        let Some(m) = &self.project_map else { return };
        let Some(view) = m.view.upgrade() else { return };
        let data = data(&m.graph, &m.folder, m.files);
        let mut tools = Vec::new();
        if above(&m.graph, &m.folder).is_some() {
            tools.push(Tool { id: "map-up", label: tr("Up"), on: false });
        }
        tools.push(Tool { id: "map-folders", label: tr("Folders"), on: !m.files });
        tools.push(Tool { id: "map-files", label: tr("Files"), on: m.files });
        // The import lines behind the red arrows, and which one to move.
        if data.items.iter().any(|i| i.alert) {
            tools.push(Tool { id: "map-cycles", label: tr("Import Cycles"), on: false });
        }
        tools.push(Tool { id: "map-refresh", label: tr("Refresh"), on: false });
        let place = m.folder.clone();
        view.update(cx, |v, cx| {
            v.set_tools(place, tools, cx);
            v.set_data(data, fresh, cx);
        });
    }

    fn on_map(&mut self, _: &gpui::Entity<GraphView>, e: &GraphEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = &mut self.project_map else { return };
        match e {
            GraphEvent::Click(id) | GraphEvent::Open(id) => {
                if m.graph.files.binary_search(id).is_ok() {
                    let path = self.root.join(id);
                    return self.open_file(&path, window, cx);
                }
                m.folder = m.graph.descend(id);
            }
            GraphEvent::Select(_) => return,
            GraphEvent::Toast(text, error) => return self.show_toast(text.clone(), *error, cx),
            GraphEvent::Tool("map-up") => m.folder = above(&m.graph, &m.folder).unwrap_or_default(),
            GraphEvent::Tool("map-refresh") => return self.read_map(cx),
            GraphEvent::Tool("map-cycles") => {
                self.open_report(super::quality_ui::Report::Cycles, window, cx);
                return self.run_report(super::quality_ui::Report::Cycles, window, cx);
            }
            GraphEvent::Tool(id) => m.files = *id == "map-files",
        }
        self.draw_map(true, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use index::import_graph::Import;

    #[test]
    fn folders_files_and_cycles() {
        let files = ["app/a.py", "app/b.py", "app/x/c.py", "lib/d.py", "main.py"].map(String::from).to_vec();
        let i = |from, to, late| Import { from, to, late };
        let g = ImportGraph { files, imports: vec![i(0, 1, false), i(1, 0, false), i(2, 3, false), i(3, 2, true), i(4, 0, false)] };
        let d = data(&g, "", false);
        assert_eq!(d.items.iter().map(|i| (i.title.as_str(), i.rows.len(), i.alert)).collect::<Vec<_>>(), [("app/", 1, false), ("lib/", 1, false), ("main.py", 0, false)]);
        let d = data(&g, "", true);
        assert_eq!(d.items.iter().map(|i| (i.group.as_str(), i.alert)).collect::<Vec<_>>(), [("app", true), ("app", true), ("app/x", false), ("lib", false), ("", false)]);
        assert_eq!(d.links.iter().map(|l| (l.alert, l.dotted)).collect::<Vec<_>>(), [(true, false), (true, false), (false, false), (false, true), (false, false)]);
        let d = data(&g, "app", true);
        assert_eq!(d.items.iter().map(|i| i.group.as_str()).collect::<Vec<_>>(), ["", "", "x"]);
        assert_eq!((above(&g, "app/x"), above(&g, "")), (Some("app".into()), None));
        assert!(data(&ImportGraph::default(), "", true).items.is_empty());
    }
}
