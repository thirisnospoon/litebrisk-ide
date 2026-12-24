//! Import Data from File: a CSV or TSV file into a new table or one that is there, with the
//! columns matched, a look at the first rows and the work in a transaction where the database
//! has them.

use super::db_form_ui::{Form, Item, Work};
use super::Workspace;
use db::import::{self, Format, Mapped, Preview, Report, Target, ENCODINGS, SEPARATORS};
use db::kinds::Kind;
use db::{Driver, Table, TableKind};
use gpui::{Context, PathPromptOptions, Window};
use i18n::{tr, trf};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::Ordering;

const SHOWN_ROWS: usize = 5;
/// The types offered for a column of a new table.
const KINDS: [Kind; 8] = [Kind::Text, Kind::Integer, Kind::Decimal, Kind::Bool, Kind::Date, Kind::DateTime, Kind::Time, Kind::Json];
/// How many skipped rows the dialog names.
const NAMED: usize = 8;

struct Import {
    source: String,
    driver: Driver,
    schema: String,
    tables: Vec<Table>,
    path: PathBuf,
    format: Option<Format>,
    encodings: Vec<String>,
    preview: Preview,
    /// The last reading of the file: an earlier one that ends later is dropped.
    turn: u64,
}

type Shared = Rc<RefCell<Import>>;

fn separator_name(c: char) -> String {
    match c {
        '\t' => tr("Tab").into(),
        c => c.to_string(),
    }
}

impl Import {
    /// The table that is chosen; None for a new one.
    fn table(&self, f: &Form) -> Option<&Table> {
        f.choice(("table", 0)).checked_sub(1).and_then(|i| self.tables.get(i))
    }

    fn target(&self, f: &Form) -> Result<Target, String> {
        let chosen = |i: usize| f.choice(("column", i)).checked_sub(1);
        let (table, columns) = match self.table(f) {
            None => {
                let columns = self.preview.names.iter().enumerate().filter_map(|(i, n)| {
                    let kind = KINDS[chosen(i)?];
                    Some(Mapped { field: i, name: n.clone(), type_name: kind.type_name(self.driver).into() })
                });
                (f.text("name"), columns.collect())
            }
            Some(t) => {
                let columns = t.columns.iter().enumerate().filter_map(|(i, c)| Some(Mapped { field: chosen(i)?, name: c.name.clone(), type_name: c.type_name.clone() }));
                (t.name.clone(), columns.collect::<Vec<_>>())
            }
        };
        if table.is_empty() {
            return Err(tr("Enter the name of the table").into());
        }
        if self.table(f).is_none() && self.tables.iter().any(|t| t.name.eq_ignore_ascii_case(&table)) {
            return Err(trf("There is a table {table} already: choose it, or another name", &[("table", &table)]));
        }
        if columns.is_empty() {
            return Err(tr("Choose at least one column").into());
        }
        Ok(Target { schema: self.schema.clone(), table, create: self.table(f).is_none(), columns, width: self.preview.names.len(), skip_bad: f.choice(("bad", 0)) == 1 })
    }

    /// The rows for the columns, by the file or by the table that is chosen.
    fn column_items(&self, f: &Form, cx: &mut Context<Workspace>) -> Vec<Item> {
        let headed = self.format.as_ref().is_some_and(|f| f.header);
        match self.table(f) {
            None => self
                .preview
                .names
                .iter()
                .zip(&self.preview.kinds)
                .enumerate()
                .map(|(i, (n, k))| {
                    let options = std::iter::once(tr("(leave out)")).chain(KINDS.iter().map(|k| tr(k.title()))).map(str::to_string).collect();
                    Item::choice(("column", i), n, options, 1 + KINDS.iter().position(|x| x == k).unwrap_or(0), cx)
                })
                .collect(),
            Some(t) => {
                let found = import::match_columns(&t.columns, &self.preview, headed);
                let row = |(i, c): (usize, &db::Column)| {
                    let options = std::iter::once(tr("(default)").to_string()).chain(self.preview.names.iter().cloned()).collect();
                    Item::choice(("column", i), &format!("{} {}", c.name, c.type_name), options, found[i].map_or(0, |f| f + 1), cx)
                };
                t.columns.iter().enumerate().map(row).collect()
            }
        }
    }
}

impl Workspace {
    pub(super) fn import_into_table(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let m = self.db_model(window, cx);
        let Some((di, schema)) = m.read(cx).selected_schema() else { return };
        let begun = m.read(cx).selected_table().filter(|t| t.2.kind == TableKind::Table).map(|t| t.2.name);
        let source = m.read(cx).sources()[di].id.clone();
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some(tr("Import").into()) });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(p) = paths.into_iter().next() {
                    let _ = this.update_in(cx, |this, window, cx| this.import_file(source, schema, begun, &p, window, cx));
                }
            }
        })
        .detach();
    }

    /// The dialog for a file.
    pub(super) fn import_file(&mut self, source: String, schema: String, begun: Option<String>, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let m = self.db_model(window, cx);
        let found = {
            let m = m.read(cx);
            m.index_of(&source).and_then(|di| Some((m.driver(di)?, m.source_name(di), m.schemas(di)?)))
        };
        let Some((driver, name, schemas)) = found else { return };
        let tables: Vec<Table> = schemas.iter().filter(|s| s.name == schema).flat_map(|s| &s.tables).filter(|t| t.kind == TableKind::Table).cloned().collect();
        let at = begun.as_ref().and_then(|b| tables.iter().position(|t| t.name == *b)).map_or(0, |i| i + 1);
        let options = std::iter::once(tr("(new table)").to_string()).chain(tables.iter().map(|t| t.name.clone())).collect();
        let stem: String = path.file_stem().unwrap_or_default().to_string_lossy().chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).collect();
        let job: Shared = Rc::new(RefCell::new(Import {
            source,
            driver,
            schema,
            tables,
            path: path.to_path_buf(),
            format: None,
            encodings: Vec::new(),
            preview: Preview::default(),
            turn: 0,
        }));
        let items = vec![
            Item::choice(("table", 0), tr("Into"), options, at, cx),
            Item::text("name", tr("Name of the new table"), &stem.to_lowercase(), "", cx),
            Item::choice(("separator", 0), tr("Separator"), SEPARATORS.iter().map(|c| separator_name(*c)).collect(), 0, cx),
            Item::choice(("encoding", 0), tr("Encoding"), Vec::new(), 0, cx),
            Item::check("header", tr("The first line has the names of the columns"), false, cx),
            Item::choice(("bad", 0), tr("Rows that do not fit"), vec![tr("Stop, and import nothing").into(), tr("Leave them out, and list them").into()], 0, cx),
        ];
        let go = job.clone();
        let mut f = Form::new(trf("Import into {source}", &[("source", &name)]), tr("Import"), items, move |this, window, cx| this.import_start(&go, window, cx), cx);
        f.note = path.display().to_string();
        let on = job.clone();
        f.changed = Rc::new(move |this, (what, _), cx| match what {
            "separator" | "encoding" | "header" => this.import_read(&on, cx),
            "table" => this.import_columns(&on, cx),
            _ => {}
        });
        if !driver.spec().transactions {
            f.warning = Some(trf("{database} has no transactions: when an import ends half-way, the rows inserted until then stay.", &[("database", driver.title())]));
        }
        self.open_form(f, window, cx);
        if let Some(di) = m.read(cx).index_of(&job.borrow().source) {
            self.warn_of_production(di, cx);
        }
        self.import_read(&job, cx);
    }

    /// Reads the beginning of the file as the dialog says; the first time, guesses.
    fn import_read(&mut self, job: &Shared, cx: &mut Context<Self>) {
        let Some(f) = &self.form else { return };
        let (path, format, turn) = {
            let mut j = job.borrow_mut();
            let (separator, encoding, header) = (SEPARATORS[f.choice(("separator", 0))], f.choice(("encoding", 0)), f.checked("header"));
            if let Some(format) = &mut j.format {
                (format.separator, format.header) = (separator, header);
                if let Some(e) = ENCODINGS.get(encoding) {
                    format.encoding = e;
                }
            }
            j.turn += 1;
            (j.path.clone(), j.format.clone(), j.turn)
        };
        let guessed = format.is_none();
        let task = cx.background_executor().spawn(async move {
            let format = match format {
                Some(f) => f,
                None => import::detect(&path, text::encoding::system_legacy())?,
            };
            let p = import::preview(&path, &format, SHOWN_ROWS)?;
            Ok::<_, String>((format, p))
        });
        let job = job.clone();
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                if job.borrow().turn != turn {
                    return;
                }
                match r {
                    Err(e) => return this.form_error(e, cx),
                    Ok((format, preview)) => {
                        let mut j = job.borrow_mut();
                        if let Some(f) = this.form.as_mut().filter(|_| guessed) {
                            f.set_choice(("separator", 0), SEPARATORS.iter().position(|c| *c == format.separator).unwrap_or(0));
                            j.encodings = ENCODINGS.iter().map(|e| e.name().to_string()).collect();
                            let known = ENCODINGS.iter().position(|e| *e == format.encoding);
                            if known.is_none() {
                                j.encodings.push(format.encoding.name().into());
                            }
                            f.set_options(("encoding", 0), j.encodings.clone());
                            f.set_choice(("encoding", 0), known.unwrap_or(ENCODINGS.len()));
                            f.set_check("header", format.header);
                        }
                        j.format = Some(format);
                        j.preview = preview;
                    }
                }
                this.import_columns(&job, cx);
            });
        })
        .detach();
    }

    /// The rows of the columns and the look at the file, after either changed.
    fn import_columns(&mut self, job: &Shared, cx: &mut Context<Self>) {
        let j = job.borrow();
        let Some(f) = &self.form else { return };
        let new = j.column_items(f, cx);
        let Some(f) = &mut self.form else { return };
        f.items.retain(|i| i.key.0 != "column");
        f.items.extend(new);
        f.table = Some((j.preview.names.clone(), j.preview.rows.clone()));
        cx.notify();
    }

    fn import_start(&mut self, job: &Shared, window: &mut Window, cx: &mut Context<Self>) {
        let j = job.borrow();
        let Some(f) = &self.form else { return };
        let (target, Some(format)) = (j.target(f), j.format.clone()) else { return };
        let target = match target {
            Ok(t) => t,
            Err(e) => return self.form_error(e, cx),
        };
        let m = self.db_model(window, cx);
        let Some((di, (conn, cancel))) = m.read(cx).index_of(&j.source).and_then(|di| Some((di, m.read(cx).connection(di)?))) else {
            return self.form_error(tr("Not connected. Connect in the Database tool window.").into(), cx);
        };
        let path = j.path.clone();
        let size = std::fs::metadata(&path).map_or(0, |m| m.len());
        let work = Work::new(tr("Importing…").into(), size, Some(cancel));
        let (stop, done, table) = (work.cancel.clone(), work.done.clone(), target.table.clone());
        self.form_work(work, cx);
        let flag = stop.clone();
        let task = cx.background_executor().spawn(async move {
            let mut c = conn.lock().unwrap_or_else(|p| p.into_inner());
            import::run(c.as_mut(), &path, &format, &target, &stop, &mut |read, _| done.store(read, Ordering::Relaxed))
        });
        cx.spawn_in(window, async move |this, cx| {
            let r = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                m.update(cx, |m, cx| m.refresh(di, cx));
                if !this.form_works(&flag) {
                    return;
                }
                match r {
                    Err(e) => this.form_error(e, cx),
                    Ok(r) => this.table_import_done(&table, r, window, cx),
                }
            });
        })
        .detach();
    }

    fn table_import_done(&mut self, table: &str, r: Report, window: &mut Window, cx: &mut Context<Self>) {
        let n = r.inserted.to_string();
        if r.skipped == 0 {
            self.close_form(window, cx);
            return self.show_toast(trf("{n} rows imported into {table}", &[("n", &n), ("table", table)]), false, cx);
        }
        // What was left out stays on the screen.
        let mut lines = vec![trf("{n} rows imported into {table}, {skipped} left out:", &[("n", &n), ("table", table), ("skipped", &r.skipped.to_string())])];
        lines.extend(r.reasons.iter().take(NAMED).map(|(line, why)| trf("line {line}: {why}", &[("line", &line.to_string()), ("why", why.lines().next().unwrap_or_default())])));
        if r.skipped as usize > NAMED {
            lines.push("…".into());
        }
        let mut f = Form::new(tr("Import Data from File").into(), tr("OK"), Vec::new(), |this, window, cx| this.close_form(window, cx), cx);
        f.note = lines.join("\n");
        self.open_form(f, window, cx);
    }
}
