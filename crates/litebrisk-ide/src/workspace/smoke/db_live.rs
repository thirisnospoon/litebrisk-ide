//! `LITEBRISK_IDE_SMOKE_DBLIVE=1` on an empty folder: the Database window against a real
//! PostgreSQL, the one of `LITEBRISK_IDE_TEST_PG_URL` (a user that may create databases), where
//! it makes the databases `litebrisk_smoke_a` and `litebrisk_smoke_b` and drops them at the end.
//! With `LITEBRISK_IDE_TEST_REDIS_URL` also a Redis or Valkey; its database 9 is emptied.
//! Exits with code 1 on a failed check. `=grid`, `import`, `sample`, `differences`, `plan`,
//! `diagram` and `redis` stop there, for screenshots, and leave the databases.

use super::sql::wait;
use crate::editor::Editor;
use crate::grid_view::GridView;
use crate::workspace::{Entity, Tab, Workspace};
use db::{DataSource, Driver};
use gpui::{AsyncWindowContext, Context, Window};
use keymap::Action;
use std::time::{Duration, Instant};

const A: &str = "smoke-a";
const B: &str = "smoke-b";
const REDIS: &str = "smoke-redis";
const ROWS: usize = 120_000;

const SHOP: &str = r#"create schema shop;
    create type shop.mood as enum ('ok', 'bad');
    create table shop.customers(id serial primary key, name varchar(60) not null unique, mood shop.mood not null default 'ok', tags text[]);
    create table shop.orders(id serial primary key, customer_id int not null references shop.customers(id), total numeric(10,2) not null, meta jsonb, at timestamptz not null default now());
    create index orders_total on shop.orders(total);
    insert into shop.customers(name) select 'клієнт ' || i from generate_series(1, 40) i;
    insert into shop.orders(customer_id, total, meta) select 1 + i % 40, i / 4.0, '{"n": 1}' from generate_series(1, 1200) i;"#;
/// Without `meta` and the index, with a table of its own.
const COPY: &str = "create schema shop;
    create type shop.mood as enum ('ok', 'bad');
    create table shop.customers(id serial primary key, name varchar(20) not null unique, mood shop.mood not null default 'ok', tags text[]);
    create table shop.orders(id serial primary key, customer_id int not null references shop.customers(id), total numeric(8,2) not null, at timestamptz not null default now());
    create table shop.old(id int);";
const SCRIPT: &str = "import psycopg\n\nrows = db.execute(\"select o. from shop.orders o\")\n";

struct Servers {
    /// The server's own database, to make and drop the smoke's ones.
    admin: DataSource,
    password: String,
    redis: Option<(DataSource, String)>,
}

fn source(url: &str, id: &str) -> Result<(DataSource, String), String> {
    let mut ds = DataSource::new(Driver::Postgres);
    let password = ds.apply_url(url).ok_or("not the address of a database server")?.unwrap_or_default();
    ds.id = id.into();
    ds.name = id.into();
    // Nothing of this goes into the system's credential store.
    ds.save_password = false;
    Ok((ds, password))
}

impl Servers {
    fn from_env() -> Result<Self, String> {
        let url = std::env::var("LITEBRISK_IDE_TEST_PG_URL").map_err(|_| "LITEBRISK_IDE_TEST_PG_URL is not set".to_string())?;
        let (admin, password) = source(&url, "admin")?;
        let redis = match std::env::var("LITEBRISK_IDE_TEST_REDIS_URL") {
            Ok(url) => Some(source(&url, REDIS).map(|(ds, p)| (DataSource { database: "9".into(), ..ds }, p))?),
            Err(_) => None,
        };
        Ok(Self { admin, password, redis })
    }

    fn run(&self, ds: &DataSource, password: &str, sql: &str) -> Result<(), String> {
        let mut c = db::connect(ds, password, &std::env::temp_dir(), None)?;
        match db::execute(c.as_mut(), sql, 1).1 {
            Some(e) => Err(format!("{e:?}")),
            None => Ok(()),
        }
    }

    fn database(&self, id: &str) -> DataSource {
        DataSource { id: id.into(), name: id.into(), database: id.replace("smoke-", "litebrisk_smoke_"), ..self.admin.clone() }
    }

    fn drop_all(&self) -> Result<(), String> {
        self.run(&self.admin, &self.password, "drop database if exists litebrisk_smoke_a with (force); drop database if exists litebrisk_smoke_b with (force)")?;
        self.redis.as_ref().map_or(Ok(()), |(ds, p)| self.run(ds, p, "FLUSHDB"))
    }

    fn make(&self) -> Result<(), String> {
        self.drop_all()?;
        self.run(&self.admin, &self.password, "create database litebrisk_smoke_a; create database litebrisk_smoke_b")?;
        self.run(&self.database(A), &self.password, SHOP)?;
        self.run(&self.database(B), &self.password, COPY)
    }
}

fn set_text(e: &mut Editor, text: &str, cx: &mut Context<Editor>) {
    e.buffer.set_text(text);
    let end = e.buffer.rope().len_chars();
    e.buffer.set_caret(end, false);
    cx.notify();
}

impl Workspace {
    fn shown_grid(&self) -> Option<Entity<GridView>> {
        match self.active.and_then(|i| self.tabs.get(i)) {
            Some(Tab::Grid(g)) => Some(g.clone()),
            _ => None,
        }
    }

    pub(in crate::workspace) fn db_live_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = std::env::var("LITEBRISK_IDE_SMOKE_DBLIVE").unwrap_or_default();
        let mut csv = String::from("id,name,price,at,ok\r\n");
        for i in 0..ROWS {
            csv += &format!("{i},\"рядок, {i}\",{}.5,2026-01-{:02} 10:00:00,{}\r\n", i % 100, 1 + i % 28, i % 2 == 0);
        }
        let (file, script) = (self.root.join("great import.csv"), self.root.join("load.py"));
        let ready = Servers::from_env().and_then(|s| {
            s.make()?;
            let all: Vec<DataSource> = [s.database(A), s.database(B)].into_iter().chain(s.redis.iter().map(|r| r.0.clone())).collect();
            db::save_sources(&self.root, &all).and_then(|()| std::fs::write(&file, csv)).and_then(|()| std::fs::write(&script, SCRIPT)).map_err(|e| e.to_string())?;
            Ok((s, all))
        });
        let (servers, all) = match ready {
            Ok(r) => r,
            Err(e) => {
                eprintln!("smoke-dblive: FAIL the servers: {e}");
                std::process::exit(1);
            }
        };
        let m = self.db_model(window, cx);
        m.update(cx, |m, _| {
            for ds in &all {
                let redis = servers.redis.as_ref().filter(|r| r.0.id == ds.id);
                m.password_for_smoke(ds, redis.map_or(&servers.password, |r| &r.1));
            }
        });
        self.db.open = true;
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-dblive: {} {what}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            let s = |v: &str| Some(v.to_string());
            let press = |cx: &mut AsyncWindowContext, keys: &str| {
                let _ = this.update_in(cx, |t, window, cx| t.smoke_press(keys, window, cx));
            };
            let pause = |cx: &mut AsyncWindowContext, ms| cx.background_executor().timer(Duration::from_millis(ms));
            let form_error = |cx: &mut AsyncWindowContext| this.update(cx, |t, _| t.form.as_ref().and_then(|f| f.error.clone())).ok().flatten();
            let has = |label: &'static str| move |t: &Workspace, cx: &gpui::App| t.active_editor().is_some_and(|e| e.read(cx).completion_labels_for_smoke().iter().any(|l| l == label));

            // The console: several statements, an error with its place, a statement that is stopped.
            let r = Self::run_on(&this, cx, A, "select 1; select count(*), max(total) from shop.orders; select mood, tags from shop.customers where id = 1").await;
            check(r == Ok(vec![vec![s("ok"), None]]), &format!("several statements at once: {r:?}"));
            let r = Self::run_on(&this, cx, A, "select 1;\nselect totl from shop.orders").await;
            check(r.as_ref().is_err_and(|e| e.contains("42703") && e.contains("total")), &format!("the server's error and its hint: {r:?}"));
            let _ = this.update_in(cx, |t, window, cx| {
                let m = t.db_model(window, cx);
                m.update(cx, |m, cx| m.run_console(0, "select pg_sleep(60)".into(), None, cx));
            });
            pause(cx, 700).await;
            let begun = Instant::now();
            let stopped = this.update(cx, |t, cx| t.db.running(cx).map(|c| c.start(|| ()))).ok().flatten().is_some();
            check(stopped && wait(&this, cx, |t, cx| t.console_result(cx).is_some()).await, "a statement that runs is stopped");
            let r = this.update(cx, |t, cx| t.console_result(cx)).ok().flatten();
            check(r.as_ref().is_some_and(|r| r.as_ref().is_err_and(|e| e.contains("57014"))) && begun.elapsed() < Duration::from_secs(4), &format!("at once: {r:?}, {:.1?}", begun.elapsed()));
            let r = Self::run_on(&this, cx, A, "select 'still here'").await;
            check(r == Ok(vec![vec![s("still here")]]), "the connection is of use after it");

            // The data of a table: pages, sort, a filter, changes.
            let _ = m.update(cx, |m, cx| {
                m.reveal_table(A, "shop", "orders", cx);
                m.open_selected(cx);
            });
            wait(&this, cx, |t, cx| t.shown_grid().is_some_and(|g| g.read(cx).output().is_some())).await;
            let Some(g) = this.update(cx, |t, _| t.shown_grid()).ok().flatten() else {
                eprintln!("smoke-dblive: FAIL no data tab");
                std::process::exit(1);
            };
            let rows = async |cx: &mut AsyncWindowContext| {
                pause(cx, 300).await;
                wait(&this, cx, |_, cx| !g.read(cx).is_running()).await;
                g.read_with(cx, |g, _| g.result_for_smoke()).ok().flatten().unwrap_or(Err("none".into()))
            };
            let first = rows(cx).await;
            check(first.as_ref().is_ok_and(|r| r.len() == 500), &format!("a page of the table: {:?}", first.as_ref().map(Vec::len)));
            for _ in 0..2 {
                let _ = g.update(cx, |g, cx| g.sort_by(2, cx));
                let _ = rows(cx).await;
            }
            let r = rows(cx).await;
            check(r.as_ref().is_ok_and(|r| r[0][2] == s("300.00")), &format!("sorted by the server: {:?}", r.as_ref().map(|r| r[0].clone())));
            if let Ok(Some(f)) = g.read_with(cx, |g, _| g.filter_field()) {
                let _ = f.update(cx, |e, cx| e.set_initial_text("meta @> '{\"n\": 1}' and total < 2", cx));
            }
            pause(cx, 1000).await;
            let r = rows(cx).await;
            check(r.as_ref().is_ok_and(|r| r.len() == 7), &format!("filtered: {:?}", r.as_ref().map(Vec::len)));
            if mode == "grid" {
                return;
            }
            let edit = |cx: &mut AsyncWindowContext, row: usize, column: usize, v: &str| {
                let _ = this.update_in(cx, |_, window, cx| {
                    g.update(cx, |g, cx| {
                        g.start_edit(row, column, window, cx);
                        if let Some(f) = g.edit_field() {
                            f.update(cx, |e, cx| set_text(e, v, cx));
                        }
                        g.commit_edit(window, cx);
                    })
                });
            };
            let submit = |cx: &mut AsyncWindowContext| {
                // The first shows the statements, the second sends them.
                for _ in 0..2 {
                    let _ = this.update_in(cx, |_, window, cx| g.update(cx, |g, cx| g.action(Action::GridSubmit, window, cx)));
                }
            };
            edit(cx, 0, 3, r#"{"n": 1, "що": ["ї'", null]}"#);
            submit(cx);
            let _ = rows(cx).await;
            let r = Self::run_on(&this, cx, A, "select count(*) from shop.orders where meta->'що'->>0 = 'ї'''").await;
            check(r == Ok(vec![vec![s("1")]]), &format!("a changed cell is saved: {r:?}"));
            edit(cx, 0, 1, "99999");
            submit(cx);
            wait(&this, cx, |_, cx| g.read(cx).note_text().is_some()).await;
            let note = g.read_with(cx, |g, _| (g.note_text().unwrap_or_default().to_string(), g.has_changes())).unwrap_or_default();
            check(note.0.contains("23503") && note.1, &format!("a refused change is told and stays in the grid: {note:?}"));
            let _ = this.update_in(cx, |_, window, cx| g.update(cx, |g, cx| g.action(Action::GridRevert, window, cx)));

            // Completion from the real tables, in the console and in Python.
            let _ = this.update_in(cx, |t, window, cx| {
                t.open_console(0, window, cx);
                if let Some(e) = t.active_editor().cloned() {
                    e.update(cx, |e, cx| e.type_for_smoke("select * from shop.orders o join shop.customers c on ", cx));
                }
            });
            press(cx, "escape");
            press(cx, "ctrl-space");
            // The first press asks for the foreign keys.
            pause(cx, 1500).await;
            press(cx, "escape");
            press(cx, "ctrl-space");
            check(wait(&this, cx, has("o.customer_id = c.id")).await, "ON offers the foreign key");
            press(cx, "escape");
            let _ = this.update_in(cx, |t, window, cx| t.open_file(&script, window, cx));
            pause(cx, 800).await;
            let _ = this.update(cx, |t, cx| t.active_editor().cloned().map(|e| e.update(cx, |e, cx| e.select_on_line(2, 28..28, cx))));
            press(cx, "ctrl-space");
            check(wait(&this, cx, has("customer_id")).await, "columns in a Python string");
            press(cx, "escape");

            // The plan, run and not.
            for analyze in [false, true] {
                let _ = this.update_in(cx, |t, window, cx| {
                    t.open_console(0, window, cx);
                    if let Some(e) = t.active_editor().cloned() {
                        e.update(cx, |e, cx| set_text(e, "select c.name, sum(o.total) from shop.orders o join shop.customers c on c.id = o.customer_id group by c.name order by 2", cx));
                    }
                    t.explain_plan(analyze, window, cx);
                });
                pause(cx, 1000).await;
                wait(&this, cx, |t, cx| t.plan_for_smoke(cx).is_some()).await;
                let plan = this.update(cx, |t, cx| t.plan_for_smoke(cx)).ok().flatten();
                let good = plan.as_ref().is_some_and(|p| p.as_ref().is_ok_and(|l| l.iter().any(|l| l.contains("Seq Scan")) && l.iter().any(|l| l.contains("Join"))));
                check(good, &format!("the plan, analyzed {analyze}: {plan:?}"));
            }
            if mode == "plan" {
                return;
            }

            // A large file: cancelled first, then whole.
            let import = |cx: &mut AsyncWindowContext| {
                let _ = this.update_in(cx, |t, window, cx| t.import_file(A.into(), "shop".into(), None, &file, window, cx));
            };
            import(cx);
            check(wait(&this, cx, |t, _| t.form.as_ref().is_some_and(|f| f.table.as_ref().is_some_and(|t| t.1.len() > 3))).await, "the import shows the file");
            pause(cx, 300).await;
            let _ = this.update_in(cx, |t, window, cx| t.form_ok(window, cx));
            pause(cx, 400).await;
            if mode == "import" {
                return;
            }
            press(cx, "escape");
            check(wait(&this, cx, |t, _| t.form.as_ref().is_some_and(|f| f.error.is_some())).await, &format!("the import is cancelled: {:?}", form_error(cx)));
            let _ = this.update_in(cx, |t, window, cx| t.close_form(window, cx));
            let r = Self::run_on(&this, cx, A, "select count(*) from pg_class where relname like 'great%'").await;
            check(r == Ok(vec![vec![s("0")]]), &format!("and leaves nothing: {r:?}"));
            import(cx);
            wait(&this, cx, |t, _| t.form.as_ref().is_some_and(|f| f.table.is_some())).await;
            pause(cx, 300).await;
            let begun = Instant::now();
            let _ = this.update_in(cx, |t, window, cx| t.form_ok(window, cx));
            for _ in 0..6 {
                if wait(&this, cx, |t, _| t.form.is_none()).await {
                    break;
                }
            }
            let took = begun.elapsed();
            let table = this.update(cx, |t, cx| m.read(cx).index_of(A).and_then(|i| m.read(cx).schemas(i)).map(|_| t.form.is_none())).ok().flatten();
            check(table == Some(true), &format!("the import ends in {took:.1?}: {:?}", form_error(cx)));
            let r = Self::run_on(&this, cx, A, "select format('select count(*), max(name), sum(price) from shop.%I', relname) from pg_class where relname like 'great%'").await;
            let count = r.ok().and_then(|r| r.into_iter().next()?.into_iter().next()?).unwrap_or_default();
            let r = Self::run_on(&this, cx, A, &count).await;
            check(r.as_ref().is_ok_and(|r| r[0][0] == Some(ROWS.to_string()) && r[0][2] == s("6000000")), &format!("all rows are there: {r:?}"));

            // Sample rows with a foreign key and an enumeration.
            for name in ["customers", "orders"] {
                let _ = this.update_in(cx, |t, window, cx| {
                    m.update(cx, |m, cx| m.reveal_table(A, "shop", name, cx));
                    t.sample_data(window, cx);
                });
                check(wait(&this, cx, |t, _| t.form.as_ref().is_some_and(|f| f.table.is_some())).await, &format!("sample rows of {name}: {:?}", form_error(cx)));
                if mode == "sample" && name == "customers" {
                    return;
                }
                let _ = this.update_in(cx, |t, window, cx| t.form_ok(window, cx));
                check(wait(&this, cx, |t, _| t.form.is_none()).await, &format!("are inserted: {:?}", form_error(cx)));
            }
            let r = Self::run_on(&this, cx, A, "select (select count(*) from shop.customers), (select count(distinct mood) from shop.customers), (select count(*) from shop.orders)").await;
            check(r == Ok(vec![vec![s("140"), s("2"), s("1300")]]), &format!("and are there: {r:?}"));

            // Two databases: what differs, and the script that ends it.
            let _ = m.update(cx, |m, cx| {
                m.connect_source(B, cx);
                m.select_source_for_smoke(A, cx);
            });
            wait(&this, cx, |_, cx| m.read(cx).index_of(B).is_some_and(|i| m.read(cx).schemas(i).is_some())).await;
            let compare = async |cx: &mut AsyncWindowContext| {
                let _ = this.update_in(cx, |t, window, cx| {
                    t.db_reports.comparison = None;
                    t.compare_databases(window, cx);
                });
                pause(cx, 1500).await;
                // Each side starts at its first schema.
                let _ = this.update_in(cx, |t, window, cx| {
                    for (side, id) in [A, B].into_iter().enumerate() {
                        let r = m.read(cx);
                        let at = r.index_of(id).and_then(|i| r.schemas(i)).and_then(|s| s.iter().position(|s| s.name == "shop"));
                        if let (Some(at), Some(f)) = (at, &mut t.form) {
                            f.set_choice(("schema", side), at);
                        }
                    }
                    t.form_ok(window, cx);
                });
                wait(&this, cx, |t, cx| t.comparison_for_smoke(cx).is_some()).await;
                this.update(cx, |t, cx| t.comparison_for_smoke(cx)).ok().flatten().map(|c| c.1)
            };
            let lines = compare(cx).await.unwrap_or_default();
            let named = |w: &str| lines.iter().any(|l| l.contains(w));
            check(named("meta") && named("orders_total") && named("numeric(10,2)") && named("old") && named("great"), &format!("what differs: {lines:?}, {:?}", form_error(cx)));
            if mode == "differences" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| t.write_comparison(window, cx));
            pause(cx, 800).await;
            let sql = this.update(cx, |t, cx| t.active_editor().map(|e| e.read(cx).text_string())).ok().flatten().unwrap_or_default();
            let r = Self::run_on(&this, cx, B, &sql).await;
            check(r.is_ok(), &format!("the script runs: {:?}\n{sql}", r.err()));
            let _ = m.update(cx, |m, cx| {
                m.select_source_for_smoke(A, cx);
                (0..2).for_each(|i| m.refresh(i, cx));
            });
            pause(cx, 1500).await;
            let lines = compare(cx).await;
            check(lines.as_ref().is_some_and(|l| l.iter().all(|l| l.contains("old"))), &format!("then only what is not deleted by itself differs: {lines:?}"));

            // The diagram.
            let _ = this.update_in(cx, |t, window, cx| {
                m.update(cx, |m, cx| m.reveal_table(A, "shop", "orders", cx));
                t.show_db_diagram(window, cx);
            });
            pause(cx, 1500).await;
            let drawn = this.update(cx, |t, cx| match t.active.and_then(|i| t.tabs.get(i)) {
                Some(Tab::Graph(v)) => v.read(cx).drawn_for_smoke(),
                _ => None,
            }).ok().flatten();
            check(drawn.as_ref().is_some_and(|d| d.0.iter().any(|n| n.contains("customers")) && d.1 >= 1), &format!("the diagram: {drawn:?}"));
            if mode == "diagram" {
                return;
            }

            if servers.redis.is_some() {
                // A change of Redis asks: Shift+Tab goes to Run.
                for line in [r#"RPUSH "список 1" one two"#, r#"SET bin "\x00\xff""#, "SETEX soon 5000 x"] {
                    let r = Self::run_on(&this, cx, REDIS, line).await;
                    check(r == Err("asks".into()), &format!("{line} asks first"));
                    press(cx, "shift-tab enter");
                    wait(&this, cx, |t, cx| t.form.is_none() && t.console_result(cx).is_some()).await;
                }
                let r = Self::run_on(&this, cx, REDIS, "@keys 9").await;
                let mut keys: Vec<String> = r.unwrap_or_default().into_iter().filter_map(|r| r.into_iter().next()?).collect();
                keys.sort();
                check(keys == ["bin", "soon", "список 1"], &format!("the keys: {keys:?}"));
                let r = Self::run_on(&this, cx, REDIS, r#"@value 9 "список 1""#).await;
                check(r == Ok(vec![vec![s("one")], vec![s("two")]]), &format!("a value: {r:?}"));
                let r = Self::run_on(&this, cx, REDIS, "FLUSHALL").await;
                check(r == Err("asks".into()), "FLUSHALL asks first");
                if mode == "redis" {
                    return;
                }
                press(cx, "escape");
                let r = Self::run_on(&this, cx, REDIS, "DBSIZE").await;
                check(r == Ok(vec![vec![s("3")]]), &format!("Esc changes nothing: {r:?}"));
            }
            let _ = m.update(cx, |m, cx| (0..all.len()).for_each(|i| m.disconnect(i, cx)));
            let dropped = servers.drop_all();
            check(dropped.is_ok(), &format!("the databases are dropped: {dropped:?}"));
            eprintln!("smoke-dblive: {}", if failed { "FAILED" } else { "OK" });
            if failed {
                std::process::exit(1);
            }
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }
}
