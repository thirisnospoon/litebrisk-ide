//! Diagrams › Show Diagram… of the Database tree: the tables of a data source as a picture in a tab (`graph_view.rs`),
//! with their columns, keys and the relations between them. It follows the data source: a
//! refresh of the tree draws it again.

use super::db_ui::{Diagrammed, Keys};
use super::{Tab, Workspace};
use crate::graph_view::{Data, GraphEvent, GraphView, Item, Link};
use db::{ForeignKey, Schema, TableKind};
use gpui::prelude::*;
use gpui::{Context, Entity, Focusable, WeakEntity, Window};
use i18n::{tr, trf};
use mermaid::{BoxRow, Mark};
use std::collections::HashMap;
use std::sync::Arc;

/// An open diagram.
pub(super) struct DbDiagram {
    view: WeakEntity<GraphView>,
    /// The id of the data source, and the only schema drawn.
    source: String,
    schema: Option<String>,
    /// The table to show with its neighbours once there is a picture.
    table: Option<String>,
    /// What it was drawn from last.
    drawn: Option<Drawn>,
}

#[derive(Clone)]
enum Drawn {
    Tables(Arc<Vec<Schema>>, Option<Arc<Vec<ForeignKey>>>),
    Message(String),
}

impl Drawn {
    fn same(&self, other: &Drawn) -> bool {
        match (self, other) {
            (Drawn::Tables(a, k), Drawn::Tables(b, l)) => Arc::ptr_eq(a, b) && k.as_ref().map(Arc::as_ptr) == l.as_ref().map(Arc::as_ptr),
            (Drawn::Message(a), Drawn::Message(b)) => a == b,
            _ => false,
        }
    }
}

/// A table's name in the graph. No name has a NUL in it.
pub(super) fn table_id(schema: &str, table: &str) -> String {
    format!("{schema}\0{table}")
}

fn data(schemas: &[Schema], only: Option<&str>, keys: Result<&[ForeignKey], &str>) -> Data {
    let schemas: Vec<&Schema> = schemas.iter().filter(|s| only.is_none_or(|o| o == s.name)).collect();
    let mut index = HashMap::new();
    let mut items = Vec::new();
    for s in &schemas {
        for t in &s.tables {
            index.insert((s.name.as_str(), t.name.as_str()), (items.len(), t));
            items.push(Item {
                id: table_id(&s.name, &t.name),
                title: if t.kind == TableKind::View { trf("{name} (view)", &[("name", &t.name)]) } else { t.name.clone() },
                group: s.name.clone(),
                rows: t
                    .columns
                    .iter()
                    .map(|c| BoxRow { text: c.name.clone(), detail: c.type_name.clone(), mark: if c.primary_key { Mark::Primary } else { Mark::None } })
                    .collect(),
                alert: false,
            });
        }
    }
    let mut links = Vec::new();
    for k in keys.unwrap_or_default() {
        let Some(&(from, table)) = index.get(&(k.schema.as_str(), k.table.as_str())) else { continue };
        let column = |t: &db::Table, name: &String| t.columns.iter().position(|c| c.name == *name);
        for c in k.columns.iter().filter_map(|c| column(table, c)) {
            let mark = &mut items[from].rows[c].mark;
            if *mark == Mark::None {
                *mark = Mark::Foreign;
            }
        }
        // A key to a table of a schema that is not drawn has no line.
        let Some(&(to, target)) = index.get(&(k.ref_schema.as_str(), k.ref_table.as_str())) else { continue };
        links.push(Link {
            from,
            to,
            from_row: k.columns.first().and_then(|c| column(table, c)),
            to_row: k.ref_columns.first().and_then(|c| column(target, c)),
            ..Default::default()
        });
    }
    let mut summary = trf("Tables: {n}, relations: {m}", &[("n", &items.len().to_string()), ("m", &links.len().to_string())]);
    if let Err(e) = keys {
        summary = format!("{summary} · {}", trf("The foreign keys could not be read: {error}", &[("error", e)]));
    }
    Data {
        items,
        links,
        frames: schemas.iter().filter(|s| !s.tables.is_empty()).count() > 1,
        detail: true,
        uses: tr("refers to"),
        used_by: tr("referred to by"),
        summary,
        empty: tr("There are no tables here").into(),
    }
}

impl Workspace {
    /// Diagrams › Show Diagram…: of the data source, schema or table selected in the tree. A table
    /// comes with its neighbours.
    pub(super) fn show_db_diagram(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let m = self.db_model(window, cx);
        let Some(Diagrammed { source, name, schema, table }) = m.read(cx).diagrammed() else {
            return self.show_toast(tr("No data sources. Add one in the Database tool window (Alt+Insert).").into(), true, cx);
        };
        let open = self.diagrams.iter_mut().find(|d| d.source == source && d.schema == schema).and_then(|d| d.view.upgrade());
        let view = match open {
            Some(v) => {
                if let Some(t) = &table {
                    v.update(cx, |v, cx| v.show_item(t, true, cx));
                }
                v
            }
            None => {
                let title = match &schema {
                    Some(s) => trf("Diagram: {name}", &[("name", &format!("{name}.{s}"))]),
                    None => trf("Diagram: {name}", &[("name", &name)]),
                };
                let dir = self.root.clone();
                let v = cx.new(|cx| GraphView::new(title, dir, cx));
                let id = source.clone();
                cx.subscribe_in(&v, window, move |t, _, e: &GraphEvent, window, cx| t.on_diagram(&id, e, window, cx)).detach();
                cx.observe_release(&v, |t, _, _| t.diagrams.retain(|d| d.view.upgrade().is_some())).detach();
                self.diagrams.push(DbDiagram { view: v.downgrade(), source: source.clone(), schema, table, drawn: None });
                m.update(cx, |m, cx| m.connect_source(&source, cx));
                self.refresh_diagrams(cx);
                v
            }
        };
        self.show_graph(view, window, cx);
    }

    /// The tab of a graph, opened if it is not.
    pub(super) fn show_graph(&mut self, view: Entity<GraphView>, window: &mut Window, cx: &mut Context<Self>) {
        let is_it = |t: &Tab| matches!(t, Tab::Graph(v) if *v == view);
        if let Some(second) = self.split.as_ref().filter(|s| s.other.tabs.iter().any(is_it)).map(|s| !s.second) {
            self.focus_pane(second, window, cx);
        }
        match self.tabs.iter().position(is_it) {
            Some(i) => self.active = Some(i),
            None => {
                self.add_tab(Tab::Graph(view.clone()));
                self.enforce_tab_limit(window, cx);
            }
        }
        window.focus(&view.read(cx).focus_handle(cx));
        cx.notify();
    }

    /// Draws again the diagrams whose data source changed. Runs on every change of the model.
    pub(super) fn refresh_diagrams(&mut self, cx: &mut Context<Self>) {
        let Some(m) = self.db_if_open().filter(|_| !self.diagrams.is_empty()) else { return };
        for d in &mut self.diagrams {
            let Some(view) = d.view.upgrade() else { continue };
            let (now, error) = match m.update(cx, |m, cx| m.tables_and_keys(&d.source, cx)) {
                Ok((_, Keys::Unread | Keys::Loading)) => {
                    view.update(cx, |v, cx| v.set_busy(true, cx));
                    continue;
                }
                Ok((schemas, Keys::Ready(keys))) => (Drawn::Tables(schemas, Some(keys)), None),
                Ok((schemas, Keys::Failed(e))) => (Drawn::Tables(schemas, None), Some(e)),
                Err(message) => (Drawn::Message(message), None),
            };
            if d.drawn.as_ref().is_some_and(|b| b.same(&now)) {
                continue;
            }
            let had_tables = matches!(d.drawn, Some(Drawn::Tables(..)));
            match &now {
                Drawn::Tables(schemas, keys) => {
                    let keys = match &keys {
                        Some(k) => Ok(k.as_slice()),
                        None => Err(error.as_deref().unwrap_or_default()),
                    };
                    let data = data(schemas, d.schema.as_deref(), keys);
                    let table = d.table.take();
                    view.update(cx, |v, cx| {
                        v.set_data(data, !had_tables, cx);
                        if let Some(t) = table {
                            v.show_item(&t, true, cx);
                        }
                    });
                }
                // Disconnected: what was drawn is still true enough to look at.
                Drawn::Message(_) if had_tables => {
                    view.update(cx, |v, cx| v.set_busy(false, cx));
                    continue;
                }
                Drawn::Message(m) => {
                    let data = Data { empty: m.clone(), ..Default::default() };
                    view.update(cx, |v, cx| v.set_data(data, true, cx));
                }
            }
            d.drawn = Some(now);
        }
    }

    /// A click goes to the table in the Database tree, a double click opens its data.
    fn on_diagram(&mut self, source: &str, e: &GraphEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (id, open) = match e {
            GraphEvent::Click(id) | GraphEvent::Select(id) => (id, false),
            GraphEvent::Open(id) => (id, true),
            GraphEvent::Toast(text, error) => return self.show_toast(text.clone(), *error, cx),
            GraphEvent::Tool(_) => return,
        };
        let Some((schema, table)) = id.split_once('\0') else { return };
        let m = self.db_model(window, cx);
        m.update(cx, |m, cx| {
            if m.reveal_table(source, schema, table, cx) && open {
                m.open_selected(cx);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use db::{Column, Table};

    fn table(name: &str, columns: &[&str]) -> Table {
        let columns = columns.iter().map(|c| Column { name: c.trim_start_matches('*').into(), type_name: "int".into(), nullable: true, primary_key: c.starts_with('*') }).collect();
        Table { name: name.into(), kind: TableKind::Table, columns }
    }

    fn key(table: &str, columns: &[&str], to: (&str, &str), refs: &[&str]) -> ForeignKey {
        let v = |s: &[&str]| s.iter().map(|c| c.to_string()).collect();
        ForeignKey { schema: "app".into(), table: table.into(), columns: v(columns), ref_schema: to.0.into(), ref_table: to.1.into(), ref_columns: v(refs) }
    }

    #[test]
    fn tables_and_relations() {
        let schemas = [
            Schema { name: "app".into(), tables: vec![table("Order Items", &["*order", "*no", "sku"]), table("orders", &["*id", "parent"])] },
            Schema { name: "ref".into(), tables: vec![table("sku", &["*code"])] },
            Schema { name: "empty".into(), tables: vec![] },
        ];
        let keys = [
            key("Order Items", &["order"], ("app", "orders"), &["id"]),
            key("Order Items", &["sku"], ("ref", "sku"), &["code"]),
            key("orders", &["parent"], ("app", "orders"), &["id"]),
            // Its table is gone.
            key("dropped", &["x"], ("app", "orders"), &["id"]),
        ];
        let d = data(&schemas, None, Ok(&keys));
        assert!(d.frames && d.items.len() == 3);
        assert_eq!(d.items[0].rows.iter().map(|r| r.mark).collect::<Vec<_>>(), [Mark::Primary, Mark::Primary, Mark::Foreign]);
        assert_eq!(d.links.iter().map(|l| (l.from, l.from_row, l.to, l.to_row)).collect::<Vec<_>>(), [(0, Some(0), 1, Some(0)), (0, Some(2), 2, Some(0)), (1, Some(1), 1, Some(0))]);
        // One schema: the key to another one is a mark without a line.
        let d = data(&schemas, Some("app"), Ok(&keys));
        assert!(!d.frames && d.items.len() == 2 && d.links.len() == 2 && d.items[0].rows[2].mark == Mark::Foreign);
        let d = data(&schemas, None, Err("denied"));
        assert!(d.links.is_empty() && d.summary.contains("denied"));
    }
}
