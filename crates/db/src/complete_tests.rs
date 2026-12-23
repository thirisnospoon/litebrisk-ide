//! Completion in SQL: `|` in a test is the caret.

use crate::*;

fn table(name: &str, cols: &[(&str, &str)]) -> Table {
    let columns = cols.iter().map(|(n, t)| Column { name: n.to_string(), type_name: t.to_string(), nullable: true, primary_key: *n == "id" }).collect();
    Table { name: name.into(), kind: if name.ends_with("_view") { TableKind::View } else { TableKind::Table }, columns }
}

fn shop() -> (Vec<Schema>, Vec<ForeignKey>) {
    let key = |t: &str, c: &[&str], rt: &str, rc: &[&str]| ForeignKey {
        schema: "public".into(),
        table: t.into(),
        columns: c.iter().map(|x| x.to_string()).collect(),
        ref_schema: "public".into(),
        ref_table: rt.into(),
        ref_columns: rc.iter().map(|x| x.to_string()).collect(),
    };
    let public = vec![
        table("customers", &[("id", "int"), ("name", "text"), ("email", "text")]),
        table("orders", &[("id", "int"), ("customer_id", "int"), ("total", "numeric")]),
        table("order_items", &[("order_id", "int"), ("line", "int"), ("sku", "text")]),
        table("Mixed Case", &[("id", "int"), ("Full Name", "text"), ("order", "int")]),
        table("big_view", &[("total", "numeric")]),
    ];
    let audit = vec![table("events", &[("at", "timestamp"), ("what", "text")]), table("orders", &[("old_total", "numeric")])];
    (
        vec![Schema { name: "audit".into(), tables: audit }, Schema { name: "public".into(), tables: public }],
        vec![key("orders", &["customer_id"], "customers", &["id"]), key("order_items", &["order_id", "line"], "orders", &["id", "total"])],
    )
}

fn at(driver: Option<Driver>, text: &str, explicit: bool) -> Option<Completion> {
    let caret = text.find('|').expect("a caret");
    let (schemas, keys) = shop();
    let cat = Catalog { driver, schemas: if driver.is_some() { &schemas } else { &[] }, keys: if driver.is_some() { &keys } else { &[] } };
    complete(&text.replacen('|', "", 1), caret, cat, explicit)
}

fn pg(text: &str) -> Vec<Item> {
    at(Some(Driver::Postgres), text, true).map(|c| c.items).unwrap_or_default()
}

fn labels(items: &[Item], kind: ItemKind) -> Vec<&str> {
    items.iter().filter(|i| i.kind == kind).map(|i| i.label.as_str()).collect()
}

fn cols(text: &str) -> Vec<String> {
    labels(&pg(text), ItemKind::Column).into_iter().map(str::to_string).collect()
}

fn has(items: &[Item], label: &str) -> bool {
    items.iter().any(|i| i.label == label)
}

#[test]
fn tables_after_from_and_join() {
    for t in ["select * from |", "select * from ord|", "update |", "insert into |", "delete from |", "select 1 from customers, |", "drop table if exists |", "SELECT * FROM (|"] {
        let items = pg(t);
        assert!(has(&items, "orders") && has(&items, "big_view") && has(&items, "audit"), "{t}: {items:?}");
        assert!(labels(&items, ItemKind::Column).is_empty(), "{t}");
    }
    // A foreign key leads to `orders`, so it comes before the rest.
    let items = pg("select * from customers c join |");
    assert_eq!(labels(&items, ItemKind::Table)[0], "orders");
    // The same name in another schema is written with it; mixed case gets quotes.
    let items = pg("select * from |");
    let inserts: Vec<&str> = items.iter().map(|i| i.insert.as_str()).collect();
    assert!(inserts.contains(&"orders") && inserts.contains(&"audit.orders") && inserts.contains(&"\"Mixed Case\""), "{inserts:?}");
    assert!(!has(&pg("select extract(year from |) from orders"), "customers"));
}

#[test]
fn columns_through_aliases() {
    assert_eq!(cols("select o.| from orders o"), ["id", "customer_id", "total"]);
    assert_eq!(cols("select O.cu| from public.orders as o where 1 = 1"), ["id", "customer_id", "total"]);
    assert_eq!(cols("select orders.| from orders"), ["id", "customer_id", "total"]);
    assert_eq!(cols("select audit.orders.| from audit.orders"), ["old_total"]);
    assert_eq!(cols("select | from customers"), ["id", "name", "email"]);
    assert_eq!(cols("select name, | from customers"), ["id", "name", "email"]);
    assert_eq!(cols("select * from customers where |"), ["id", "name", "email"]);
    assert_eq!(cols("select * from customers where id = 1 and |"), ["id", "name", "email"]);
    assert_eq!(cols("select count(|) from customers"), ["id", "name", "email"]);
    assert_eq!(cols("update customers set |"), ["id", "name", "email"]);
    assert_eq!(cols("update customers set name = 'x', |"), ["id", "name", "email"]);
    // Quoted, and with a reserved word as a name.
    let items = pg("select m.| from \"Mixed Case\" m");
    assert_eq!(items.iter().map(|i| i.insert.as_str()).collect::<Vec<_>>(), ["id", "\"Full Name\"", "\"order\""]);
    // A schema gives its tables.
    assert_eq!(labels(&pg("select * from audit.|"), ItemKind::Table), ["events", "orders"]);
}

#[test]
fn a_column_of_two_tables_is_written_with_its_table() {
    let items = pg("select | from orders o join customers c on true");
    let ids: Vec<&str> = items.iter().filter(|i| i.label == "id").map(|i| i.insert.as_str()).collect();
    assert_eq!(ids, ["o.id", "c.id"]);
    assert!(items.iter().any(|i| i.insert == "email"));
    assert_eq!(labels(&items, ItemKind::Alias), ["o", "c"]);
}

#[test]
fn inside_quotes() {
    let c = at(Some(Driver::Postgres), "select m.\"Fu| from \"Mixed Case\" m", true);
    // The quote is open to the next one, which hides the table: nothing false is offered.
    assert!(c.is_none_or(|c| c.items.iter().all(|i| i.kind != ItemKind::Keyword)));
    let c = at(Some(Driver::Postgres), "select * from \"Mi|", true).unwrap();
    let i = c.items.iter().find(|i| i.label == "Mixed Case").unwrap();
    assert_eq!((c.start, i.insert.as_str()), (15, "Mixed Case\""));
    let c = at(Some(Driver::Postgres), "select * from \"Mi|\"", true).unwrap();
    assert_eq!(c.items.iter().find(|i| i.label == "Mixed Case").unwrap().insert, "Mixed Case");
    let c = at(Some(Driver::Mysql), "select * from `Mi|`", true).unwrap();
    assert!(has(&c.items, "Mixed Case"));
    let c = at(Some(Driver::Mysql), "select * from |", true).unwrap();
    assert!(c.items.iter().any(|i| i.insert == "`Mixed Case`"));
    let c = at(Some(Driver::Sqlite), "select * from [Mi|]", true).unwrap();
    assert!(has(&c.items, "Mixed Case"));
}

#[test]
fn ctes_and_subqueries() {
    let with = "with big as (select o.id, o.total t, count(*) as n from orders o), named(a, b) as (select 1, 2) ";
    assert_eq!(cols(&format!("{with} select b.| from big b")), ["id", "t", "n"]);
    assert_eq!(cols(&format!("{with} select | from named")), ["a", "b"]);
    assert!(has(&pg(&format!("{with} select * from |")), "big"));
    // In a CTE: the ones before it, not the query after.
    assert_eq!(cols("with a as (select id from customers), b as (select a.| from a) select * from orders"), ["id"]);
    assert_eq!(cols("with a as (select | from customers) select * from orders"), ["id", "name", "email"]);
    // `*` passes everything on, also through two levels.
    assert_eq!(cols("select x.| from (select * from (select c.* from customers c) y) x"), ["id", "name", "email"]);
    // A subquery in WHERE sees both queries, its own first.
    let c = cols("select * from customers c where exists (select 1 from orders o where |)");
    assert_eq!(c, ["id", "customer_id", "total", "id", "name", "email"]);
    // One in FROM does not see its neighbours, unless it is LATERAL.
    assert_eq!(cols("select * from customers c, (select | from orders) x"), ["id", "customer_id", "total"]);
    assert!(cols("select * from customers c, lateral (select | from orders) x").contains(&"email".to_string()));
    // Each side of a UNION reads its own tables.
    assert_eq!(cols("select id from orders union all select | from customers"), ["id", "name", "email"]);
    assert_eq!(cols("select | from orders union all select 1 from customers"), ["id", "customer_id", "total"]);
    assert_eq!(cols("with recursive t(n) as (select 1 union all select | from t) select * from t"), ["n"]);
}

#[test]
fn join_conditions() {
    let items = pg("select * from orders o join customers c on |");
    assert_eq!(items[0], Item { label: "o.customer_id = c.id".into(), insert: "o.customer_id = c.id".into(), detail: String::new(), kind: ItemKind::Join });
    let items = pg("select * from customers join orders on | where 1 = 1");
    assert_eq!(items[0].insert, "orders.customer_id = customers.id");
    // A key of two columns; the join after the caret does not count.
    let items = pg("SELECT * FROM orders o JOIN order_items i ON | JOIN customers c ON true");
    assert_eq!(labels(&items, ItemKind::Join), ["i.order_id = o.id AND i.line = o.total"]);
    assert!(labels(&pg("select * from orders o join customers c on o.id = 1 and |"), ItemKind::Join).is_empty());
    assert_eq!(cols("select * from orders join customers using (|)"), ["id"]);
}

#[test]
fn insert_lists_and_conflicts() {
    assert_eq!(cols("insert into orders (id, |) values (1, 2)"), ["id", "customer_id", "total"]);
    assert_eq!(cols("insert into audit.events (|"), ["at", "what"]);
    assert!(cols("insert into orders (id) values (|").is_empty());
    // The query of an INSERT reads its own tables only.
    assert_eq!(cols("insert into orders (id) select | from customers"), ["id", "name", "email"]);
    assert_eq!(cols("insert into customers (id) values (1) on conflict (|)"), ["id", "name", "email"]);
    assert_eq!(cols("insert into customers (id) values (1) on conflict (id) do update set name = excluded.|"), ["id", "name", "email"]);
    assert_eq!(cols("create index i on orders (|)"), ["id", "customer_id", "total"]);
    assert_eq!(cols("create table t (a int references customers (|"), ["id", "name", "email"]);
}

#[test]
fn words_where_only_words_fit() {
    assert!(has(&pg("|"), "SELECT"));
    assert!(has(&pg("sel|"), "select") && has(&pg("SEL|"), "SELECT"));
    let items = pg("select name | from customers");
    assert!(has(&items, "as") && labels(&items, ItemKind::Column).is_empty() && labels(&items, ItemKind::Function).is_empty());
    assert_eq!(pg("select * from a left |").iter().map(|i| i.label.as_str()).collect::<Vec<_>>(), ["join", "outer join"]);
    assert_eq!(pg("SELECT 1 GROUP |")[0].label, "BY");
    assert!(has(&pg("select a::|"), "jsonb") && has(&pg("select cast(a as |"), "integer"));
    assert!(pg("select a as |").is_empty() && pg("select * from orders limit |").is_empty());
    assert!(has(&pg("create table t (id |"), "bigserial"));
    // A name of one's own (an alias) is likely here: quiet until two letters are typed.
    assert!(at(Some(Driver::Postgres), "select * from orders o|", false).is_none());
    assert!(at(Some(Driver::Postgres), "select * from orders wh|", false).is_some());
}

#[test]
fn quiet_in_strings_comments_and_numbers() {
    for t in ["select 'a |' from orders", "select 'a |", "select 1 -- from |", "select /* from | */ 1", "select 12|", "select :na|", "select %(na|)s", "select 1.|"] {
        assert!(at(Some(Driver::Postgres), t, true).is_none(), "{t}");
    }
    assert!(has(&pg("select /* x */|"), "count"));
    assert!(at(Some(Driver::Mysql), "select 'it\\'s |' from t", true).is_none());
}

#[test]
fn unfinished_and_neighbour_statements() {
    // The statement before has no `;`: a blank line and SELECT start the next one.
    assert_eq!(cols("select * from orders\n\nselect | from customers"), ["id", "name", "email"]);
    assert_eq!(cols("select | from customers\n\nselect * from orders"), ["id", "name", "email"]);
    assert_eq!(cols("select * from orders; select | from customers; select * from orders"), ["id", "name", "email"]);
    assert_eq!(cols("select (((c.| from customers c"), Vec::<String>::new());
    assert_eq!(cols("select * from customers c where c.|\n\n\n"), ["id", "name", "email"]);
    assert_eq!(cols("select * from customers c where lower(c.|"), ["id", "name", "email"]);
    // CRLF, tabs, Cyrillic and emoji around the caret.
    assert_eq!(cols("select 'Привіт 🎉',\r\n\tк.| from customers к"), ["id", "name", "email"]);
    // In the body of a function.
    assert_eq!(cols("create function f() returns int as $$ begin select | from customers; end $$ language plpgsql"), ["id", "name", "email"]);
    for t in ["(|", ")|", "with |", "with a as |", "with a as (|", "select from where |", "((((((((|))))", "from |, join", "select .|", "\"|", "union |", "insert into orders (|", "create table |"] {
        pg(t);
    }
}

#[test]
fn values_a_program_puts_in() {
    assert_eq!(cols("select | from customers where id = %s and name = :name"), ["id", "name", "email"]);
    assert_eq!(cols(&format!("select c.| from {HOLE} x join customers c on c.id = {HOLE}")), ["id", "name", "email"]);
    assert_eq!(cols("select | from customers where name like ? limit $1"), ["id", "name", "email"]);
}

#[test]
fn before_from_and_order_by() {
    let items = pg("select em|");
    assert!(items.iter().any(|i| i.label == "email" && i.detail == "text  customers"), "{items:?}");
    let items = pg("select total * 2 as twice from orders order by |");
    assert!(has(&items, "twice") && has(&items, "total"));
}

#[test]
fn without_a_connection() {
    let c = at(None, "create table films (title text);\nselect f.title, f.rating from films f where f.|", true).unwrap();
    assert_eq!(c.items.iter().map(|i| i.label.as_str()).collect::<Vec<_>>(), ["title", "rating"]);
    let c = at(None, "select * from films;\nselect * from |", true).unwrap();
    assert!(has(&c.items, "films"));
    let c = at(None, "select title from films where |", true).unwrap();
    assert!(has(&c.items, "title") && has(&c.items, "coalesce") && has(&c.items, "AND") | has(&c.items, "and"));
    assert!(!has(&c.items, "jsonb_agg"));
}

#[test]
fn big_texts_are_cut_around_the_caret() {
    let mut sql = "insert into orders values (1, 'ї', 3);\n".repeat(60_000);
    let caret = sql.len() / 2;
    let caret = caret + sql[caret..].find('\n').unwrap() + 1;
    sql.insert_str(caret, "select  from customers;\n");
    let (schemas, keys) = shop();
    let t = std::time::Instant::now();
    let c = complete(&sql, caret + 7, Catalog { driver: Some(Driver::Sqlite), schemas: &schemas, keys: &keys }, true).unwrap();
    assert_eq!(c.start, caret + 7);
    assert_eq!(labels(&c.items, ItemKind::Column), ["id", "name", "email"]);
    // One statement of 128 KB is still quick (a debug build here).
    let long = format!("select * from customers where id in ({}) and ", vec!["(1)"; 60_000].join(", "));
    complete(&long, long.len(), Catalog { driver: Some(Driver::Sqlite), schemas: &schemas, keys: &keys }, true);
    assert!(t.elapsed().as_secs() < 5, "{:?}", t.elapsed());
}

#[test]
fn foreign_keys_of_sqlite() {
    let dir = std::env::temp_dir().join(format!("litebrisk-fk-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut ds = DataSource::new(Driver::Sqlite);
    ds.file = dir.join("k.db").to_string_lossy().into_owned();
    let mut conn = connect(&ds, "", &dir, None).unwrap();
    let script = "create table \"Users\" (id integer primary key, a int, b int, unique (a, b));
        create table posts (id integer primary key, author int references users, x int, y int, foreign key (x, y) references \"Users\" (a, b));
        create table lost (id int references nowhere (id));";
    let (_, err) = execute(conn.as_mut(), script, 10);
    assert_eq!(err, None);
    let schemas = introspect(conn.as_mut()).unwrap();
    let keys = foreign_keys(conn.as_mut(), &schemas).unwrap();
    let mut got: Vec<String> = keys.iter().map(|k| format!("{}({}) -> {}({})", k.table, k.columns.join(","), k.ref_table, k.ref_columns.join(","))).collect();
    got.sort();
    assert_eq!(got, ["posts(author) -> Users(id)", "posts(x,y) -> Users(a,b)"]);
    drop(conn);
    let _ = std::fs::remove_dir_all(&dir);
}
