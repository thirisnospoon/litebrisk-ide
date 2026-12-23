//! Compare Tables: which two of the open tables, or files, and what is read of them. The
//! comparison itself is in `tabular::compare`, its tab in `table_compare_view.rs`.

use super::db_form_ui::{Form, Item};
use super::menu_ui::Entry;
use super::{Tab, Workspace};
use crate::csv_view::CsvView;
use crate::data_view::DataView;
use crate::editor::disk;
use crate::grid_view::GridView;
use crate::table_compare_view::{CompareEvent, CompareView, Input};
use gpui::prelude::*;
use gpui::{App, Context, Entity, PathPromptOptions, Pixels, Point, Task, Window};
use i18n::{tr, trf};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use tabular::Table;

/// Larger files are not compared: both are in memory at once.
const MAX_FILE: u64 = 512 * 1024 * 1024;

/// A table that can be compared.
#[derive(Clone)]
pub(super) enum Source {
    File(PathBuf),
    /// The rows of a query or of a table of a database.
    Grid(Entity<GridView>),
    /// A DataFrame or an array of the debugged program.
    Data(Entity<DataView>),
    /// Rows that are shown as a table: a sheet, a list of a JSON file.
    Rows(Entity<CsvView>),
}

impl Source {
    fn is(&self, other: &Source) -> bool {
        match (self, other) {
            (Source::File(a), Source::File(b)) => a == b,
            (Source::Grid(a), Source::Grid(b)) => a == b,
            (Source::Data(a), Source::Data(b)) => a == b,
            (Source::Rows(a), Source::Rows(b)) => a == b,
            _ => false,
        }
    }
}

fn name_of(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn parse(name: String, text: Arc<str>, delimiter: Option<u8>, header: Option<bool>, cut: bool) -> Result<Input, String> {
    let delimiter = delimiter.unwrap_or_else(|| tabular::detect_delimiter(&text));
    let table = Table::parse(text, delimiter).map_err(|_| trf("{name} is too large to compare", &[("name", &name)]))?;
    let header = header.unwrap_or_else(|| table.has_header());
    Ok(Input { name, table: Arc::new(table), header, cut })
}

/// The rows of a query as text a [`Table`] reads. NULL is not an empty text.
fn text_of(o: &db::QueryOutput) -> String {
    let put = |out: &mut String, v: &str| {
        if v.contains(['\t', '\n', '\r', '"']) {
            out.push('"');
            out.push_str(&v.replace('"', "\"\""));
            out.push('"');
        } else {
            out.push_str(v);
        }
    };
    let mut out = String::new();
    for (i, c) in o.columns.iter().enumerate() {
        if i > 0 {
            out.push('\t');
        }
        put(&mut out, c);
    }
    for r in &o.rows {
        out.push('\n');
        // A blank line would be no row.
        if r.iter().all(|v| v.as_deref().is_some_and(|v| v.trim().is_empty())) {
            out.push_str(&r.iter().map(|v| format!("\"{}\"", v.as_deref().unwrap_or_default())).collect::<Vec<_>>().join("\t"));
            continue;
        }
        for (i, v) in r.iter().enumerate() {
            if i > 0 {
                out.push('\t');
            }
            put(&mut out, v.as_deref().unwrap_or("<null>"));
        }
    }
    out
}

impl Workspace {
    /// The open tables, the one in front first.
    fn open_tables(&self, cx: &App) -> Vec<(String, Source)> {
        let mut out: Vec<(String, Source)> = Vec::new();
        let mut add = |name: String, s: Source| {
            if !out.iter().any(|(_, o)| o.is(&s)) {
                out.push((name, s));
            }
        };
        if let Some(p) = self.active_editor().and_then(|e| e.read(cx).path.clone()).filter(|p| tabular::is_table_path(p)) {
            add(name_of(&p), Source::File(p));
        } else if let Some(v) = self.active_table(cx) {
            let name = self.active.and_then(|i| self.tabs.get(i)).and_then(|t| Self::tab_path(t, cx)).map(|p| name_of(&p)).unwrap_or_else(|| tr("Table").into());
            add(name, Source::Rows(v));
        }
        let front = self.active.and_then(|i| self.tabs.get(i));
        for t in front.into_iter().chain(self.all_tabs()) {
            match t {
                Tab::Grid(g) if g.read(cx).output().is_some() => add(g.read(cx).title.clone(), Source::Grid(g.clone())),
                Tab::Data(v) => add(v.read(cx).title.clone(), Source::Data(v.clone())),
                Tab::Editor(e) => {
                    if let Some(p) = e.read(cx).path.clone().filter(|p| tabular::is_table_path(p)) {
                        add(name_of(&p), Source::File(p));
                    }
                }
                _ => {}
            }
        }
        if let Some(g) = self.db.results(cx).filter(|g| g.read(cx).output().is_some_and(|o| o.has_rows())) {
            add(trf("{source}: results", &[("source", &g.read(cx).title)]), Source::Grid(g));
        }
        out
    }

    /// Two files selected in the Project view, or a question which tables.
    pub(super) fn open_compare_tables(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tree_focus.is_focused(window) {
            if let [(a, false), (b, false)] = self.selected_paths().as_slice() {
                if tabular::is_table_path(a) && tabular::is_table_path(b) {
                    return self.compare_two(Source::File(a.clone()), Source::File(b.clone()), window, cx);
                }
            }
        }
        let tables = Rc::new(self.open_tables(cx));
        let options: Vec<String> = tables.iter().map(|t| t.0.clone()).chain([tr("A CSV or TSV file…").to_string()]).collect();
        let items = vec![
            Item::choice(("table", 0), tr("The old one"), options.clone(), 0, cx),
            Item::choice(("table", 1), tr("The new one"), options, 1.min(tables.len()), cx),
        ];
        let list = tables.clone();
        let go = move |this: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>| {
            let Some(f) = &this.form else { return };
            let picked = [f.choice(("table", 0)), f.choice(("table", 1))].map(|i| list.get(i).map(|t| t.1.clone()));
            if let [Some(a), Some(b)] = &picked {
                if a.is(b) {
                    return this.form_error(tr("Choose two different tables").into(), cx);
                }
            }
            this.close_form(window, cx);
            let missing = picked.iter().filter(|p| p.is_none()).count();
            if let [Some(a), Some(b)] = picked {
                return this.compare_two(a, b, window, cx);
            }
            let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: missing > 1, prompt: Some(tr("Compare").into()) });
            cx.spawn_in(window, async move |this, cx| {
                let Ok(Ok(Some(paths))) = rx.await else { return };
                let mut files = paths.into_iter().map(Source::File);
                let [a, b] = picked.map(|p| p.or_else(|| files.next()));
                let _ = this.update_in(cx, |this, window, cx| match (a, b) {
                    (Some(a), Some(b)) => this.compare_two(a, b, window, cx),
                    _ => this.show_toast(tr("Choose two files").into(), true, cx),
                });
            })
            .detach();
        };
        let mut f = Form::new(tr("Compare Tables").into(), tr("Compare"), items, go, cx);
        f.note = tr("CSV files, query results, tables of a database and DataFrames that are open.").into();
        self.open_form(f, window, cx);
    }

    /// Reads both and opens the comparison in a tab.
    pub(super) fn compare_two(&mut self, a: Source, b: Source, window: &mut Window, cx: &mut Context<Self>) {
        self.status = tr("Reading the tables…").into();
        cx.notify();
        let (a, b) = (self.read_table(a, cx), self.read_table(b, cx));
        cx.spawn_in(window, async move |this, cx| {
            let r = match (a.await, b.await) {
                (Ok(a), Ok(b)) => Ok((a, b)),
                (Err(e), _) | (_, Err(e)) => Err(e),
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.status.clear();
                let (a, b) = match r {
                    Ok(r) => r,
                    Err(e) => return this.show_toast(e, true, cx),
                };
                let v = cx.new(|cx| CompareView::new(a, b, window, cx));
                cx.subscribe(&v, |this, v, e: &CompareEvent, cx| match e {
                    CompareEvent::KeyMenu(at) => this.compare_key_menu(&v, *at, cx),
                })
                .detach();
                this.add_tab(Tab::Compare(v.clone()));
                window.focus(&gpui::Focusable::focus_handle(v.read(cx), cx));
                cx.notify();
            });
        })
        .detach();
    }

    fn compare_key_menu(&mut self, v: &Entity<CompareView>, at: Point<Pixels>, cx: &mut Context<Self>) {
        let columns = v.read(cx).key_columns();
        let none = !columns.iter().any(|c| c.2);
        let entry = |label: String, on: bool, column: Option<usize>| {
            let v = v.clone();
            Entry::Item {
                label: format!("{} {label}", if on { "✓" } else { "\u{2003}" }),
                shortcut: String::new(),
                enabled: true,
                run: Rc::new(move |_, _, cx| v.update(cx, |v, cx| v.toggle_key(column, cx))),
            }
        };
        let mut entries = vec![entry(tr("The order of the rows").into(), none, None), Entry::Separator];
        entries.extend(columns.into_iter().take(40).map(|(i, name, on)| entry(name, on, Some(i))));
        self.open_menu(at, entries, cx);
    }

    fn read_table(&mut self, s: Source, cx: &mut Context<Self>) -> Task<Result<Input, String>> {
        match s {
            Source::File(p) => {
                let name = name_of(&p);
                let open = self.editors().find(|e| e.read(cx).path.as_deref() == Some(p.as_path()) && e.read(cx).read_error.is_none()).cloned();
                let text = open.map(|e| e.update(cx, |e, _| e.text_snapshot()));
                cx.background_executor().spawn(async move {
                    let text = match text {
                        Some(t) => t,
                        None => match disk::load_up_to(&p, MAX_FILE) {
                            (_, _, Some(e)) => return Err(trf("Cannot read {name}: {error}", &[("name", &name), ("error", &e)])),
                            (t, ..) => t.into(),
                        },
                    };
                    parse(name, text, None, None, false)
                })
            }
            Source::Grid(g) => {
                let name = g.read(cx).title.clone();
                let Some(m) = self.db_if_open() else { return Task::ready(Err(tr("The table is not there any more").into())) };
                let rows = m.update(cx, |m, cx| m.all_rows(&g, cx));
                cx.background_executor().spawn(async move {
                    let (o, cut) = rows.await?;
                    parse(name, text_of(&o).into(), Some(b'\t'), Some(true), cut)
                })
            }
            Source::Data(v) => {
                let name = v.read(cx).title.clone();
                let rows = v.read(cx).whole(cx);
                cx.background_executor().spawn(async move {
                    let (text, cut) = rows.await?;
                    parse(name, text.into(), Some(b'\t'), Some(true), cut)
                })
            }
            Source::Rows(v) => {
                let Some((table, header)) = v.read(cx).grid().read(cx).file().map(|f| (f.table.clone(), f.header)) else {
                    return Task::ready(Err(tr("The table is not there any more").into()));
                };
                Task::ready(Ok(Input { name: tr("Table").into(), table, header, cut: false }))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_rows_as_a_table() {
        let s = |v: &str| Some(v.to_string());
        let o = db::QueryOutput { columns: vec!["a".into(), "b\"c".into()], rows: vec![vec![None, s("x\ty")], vec![s(""), s("Ж\n")]], ..Default::default() };
        let i = parse("t".into(), text_of(&o).into(), Some(b'\t'), Some(true), false).unwrap();
        let row = |r: usize| i.table.fields(r).map(|f| i.table.value(f).into_owned()).collect::<Vec<_>>();
        assert_eq!((row(0), row(1), row(2)), (vec!["a".into(), "b\"c".into()], vec!["<null>".into(), "x\ty".into()], vec!["".into(), "Ж\n".into()]));
        let one = db::QueryOutput { columns: vec!["a".into()], rows: vec![vec![s("")], vec![s("1")]], ..Default::default() };
        assert_eq!(parse("t".into(), text_of(&one).into(), Some(b'\t'), Some(true), false).unwrap().table.len(), 3);
    }
}
