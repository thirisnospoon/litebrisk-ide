//! Plausible rows for a table: values by the type and the name of each column, foreign keys
//! out of the rows of the tables they point to, unique values once each. The same seed gives
//! the same rows.

use crate::kinds::{self, Kind};
use crate::meta::cell;
use crate::{quote_ident, sql_literal, table_name, Column, Connection, Driver, KeyKind, Row, Tx};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

pub const MAX_ROWS: usize = 1_000_000;
/// The rows of a table that are looked at for the values taken already, and of another for
/// what a foreign key may point to.
const MAX_LOOKED_AT: usize = 100_000;
/// How often a row is made again when it has a value that is taken.
const TRIES: usize = 500;

#[derive(Clone, Debug)]
struct Field {
    name: String,
    kind: Kind,
    /// The most characters, or digits before the point.
    size: Option<usize>,
    scale: usize,
    nullable: bool,
    /// The values of an enumeration.
    choices: Vec<String>,
    /// Unique by itself.
    unique: bool,
    /// Unique numbers go on from here.
    next: i64,
}

/// Columns that take their values together from a row of another table.
#[derive(Clone, Debug)]
struct Link {
    fields: Vec<usize>,
    rows: Vec<Row>,
    nullable: bool,
}

/// What the rows of a table have to respect.
#[derive(Clone, Debug)]
pub struct Rules {
    driver: Driver,
    table: String,
    fields: Vec<Field>,
    links: Vec<Link>,
    /// The sets of columns that are unique together, with the values taken.
    unique: Vec<(Vec<usize>, HashSet<Row>)>,
    /// Columns the database fills itself, for the user to know.
    pub automatic: Vec<String>,
}

/// The columns a database fills itself: a counter, or a formula.
fn automatic(c: &mut dyn Connection, schema: &str, table: &str, columns: &[Column]) -> Result<Vec<String>, String> {
    let d = c.driver();
    let (s, t) = (sql_literal(d, Some(schema)), sql_literal(d, Some(table)));
    let of = format!("table_schema = {s} AND table_name = {t}");
    let q = match d {
        // An INTEGER PRIMARY KEY is the number of the row.
        Driver::Sqlite => {
            let mut keys = columns.iter().filter(|c| c.primary_key);
            return Ok(match (keys.next(), keys.next()) {
                (Some(k), None) if k.type_name.eq_ignore_ascii_case("integer") => vec![k.name.clone()],
                _ => Vec::new(),
            });
        }
        Driver::Postgres => format!("SELECT column_name FROM information_schema.columns WHERE {of} AND (column_default LIKE 'nextval(%' OR is_identity = 'YES' OR is_generated = 'ALWAYS')"),
        Driver::DuckDb => format!("SELECT column_name FROM information_schema.columns WHERE {of} AND column_default LIKE '%nextval(%'"),
        Driver::Mysql => format!("SELECT COLUMN_NAME FROM information_schema.COLUMNS WHERE {of} AND (EXTRA LIKE '%auto_increment%' OR EXTRA LIKE '%GENERATED%')"),
        Driver::SqlServer => {
            let name = sql_literal(d, Some(&table_name(d, schema, table)));
            format!("SELECT name FROM sys.columns WHERE object_id = OBJECT_ID({name}) AND (is_identity = 1 OR is_computed = 1 OR system_type_id = 189)")
        }
        Driver::Clickhouse => format!("SELECT name FROM system.columns WHERE database = {s} AND table = {t} AND default_kind IN ('MATERIALIZED', 'ALIAS')"),
        Driver::Redis | Driver::MongoDb | Driver::Odbc(_) => return Ok(Vec::new()),
    };
    Ok(c.run(&q, usize::MAX)?.rows.iter().map(|r| cell(r, 0)).collect())
}

/// `enum('a','b')` of MySQL, `Enum8('a' = 1)` of ClickHouse.
fn choices(type_name: &str) -> Vec<String> {
    if !type_name.to_ascii_lowercase().contains("enum") {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut rest = type_name;
    while let Some(i) = rest.find('\'') {
        rest = &rest[i + 1..];
        let mut value = String::new();
        while let Some(e) = rest.find('\'') {
            value.push_str(&rest[..e]);
            rest = &rest[e + 1..];
            if !rest.starts_with('\'') {
                break;
            }
            value.push('\'');
            rest = &rest[1..];
        }
        out.push(value);
    }
    out
}

/// The numbers in the brackets of a type: `numeric(10,2)`.
fn sizes(type_name: &str) -> (Option<usize>, Option<usize>) {
    let inside = type_name.rsplit_once('(').and_then(|(_, r)| r.split_once(')')).map_or("", |x| x.0);
    let mut n = inside.split(',').map(|x| x.trim().parse().ok());
    (n.next().flatten(), n.next().flatten())
}

/// Reads what the rows of a table have to respect.
pub fn rules(c: &mut dyn Connection, schema: &str, table: &str, columns: &[Column]) -> Result<Rules, String> {
    let d = c.driver();
    let filled = automatic(c, schema, table, columns)?;
    let details = c.details(schema, table)?;
    let name = table_name(d, schema, table);
    let columns: Vec<&Column> = columns.iter().filter(|c| !filled.contains(&c.name)).collect();
    let at = |n: &str| columns.iter().position(|c| c.name == n);
    let all = |names: &[String]| names.iter().map(|n| at(n)).collect::<Option<Vec<usize>>>();
    let mut enums = Vec::new();
    if d == Driver::Postgres {
        let q = format!(
            "SELECT a.attname, e.enumlabel FROM pg_attribute a JOIN pg_enum e ON e.enumtypid = a.atttypid JOIN pg_class t ON t.oid = a.attrelid JOIN pg_namespace n ON n.oid = t.relnamespace \
             WHERE n.nspname = {} AND t.relname = {} ORDER BY e.enumsortorder",
            sql_literal(d, Some(schema)),
            sql_literal(d, Some(table))
        );
        enums = c.run(&q, usize::MAX)?.rows;
    }
    let mut fields: Vec<Field> = columns
        .iter()
        .map(|c| {
            let (size, scale) = sizes(&c.type_name);
            let mut choices = choices(&c.type_name);
            choices.extend(enums.iter().filter(|r| cell(r, 0) == c.name).map(|r| cell(r, 1)));
            let kind = if choices.is_empty() { Kind::of(&c.type_name) } else { Kind::Text };
            let nullable = c.nullable && !c.primary_key || c.type_name.contains("Nullable(");
            Field { name: c.name.clone(), kind, size, scale: scale.unwrap_or(0), nullable, choices, unique: false, next: 1 }
        })
        .collect();
    let mut links = Vec::new();
    for k in details.keys.iter().filter(|k| k.kind == KeyKind::Foreign) {
        let (Some((target, to)), Some(of)) = (&k.references, all(&k.columns)) else { continue };
        // SQLite names the table alone, and may leave out the columns, which then are its key.
        let (rs, rt) = target.split_once('.').unwrap_or((schema, target));
        let to = if to.is_empty() {
            c.details(rs, rt)?.keys.into_iter().find(|k| k.kind == KeyKind::Primary).map(|k| k.columns).unwrap_or_default()
        } else {
            to.clone()
        };
        let list = to.iter().map(|n| quote_ident(d, n)).collect::<Vec<_>>().join(", ");
        let rows = c.run(&format!("SELECT {list} FROM {}", table_name(d, rs, rt)), MAX_LOOKED_AT)?.rows;
        let rows: Vec<Row> = rows.into_iter().filter(|r| r.iter().all(Option::is_some)).collect();
        let nullable = of.iter().any(|&i| fields[i].nullable);
        if rows.is_empty() && !nullable {
            return Err(format!("{} points to {rt}, which has no rows: fill that table first", k.columns.join(", ")));
        }
        links.push(Link { fields: of, rows, nullable });
    }
    let mut sets: Vec<Vec<usize>> = Vec::new();
    let keys = details.keys.iter().filter(|k| k.kind != KeyKind::Foreign).map(|k| &k.columns);
    for names in keys.chain(details.indexes.iter().filter(|i| i.unique).map(|i| &i.columns)) {
        if let Some(mut s) = all(names) {
            s.sort_unstable();
            if !s.is_empty() && !sets.contains(&s) {
                sets.push(s);
            }
        }
    }
    let mut unique = Vec::new();
    for s in sets {
        let list = s.iter().map(|&i| quote_ident(d, &fields[i].name)).collect::<Vec<_>>().join(", ");
        let o = c.run(&format!("SELECT {list} FROM {name}"), MAX_LOOKED_AT)?;
        if let [i] = s.as_slice() {
            let f = &mut fields[*i];
            f.unique = true;
            if f.kind == Kind::Integer {
                let max = c.run(&format!("SELECT max({list}) FROM {name}"), 1)?;
                f.next = max.rows.first().and_then(|r| cell(r, 0).parse::<i64>().ok()).unwrap_or(0).max(0).saturating_add(1);
            }
        }
        unique.push((s, o.rows.into_iter().collect()));
    }
    for (i, f) in fields.iter().enumerate() {
        if f.kind == Kind::Other && !f.nullable && !links.iter().any(|l| l.fields.contains(&i)) {
            return Err(format!("{} has the type {}, for which no values can be made, and cannot be empty", f.name, columns[i].type_name));
        }
    }
    if fields.is_empty() {
        return Err("The database fills every column of this table itself".into());
    }
    Ok(Rules { driver: d, table: name, fields, links, unique, automatic: filled })
}

/// splitmix64: small, and the same on every machine.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }

    fn pick<'a>(&mut self, list: &[&'a str]) -> &'a str {
        list[self.below(list.len())]
    }
}

const FIRST: &[&str] = &["Anna", "Oleh", "Maria", "James", "Sofia", "David", "Olena", "Peter", "Laura", "Ivan", "Emma", "Marko", "Julia", "Thomas", "Nina", "Paul", "Iryna", "Lucas", "Clara", "Adam"];
const LAST: &[&str] = &["Smith", "Kovalenko", "Garcia", "Miller", "Novak", "Rossi", "Shevchenko", "Weber", "Martin", "Bondar", "Larsen", "Silva", "Taylor", "Dubois", "Wilson", "Moroz", "Fischer", "Brown"];
const CITY: &[&str] = &["Kyiv", "London", "Berlin", "Paris", "Lviv", "Madrid", "Warsaw", "Rome", "Oslo", "Vienna", "Prague", "Odesa", "Lisbon", "Toronto", "Dublin"];
const COUNTRY: &[&str] = &["Ukraine", "Germany", "France", "Spain", "Poland", "Italy", "Norway", "Austria", "Canada", "Ireland", "Portugal", "Japan"];
const STREET: &[&str] = &["Main St", "Oak Ave", "Park Rd", "Hill St", "Lake Dr", "Station Rd", "Garden Ln", "Mill St"];
const COMPANY: &[&str] = &["Northwind", "Bluebird", "Granite", "Clearwater", "Redwood", "Summit", "Harbor", "Lantern"];
const PRODUCT: &[&str] = &["Desk Lamp", "Notebook", "Coffee Mug", "Backpack", "Wireless Mouse", "Water Bottle", "Office Chair", "Headphones", "Wall Clock", "Travel Pillow"];
const STATUS: &[&str] = &["new", "active", "pending", "done", "cancelled"];
const COLOR: &[&str] = &["red", "blue", "green", "black", "white", "orange", "grey"];
const WORDS: &[&str] = &["quick", "order", "small", "report", "simple", "table", "green", "value", "early", "market", "open", "window", "paper", "strong", "river", "light", "garden", "sample"];

/// 2024-01-01, from which dates go back.
const LATEST: i64 = 19_723;

/// Text a column of this name may well have.
fn text_for(name: &str, r: &mut Random) -> String {
    let n = name.to_ascii_lowercase();
    let has = |w: &[&str]| w.iter().any(|w| n.contains(w));
    if has(&["email", "e_mail"]) {
        return format!("{}.{}{}@example.com", r.pick(FIRST).to_lowercase(), r.pick(LAST).to_lowercase(), r.below(100));
    }
    if has(&["first", "given"]) {
        return r.pick(FIRST).into();
    }
    if has(&["last_name", "lastname", "surname", "family"]) {
        return r.pick(LAST).into();
    }
    if has(&["login", "username", "user_name", "nick"]) {
        return format!("{}{}", r.pick(FIRST).to_lowercase(), r.below(1000));
    }
    if has(&["phone", "mobile", "fax"]) {
        // 555-01xx: numbers nobody has.
        return format!("+1-202-555-01{:02}", r.below(100));
    }
    if has(&["city", "town"]) {
        return r.pick(CITY).into();
    }
    if has(&["country"]) {
        return r.pick(COUNTRY).into();
    }
    if has(&["address", "street"]) {
        return format!("{} {}", r.below(200) + 1, r.pick(STREET));
    }
    if has(&["zip", "postal", "postcode"]) {
        return format!("{:05}", r.below(100_000));
    }
    if has(&["url", "link", "website", "site"]) {
        return format!("https://example.com/{}/{}", r.pick(WORDS), r.below(1000));
    }
    if has(&["company", "organi", "vendor", "supplier"]) {
        return format!("{} Ltd", r.pick(COMPANY));
    }
    if has(&["product", "item"]) {
        return r.pick(PRODUCT).into();
    }
    if has(&["status", "state"]) {
        return r.pick(STATUS).into();
    }
    if has(&["color", "colour"]) {
        return r.pick(COLOR).into();
    }
    if has(&["currency"]) {
        return r.pick(&["USD", "EUR", "UAH", "GBP"]).into();
    }
    if has(&["code", "sku", "token", "slug"]) {
        return format!("{}-{:04}", r.pick(WORDS), r.below(10_000));
    }
    if has(&["name"]) && !has(&["file", "table", "host"]) {
        return if has(&["full", "customer", "user", "person", "author", "contact"]) || n == "name" { format!("{} {}", r.pick(FIRST), r.pick(LAST)) } else { r.pick(PRODUCT).into() };
    }
    let mut words: Vec<String> = (0..3 + r.below(6)).map(|_| r.pick(WORDS).to_string()).collect();
    words[0] = words[0][..1].to_uppercase() + &words[0][1..];
    words.join(" ")
}

fn date(days: i64) -> String {
    let (y, m, d) = crate::bson::civil(days);
    format!("{y:04}-{m:02}-{d:02}")
}

impl Field {
    fn value(&self, row: usize, r: &mut Random) -> Option<String> {
        // About one in ten, where it is allowed and does not have to differ.
        if self.nullable && !self.unique && r.below(10) == 0 {
            return None;
        }
        if !self.choices.is_empty() {
            return Some(self.choices[r.below(self.choices.len())].clone());
        }
        let n = self.name.to_ascii_lowercase();
        Some(match self.kind {
            Kind::Integer if self.unique => (self.next.saturating_add(row as i64)).to_string(),
            Kind::Integer if n.contains("year") => (1990 + r.below(35)).to_string(),
            Kind::Integer if n.contains("age") => (18 + r.below(60)).to_string(),
            Kind::Integer if ["quantity", "qty", "count", "stock"].iter().any(|w| n.contains(w)) => (1 + r.below(20)).to_string(),
            // Fits the smallest of integers.
            Kind::Integer => (1 + r.below(100)).to_string(),
            Kind::Decimal => {
                let whole = 10usize.pow((self.size.unwrap_or(5).saturating_sub(self.scale)).clamp(0, 3) as u32);
                let cents = if self.size.is_some() { self.scale.min(2) } else { 2 };
                let whole = r.below(whole);
                if cents == 0 { whole.to_string() } else { format!("{whole}.{:0cents$}", r.below(10usize.pow(cents as u32))) }
            }
            Kind::Bool => (r.below(2) == 0).to_string(),
            Kind::Date => date(LATEST - r.below(3 * 365) as i64),
            Kind::Time => format!("{:02}:{:02}:{:02}", r.below(24), r.below(60), r.below(60)),
            Kind::DateTime => format!("{} {:02}:{:02}:{:02}", date(LATEST - r.below(3 * 365) as i64), r.below(24), r.below(60), r.below(60)),
            Kind::Uuid => {
                let (a, b) = (r.next(), r.next());
                // Version 4, variant 1.
                format!("{:08x}-{:04x}-4{:03x}-{:x}{:03x}-{:012x}", a >> 32, (a >> 16) & 0xffff, a & 0xfff, 8 + ((b >> 62) & 3), (b >> 48) & 0xfff, b & 0xffff_ffff_ffff)
            }
            Kind::Json => format!("{{\"{}\": {}}}", r.pick(WORDS), r.below(100)),
            Kind::Text => {
                let mut t = text_for(&self.name, r);
                let max = self.size.unwrap_or(200).max(1);
                if self.unique {
                    // A number makes it differ; it must not be what is cut off.
                    let mark = (self.next.saturating_add(row as i64)).to_string();
                    let room = max.saturating_sub(mark.len());
                    match t.split_once('@') {
                        Some((a, b)) if a.len() + b.len() < room => t = format!("{a}{mark}@{b}"),
                        _ => {
                            t.truncate(room);
                            t.push_str(&mark);
                        }
                    }
                }
                t.truncate(max);
                t
            }
            Kind::Other => return None,
        })
    }
}

/// Makes the rows one after another.
pub struct Rows {
    rules: Rules,
    random: Random,
    row: usize,
}

impl Rules {
    pub fn rows(&self, seed: u64) -> Rows {
        Rows { rules: self.clone(), random: Random(seed), row: 0 }
    }

    pub fn columns(&self) -> Vec<String> {
        self.fields.iter().map(|f| f.name.clone()).collect()
    }
}

impl Iterator for Rows {
    type Item = Result<Row, String>;

    fn next(&mut self) -> Option<Self::Item> {
        let Self { rules, random, row } = self;
        for _ in 0..TRIES {
            let mut out: Row = rules.fields.iter().map(|f| f.value(*row, random)).collect();
            for l in &rules.links {
                let none = l.rows.is_empty() || (l.nullable && random.below(10) == 0);
                let from = if none { None } else { Some(&l.rows[random.below(l.rows.len())]) };
                for (i, &f) in l.fields.iter().enumerate() {
                    if from.is_some() || rules.fields[f].nullable {
                        out[f] = from.and_then(|r| r[i].clone());
                    }
                }
            }
            // NULLs do not count as equal.
            let value = |s: &[usize]| s.iter().map(|&i| out[i].clone()).collect::<Row>();
            if rules.unique.iter().any(|(s, taken)| s.iter().all(|&i| out[i].is_some()) && taken.contains(&value(s))) {
                continue;
            }
            let new: Vec<Row> = rules.unique.iter().map(|(s, _)| value(s)).collect();
            rules.unique.iter_mut().zip(new).for_each(|((_, taken), v)| {
                taken.insert(v);
            });
            *row += 1;
            return Some(Ok(out));
        }
        let names: Vec<_> = rules.unique.iter().map(|(s, _)| s.iter().map(|&i| rules.fields[i].name.as_str()).collect::<Vec<_>>().join(", ")).collect();
        Some(Err(format!("After {} rows no more different values were found for: {}", *row, names.join("; "))))
    }
}

/// Inserts `count` rows, all of them or, where there are transactions, none.
pub fn fill(c: &mut dyn Connection, rules: &Rules, seed: u64, count: usize, cancel: &AtomicBool, progress: &mut dyn FnMut(usize)) -> Result<usize, String> {
    let spec = c.driver().spec();
    if spec.transactions {
        c.transaction(Tx::Begin)?;
    }
    let mut done = 0;
    let r = insert(c, rules, seed, count.min(MAX_ROWS), cancel, &mut done, progress);
    let r = match r {
        Ok(()) if spec.transactions => c.transaction(Tx::Commit),
        r => r,
    };
    // The statement a cancel stops fails with the words of its database.
    let r = r.map_err(|e| if cancel.load(Ordering::Relaxed) { "Cancelled".into() } else { e });
    match r {
        Ok(()) => Ok(done),
        Err(e) if spec.transactions => {
            let _ = c.transaction(Tx::Rollback);
            Err(e)
        }
        Err(e) if done > 0 => Err(format!("{e}\n{done} rows were inserted before that and stay: {} has no transactions", spec.title)),
        Err(e) => Err(e),
    }
}

fn insert(c: &mut dyn Connection, rules: &Rules, seed: u64, count: usize, cancel: &AtomicBool, done: &mut usize, progress: &mut dyn FnMut(usize)) -> Result<(), String> {
    let columns: Vec<(String, Kind)> = rules.fields.iter().map(|f| (f.name.clone(), f.kind)).collect();
    let mut rows = rules.rows(seed);
    while *done < count {
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        let batch = rows.by_ref().take((count - *done).min(rules.driver.spec().insert_rows)).collect::<Result<Vec<Row>, String>>()?;
        c.run(&kinds::insert(rules.driver, &rules.table, &columns, &batch), 0)?;
        *done += batch.len();
        progress(*done);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (crate::sqlite::Sqlite, Vec<crate::Schema>) {
        let mut c = crate::sqlite::connect(&std::env::temp_dir().join(format!("litebrisk-sample-{}.db", crate::new_id())), false).unwrap();
        let script = "pragma foreign_keys = on; create table users(id integer primary key, email varchar(24) not null unique, age int, born date, vip boolean not null, note text);
            create table tags(code char(4) primary key, name text not null);
            create table user_tags(user_id int not null references users, tag char(4) not null references tags(code), primary key (user_id, tag));
            create table tree(id int primary key, parent int references tree(id)); create table bad(b blob not null);";
        assert_eq!(crate::execute(&mut c, script, 1).1, None);
        let s = crate::introspect(&mut c).unwrap();
        (c, s)
    }

    fn go(c: &mut dyn Connection, s: &[crate::Schema], table: &str, n: usize, seed: u64) -> Result<usize, String> {
        let columns = &s[0].tables.iter().find(|t| t.name == table).unwrap().columns;
        let r = rules(c, "main", table, columns)?;
        fill(c, &r, seed, n, &AtomicBool::new(false), &mut |_| {})
    }

    #[test]
    fn respects_the_table() {
        let (mut c, s) = setup();
        // Nothing to point to yet.
        assert!(go(&mut c, &s, "user_tags", 1, 1).unwrap_err().contains("fill that table first"));
        assert_eq!(go(&mut c, &s, "users", 1200, 1), Ok(1200));
        assert_eq!(go(&mut c, &s, "users", 800, 1), Ok(800));
        assert_eq!(go(&mut c, &s, "tags", 5, 1), Ok(5));
        assert_eq!(go(&mut c, &s, "user_tags", 3000, 7), Ok(3000));
        assert_eq!(go(&mut c, &s, "tree", 50, 7), Ok(50));
        assert!(go(&mut c, &s, "bad", 1, 7).unwrap_err().contains("no values can be made"));
        let one = |c: &mut dyn Connection, q: &str| c.run(q, 1).unwrap().rows[0][0].clone().unwrap();
        assert_eq!(one(&mut c, "select count(*) from users where length(email) > 24 or email not like '%@%' or vip not in (0, 1)"), "0");
        assert_eq!(one(&mut c, "select count(*) from pragma_foreign_key_check"), "0");
        // 5 tags cannot be told apart more often than there are users: all or nothing.
        assert!(go(&mut c, &s, "user_tags", 9000, 7).unwrap_err().contains("no more different values"));
        assert_eq!(one(&mut c, "select count(*) from user_tags"), "3000");
    }

    #[test]
    fn a_seed_is_a_set_of_rows() {
        let (mut c, s) = setup();
        let r = rules(&mut c, "main", "users", &s[0].tables.iter().find(|t| t.name == "users").unwrap().columns).unwrap();
        assert_eq!((r.automatic.clone(), r.columns().len()), (vec!["id".to_string()], 5));
        let take = |seed| r.rows(seed).take(20).map(Result::unwrap).collect::<Vec<_>>();
        assert!(take(5) == take(5) && take(5) != take(6));
    }

    #[test]
    fn reads_types() {
        assert_eq!(choices("enum('a','it''s')"), ["a", "it's"]);
        assert_eq!(choices("Enum8('x' = 1, 'y' = 2)"), ["x", "y"]);
        assert_eq!((sizes("numeric(10, 2)"), sizes("text")), ((Some(10), Some(2)), (None, None)));
    }
}
