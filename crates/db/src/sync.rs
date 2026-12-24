//! Comparing two databases: what one schema has that another has not, and the rows of one
//! table by its key. Each difference comes with the statements that would make the second (the
//! target) like the first; nothing here runs them.

use crate::kinds::Kind;
use crate::{change_sql, quote_ident, table_name, Column, Connection, Driver, Index, Key, KeyKind, Row, RowChange, Schema, TableDetails, TableKind};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};

/// The most rows of each side compared.
pub const MAX_ROWS: usize = 100_000;

/// A table as it is compared.
#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    pub name: String,
    pub kind: TableKind,
    pub columns: Vec<Column>,
    pub details: TableDetails,
}

/// The tables of one schema with their keys and indexes.
pub fn read(c: &mut dyn Connection, schema: &Schema, cancel: &AtomicBool, progress: &mut dyn FnMut(usize, usize)) -> Result<Vec<Shape>, String> {
    let mut out = Vec::new();
    for (i, t) in schema.tables.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        progress(i, schema.tables.len());
        let details = if t.kind == TableKind::Table { c.details(&schema.name, &t.name)? } else { TableDetails::default() };
        out.push(Shape { name: t.name.clone(), kind: t.kind, columns: t.columns.clone(), details });
    }
    Ok(out)
}

/// One side: which database it is in, and where.
#[derive(Clone, Debug, PartialEq)]
pub struct Side {
    pub driver: Driver,
    pub schema: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Table,
    View,
    Column,
    Type,
    Nullable,
    Key,
    Index,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Difference {
    pub table: String,
    pub what: What,
    pub name: String,
    /// What each side has; empty when it does not have it.
    pub source: String,
    pub target: String,
    /// The statements that make the target like the source, or a comment that says why there
    /// are none.
    pub sql: Vec<String>,
}

impl Difference {
    /// Its statements delete what is in the target.
    pub fn destroys(&self) -> bool {
        self.source.is_empty() && matches!(self.what, What::Table | What::View | What::Column)
    }
}

/// `CREATE [UNIQUE] INDEX name ON table (a, b)`.
pub fn create_index(driver: Driver, schema: &str, table: &str, i: &Index) -> String {
    // PostgreSQL gives expressions, and names it has quoted already.
    let column = |c: &String| if driver == Driver::Postgres { c.clone() } else { quote_ident(driver, c) };
    let columns = i.columns.iter().map(column).collect::<Vec<_>>().join(", ");
    let name = if driver == Driver::Sqlite && schema != "main" && !schema.is_empty() { table_name(driver, schema, &i.name) } else { quote_ident(driver, &i.name) };
    format!("CREATE {}INDEX {name} ON {} ({columns})", if i.unique { "UNIQUE " } else { "" }, table_name(driver, schema, table))
}

fn describe_key(k: &Key) -> String {
    let kind = match k.kind {
        KeyKind::Primary => "PRIMARY KEY",
        KeyKind::Unique => "UNIQUE",
        KeyKind::Foreign => "FOREIGN KEY",
    };
    let to = k.references.as_ref().map(|(t, c)| format!(" → {t} ({})", c.join(", "))).unwrap_or_default();
    format!("{kind} ({}){to}", k.columns.join(", "))
}

/// The same key whatever it is called and whatever schema it is in.
fn key_id(k: &Key, schema: &str) -> String {
    let to = k.references.as_ref().map(|(t, c)| (t.strip_prefix(&format!("{schema}.")).unwrap_or(t).to_lowercase(), c.clone()));
    format!("{:?} {:?} {to:?}", k.kind, k.columns)
}

/// Types of one make are compared as written; of two, by what they hold.
fn same_type(a: &str, ad: Driver, b: &str, bd: Driver) -> bool {
    if ad == bd {
        let plain = |t: &str| t.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ");
        return plain(a) == plain(b);
    }
    // SQLite and MySQL keep a boolean as a number, SQLite a date as text.
    let kind = |t: &str, d: Driver| match (Kind::of(t), d, if d == ad { bd } else { ad }) {
        (Kind::Bool, _, Driver::Mysql | Driver::Sqlite) | (Kind::Bool, Driver::Mysql | Driver::Sqlite, _) => Kind::Integer,
        (Kind::Uuid | Kind::Json, ..) => Kind::Text,
        (k, ..) => k,
    };
    kind(a, ad) == kind(b, bd)
}

struct Script<'a> {
    from: &'a Side,
    to: &'a Side,
}

impl Script<'_> {
    fn table(&self, t: &str) -> String {
        table_name(self.to.driver, &self.to.schema, t)
    }

    fn quoted(&self, v: &[String]) -> String {
        v.iter().map(|c| quote_ident(self.to.driver, c)).collect::<Vec<_>>().join(", ")
    }

    /// The type for the target: as it is within one make, else the nearest one.
    fn type_name(&self, t: &str) -> String {
        if self.from.driver == self.to.driver { t.to_string() } else { Kind::of(t).type_name(self.to.driver).to_string() }
    }

    /// `None` for a key this database cannot be given afterwards, or at all.
    /// What a key is in a definition; None where the database has no such keys.
    fn key(&self, k: &Key) -> Option<String> {
        Some(match (k.kind, &k.references) {
            (KeyKind::Primary, _) => format!("PRIMARY KEY ({})", self.quoted(&k.columns)),
            (KeyKind::Unique, _) => format!("UNIQUE ({})", self.quoted(&k.columns)),
            (KeyKind::Foreign, Some((to, columns))) if self.to.driver.spec().foreign_keys => {
                let (schema, t) = to.split_once('.').unwrap_or((self.from.schema.as_str(), to));
                // Within the schema compared it points into the target's.
                let schema = if schema == self.from.schema { &self.to.schema } else { schema };
                format!("FOREIGN KEY ({}) REFERENCES {} ({})", self.quoted(&k.columns), table_name(self.to.driver, schema, t), self.quoted(columns))
            }
            (KeyKind::Foreign, _) => return None,
        })
    }

    /// A key only the definition of a new table can have: it cannot be added to it later.
    /// DuckDB wants the table a foreign key points to first, which is not known to be so here.
    fn only_with_table(&self, k: &Key) -> bool {
        match self.to.driver {
            Driver::Sqlite => k.kind != KeyKind::Primary,
            Driver::DuckDb => k.kind == KeyKind::Unique,
            _ => false,
        }
    }

    fn add_key(&self, table: &str, k: &Key) -> Option<String> {
        let never = matches!(self.to.driver, Driver::Sqlite | Driver::Clickhouse) || (self.to.driver == Driver::DuckDb && k.kind != KeyKind::Primary);
        let what = self.key(k).filter(|_| !never)?;
        let (table, name) = (self.table(table), quote_ident(self.to.driver, &k.name));
        // MySQL calls every primary key PRIMARY.
        Some(if self.to.driver == Driver::Mysql && k.kind == KeyKind::Primary { format!("ALTER TABLE {table} ADD {what}") } else { format!("ALTER TABLE {table} ADD CONSTRAINT {name} {what}") })
    }

    fn drop_key(&self, table: &str, k: &Key) -> Option<String> {
        let t = self.table(table);
        let name = quote_ident(self.to.driver, &k.name);
        match (self.to.driver, k.kind) {
            (Driver::Sqlite | Driver::Clickhouse | Driver::DuckDb, _) => None,
            (Driver::Mysql, KeyKind::Primary) => Some(format!("ALTER TABLE {t} DROP PRIMARY KEY")),
            (Driver::Mysql, KeyKind::Unique) => Some(format!("ALTER TABLE {t} DROP INDEX {name}")),
            (Driver::Mysql, KeyKind::Foreign) => Some(format!("ALTER TABLE {t} DROP FOREIGN KEY {name}")),
            _ => Some(format!("ALTER TABLE {t} DROP CONSTRAINT {name}")),
        }
    }

    fn drop_index(&self, table: &str, i: &Index) -> String {
        let name = quote_ident(self.to.driver, &i.name);
        match self.to.driver {
            Driver::Mysql | Driver::SqlServer => format!("DROP INDEX {name} ON {}", self.table(table)),
            Driver::Clickhouse => format!("ALTER TABLE {} DROP INDEX {name}", self.table(table)),
            d => format!("DROP INDEX {}", table_name(d, &self.to.schema, &i.name)),
        }
    }

    /// `c type [NOT NULL]`, as after ADD and MODIFY.
    fn column(&self, c: &Column) -> String {
        let t = self.type_name(&c.type_name);
        let name = quote_ident(self.to.driver, &c.name);
        match self.to.driver {
            Driver::Clickhouse if c.nullable && !t.contains("Nullable(") => format!("{name} Nullable({t})"),
            Driver::Clickhouse => format!("{name} {t}"),
            _ => format!("{name} {t}{}", if c.nullable { "" } else { " NOT NULL" }),
        }
    }

    fn add_column(&self, table: &str, c: &Column) -> Vec<String> {
        let word = if self.to.driver == Driver::SqlServer { "ADD" } else { "ADD COLUMN" };
        let mut v = Vec::new();
        if !c.nullable && self.to.driver != Driver::Clickhouse {
            v.push(format!("-- {} is NOT NULL: a table with rows wants a DEFAULT here", c.name));
        }
        v.push(format!("ALTER TABLE {} {word} {}", self.table(table), self.column(c)));
        v
    }

    fn change_column(&self, table: &str, c: &Column, type_differs: bool) -> Vec<String> {
        let (t, name) = (self.table(table), quote_ident(self.to.driver, &c.name));
        let ty = self.type_name(&c.type_name);
        match self.to.driver {
            Driver::Sqlite => vec![format!("-- SQLite cannot change {name}: {t} has to be made anew and filled from the old one")],
            Driver::Mysql => vec![format!("ALTER TABLE {t} MODIFY COLUMN {}", self.column(c))],
            Driver::Clickhouse => vec![format!("ALTER TABLE {t} MODIFY COLUMN {}", self.column(c))],
            Driver::SqlServer => vec![format!("ALTER TABLE {t} ALTER COLUMN {}", self.column(c))],
            _ if type_differs => vec![format!("ALTER TABLE {t} ALTER COLUMN {name} TYPE {ty}{}", if self.to.driver == Driver::Postgres { format!(" USING {name}::{ty}") } else { String::new() })],
            _ => vec![format!("ALTER TABLE {t} ALTER COLUMN {name} {} NOT NULL", if c.nullable { "DROP" } else { "SET" })],
        }
    }

    fn create(&self, t: &Shape) -> Vec<String> {
        if t.kind == TableKind::View {
            return vec![format!("-- The view {} is to be created from its own definition", t.name)];
        }
        let columns: Vec<_> = t.columns.iter().map(|c| (c.name.clone(), self.type_name(&c.type_name), c.nullable)).collect();
        let primary = t.details.keys.iter().find(|k| k.kind == KeyKind::Primary).map(|k| k.columns.clone()).unwrap_or_default();
        let within: Vec<String> = t.details.keys.iter().filter(|k| self.only_with_table(k)).filter_map(|k| self.key(k)).collect();
        let mut v = vec![crate::kinds::create_table(self.to.driver, &self.table(&t.name), &columns, &primary, &within)];
        for k in t.details.keys.iter().filter(|k| k.kind == KeyKind::Unique && !self.only_with_table(k)) {
            v.extend(key_difference(self, &t.name, k, true).sql);
        }
        v.extend(own_indexes(t).filter(|_| self.to.driver != Driver::Clickhouse).map(|i| create_index(self.to.driver, &self.to.schema, &t.name, i)));
        v
    }
}

/// The indexes that are not there for the sake of a key.
fn own_indexes(t: &Shape) -> impl Iterator<Item = &Index> {
    t.details.indexes.iter().filter(|i| i.name != "PRIMARY" && !i.name.starts_with("sqlite_autoindex_") && !t.details.keys.iter().any(|k| k.kind != KeyKind::Foreign && k.name == i.name))
}

/// What the source has and the target has not, and the other way round. Names are compared
/// without regard to case, as most databases do.
pub fn structure(source: &[Shape], from: &Side, target: &[Shape], to: &Side) -> Vec<Difference> {
    let s = Script { from, to };
    let mut out = Vec::new();
    let find = |list: &[Shape], n: &str| list.iter().position(|t| t.name == n).or_else(|| list.iter().position(|t| t.name.eq_ignore_ascii_case(n)));
    let what = |t: &Shape| if t.kind == TableKind::View { What::View } else { What::Table };
    let kind = |t: &Shape| if t.kind == TableKind::View { "view" } else { "table" }.to_string();
    let mut later = Vec::new();
    for t in source {
        let Some(i) = find(target, &t.name) else {
            out.push(Difference { table: t.name.clone(), what: what(t), name: t.name.clone(), source: kind(t), target: String::new(), sql: s.create(t) });
            // Foreign keys once every table is there.
            for k in t.details.keys.iter().filter(|k| k.kind == KeyKind::Foreign && !s.only_with_table(k)) {
                later.push(key_difference(&s, &t.name, k, true));
            }
            continue;
        };
        let other = &target[i];
        for c in &t.columns {
            let Some(d) = other.columns.iter().find(|d| d.name.eq_ignore_ascii_case(&c.name)) else {
                out.push(Difference { table: other.name.clone(), what: What::Column, name: c.name.clone(), source: c.type_name.clone(), target: String::new(), sql: s.add_column(&other.name, c) });
                continue;
            };
            let named = Column { name: d.name.clone(), ..c.clone() };
            if !same_type(&c.type_name, from.driver, &d.type_name, to.driver) {
                let sql = s.change_column(&other.name, &named, true);
                out.push(Difference { table: other.name.clone(), what: What::Type, name: c.name.clone(), source: c.type_name.clone(), target: d.type_name.clone(), sql });
            }
            // In ClickHouse it is part of the type, and of a view nobody knows.
            let known = t.kind == TableKind::Table && ![from.driver, to.driver].contains(&Driver::Clickhouse);
            if known && c.nullable != d.nullable {
                let text = |n: bool| if n { "NULL" } else { "NOT NULL" }.to_string();
                let sql = s.change_column(&other.name, &named, false);
                out.push(Difference { table: other.name.clone(), what: What::Nullable, name: c.name.clone(), source: text(c.nullable), target: text(d.nullable), sql });
            }
        }
        for d in other.columns.iter().filter(|d| !t.columns.iter().any(|c| c.name.eq_ignore_ascii_case(&d.name))) {
            let sql = vec![format!("ALTER TABLE {} DROP COLUMN {}", s.table(&other.name), quote_ident(to.driver, &d.name))];
            out.push(Difference { table: other.name.clone(), what: What::Column, name: d.name.clone(), source: String::new(), target: d.type_name.clone(), sql });
        }
        let ids = |t: &Shape, schema: &str| t.details.keys.iter().map(|k| key_id(k, schema)).collect::<HashSet<_>>();
        let (a, b) = (ids(t, &from.schema), ids(other, &to.schema));
        for k in other.details.keys.iter().filter(|k| !a.contains(&key_id(k, &to.schema))) {
            out.push(key_difference(&s, &other.name, k, false));
        }
        for k in t.details.keys.iter().filter(|k| !b.contains(&key_id(k, &from.schema))) {
            let d = key_difference(&s, &other.name, k, true);
            if k.kind == KeyKind::Foreign { later.push(d) } else { out.push(d) }
        }
        let same = |a: &Index, b: &Index| a.unique == b.unique && a.columns == b.columns;
        let text = |i: &Index| format!("{}({})", if i.unique { "UNIQUE " } else { "" }, i.columns.join(", "));
        for i in own_indexes(other).filter(|i| !own_indexes(t).any(|x| same(x, i))) {
            out.push(Difference { table: other.name.clone(), what: What::Index, name: i.name.clone(), source: String::new(), target: text(i), sql: vec![s.drop_index(&other.name, i)] });
        }
        for i in own_indexes(t).filter(|i| !own_indexes(other).any(|x| same(x, i))) {
            out.push(Difference { table: other.name.clone(), what: What::Index, name: i.name.clone(), source: text(i), target: String::new(), sql: vec![create_index(to.driver, &to.schema, &other.name, i)] });
        }
    }
    out.extend(later);
    for t in target.iter().filter(|t| find(source, &t.name).is_none()) {
        let sql = vec![format!("DROP {} {}", if t.kind == TableKind::View { "VIEW" } else { "TABLE" }, s.table(&t.name))];
        out.push(Difference { table: t.name.clone(), what: what(t), name: t.name.clone(), source: String::new(), target: kind(t), sql });
    }
    out
}

fn key_difference(s: &Script, table: &str, k: &Key, add: bool) -> Difference {
    let sql = if add { s.add_key(table, k) } else { s.drop_key(table, k) };
    let text = describe_key(k);
    let sql = sql.unwrap_or_else(|| format!("-- {} cannot {} a key of a table that is there: {text}", s.to.driver.title(), if add { "add" } else { "drop" }));
    let (source, target) = if add { (text, String::new()) } else { (String::new(), text) };
    Difference { table: table.into(), what: What::Key, name: k.name.clone(), source, target, sql: vec![sql] }
}

// ---- the rows of one table ----

#[derive(Clone, Debug, PartialEq)]
pub enum RowDifference {
    /// Only the source has it.
    Missing { key: Row, row: Row },
    /// Only the target has it.
    Extra { key: Row },
    /// Columns by their place, with both values.
    Changed { key: Row, cells: Vec<(usize, Option<String>, Option<String>)> },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rows {
    pub key: Vec<String>,
    /// The columns both have, those of the key first.
    pub columns: Vec<String>,
    pub differences: Vec<RowDifference>,
    pub same: usize,
}

/// The columns of the key and all that both tables have, those of the key first.
pub fn common(source: &Shape, target: &Shape) -> Result<(Vec<String>, Vec<String>), String> {
    let key = source.details.keys.iter().find(|k| k.kind == KeyKind::Primary).or_else(|| source.details.keys.iter().find(|k| k.kind == KeyKind::Unique));
    let key = key.map(|k| k.columns.clone()).ok_or_else(|| format!("{} has no primary or unique key to find its rows by", source.name))?;
    let has = |n: &String| target.columns.iter().any(|c| c.name == *n);
    if let Some(n) = key.iter().find(|n| !has(n)) {
        return Err(format!("The other table has no column {n}, which is in the key"));
    }
    let rest = source.columns.iter().map(|c| c.name.clone()).filter(|n| !key.contains(n) && has(n));
    let columns = key.iter().cloned().chain(rest).collect();
    Ok((key, columns))
}

/// The rows of a table with these columns. One side after the other: both may be of one
/// connection.
pub fn read_rows(c: &mut dyn Connection, schema: &str, table: &str, columns: &[String]) -> Result<Vec<Row>, String> {
    let d = c.driver();
    let list = columns.iter().map(|n| quote_ident(d, n)).collect::<Vec<_>>().join(", ");
    let o = c.run(&format!("SELECT {list} FROM {}", table_name(d, schema, table)), MAX_ROWS)?;
    if o.truncated {
        return Err(format!("{table} has more than {MAX_ROWS} rows, more than are compared"));
    }
    Ok(o.rows)
}

/// Compares the rows of a table in both databases, read with the columns `common` gave.
pub fn data(source: (&Shape, Driver, Vec<Row>), target: (Driver, Vec<Row>), key: Vec<String>, columns: Vec<String>) -> Rows {
    // Of two makes the same value may be written in two ways.
    let kinds: Vec<Kind> = columns.iter().map(|n| source.0.columns.iter().find(|c| c.name == *n).map_or(Kind::Text, |c| Kind::of(&c.type_name))).collect();
    compare_rows(key, columns, &kinds, source.1 != target.0, source.2, target.1)
}

/// The value in the form two databases share: `1`, `t` and `true`, `1.50` and `1.5`.
fn plain(v: &Option<String>, kind: Kind) -> Option<String> {
    let v = v.as_deref()?;
    Some(match kind {
        Kind::Bool => matches!(v, "1" | "t" | "true" | "True").to_string(),
        Kind::Integer | Kind::Decimal => v.parse::<f64>().map_or_else(|_| v.to_string(), |f| if v.len() > 15 { v.trim_end_matches('0').to_string() } else { f.to_string() }),
        Kind::DateTime => v.replace('T', " ").trim_end_matches(" 00:00:00").trim_end_matches(".000").to_string(),
        _ => v.to_string(),
    })
}

fn compare_rows(key: Vec<String>, columns: Vec<String>, kinds: &[Kind], across: bool, a: Vec<Row>, b: Vec<Row>) -> Rows {
    let n = key.len();
    let form = |r: &Row, i: usize| if across { plain(&r[i], kinds[i]) } else { r[i].clone() };
    let key_of = |r: &Row| (0..n).map(|i| form(r, i)).collect::<Row>();
    let mut there: HashMap<Row, Row> = b.into_iter().map(|r| (key_of(&r), r)).collect();
    let mut out = Rows { key, columns, ..Default::default() };
    for r in a {
        let k = key_of(&r);
        match there.remove(&k) {
            None => out.differences.push(RowDifference::Missing { key: r[..n].to_vec(), row: r }),
            Some(t) => {
                let cells: Vec<_> = (n..r.len()).filter(|&i| form(&r, i) != form(&t, i)).map(|i| (i, r[i].clone(), t[i].clone())).collect();
                if cells.is_empty() {
                    out.same += 1;
                } else {
                    // By the target's own writing of the key, which its WHERE is to find.
                    out.differences.push(RowDifference::Changed { key: t[..n].to_vec(), cells });
                }
            }
        }
    }
    let mut extra: Vec<Row> = there.into_values().map(|r| r[..n].to_vec()).collect();
    extra.sort();
    out.differences.extend(extra.into_iter().map(|key| RowDifference::Extra { key }));
    out
}

impl Rows {
    /// The statements that make the target's rows like the source's: first what goes, then what
    /// changes, then what comes, so unique values are free when they are needed.
    pub fn statements(&self, to: &Side, table: &str) -> Vec<String> {
        let t = table_name(to.driver, &to.schema, table);
        let named = |r: &Row| self.columns.iter().cloned().zip(r.iter().cloned()).collect::<Vec<_>>();
        let order = |d: &RowDifference| match d {
            RowDifference::Extra { .. } => 0,
            RowDifference::Changed { .. } => 1,
            RowDifference::Missing { .. } => 2,
        };
        let mut all: Vec<&RowDifference> = self.differences.iter().collect();
        all.sort_by_key(|d| order(d));
        let change = |d: &RowDifference| match d {
            RowDifference::Extra { key } => RowChange::Delete { key: named(key) },
            RowDifference::Missing { row, .. } => RowChange::Insert(named(row)),
            RowDifference::Changed { key, cells } => {
                RowChange::Update { key: named(key), set: cells.iter().map(|(i, new, _)| (self.columns[*i].clone(), new.clone())).collect() }
            }
        };
        all.into_iter().map(|d| change_sql(to.driver, &t, &change(d)).shown).collect()
    }
}

/// One script out of statements and comments.
pub fn script(statements: impl IntoIterator<Item = String>) -> String {
    statements.into_iter().map(|s| if s.starts_with("--") { format!("{s}\n") } else { format!("{s};\n") }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db(script: &str) -> crate::sqlite::Sqlite {
        let mut c = crate::sqlite::connect(&std::env::temp_dir().join(format!("litebrisk-sync-{}.db", crate::new_id())), false).unwrap();
        let (_, e) = crate::execute(&mut c, script, 10);
        assert_eq!(e, None);
        c
    }

    fn shapes(c: &mut dyn Connection) -> Vec<Shape> {
        let s = crate::introspect(c).unwrap();
        read(c, &s[0], &AtomicBool::new(false), &mut |_, _| {}).unwrap()
    }

    fn side(driver: Driver) -> Side {
        Side { driver, schema: "main".into() }
    }

    #[test]
    fn a_script_makes_them_equal() {
        let mut a = db("create table t(id integer primary key, name text, extra int); create index i on t(name); create table new(a int not null, b text unique, c int references t(id), primary key(a)); insert into t values (1, 'a', 1), (2, 'it''s', null), (4, 'd', 4)");
        let mut b = db("create table t(id integer primary key, name text, old int); create table gone(x int); insert into t values (1, 'a', 9), (2, 'b', 9), (3, 'c', 9)");
        let lite = side(Driver::Sqlite);
        let d = structure(&shapes(&mut a), &lite, &shapes(&mut b), &lite);
        let brief: Vec<_> = d.iter().map(|d| (d.what, d.name.as_str(), d.destroys())).collect();
        assert_eq!(brief, [(What::Table, "new", false), (What::Column, "extra", false), (What::Column, "old", true), (What::Index, "i", false), (What::Table, "gone", true)]);
        let text = script(d.into_iter().flat_map(|d| d.sql));
        let (_, e) = crate::execute(&mut b, &text, 10);
        assert_eq!(e, None, "{text}");
        let (sa, sb) = (shapes(&mut a), shapes(&mut b));
        assert_eq!(structure(&sa, &lite, &sb, &lite), []);
        let t = |s: &[Shape]| s.iter().find(|t| t.name == "t").unwrap().clone();
        let (ta, tb) = (t(&sa), t(&sb));
        let (key, columns) = common(&ta, &tb).unwrap();
        let mut rows = |b: &mut crate::sqlite::Sqlite| {
            let (x, y) = (read_rows(&mut a, "main", "t", &columns).unwrap(), read_rows(b, "main", "t", &columns).unwrap());
            data((&ta, lite.driver, x), (lite.driver, y), key.clone(), columns.clone())
        };
        let r = rows(&mut b);
        assert_eq!((r.differences.len(), r.same), (4, 0));
        let text = script(r.statements(&lite, "t"));
        assert!(text.contains("SET \"name\" = 'it''s'"), "{text}");
        crate::execute(&mut b, &text, 10);
        let r = rows(&mut b);
        assert_eq!((r.differences.len(), r.same), (0, 3));
    }

    fn shape(name: &str, columns: &[(&str, &str, bool)], keys: Vec<Key>, indexes: Vec<Index>) -> Shape {
        let columns = columns.iter().map(|(n, t, null)| Column { name: n.to_string(), type_name: t.to_string(), nullable: *null, primary_key: false }).collect();
        Shape { name: name.into(), kind: TableKind::Table, columns, details: TableDetails { keys, indexes, triggers: Vec::new() } }
    }

    #[test]
    fn statements_of_each_make() {
        let fk = Key { name: "f".into(), kind: KeyKind::Foreign, columns: vec!["b".into()], references: Some(("main.u".into(), vec!["id".into()])) };
        let a = [shape("t", &[("a", "bigint", false), ("b", "text", true)], vec![fk], vec![])];
        let b = [shape("t", &[("a", "integer", true), ("b", "text", true)], vec![], vec![Index { name: "i".into(), columns: vec!["b".into()], unique: false }])];
        let sql = |d: Driver| structure(&a, &side(d), &b, &side(d)).into_iter().flat_map(|d| d.sql).collect::<Vec<_>>();
        assert_eq!(sql(Driver::Postgres), [
            "ALTER TABLE \"main\".\"t\" ALTER COLUMN \"a\" TYPE bigint USING \"a\"::bigint",
            "ALTER TABLE \"main\".\"t\" ALTER COLUMN \"a\" SET NOT NULL",
            "DROP INDEX \"main\".\"i\"",
            "ALTER TABLE \"main\".\"t\" ADD CONSTRAINT \"f\" FOREIGN KEY (\"b\") REFERENCES \"main\".\"u\" (\"id\")",
        ]);
        let new = |d: Driver| structure(&a, &side(d), &[], &side(d)).into_iter().flat_map(|d| d.sql).collect::<Vec<_>>();
        assert!(new(Driver::Postgres).len() == 2 && new(Driver::Sqlite).len() == 1 && new(Driver::Sqlite)[0].contains("FOREIGN KEY (\"b\") REFERENCES \"u\""));
        assert!(new(Driver::DuckDb)[1].starts_with("-- DuckDB cannot add"));
        let my = sql(Driver::Mysql);
        assert!(my[0] == "ALTER TABLE `main`.`t` MODIFY COLUMN `a` bigint NOT NULL" && my[2] == "DROP INDEX `i` ON `main`.`t`", "{my:?}");
        assert!(sql(Driver::Sqlite)[0].starts_with("-- SQLite cannot change"));
        assert_eq!(sql(Driver::SqlServer)[0], "ALTER TABLE [main].[t] ALTER COLUMN [a] bigint NOT NULL");
        // Across makes a type is the same when it holds the same.
        let pg = [shape("t", &[("a", "boolean", true), ("b", "character varying", true)], vec![], vec![])];
        let my = [shape("T", &[("A", "tinyint(1)", true), ("b", "varchar(20)", true)], vec![], vec![])];
        assert_eq!(structure(&pg, &side(Driver::Postgres), &my, &side(Driver::Mysql)), []);
    }

    #[test]
    fn values_across_makes() {
        let s = |v: &str| Some(v.to_string());
        let kinds = [Kind::Integer, Kind::Bool, Kind::Decimal];
        let r = compare_rows(vec!["id".into()], vec!["id".into(), "b".into(), "c".into()], &kinds, true, vec![vec![s("1"), s("t"), s("1.50")], vec![s("2"), None, s("2")]], vec![vec![s("1"), s("1"), s("1.5")], vec![s("2"), s("0"), s("2")]]);
        assert_eq!((r.same, r.differences.len()), (1, 1));
        let no_key = shape("t", &[("a", "int", true)], vec![], vec![]);
        assert!(common(&no_key, &no_key).unwrap_err().contains("no primary or unique key"));
    }
}
