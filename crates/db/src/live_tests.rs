//! The tools of the Database window against real servers: PostgreSQL in
//! `LITEBRISK_IDE_TEST_PG_URL`, Redis or Valkey in `LITEBRISK_IDE_TEST_REDIS_URL`. Skipped when
//! unset. PostgreSQL gets two databases of its own; of Redis, database 9 is emptied.

use crate::sync::{self, Shape, Side};
use crate::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn server(var: &str, driver: Driver) -> Option<(DataSource, String)> {
    let Ok(url) = std::env::var(var) else {
        eprintln!("{var} not set");
        return None;
    };
    let mut ds = DataSource::new(driver);
    let pw = ds.apply_url(&url).unwrap().unwrap_or_default();
    Some((ds, pw))
}

fn open(ds: &DataSource, pw: &str) -> Box<dyn Connection> {
    connect(ds, pw, &std::env::temp_dir(), None).unwrap()
}

fn rows(c: &mut dyn Connection, sql: &str) -> Vec<Row> {
    c.run(sql, usize::MAX).unwrap_or_else(|e| panic!("{sql}: {e}")).rows
}

fn one(c: &mut dyn Connection, sql: &str) -> String {
    rows(c, sql)[0][0].clone().unwrap_or_else(|| "NULL".into())
}

fn script(c: &mut dyn Connection, sql: &str) {
    let (_, e) = execute(c, sql, 10);
    assert!(e.is_none(), "{e:?}\n{sql}");
}

/// When the work is cancelled, in ms: inside its statements and between them.
fn moments() -> impl Iterator<Item = u64> {
    (0..24).map(|i| i * 13)
}

/// `work` cancelled the way a user does it: the server's statement is stopped too.
fn cancelled_after(ms: u64, canceller: Canceller, work: impl FnOnce(&AtomicBool) -> Result<(), String>) -> Result<(), String> {
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let t = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(ms));
        canceller.start(move || flag.store(true, Ordering::Relaxed));
    });
    let r = work(&stop);
    t.join().unwrap();
    r
}

/// What is run right after a cancel does not get one that comes late: a read and a transaction,
/// at once and when it has surely arrived.
fn usable(c: &mut dyn Connection, ms: u64) {
    for _ in 0..2 {
        introspect(c).unwrap_or_else(|e| panic!("after {ms} ms: {e}"));
        script(c, "begin; create temp table after_cancel(n int); insert into after_cancel values (1); drop table after_cancel; commit");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// A database of this test's own, made anew.
fn database(ds: &DataSource, pw: &str, name: &str) -> Box<dyn Connection> {
    script(open(ds, pw).as_mut(), &format!("drop database if exists {name} with (force); create database {name}"));
    open(&DataSource { database: name.into(), ..ds.clone() }, pw)
}

fn drop_database(ds: &DataSource, pw: &str, name: &str) {
    script(open(ds, pw).as_mut(), &format!("drop database if exists {name} with (force)"));
}

const SHOP: &str = r#"
    create schema shop;
    create type shop."Mood" as enum ('ok', 'it''s bad', 'ї');
    create table shop.customers(id serial primary key, email varchar(60) unique not null, mood shop."Mood" not null, tags text[] default '{}');
    create table shop.orders(id bigint generated always as identity primary key, customer_id int not null references shop.customers(id), total numeric(10,2) not null,
        meta jsonb, at timestamptz not null default now(), ref uuid, raw bytea, code char(3), paid boolean);
    create index orders_at on shop.orders(at desc, lower(code));
    create view shop.cheap as select id, total from shop.orders where total < 10;
    create materialized view shop.totals as select customer_id, sum(total) as total from shop.orders group by 1;
    create table shop.events(id int, at date not null, primary key (id, at)) partition by range (at);
    create table shop.events_2026 partition of shop.events for values from ('2026-01-01') to ('2027-01-01');"#;

fn table<'a>(s: &'a [Schema], schema: &str, name: &str) -> &'a Table {
    s.iter().find(|s| s.name == schema).unwrap().tables.iter().find(|t| t.name == name).unwrap_or_else(|| panic!("no {schema}.{name}"))
}

#[test]
#[ignore]
fn postgres_tree_and_types() {
    let Some((ds, pw)) = server("LITEBRISK_IDE_TEST_PG_URL", Driver::Postgres) else { return };
    let mut c = database(&ds, &pw, "litebrisk_types");
    let c = c.as_mut();
    script(c, SHOP);
    let s = introspect(c).unwrap();
    let types = |t: &str| table(&s, "shop", t).columns.iter().map(|c| c.type_name.clone()).collect::<Vec<_>>().join(" | ");
    assert_eq!(types("customers"), r#"integer | character varying(60) | "Mood" | text[]"#);
    assert_eq!(types("orders"), "bigint | integer | numeric(10,2) | jsonb | timestamp with time zone | uuid | bytea | character(3) | boolean");
    assert_eq!((table(&s, "shop", "totals").kind, table(&s, "shop", "cheap").kind, table(&s, "shop", "events").kind), (TableKind::View, TableKind::View, TableKind::Table));
    let events = &table(&s, "shop", "events_2026").columns;
    assert!(events.iter().all(|c| c.primary_key && !c.nullable), "{events:?}");
    assert!(s.iter().any(|s| s.name == "public" && s.tables.is_empty()));

    // What is typed into the grid's cells comes back as the server writes it.
    let t = table_name(Driver::Postgres, "shop", "orders");
    let set = |cells: &[(&str, Option<&str>)]| cells.iter().map(|(n, v)| (n.to_string(), v.map(str::to_string))).collect::<Vec<_>>();
    let customer = RowChange::Insert(set(&[("email", Some("a'b@x")), ("mood", Some("it's bad")), ("tags", Some(r#"{a,"b c",NULL}"#))]));
    let order = RowChange::Insert(set(&[
        ("customer_id", Some("1")),
        ("total", Some("12.5")),
        ("meta", Some(r#"{"ключ": [1, null, "\\"]}"#)),
        ("at", Some("2026-03-01 10:00+02")),
        ("ref", Some("0B6B9A3E-9E1C-4E8E-8F3A-2B1F4D5C6A7B")),
        ("raw", Some("\\x00ff")),
        ("code", Some("ab")),
        ("paid", Some("yes")),
    ]));
    let customers = table_name(Driver::Postgres, "shop", "customers");
    let n = apply_changes(c, &[change_sql(Driver::Postgres, &customers, &customer), change_sql(Driver::Postgres, &t, &order)]).unwrap();
    assert_eq!(n, 2);
    script(c, "set time zone 'UTC'");
    let got = rows(c, "select meta, at, ref, raw, code, paid, total from shop.orders").remove(0);
    let got: Vec<&str> = got.iter().map(|v| v.as_deref().unwrap_or("NULL")).collect();
    assert_eq!(got, [r#"{"ключ": [1, null, "\\"]}"#, "2026-03-01 08:00:00+00", "0b6b9a3e-9e1c-4e8e-8f3a-2b1f4d5c6a7b", "\\x00ff", "ab ", "t", "12.50"]);
    assert_eq!(rows(c, "select mood, tags from shop.customers").remove(0), [Some("it's bad".into()), Some("{a,\"b c\",NULL}".into())]);
    // Every type as a value to find the row by and to change.
    for (name, value) in [("meta", r#"{"a": 1}"#), ("at", "2026-04-01 00:00:00+00"), ("raw", "\\xdeadbeef"), ("paid", "f"), ("ref", "00000000-0000-4000-8000-000000000000")] {
        let key = rows(c, &format!("select {name} from shop.orders")).remove(0).remove(0);
        let st = change_sql(Driver::Postgres, &t, &RowChange::Update { key: vec![(name.into(), key)], set: set(&[(name, Some(value))]) });
        assert_eq!(apply_changes(c, &[st]).map_err(|e| format!("{name}: {e}")), Ok(1));
    }
    for (name, bad) in [("meta", "{"), ("total", "1,5"), ("at", "someday"), ("ref", "1")] {
        let st = change_sql(Driver::Postgres, &t, &RowChange::Update { key: set(&[("id", Some("1"))]), set: set(&[(name, Some(bad))]) });
        assert!(apply_changes(c, &[st]).unwrap_err().starts_with("[22"), "{name}");
    }
    assert_eq!(one(c, "select count(*) from shop.orders where raw = '\\xdeadbeef'"), "1");

    // The plan, with and without running it.
    let q = "select c.email, sum(o.total) from shop.orders o join shop.customers c on c.id = o.customer_id group by 1 order by 2 desc";
    let p = plan::explain(c, q, false).unwrap();
    assert!(p.steps.len() > 3 && p.steps.iter().all(|s| s.cost.is_some() && s.ms.is_none()), "{:?}", p.steps);
    let p = plan::explain(c, &format!("{q};"), true).unwrap();
    assert!(p.analyzed && p.steps.iter().all(|s| s.ms.is_some() && s.actual.is_some()), "{:?}", p.steps);
    assert!(plan::explain(c, "select nope from shop.orders", false).unwrap_err().contains("42703"));
    drop_database(&ds, &pw, "litebrisk_types");
}

#[test]
#[ignore]
fn postgres_import_and_sample() {
    let Some((ds, pw)) = server("LITEBRISK_IDE_TEST_PG_URL", Driver::Postgres) else { return };
    let mut c = database(&ds, &pw, "litebrisk_import");
    let c = c.as_mut();
    script(c, SHOP);
    let path = std::env::temp_dir().join(format!("litebrisk live {}.csv", std::process::id()));
    const ROWS: usize = 200_000;
    let mut text = String::from("Номер,name,price,at,ok,uid\r\n");
    for i in 0..ROWS {
        text += &format!("{i},\"Ім'я, {i}\\\",{}.25,2026-01-{:02} 10:00:00,{},0b6b9a3e-9e1c-4e8e-8f3a-{i:012x}\r\n", i % 100, 1 + i % 28, i % 2 == 0);
    }
    std::fs::write(&path, &text).unwrap();
    let format = import::detect(&path, encoding_rs::WINDOWS_1251).unwrap();
    let preview = import::preview(&path, &format, 5).unwrap();
    let kinds: Vec<_> = preview.kinds.iter().map(|k| k.type_name(Driver::Postgres)).collect();
    assert_eq!(kinds, ["bigint", "text", "double precision", "timestamp", "boolean", "uuid"]);
    let mut target =
        import::Target { schema: "shop".into(), table: "great import".into(), create: true, columns: import::new_columns(Driver::Postgres, &preview), width: 6, skip_bad: false };
    let cancel = AtomicBool::new(false);
    // Cancelled half-way: not even the table stays.
    let e = import::run(c, &path, &format, &target, &cancel, &mut |_, n| cancel.store(n > 50_000, Ordering::Relaxed)).unwrap_err();
    assert_eq!(e, "Cancelled");
    assert_eq!(one(c, "select to_regclass('shop.\"great import\"')"), "NULL");
    for ms in moments() {
        target.skip_bad = ms % 2 == 1;
        let e = cancelled_after(ms, c.canceller(), |stop| import::run(c, &path, &format, &target, stop, &mut |_, _| ()).map(drop));
        usable(c, ms);
        assert_eq!(e, Err("Cancelled".into()), "after {ms} ms");
        assert_eq!(one(c, "select to_regclass('shop.\"great import\"')"), "NULL", "after {ms} ms");
    }
    target.skip_bad = false;
    cancel.store(false, Ordering::Relaxed);
    let t = Instant::now();
    let r = import::run(c, &path, &format, &target, &cancel, &mut |_, _| ()).unwrap();
    eprintln!("{ROWS} rows, {} MB in {:.1?}", text.len() >> 20, t.elapsed());
    assert_eq!((r.inserted, r.skipped), (ROWS as u64, 0));
    assert_eq!(one(c, r#"select count(*) || ' ' || sum(price) || ' ' || min(name) from shop."great import" where "Номер" = 7"#), "1 7.25 Ім'я, 7\\");
    // Rows the server refuses are left out one by one.
    std::fs::write(&path, "email,mood,tags\na@x,ok,\"{1,2}\"\nb@x,sad,\nc@x,ї,\"{\"\na@x,ok,\nd@x,it's bad,\n").unwrap();
    let format = import::detect(&path, encoding_rs::WINDOWS_1251).unwrap();
    let columns = [("email", "character varying(60)"), ("mood", "\"Mood\""), ("tags", "text[]")];
    target = import::Target {
        table: "customers".into(),
        create: false,
        columns: columns.iter().enumerate().map(|(field, (n, t))| import::Mapped { field, name: n.to_string(), type_name: t.to_string() }).collect(),
        width: 3,
        skip_bad: true,
        ..target
    };
    let r = import::run(c, &path, &format, &target, &cancel, &mut |_, _| ()).unwrap();
    assert_eq!((r.inserted, r.reasons.iter().map(|r| r.0).collect::<Vec<_>>()), (2, vec![3, 4, 5]), "{:?}", r.reasons);
    let _ = std::fs::remove_file(&path);

    // Sample rows: the enumeration, the unique column, the foreign key, every type.
    let s = introspect(c).unwrap();
    for name in ["customers", "orders"] {
        let rules = sample::rules(c, "shop", name, &table(&s, "shop", name).columns).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(rules.automatic == ["id"], "{:?}", rules.automatic);
        assert_eq!(sample::fill(c, &rules, 7, 3000, &cancel, &mut |_| ()), Ok(3000), "{name}");
    }
    assert_eq!(one(c, "select count(distinct mood) from shop.customers"), "3");
    assert!(one(c, "select count(distinct customer_id) from shop.orders").parse::<u32>().unwrap() > 1000);
    let rules = sample::rules(c, "shop", "orders", &table(&s, "shop", "orders").columns).unwrap();
    for ms in moments() {
        let e = cancelled_after(ms, c.canceller(), |stop| sample::fill(c, &rules, 7, sample::MAX_ROWS, stop, &mut |_| ()).map(drop));
        usable(c, ms);
        assert_eq!((e, one(c, "select count(*) from shop.orders")), (Err("Cancelled".into()), "3000".into()), "after {ms} ms");
    }
    drop_database(&ds, &pw, "litebrisk_import");
}

fn shapes(c: &mut dyn Connection, schema: &str) -> Vec<Shape> {
    let all = introspect(c).unwrap();
    sync::read(c, all.iter().find(|s| s.name == schema).unwrap(), &AtomicBool::new(false), &mut |_, _| ()).unwrap()
}

#[test]
#[ignore]
fn postgres_compared_and_made_equal() {
    let Some((ds, pw)) = server("LITEBRISK_IDE_TEST_PG_URL", Driver::Postgres) else { return };
    let (mut a, mut b) = (database(&ds, &pw, "litebrisk_a"), database(&ds, &pw, "litebrisk_b"));
    let (a, b) = (a.as_mut(), b.as_mut());
    script(
        a,
        "create type mood as enum ('ok', 'bad');
        create table city(id int primary key, name varchar(40) not null, area numeric(12,4));
        create table person(id serial primary key, city_id int references city(id), \"Full Name\" text not null, mood mood, born date, tags text[] not null default '{}', unique (\"Full Name\", born));
        create index person_mood on person(mood, lower(\"Full Name\"));
        insert into city values (1, 'Київ', 839.0), (2, 'O''Brien', null), (3, 'c', 1.5);",
    );
    script(
        b,
        "create type mood as enum ('ok', 'bad');
        create table city(id int primary key, name varchar(20), area numeric(10,2), gone int);
        create table old(id int);
        insert into city values (1, 'Київ', 839), (2, 'x', null), (4, 'd', 1);",
    );
    let side = Side { driver: Driver::Postgres, schema: "public".into() };
    let (sa, sb) = (shapes(a, "public"), shapes(b, "public"));
    let d = sync::structure(&sa, &side, &sb, &side);
    let lines: Vec<String> = d.iter().map(|d| format!("{}.{} {} -> {}", d.table, d.name, d.source, d.target)).collect();
    for want in ["city.name character varying(40) -> character varying(20)", "city.area numeric(12,4) -> numeric(10,2)", "city.name NOT NULL -> NULL", "city.gone  -> integer", "old.old  -> table", "person.person table -> "] {
        assert!(lines.iter().any(|l| l == want), "{want}: {lines:#?}");
    }
    script(b, &sync::script(d.into_iter().flat_map(|d| d.sql)));
    let left = sync::structure(&sa, &side, &shapes(b, "public"), &side);
    assert!(left.is_empty(), "{left:#?}");
    // The rows.
    let sb = shapes(b, "public");
    let city = |s: &[Shape]| s.iter().find(|t| t.name == "city").unwrap().clone();
    let (key, columns) = sync::common(&city(&sa), &city(&sb)).unwrap();
    let read = |c: &mut dyn Connection| sync::read_rows(c, "public", "city", &columns).unwrap();
    let (ra, rb) = (read(a), read(b));
    let diff = sync::data((&city(&sa), Driver::Postgres, ra), (Driver::Postgres, rb), key.clone(), columns.clone());
    assert_eq!((diff.differences.len(), diff.same), (3, 1), "{:?}", diff.differences);
    script(b, &sync::script(diff.statements(&side, "city")));
    assert_eq!(read(a), {
        let mut r = read(b);
        r.sort();
        r
    });
    // Reading both, cancelled on either side: the reads alone say so in the server's words.
    let (all_a, all_b) = (introspect(a).unwrap(), introspect(b).unwrap());
    let schema = |all: &[Schema]| all.iter().find(|s| s.name == "public").unwrap().clone();
    let (all_a, all_b) = (schema(&all_a), schema(&all_b));
    for ms in moments() {
        let e = cancelled_after(ms, a.canceller().and(b.canceller()), |stop| loop {
            sync::read(a, &all_a, stop, &mut |_, _| ())?;
            sync::read(b, &all_b, stop, &mut |_, _| ())?;
        });
        usable(a, ms);
        usable(b, ms);
        assert!(matches!(&e, Err(e) if e == "Cancelled" || e.contains("57014")), "after {ms} ms: {e:?}");
    }
    drop_database(&ds, &pw, "litebrisk_a");
    drop_database(&ds, &pw, "litebrisk_b");
}

#[test]
#[ignore]
fn redis_values_and_keys() {
    let Some((ds, pw)) = server("LITEBRISK_IDE_TEST_REDIS_URL", Driver::Redis) else { return };
    let root = std::env::temp_dir();
    eprintln!("{}", test_connection(&ds, &pw, &root, None).unwrap());
    if !pw.is_empty() {
        assert!(test_connection(&ds, "wrong", &root, None).unwrap_err().contains("WRONGPASS"));
        assert!(test_connection(&ds, "", &root, None).unwrap_err().contains("NOAUTH"));
    }
    let mut c = open(&DataSource { database: "9".into(), ..ds.clone() }, &pw);
    let c = c.as_mut();
    let run = |c: &mut dyn Connection, line: &str| c.run(line, 100).unwrap_or_else(|e| panic!("{line}: {e}"));
    run(c, "FLUSHDB");
    for line in [
        r#"SET "ключ з пробілом" "a\"b\nї""#,
        r#"SET "bin\x00\xff" "\x00\x01\xfe\xff""#,
        "SET empty \"\"",
        "SETEX soon 100000 x",
        "RPUSH list 1 2 3",
        "SADD set a b",
        "ZADD z 1.5 one 2 two",
        "HSET h f1 v1 f2 \"\"",
        "XADD stream 1-1 field value",
        "PFADD hll a b",
        "GEOADD geo 30.5 50.4 kyiv",
        "SETBIT bits 7 1",
        "SELECT 9",
    ] {
        run(c, line);
    }
    let keys = run(c, "@keys 9");
    let row = |k: &str| keys.rows.iter().find(|r| r[0].as_deref() == Some(k)).unwrap_or_else(|| panic!("{k}: {:?}", keys.rows));
    assert_eq!(keys.rows.len(), 12);
    assert_eq!(row("soon")[1..], [Some("string".into()), Some("1 d 03:46:40".into()), Some("1".into())]);
    let binary = r#""bin\x00\xff""#;
    assert_eq!(row(binary)[3].as_deref(), Some("4"));
    let value = |c: &mut dyn Connection, k: &str| run(c, &value_command("9", k)).rows.iter().map(|r| r.iter().map(|v| v.clone().unwrap_or("NULL".into())).collect::<Vec<_>>().join("=")).collect::<Vec<_>>();
    assert_eq!(value(c, binary), [r#""\x00\x01\xfe\xff""#]);
    assert_eq!(value(c, "ключ з пробілом"), ["a\"b\nї"]);
    assert_eq!(value(c, "empty"), [""]);
    assert_eq!(value(c, "list"), ["1", "2", "3"]);
    assert_eq!(value(c, "z"), ["one=1.5", "two=2"]);
    let mut h = value(c, "h");
    h.sort();
    assert_eq!(h, ["f1=v1", "f2="]);
    assert_eq!(value(c, "stream"), ["1-1=[\"field\",\"value\"]"]);
    assert!(c.run(&value_command("9", "none"), 10).unwrap_err().contains("no such key"));
    assert!(c.run("LPUSH h 1", 10).unwrap_err().starts_with("WRONGTYPE"));

    // Many keys, and big ones, a page at a time.
    run(c, "EVAL \"for i=1,30000 do redis.call('SET','many:'..i,i) redis.call('RPUSH','long',i) redis.call('HSET','wide',i,i) end\" 0");
    let mut seen = std::collections::HashSet::new();
    for page in 0.. {
        let o = c.page("@keys 9 many:*", page * 500, 500).unwrap();
        seen.extend(o.rows.into_iter().map(|r| r[0].clone()));
        if !o.truncated {
            break;
        }
    }
    assert_eq!(seen.len(), 30_000);
    let o = c.page("@value 9 long", 29_900, 500).unwrap();
    assert_eq!((o.rows.len(), o.rows[0][0].as_deref(), o.truncated), (100, Some("29901"), false));
    let o = c.page("@value 9 wide", 0, 500).unwrap();
    assert_eq!((o.rows.len(), o.truncated), (500, true));
    run(c, "EVAL \"redis.call('SET','huge',string.rep('x',5000000))\" 0");
    let huge = value(c, "huge").remove(0);
    assert!(huge.ends_with("x…") && huge.len() < 1_100_000, "{}", huge.len());

    // A command that waits is cancelled, and the connection is of use after it.
    let cancel = c.canceller();
    let t = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(400));
        cancel.cancel();
    });
    let started = Instant::now();
    assert!(c.run("BLPOP nothing 20", 10).is_err());
    t.join().unwrap();
    assert!(started.elapsed() < Duration::from_secs(3));
    assert_eq!(run(c, "GET soon").rows[0][0].as_deref(), Some("x"), "still in database 9");
    run(c, "FLUSHDB");
}
