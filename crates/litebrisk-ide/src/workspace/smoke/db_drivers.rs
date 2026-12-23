//! `LITEBRISK_IDE_SMOKE_DBDRIVERS=1` on an empty trusted folder: ClickHouse, Redis, MongoDB and
//! DuckDB through the Database window and the console, against small servers of `db::fakes` on
//! 127.0.0.1 and a `duckdb` module of our own. Exits with code 1 on a failed check. `=hold`
//! stops with the data sources connected, `=dialog` at a new SQL Server data source.

use super::sql::wait;
use crate::workspace::Workspace;
use db::{DataSource, Driver};
use gpui::{AsyncWindowContext, Context, WeakEntity, Window};
use std::time::Duration;

const PASSWORD: &str = "s3cret";

/// Answers what the driver asks for its tree, and one table.
fn clickhouse(r: &db::fakes::Seen) -> db::fakes::Answer {
    let tsv = |b: &str| (200, vec![("X-ClickHouse-Format", "TabSeparatedWithNamesAndTypes".to_string())], b.as_bytes().to_vec());
    match r.body.as_str() {
        q if q.contains("version()") => tsv("version()\nString\n24.8.1\n"),
        q if q.contains("system.databases") => tsv("name\nString\nshop\n"),
        q if q.contains("system.columns") => tsv(
            "database\ttable\tengine\tname\ttype\tnullable\tis_in_primary_key\nString\tString\tString\tString\tString\tUInt8\tUInt8\nshop\tevents\tMergeTree\tid\tUInt64\t0\t1\nshop\tevents\tMergeTree\ttitle\tNullable(String)\t1\t0\n",
        ),
        q if q.starts_with("SELEKT") => (400, vec![], "Code: 62. DB::Exception: Syntax error: failed at position 1 ('SELEKT') (line 1, col 1). (SYNTAX_ERROR)\n".into()),
        q if q.contains("events") => tsv("id\ttitle\nUInt64\tNullable(String)\n1\tЖ\n2\t\\N\n"),
        _ => tsv("a\nString\n"),
    }
}

fn source(driver: Driver, port: u16) -> DataSource {
    let mut ds = DataSource::new(driver);
    ds.id = format!("smoke-{}", driver.spec().id);
    (ds.host, ds.port, ds.user) = ("127.0.0.1".into(), port, "reader".into());
    if driver == Driver::MongoDb {
        ds.database = "shop".into();
    }
    // Nothing of this goes into the system's credential store.
    ds.save_password = false;
    ds
}

type Rows = Vec<Vec<Option<String>>>;

impl Workspace {
    /// What the console's grid shows: its rows or its error; None while it runs.
    pub(super) fn console_result(&self, cx: &gpui::App) -> Option<Result<Rows, String>> {
        self.db.results(cx)?.read(cx).result_for_smoke()
    }

    /// Runs a text on a data source as its console does, and waits for the end.
    pub(super) async fn run_on(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext, id: &str, text: &str) -> Result<Rows, String> {
        let _ = this.update_in(cx, |t, window, cx| {
            let m = t.db_model(window, cx);
            m.update(cx, |m, cx| {
                if let Some(di) = m.index_of(id) {
                    m.run_console(di, text.into(), None, cx);
                }
            });
        });
        cx.background_executor().timer(Duration::from_millis(100)).await;
        wait(this, cx, |t, cx| t.form.is_some() || t.console_result(cx).is_some()).await;
        this.update(cx, |t, cx| if t.form.is_some() { Err("asks".into()) } else { t.console_result(cx).unwrap_or(Err("no answer".into())) }).unwrap_or(Err("closed".into()))
    }

    pub(in crate::workspace) fn db_drivers_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = std::env::var("LITEBRISK_IDE_SMOKE_DBDRIVERS").unwrap_or_default();
        let (http, seen) = db::fakes::http(clickhouse);
        let mut all = vec![source(Driver::Clickhouse, http), source(Driver::Redis, db::fakes::redis("reader", PASSWORD)), source(Driver::MongoDb, db::fakes::mongo("reader", PASSWORD))];
        let mut wrong = all[1].clone();
        (wrong.id, wrong.name) = ("smoke-wrong".into(), "wrong password".into());
        all.push(wrong);
        let mut duck = DataSource::new(Driver::DuckDb);
        (duck.id, duck.file) = ("smoke-duckdb".into(), "Ж.duckdb".into());
        all.push(duck);
        // The project's folder is on the path of its own Python.
        let made = std::fs::write(self.root.join("duckdb.py"), db::fakes::DUCKDB).and_then(|()| db::save_sources(&self.root, &all));
        // A data source of a later version stays in the file.
        let file = self.root.join(db::CONFIG_FILE);
        let later = made.and_then(|()| std::fs::read_to_string(&file)).map(|t| t.replacen('[', "[{\"id\": \"later\", \"name\": \"later\", \"driver\": \"cassandra\", \"nodes\": 3},", 1));
        if let Err(e) = later.and_then(|t| std::fs::write(&file, t)) {
            eprintln!("smoke-dbdrivers: FAIL the data sources: {e}");
            std::process::exit(1);
        }
        let m = self.db_model(window, cx);
        m.update(cx, |m, _| {
            all.iter().filter(|s| !s.user.is_empty()).for_each(|s| m.password_for_smoke(s, if s.id == "smoke-wrong" { "no" } else { PASSWORD }));
        });
        self.db.open = true;
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-dbdrivers: {} {what}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            let s = |v: &str| Some(v.to_string());
            let press = |cx: &mut AsyncWindowContext, keys: &str| {
                let _ = this.update_in(cx, |t, window, cx| t.smoke_press(keys, window, cx));
            };
            if mode == "dialog" || mode == "odbc" {
                let driver = if mode == "odbc" { Driver::Odbc(db::Quote::Double) } else { Driver::SqlServer };
                let _ = m.update(cx, |m, cx| m.dialog_for_smoke(driver, cx));
                return;
            }
            check(m.update(cx, |m, _| m.sources().len() == 5 && !m.connected_for_smoke()).unwrap_or(false), "nothing connects by itself, and an unknown driver hides no other data source");

            let r = Self::run_on(&this, cx, "smoke-clickhouse", "SELECT * FROM events").await;
            check(r == Ok(vec![vec![s("1"), s("Ж")], vec![s("2"), None]]), &format!("ClickHouse: rows and NULL: {r:?}"));
            let tables = m.update(cx, |m, _| m.index_of("smoke-clickhouse").and_then(|di| m.schemas(di)).map(|s| s.iter().flat_map(|s| &s.tables).map(|t| format!("{}:{}", t.name, t.columns.len())).collect::<Vec<_>>())).ok().flatten();
            check(tables == Some(vec!["events:2".into()]), &format!("ClickHouse: the tree: {tables:?}"));
            let r = Self::run_on(&this, cx, "smoke-clickhouse", "SELEKT 1").await;
            check(r.as_ref().is_err_and(|e| e.contains("Syntax error")), &format!("ClickHouse: an error: {r:?}"));
            check(seen.lock().map(|s| s.iter().all(|r| !r.target.contains(PASSWORD))).unwrap_or(false), "ClickHouse: the password is not in the address");

            let r = Self::run_on(&this, cx, "smoke-redis", "@keys 0 user:*").await;
            check(r.as_ref().is_ok_and(|r| r.len() == 1 && r[0][0] == s("user:1")), &format!("Redis: keys by a pattern: {r:?}"));
            let r = Self::run_on(&this, cx, "smoke-redis", "GET key:7").await;
            check(r == Ok(vec![vec![s("value 7")]]), &format!("Redis: a value: {r:?}"));
            let r = Self::run_on(&this, cx, "smoke-redis", "SET key:7 new").await;
            check(r == Err("asks".into()), &format!("Redis: a change asks first: {r:?}"));
            press(cx, "escape");
            let r = Self::run_on(&this, cx, "smoke-redis", "GET key:7").await;
            check(r == Ok(vec![vec![s("value 7")]]), "Redis: Esc changes nothing");
            let _ = Self::run_on(&this, cx, "smoke-redis", "SET key:7 new").await;
            // Cancel has the focus.
            press(cx, "enter");
            let r = Self::run_on(&this, cx, "smoke-redis", "GET key:7").await;
            check(r == Ok(vec![vec![s("value 7")]]), "Redis: Enter alone changes nothing");
            let _ = Self::run_on(&this, cx, "smoke-redis", "SET key:7 new").await;
            press(cx, "shift-tab enter");
            cx.background_executor().timer(Duration::from_millis(500)).await;
            let r = Self::run_on(&this, cx, "smoke-redis", "GET key:7").await;
            check(r == Ok(vec![vec![s("new")]]), &format!("Redis: Run changes it: {r:?}"));
            let r = Self::run_on(&this, cx, "smoke-wrong", "GET key:7").await;
            check(r.as_ref().is_err_and(|e| e.contains("WRONGPASS")), &format!("Redis: a wrong password: {r:?}"));

            let r = Self::run_on(&this, cx, "smoke-mongodb", "db.orders.find().limit(150)").await;
            check(r.as_ref().is_ok_and(|r| r.len() == 150), &format!("MongoDB: a find over two batches: {:?}", r.as_ref().map(Vec::len)));
            let r = Self::run_on(&this, cx, "smoke-mongodb", "db.orders.insertOne({_id: 1})").await;
            check(r == Err("asks".into()), &format!("MongoDB: a change asks first: {r:?}"));
            press(cx, "escape");

            platform::trust::set_restricted(true);
            let r = Self::run_on(&this, cx, "smoke-duckdb", "select 1").await;
            platform::trust::set_restricted(false);
            let ran = this.update(cx, |t, _| t.root.join("Ж.duckdb").exists()).unwrap_or(true);
            check(r.as_ref().is_err_and(|e| e.contains("Restricted")) && !ran, &format!("DuckDB: no Python runs in a project that is not trusted: {r:?}"));
            let _ = Self::run_on(&this, cx, "smoke-duckdb", "create table t(a, b); insert into t values (1, 'Ж')").await;
            let r = Self::run_on(&this, cx, "smoke-duckdb", "select * from t").await;
            check(r == Ok(vec![vec![s("1"), s("Ж")]]), &format!("DuckDB: through the project's Python: {r:?}"));
            if mode == "hold" {
                return;
            }
            let kept = this.update(cx, |t, _| db::save_sources(&t.root, &db::load_sources(&t.root).0)).ok();
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            check(matches!(kept, Some(Ok(()))) && text.contains("cassandra") && text.contains("nodes") && !text.contains(PASSWORD), "saving keeps the unknown data source, and no password");
            let _ = m.update(cx, |m, cx| m.dialog_for_smoke(Driver::SqlServer, cx));
            wait(&this, cx, |t, cx| t.db.model_ref(cx).is_some_and(|m| m.needs_for_smoke().is_some())).await;
            let says = m.update(cx, |m, _| m.needs_for_smoke()).ok().flatten().flatten();
            let there = db::odbc_drivers().is_ok_and(|d| db::has_mssql_driver(&d));
            check(there == says.is_none(), &format!("SQL Server: what is missing is said: {says:?}"));
            eprintln!("smoke-dbdrivers: {}", if failed { "FAILED" } else { "OK" });
            if failed {
                std::process::exit(1);
            }
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }
}
