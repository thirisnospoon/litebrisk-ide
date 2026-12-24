//! Profiler › Call Graph: who called whom in the last profiled run, as a picture in a tab
//! (`graph_view.rs`). The project's own functions first; the libraries' around them on request.

use super::refactor_ui::plural;
use super::Workspace;
use crate::graph_view::{Data, GraphEvent, GraphView, Item, Link, Tool};
use gpui::prelude::*;
use gpui::{Context, Entity, WeakEntity, Window};
use i18n::{mark, tr, trf};
use mermaid::BoxRow;
use run::call_graph::{self, Graph};
use run::profile::Profile;
use std::path::Path;

pub(super) struct CallGraph {
    view: WeakEntity<GraphView>,
    libraries: bool,
}

fn data(p: &Profile, g: &Graph, root: &Path) -> Data {
    let ms = |s: f64| format!("{:.1} ms", s * 1000.);
    let item = |n: &call_graph::Node| {
        let r = &p.rows[n.row];
        let file = r.file.replace('\\', "/");
        let group = match project::rel_path(root, Path::new(&r.file)).filter(|_| n.own) {
            Some(rel) => rel,
            None if r.file == "~" => tr("Built-in").to_string(),
            // A library's file by its package: the way to it says nothing.
            None => file.rsplit('/').take(2).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("/"),
        };
        let mut rows = vec![BoxRow { text: format!("{}, {}", plural(r.calls as usize, mark("1 call"), mark("{n} calls")), ms(r.total)), ..Default::default() }];
        if let Some(first) = n.called_by.first() {
            let text = match n.called_by.len() {
                1 => trf("called by {name}", &[("name", first)]),
                k => trf("called by {name} and {n} more", &[("name", first), ("n", &(k - 1).to_string())]),
            };
            rows.push(BoxRow { text, ..Default::default() });
        }
        let title = if r.file == "~" { call_graph::short_name(r) } else { r.func.clone() };
        Item { id: format!("{}\0{}\0{}", r.file, r.line, r.func), title, group, rows, alert: false }
    };
    let mut summary = trf("Functions: {n}, calls between them: {m}", &[("n", &g.nodes.len().to_string()), ("m", &g.links.iter().map(|l| l.2).sum::<u64>().to_string())]);
    if g.all > g.nodes.len() {
        summary = format!("{summary} · {}", trf("those with the most time of {n}", &[("n", &g.all.to_string())]));
    }
    Data {
        items: g.nodes.iter().map(item).collect(),
        links: g.links.iter().map(|&(from, to, _)| Link { from, to, ..Default::default() }).collect(),
        frames: true,
        detail: false,
        uses: tr("calls"),
        used_by: tr("called by"),
        summary,
        empty: tr("The run called no function of the project").into(),
    }
}

impl Workspace {
    pub(super) fn show_call_graph(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, name)) = self.last_profile(cx) else {
            return self.show_toast(tr("The call graph is drawn from a profile: Run › Profile first").into(), false, cx);
        };
        let open = self.call_graph.as_ref().and_then(|g| g.view.upgrade());
        let view = open.unwrap_or_else(|| {
            let dir = self.root.clone();
            let v = cx.new(|cx| GraphView::new(trf("Calls: {name}", &[("name", &name)]), dir, cx));
            cx.subscribe_in(&v, window, Self::on_call_graph).detach();
            cx.observe_release(&v, |t, _, _| t.call_graph = None).detach();
            self.call_graph = Some(CallGraph { view: v.downgrade(), libraries: false });
            v
        });
        self.redraw_call_graph(cx);
        self.show_graph(view, window, cx);
    }

    /// Draws the open graph from the last profile.
    pub(super) fn redraw_call_graph(&mut self, cx: &mut Context<Self>) {
        let Some((view, libraries)) = self.call_graph.as_ref().and_then(|g| Some((g.view.upgrade()?, g.libraries))) else { return };
        let Some((profile, name)) = self.last_profile(cx) else { return };
        let root = self.root.clone();
        view.update(cx, |v, cx| {
            v.title = trf("Calls: {name}", &[("name", &name)]);
            v.set_busy(true, cx);
        });
        let drawn = profile.clone();
        let task = cx.background_executor().spawn(async move { data(&profile, &call_graph::build(&profile, &root, libraries), &root) });
        cx.spawn(async move |this, cx| {
            let data = task.await;
            let _ = this.update(cx, |this, cx| {
                // Another profile or choice since: that one draws itself.
                let same = this.call_graph.as_ref().is_some_and(|g| g.libraries == libraries) && this.last_profile(cx).is_some_and(|(p, _)| std::sync::Arc::ptr_eq(&p, &drawn));
                if !same {
                    return;
                }
                let tools = vec![Tool { id: "calls-own", label: tr("Project Only"), on: !libraries }, Tool { id: "calls-all", label: tr("With Libraries"), on: libraries }];
                view.update(cx, |v, cx| {
                    v.set_tools(String::new(), tools, cx);
                    v.set_data(data, true, cx);
                });
            });
        })
        .detach();
    }

    fn on_call_graph(&mut self, _: &Entity<GraphView>, e: &GraphEvent, window: &mut Window, cx: &mut Context<Self>) {
        match e {
            GraphEvent::Open(id) => {
                let mut parts = id.split('\0');
                let (Some(file), Some(line)) = (parts.next(), parts.next().and_then(|l| l.parse::<usize>().ok())) else { return };
                let path = Path::new(file);
                if !path.is_absolute() || !path.is_file() {
                    return self.show_toast(tr("A built-in function has no Python source").into(), false, cx);
                }
                self.navigate_to(super::lsp_ui::NavPos { path: path.to_path_buf(), line: line.saturating_sub(1), col: 0 }, window, cx);
            }
            GraphEvent::Tool(id) => {
                if let Some(g) = &mut self.call_graph {
                    g.libraries = *id == "calls-all";
                }
                self.redraw_call_graph(cx);
            }
            GraphEvent::Toast(text, error) => self.show_toast(text.clone(), *error, cx),
            GraphEvent::Select(_) | GraphEvent::Click(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use run::profile::Row;

    #[test]
    fn functions_with_their_files_times_and_callers() {
        let root = std::env::temp_dir().join("calls ї");
        let row = |file: String, func: &str| Row { file, line: 3, func: func.into(), calls: 2, primitive: 2, own: 0.01, total: 0.0125 };
        let p = Profile {
            rows: vec![row(root.join("pkg").join("a.py").display().to_string(), "key"), row("~".into(), "<built-in method builtins.sorted>"), row("~".into(), "<built-in method builtins.max>")],
            total: 1.,
            calls: vec![(1, 0, 2), (2, 0, 1)],
        };
        let d = data(&p, &call_graph::build(&p, &root, false), &root);
        assert_eq!((d.items[0].title.as_str(), d.items[0].group.as_str()), ("key", "pkg/a.py"));
        assert_eq!(d.items[0].rows.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), ["2 calls, 12.5 ms", "called by max and 1 more"]);
        let d = data(&p, &call_graph::build(&p, &root, true), &root);
        assert_eq!((d.items.len(), d.links.len(), d.items[0].rows.len()), (3, 2, 1));
    }
}
