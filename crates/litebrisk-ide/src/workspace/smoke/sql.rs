//! `LITEBRISK_IDE_SMOKE_SQL=1` on an empty folder: SQL completion and the queries of Python
//! strings. Writes `data/shop.db`, a query and a script; completes in both with and without a
//! connection; runs a read, then a change with parameters, which must wait for the
//! confirmation. Exits with code 1 on a failed check. `=hold` stops at the dialog.

use crate::workspace::{Entity, Workspace};
use gpui::{AsyncWindowContext, Context, WeakEntity, Window};
use std::path::Path;
use std::time::Duration;

const SCRIPT: &str = "import sqlite3\n\ndb = sqlite3.connect('data/shop.db')\nrows = db.execute(\"select c. from customers c\")\nall_rows = db.execute(\"\"\"\n    select name, email\n    from customers\n    order by id\n\"\"\")\nlimit = 100\ndb.execute(f\"update orders set status = ? where total > {limit}\", (\"big\",))\ntitle = \"Select a file\"\n";

pub(super) async fn wait(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext, until: impl Fn(&Workspace, &gpui::App) -> bool) -> bool {
    for _ in 0..100 {
        if this.update(cx, |t, cx| until(t, cx)).unwrap_or(false) {
            return true;
        }
        cx.background_executor().timer(Duration::from_millis(100)).await;
    }
    false
}

/// A SQLite file made by `script`, and its data source.
pub(super) fn sqlite(root: &Path, name: &str, script: &str) -> Result<db::DataSource, String> {
    let _ = std::fs::create_dir_all(root.join("data"));
    let mut ds = db::DataSource::new(db::Driver::Sqlite);
    ds.id = format!("smoke-{name}");
    ds.name = format!("{name}.db");
    ds.file = format!("data/{name}.db");
    let mut c = db::connect(&ds, "", root, None)?;
    match db::execute(c.as_mut(), script, 1).1 {
        Some(e) => Err(format!("{e:?}")),
        None => Ok(ds),
    }
}

pub(super) const SHOP: &str = "create table customers(id integer primary key, name text not null, email text);
    create table orders(id integer primary key, customer_id integer not null references customers(id), total real, status text);
    create table order_items(order_id integer not null references orders(id), line integer not null, title text, primary key(order_id, line));
    create table audit(id integer primary key, note text);
    create view big_orders as select * from orders where total > 100;
    insert into customers(name, email) values ('Ann', 'ann@example.com'), ('Іван', null);
    insert into orders(customer_id, total, status) values (1, 50, 'new'), (2, 150, 'new'), (1, 300, 'paid');";

impl Workspace {
    fn labels(&self, cx: &gpui::App) -> Vec<String> {
        self.active_editor().map(|e| e.read(cx).completion_labels_for_smoke()).unwrap_or_default()
    }

    fn smoke_status(&self) -> Vec<Vec<Option<String>>> {
        let mut c = db::connect(&sqlite_source(), "", &self.root, None).ok();
        let out = c.as_mut().map(|c| db::execute(c.as_mut(), "select status from orders order by id", 10).0);
        out.and_then(|o| o.into_iter().next()).map(|o| o.rows).unwrap_or_default()
    }

    pub(in crate::workspace) fn sql_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let made = sqlite(&self.root, "shop", SHOP).and_then(|ds| db::save_sources(&self.root, &[ds]).map_err(|e| e.to_string()));
        if let Err(e) = made {
            eprintln!("smoke-sql: FAIL the database: {e}");
            std::process::exit(1);
        }
        let (query, script) = (self.root.join("query.sql"), self.root.join("load.py"));
        let _ = std::fs::write(&query, "");
        let _ = std::fs::write(&script, SCRIPT);
        self.open_file(&query, window, cx);
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_SQL").as_deref() == Ok("hold");
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-sql: {} {what}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            pause(800).await;
            let kind = |cx: &mut AsyncWindowContext, text: &str| {
                let _ = this.update(cx, |t, cx| {
                    if let Some(ed) = t.active_editor().cloned() {
                        ed.update(cx, |e, cx| e.type_for_smoke(text, cx));
                    }
                });
            };
            let press = |cx: &mut AsyncWindowContext, keys: &str| {
                let _ = this.update_in(cx, |t, window, cx| t.smoke_press(keys, window, cx));
            };
            let has = |label: &'static str| move |t: &Workspace, cx: &gpui::App| t.labels(cx).iter().any(|l| l == label);

            // Nothing is connected yet: the words of the language.
            kind(cx, "s");
            kind(cx, "el");
            check(wait(&this, cx, has("select")).await, "a keyword completes without a connection");
            check(this.update(cx, |t, cx| t.db_if_open().is_none_or(|m| !m.read(cx).connected_for_smoke())).unwrap_or(false), "typing does not connect");
            kind(cx, "ect * from orders o join ");
            press(cx, "escape");
            press(cx, "ctrl-space");
            // The first press connects; what was offered before the tables came has none of them.
            pause(1500).await;
            press(cx, "escape");
            press(cx, "ctrl-space");
            check(wait(&this, cx, has("customers")).await, "JOIN offers the tables");
            press(cx, "escape");
            kind(cx, "customers c on ");
            press(cx, "ctrl-space");
            check(wait(&this, cx, has("o.customer_id = c.id")).await, "ON offers the foreign key");
            press(cx, "escape");
            kind(cx, "true where c.");
            check(wait(&this, cx, has("email")).await, "the columns of an alias");
            press(cx, "escape");

            let _ = this.update_in(cx, |t, window, cx| t.open_file(&script, window, cx));
            pause(500).await;
            let caret = |cx: &mut AsyncWindowContext, line: usize, col: usize| {
                let _ = this.update(cx, |t, cx| {
                    if let Some(ed) = t.active_editor().cloned() {
                        ed.update(cx, |e, cx| e.select_on_line(line, col..col, cx));
                    }
                });
            };
            caret(cx, 3, 28);
            press(cx, "ctrl-space");
            check(wait(&this, cx, has("email")).await, "columns inside a Python string");
            press(cx, "escape");

            let offered = |cx: &mut AsyncWindowContext| {
                this.update(cx, |t, cx| t.active_editor().cloned().is_some_and(|e: Entity<_>| !t.sql_items(&e, cx).is_empty())).unwrap_or(false)
            };
            caret(cx, 11, 12);
            check(!offered(cx), "ordinary text is not a query");
            caret(cx, 6, 6);
            check(offered(cx), "Run Query in Console is offered in a triple-quoted string");
            let run = |cx: &mut AsyncWindowContext| {
                let _ = this.update_in(cx, |t, window, cx| {
                    if let Some(e) = t.active_editor().cloned() {
                        t.run_sql_string(&e, window, cx);
                    }
                });
            };
            run(cx);
            let got = wait(&this, cx, |t, cx| t.db.results(cx).is_some_and(|g| g.read(cx).rows_for_smoke() == 2)).await;
            check(got, "a read runs at once, with its rows in Services");

            caret(cx, 10, 20);
            run(cx);
            pause(300).await;
            let state = this.update(cx, |t, _| t.sql_runs.state_for_smoke()).ok().flatten();
            check(matches!(&state, Some((labels, true)) if labels.len() == 2), &format!("a change asks for its values and a confirmation: {state:?}"));
            if hold {
                return;
            }
            let _ = this.update(cx, |t, cx| {
                for (f, v) in t.sql_runs.fields().into_iter().zip(["big", "100"]) {
                    f.update(cx, |f, cx| f.type_for_smoke(v, cx));
                }
            });
            // Enter goes over the fields to Run and stops there.
            press(cx, "enter");
            press(cx, "enter");
            pause(500).await;
            let before = this.update(cx, |t, _| (t.sql_runs.state_for_smoke().is_some(), t.smoke_status())).ok();
            check(before.is_some_and(|(open, rows)| open && rows.iter().flatten().all(|s| s.as_deref() != Some("big"))), "nothing runs before Run is pressed");
            press(cx, "enter");
            pause(1500).await;
            let after: Vec<String> = this.update(cx, |t, _| t.smoke_status().into_iter().flatten().flatten().collect()).unwrap_or_default();
            check(after == ["new", "big", "big"], &format!("the change ran with its values: {after:?}"));
            eprintln!("smoke-sql: {}", if failed { "FAILED" } else { "OK" });
            if failed {
                std::process::exit(1);
            }
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }
}

fn sqlite_source() -> db::DataSource {
    let mut ds = db::DataSource::new(db::Driver::Sqlite);
    ds.file = "data/shop.db".into();
    ds
}
