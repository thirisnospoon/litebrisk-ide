//! `LITEBRISK_IDE_SMOKE_DBTOOLS=1` on an empty folder: the query plan, the history, the import
//! of a CSV file, sample data and the comparison of two databases, on SQLite files it makes.
//! Exits with code 1 on a failed check. `=plan`, `=history`, `=import`, `=sample`, `=compare`
//! and `=differences` stop there, for screenshots.

use super::sql::{sqlite, wait, SHOP};
use crate::workspace::Workspace;
use gpui::{AsyncWindowContext, Context, Window};
use std::time::Duration;

const SHOP_ID: &str = "smoke-shop";
/// Without `audit` and `orders.status`, with a table and a customer of its own.
const COPY: &str = "create table customers(id integer primary key, name text not null, email text);
    create table orders(id integer primary key, customer_id integer not null references customers(id), total real);
    create table old(id integer primary key);
    insert into customers(name, email) values ('Ann', 'ann@example.org'), ('Іван', null), ('Zoe', null);";
const CSV: &str = "name;email;age\r\n\"Li; Wei\";li@example.com;30\r\nОля;;41\r\n漢字 🙂;\"a\r\nb\";x\r\n";

impl Workspace {
    pub(in crate::workspace) fn db_tools_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = std::env::var("LITEBRISK_IDE_SMOKE_DBTOOLS").unwrap_or_default();
        let made = sqlite(&self.root, "shop", SHOP).and_then(|a| Ok(vec![a, sqlite(&self.root, "copy", COPY)?]));
        let csv = self.root.join("люди.csv");
        let made = made.and_then(|all| db::save_sources(&self.root, &all).and_then(|()| std::fs::write(&csv, CSV)).map_err(|e| e.to_string()));
        if let Err(e) = made {
            eprintln!("smoke-dbtools: FAIL the databases: {e}");
            std::process::exit(1);
        }
        let m = self.db_model(window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-dbtools: {} {what}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            let s = |v: &str| Some(v.to_string());
            let press = |cx: &mut AsyncWindowContext, keys: &str| {
                let _ = this.update_in(cx, |t, window, cx| t.smoke_press(keys, window, cx));
            };
            let pause = |cx: &mut AsyncWindowContext, ms| cx.background_executor().timer(Duration::from_millis(ms));
            let form_error = |cx: &mut AsyncWindowContext| this.update(cx, |t, _| t.form.as_ref().and_then(|f| f.error.clone())).ok().flatten();

            // The plan.
            let r = Self::run_on(&this, cx, SHOP_ID, "select count(*) from orders").await;
            check(r == Ok(vec![vec![s("3")]]), &format!("the console: {r:?}"));
            let _ = this.update_in(cx, |t, window, cx| {
                let di = m.read(cx).index_of(SHOP_ID).unwrap_or(0);
                t.open_console(di, window, cx);
                t.insert_statement("select * from orders o join customers c on c.id = o.customer_id order by o.total", None, cx);
            });
            pause(cx, 500).await;
            let _ = this.update_in(cx, |t, window, cx| t.explain_plan(false, window, cx));
            check(wait(&this, cx, |t, cx| t.plan_for_smoke(cx).is_some()).await, "a plan");
            let plan = this.update(cx, |t, cx| t.plan_for_smoke(cx)).ok().flatten().and_then(Result::ok).unwrap_or_default();
            check(plan.iter().any(|l| l.contains("SEARCH")) && plan.iter().any(|l| l.contains("SCAN")), &format!("the steps of the plan: {plan:?}"));
            if mode == "plan" {
                return;
            }

            // The history.
            let _ = Self::run_on(&this, cx, SHOP_ID, "select nothing from nowhere").await;
            press(cx, "ctrl-alt-e");
            check(wait(&this, cx, |t, _| t.query_history.as_ref().is_some_and(|h| h.shown_for_smoke().len() == 2)).await, "both statements are in the history");
            if mode == "history" {
                return;
            }
            let seen = this.update(cx, |t, _| t.query_history.as_ref().map(|h| h.shown_for_smoke().iter().map(|e| (e.rows, e.error.is_some())).collect::<Vec<_>>())).ok().flatten().unwrap_or_default();
            check(seen == [(None, true), (Some(1), false)], &format!("the last one first, with its error and rows: {seen:?}"));
            press(cx, "down enter");
            pause(cx, 300).await;
            let text = this.update(cx, |t, cx| t.active_editor().map(|e| e.read(cx).text_string())).ok().flatten().unwrap_or_default();
            check(text.contains("count(*)"), "Enter puts a statement into the console");

            // The import, into a new table and into one that is there.
            let import = |cx: &mut AsyncWindowContext, table: Option<&str>| {
                let _ = this.update_in(cx, |t, window, cx| t.import_file(SHOP_ID.into(), "main".into(), table.map(Into::into), &csv, window, cx));
            };
            import(cx, None);
            check(wait(&this, cx, |t, _| t.form.as_ref().is_some_and(|f| f.table.as_ref().is_some_and(|t| t.1.len() == 3))).await, "the import shows the file");
            pause(cx, 200).await;
            if mode == "import" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| t.form_ok(window, cx));
            check(wait(&this, cx, |t, _| t.form.is_none()).await, &format!("the import ends: {:?}", form_error(cx)));
            let r = Self::run_on(&this, cx, SHOP_ID, "select name, email, age from люди").await;
            let rows = vec![vec![s("Li; Wei"), s("li@example.com"), s("30")], vec![s("Оля"), None, s("41")], vec![s("漢字 🙂"), s("a\r\nb"), s("x")]];
            check(r == Ok(rows), &format!("the rows of the file: {r:?}"));
            import(cx, Some("customers"));
            wait(&this, cx, |t, _| t.form.as_ref().is_some_and(|f| f.table.is_some())).await;
            pause(cx, 200).await;
            let _ = this.update_in(cx, |t, window, cx| t.form_ok(window, cx));
            wait(&this, cx, |t, _| t.form.is_none()).await;
            let r = Self::run_on(&this, cx, SHOP_ID, "select count(*) from customers").await;
            check(r == Ok(vec![vec![s("5")]]), &format!("columns are matched by name: {r:?}"));

            // Sample data.
            let _ = this.update_in(cx, |t, window, cx| {
                m.update(cx, |m, cx| m.reveal_table(SHOP_ID, "main", "orders", cx));
                t.sample_data(window, cx);
            });
            check(wait(&this, cx, |t, _| t.form.as_ref().is_some_and(|f| f.table.is_some())).await, "sample rows are shown first");
            if mode == "sample" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| t.form_ok(window, cx));
            check(wait(&this, cx, |t, _| t.form.is_none()).await, &format!("sample rows are inserted: {:?}", form_error(cx)));
            let r = Self::run_on(&this, cx, SHOP_ID, "select count(*), sum(customer_id not in (select id from customers)) from orders").await;
            check(r == Ok(vec![vec![s("103"), s("0")]]), &format!("they respect the foreign key: {r:?}"));

            // The comparison: the structure, then the rows of a table.
            let compare = |cx: &mut AsyncWindowContext| {
                let _ = this.update_in(cx, |t, window, cx| t.compare_databases(window, cx));
            };
            let _ = m.update(cx, |m, cx| m.select_source_for_smoke(SHOP_ID, cx));
            compare(cx);
            pause(cx, 1500).await;
            if mode == "compare" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| t.form_ok(window, cx));
            let ended = wait(&this, cx, |t, cx| t.comparison_for_smoke(cx).is_some()).await;
            check(ended, &format!("the structures are compared: {:?}", form_error(cx)));
            let (_, lines) = this.update(cx, |t, cx| t.comparison_for_smoke(cx)).ok().flatten().unwrap_or_default();
            let has = |w: &str| lines.iter().any(|l| l.contains(w));
            check(has("status") && has("audit") && lines.iter().any(|l| l.starts_with("- ") && l.contains("old")), &format!("what differs; a deletion is not chosen: {lines:?}"));
            if mode == "differences" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| t.write_comparison(window, cx));
            pause(cx, 500).await;
            let console = this.update(cx, |t, cx| t.active_editor().map(|e| e.read(cx).text_string())).ok().flatten().unwrap_or_default();
            check(console.contains("audit") && console.contains("status") && !console.to_lowercase().contains("drop table \"old\""), &format!("the script is in the console: {console:?}"));
            let r = Self::run_on(&this, cx, "smoke-copy", "select count(*) from sqlite_master where name = 'audit'").await;
            check(r == Ok(vec![vec![s("0")]]), "and did not run");
            compare(cx);
            pause(cx, 800).await;
            let at = this.update(cx, |t, cx| m.read(cx).index_of(SHOP_ID).and_then(|di| m.read(cx).schemas(di)).and_then(|s| s[0].tables.iter().filter(|t| t.kind == db::TableKind::Table).position(|t| t.name == "customers")).inspect(|i| t.form_set(("what", 0), i + 1, cx))).ok().flatten();
            let _ = this.update_in(cx, |t, window, cx| {
                t.db_reports.comparison = None;
                t.form_ok(window, cx);
            });
            check(at.is_some() && wait(&this, cx, |t, cx| t.comparison_for_smoke(cx).is_some()).await, &format!("the rows are compared: {:?}", form_error(cx)));
            let (summary, lines) = this.update(cx, |t, cx| t.comparison_for_smoke(cx)).ok().flatten().unwrap_or_default();
            check(lines.len() == 4 && lines[0].contains("ann@example.org → ann@example.com"), &format!("{summary}: {lines:?}"));
            eprintln!("smoke-dbtools: {}", if failed { "FAILED" } else { "OK" });
            if failed {
                std::process::exit(1);
            }
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }
}
