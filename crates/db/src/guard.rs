//! What protects a database in use: which data sources look like production, which statements
//! change something and how many rows, and connections that only read.

use crate::split::code_only;
use crate::tokens::{tokens, Kind, Token};
use crate::{mongo, redis, split_statements, Canceller, Connection, DataSource, Driver, QueryOutput, Row, Schema, TableDetails, Tx};

/// Words of a name or a host that say "production".
const PRODUCTION: [&str; 4] = ["prod", "production", "prd", "live"];
/// Before one of those they say the opposite.
const NOT: [&str; 4] = ["non", "not", "pre", "no"];

impl DataSource {
    /// Whether to ask if this is a production database: its name, host, database or file says so,
    /// and nobody has answered yet.
    pub fn looks_like_production(&self) -> bool {
        let says = |text: &str| {
            let words: Vec<String> = text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(|w| w.trim_end_matches(|c: char| c.is_ascii_digit()).to_lowercase()).collect();
            words.iter().enumerate().any(|(i, w)| PRODUCTION.contains(&w.as_str()) && (i == 0 || !NOT.contains(&words[i - 1].as_str())))
        };
        self.production.is_none() && [&self.name, &self.host, &self.database, &self.connection].into_iter().any(|t| says(t))
    }

    pub fn is_production(&self) -> bool {
        self.production == Some(true)
    }

    /// Where the statement goes, for a question about it: `shop on db.example.com`, the file.
    pub fn place(&self) -> String {
        match self.driver.spec().place {
            crate::Place::File => self.file.clone(),
            crate::Place::Connection => self.display_name(),
            crate::Place::Server if self.database.is_empty() => format!("{}:{}", self.host, self.port),
            crate::Place::Server => format!("{} · {}:{}", self.database, self.host, self.port),
        }
    }
}

/// Whether the statement can change data or the schema. What is not known counts as a change;
/// a function called by a SELECT is not looked into.
pub fn changes(stmt: &str, driver: Driver) -> bool {
    match driver {
        Driver::Redis => return !redis::only_reads(stmt),
        Driver::MongoDb => return !mongo::only_reads(stmt),
        _ => {}
    }
    if runs_comments(stmt, driver) {
        return true;
    }
    let code = code_only(stmt, driver).to_ascii_lowercase();
    let words: Vec<&str> = code.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| !w.is_empty()).collect();
    let Some(first) = words.first() else { return false };
    // T-SQL needs nothing between two statements.
    let batch = matches!(driver, Driver::SqlServer | Driver::Odbc(_));
    if batch && words.iter().skip(1).any(|w| matches!(*w, "drop" | "truncate" | "merge" | "exec" | "execute" | "alter" | "create" | "grant" | "revoke" | "deny" | "insert" | "update" | "delete")) {
        return true;
    }
    match *first {
        // `SET GLOBAL`, `SET PERSIST` and `SET PASSWORD` are for everybody.
        "set" => words.iter().skip(1).any(|w| matches!(*w, "global" | "persist" | "persist_only" | "password" | "role")),
        "use" | "begin" | "start" | "commit" | "rollback" | "savepoint" | "release" | "end" | "abort" | "reset" | "discard" | "fetch" | "close" | "print" => false,
        // `pragma user_version(3)` sets it as `= 3` does; `pragma table_info(t)` asks.
        "pragma" => code.contains('=') || code.contains('(') && !words.iter().any(|w| ["_info", "_xinfo", "_list", "_check"].iter().any(|e| w.ends_with(e))),
        "explain" => match words.iter().position(|w| matches!(*w, "analyze" | "analyse")) {
            // It runs the statement.
            Some(i) => {
                let rest = &words[i + 1..];
                !rest.iter().any(|w| matches!(*w, "select" | "with" | "table" | "values")) || rest.iter().any(|w| matches!(*w, "insert" | "update" | "delete" | "merge" | "into" | "create" | "nextval"))
            }
            None => false,
        },
        _ => !crate::safe_to_rerun(stmt, driver),
    }
}

/// Whether a "comment" in the text is code for the server: `/*!50000 DELETE FROM t */` of MySQL
/// and MariaDB. What it does is not looked into.
pub(crate) fn runs_comments(stmt: &str, driver: Driver) -> bool {
    stmt.match_indices("/*").any(|(i, _)| crate::split::runs(&stmt[i + 2..], driver))
}

/// The statements of a script that change something.
pub fn changing(script: &str, driver: Driver) -> Vec<&str> {
    split_statements(script, driver).into_iter().map(|r| &script[r]).filter(|s| changes(s, driver)).collect()
}

/// Whether a statement would turn off the reading only of its session.
fn lifts(stmt: &str, driver: Driver) -> bool {
    if !driver.spec().sql {
        return false;
    }
    let first = crate::first_keyword(stmt);
    if first == "select" || first == "with" {
        // `SELECT set_config('transaction_read_only', 'off', false)`.
        let text = stmt.to_ascii_lowercase();
        return text.contains("set_config") && text.contains("read_only");
    }
    let code = code_only(stmt, driver).to_ascii_lowercase();
    let words: Vec<&str> = code.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| !w.is_empty()).collect();
    words.windows(2).any(|w| w == ["read", "write"])
        || words.iter().any(|w| matches!(*w, "readonly" | "query_only" | "transaction_read_only" | "default_transaction_read_only" | "tx_read_only"))
        || matches!(first.as_str(), "reset" | "discard")
}

/// How to learn what a statement would change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Affected {
    /// This statement counts it: its answer goes to [`counted`].
    Count(String),
    AtMost(u64),
}

/// How many rows `stmt` would change, when that can be told from its text: UPDATE and DELETE of
/// one table, TRUNCATE and DROP TABLE, keys of Redis, a filter of MongoDB.
pub fn affected(stmt: &str, driver: Driver) -> Option<Affected> {
    let a = match driver {
        Driver::Redis => redis::affected(stmt)?,
        Driver::MongoDb => mongo::affected(stmt)?,
        _ => Affected::Count(count_rows(stmt, driver)?),
    };
    match &a {
        Affected::Count(c) if changes(c, driver) => None,
        _ => Some(a),
    }
}

fn count_rows(stmt: &str, driver: Driver) -> Option<String> {
    let all = tokens(stmt, Some(driver));
    let toks: Vec<&Token> = all.iter().filter(|t| t.kind != Kind::Comment).collect();
    let word = |i: usize| toks.get(i).filter(|t| t.kind == Kind::Word).map(|t| stmt[t.start..t.end].to_ascii_lowercase()).unwrap_or_default();
    let is = |i: usize, w: &str| word(i) == w;
    // The clauses outside of brackets.
    let mut depth = 0usize;
    let mut top: Vec<(usize, String)> = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        match t.kind {
            Kind::Punct(b'(') => depth += 1,
            Kind::Punct(b')') => depth = depth.saturating_sub(1),
            Kind::Word if depth == 0 => top.push((i, word(i))),
            Kind::Param => return None,
            _ => {}
        }
    }
    let clause = |w: &str| top.iter().find(|(i, x)| *i > 0 && x == w).map(|x| x.0);
    let text = |from: usize, to: usize| -> &str {
        match (toks.get(from), to.checked_sub(1).and_then(|t| toks.get(t))) {
            (Some(a), Some(b)) if a.start < b.end => &stmt[a.start..b.end],
            _ => "",
        }
    };
    let end = toks.iter().position(|t| t.kind == Kind::End).unwrap_or(toks.len());
    let whole = |from: usize| {
        let to = (from..end).take_while(|&i| matches!(toks[i].kind, Kind::Word | Kind::Quoted | Kind::Punct(b'.')) && !matches!(word(i).as_str(), "cascade" | "restrict" | "restart" | "continue")).last()? + 1;
        // Several tables: their names are after a comma.
        (to == end || matches!(word(to).as_str(), "cascade" | "restrict" | "restart" | "continue")).then(|| format!("SELECT count(*) FROM {}", text(from, to)))
    };
    match word(0).as_str() {
        "truncate" => whole(if is(1, "table") { 2 } else { 1 }),
        "drop" if is(1, "table") => whole(if is(2, "if") && is(3, "exists") { 4 } else { 2 }),
        first @ ("update" | "delete") => {
            // Joins count pairs, not rows; the rest is syntax of one database.
            if ["using", "join", "limit", "top", "order", "output", "option", "low_priority", "ignore", "quick", "or"].iter().any(|w| clause(w).is_some()) {
                return None;
            }
            let end = clause("returning").unwrap_or(end);
            let place = clause("where").unwrap_or(end);
            let table = if first == "update" {
                let set = clause("set").filter(|s| s + 1 < place)?;
                if clause("from").is_some_and(|f| f < place) {
                    return None;
                }
                text(1, set)
            } else {
                // SQL Server lets the FROM out, and has a second one for joins.
                let from = usize::from(is(1, "from")) + 1;
                if top.iter().filter(|(i, w)| *i > 0 && *i < place && w == "from").count() > 1 {
                    return None;
                }
                text(from, place)
            };
            // `UPDATE a, b` of MySQL.
            if table.is_empty() || table.contains(',') || place > end {
                return None;
            }
            Some(format!("SELECT count(*) FROM {table} {}", text(place, end)).trim_end().to_string())
        }
        _ => None,
    }
}

/// Runs what [`affected`] gives. A count that fails or is cancelled does not end the transaction
/// the connection may be in, where the database can undo a part of one.
pub fn count_affected(c: &mut dyn Connection, stmt: &str, driver: Driver) -> Option<u64> {
    let count = match affected(stmt, driver)? {
        Affected::AtMost(n) => return Some(n),
        Affected::Count(c) => c,
    };
    // Outside of a transaction PostgreSQL refuses it, which changes nothing.
    let saved = driver.spec().savepoints && c.run("SAVEPOINT litebrisk_count", 0).is_ok();
    let r = c.run(&count, 1);
    if saved {
        if r.is_err() {
            let _ = c.run("ROLLBACK TO SAVEPOINT litebrisk_count", 0);
        }
        let _ = c.run("RELEASE SAVEPOINT litebrisk_count", 0);
    }
    counted(&r.ok()?)
}

/// The number in the answer to [`Affected::Count`].
pub fn counted(o: &QueryOutput) -> Option<u64> {
    let digits: String = o.rows.first()?.last()?.as_deref()?.chars().skip_while(|c| !c.is_ascii_digit()).take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// The error of a statement that is not sent.
pub const READ_ONLY: &str = "This data source is read-only: the statement was not sent. Data Source Properties has the switch";

/// A connection that sends nothing that changes data. Where the database can, its session refuses
/// changes too ([`crate::Spec::read_only`]), also those that cannot be seen in the text.
pub(crate) struct ReadOnly(pub Box<dyn Connection>);

impl ReadOnly {
    fn check(&self, script: &str) -> Result<(), String> {
        let driver = self.0.driver();
        // A part that is not split here may still be several statements for the server.
        let parts = split_statements(script, driver);
        match parts.into_iter().any(|r| changes(&script[r.clone()], driver) || lifts(&script[r], driver)) {
            true => Err(READ_ONLY.into()),
            false => Ok(()),
        }
    }
}

impl Connection for ReadOnly {
    fn driver(&self) -> Driver {
        self.0.driver()
    }
    fn run(&mut self, sql: &str, limit: usize) -> Result<QueryOutput, String> {
        self.check(sql)?;
        self.0.run(sql, limit)
    }
    fn execute_params(&mut self, _sql: &str, _params: &[Option<String>]) -> Result<u64, String> {
        Err(READ_ONLY.into())
    }
    fn canceller(&self) -> Canceller {
        self.0.canceller()
    }
    fn server_version(&mut self) -> String {
        self.0.server_version()
    }
    fn schemas(&mut self) -> Result<Vec<Schema>, String> {
        self.0.schemas()
    }
    fn details(&mut self, schema: &str, table: &str) -> Result<TableDetails, String> {
        self.0.details(schema, table)
    }
    fn key_columns(&mut self) -> Result<Vec<Row>, String> {
        self.0.key_columns()
    }
    fn ddl(&mut self, schema: &str, table: &str) -> Result<Vec<String>, String> {
        self.0.ddl(schema, table)
    }
    fn transaction(&mut self, step: Tx) -> Result<(), String> {
        self.0.transaction(step)
    }
    fn results(&mut self, sql: &str, keep: usize) -> Result<Vec<Vec<Row>>, String> {
        self.check(sql)?;
        self.0.results(sql, keep)
    }
    fn page(&mut self, sql: &str, offset: usize, limit: usize) -> Result<QueryOutput, String> {
        self.check(sql)?;
        self.0.page(sql, offset, limit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guesses_production() {
        let of = |name: &str, host: &str, database: &str| {
            let mut ds = DataSource::new(Driver::Postgres);
            (ds.name, ds.host, ds.database) = (name.into(), host.into(), database.into());
            ds
        };
        for (n, h, d) in [("Shop PROD", "", ""), ("", "db-prod-01.example.com", ""), ("", "prod1.internal", ""), ("", "h", "shop_production"), ("live", "", "")] {
            assert!(of(n, h, d).looks_like_production(), "{n} {h} {d}");
        }
        for (n, h, d) in [("products", "localhost", "product"), ("non-prod", "pre-prod.example.com", "preprod"), ("", "delivery.example.com", "alive"), ("", "", "")] {
            assert!(!of(n, h, d).looks_like_production(), "{n} {h} {d}");
        }
        // Asked once.
        for answer in [true, false] {
            assert!(!DataSource { production: Some(answer), ..of("prod", "", "") }.looks_like_production());
        }
    }

    #[test]
    fn tells_changes_from_reads() {
        use Driver as D;
        let sql = [D::Postgres, D::Mysql, D::Sqlite, D::SqlServer, D::Clickhouse, D::DuckDb];
        for d in sql {
            for read in ["select * from t -- delete", "WITH a AS (SELECT 1) SELECT * FROM a", "explain select 1", "begin", "COMMIT", "set x = 1", "show tables", "", "select 'drop table t'"] {
                assert!(!changes(read, d), "{d:?} {read}");
            }
            for change in ["update t set a = 1", "/* x */ DELETE FROM t", "drop table t", "with d as (delete from t returning *) select * from d", "create index i on t(a)", "call p()", "grant all on t to x", "merge into t using s on 1=1", "vacuum", "copy t from 'x'"] {
                assert!(changes(change, d), "{d:?} {change}");
            }
        }
        assert!(changes("explain analyze delete from t", D::Postgres) && !changes("explain analyze select 1", D::Postgres) && !changes("explain delete from t", D::Postgres));
        assert!(changes("explain (analyze, buffers) update t set a = 1", D::Postgres) && changes("select nextval('s')", D::Postgres));
        assert!(changes("set global x = 1", D::Mysql) && changes("select 1 drop table t", D::SqlServer) && changes("exec p", D::SqlServer));
        assert!(changes("pragma user_version = 3", D::Sqlite) && !changes("pragma table_info(t)", D::Sqlite));
        assert!(changes("pragma user_version(3)", D::Sqlite) && !changes("pragma main.foreign_key_check(t)", D::Sqlite) && !changes("pragma journal_mode", D::Sqlite));
        for hidden in ["/*!50000 DELETE FROM t */", "/*M! drop table t */", "select 1 /*! into outfile 'x' */"] {
            assert!(changes(hidden, D::Mysql) && !crate::safe_to_rerun(hidden, D::Mysql), "{hidden}");
            assert_eq!(changing(hidden, D::Mysql), [hidden]);
        }
        // A dump of MySQL: each of them runs, the plain comments do not.
        let dump = "-- x\n/*!40101 SET NAMES utf8 */;\n/* y */;\n/*M!100616 SET @a=1 */;";
        let run = |d| split_statements(dump, d).into_iter().map(|r| &dump[r]).collect::<Vec<_>>();
        assert_eq!(run(D::Mysql), ["-- x\n/*!40101 SET NAMES utf8 */", "/*M!100616 SET @a=1 */"]);
        assert!(run(D::Postgres).is_empty());
        assert!(changes("DEL a", D::Redis) && !changes("GET a", D::Redis) && changes("db.a.drop()", D::MongoDb) && !changes("db.a.find()", D::MongoDb));
        assert_eq!(changing("select 1; delete from a; insert into b values (';');", D::Postgres), ["delete from a", "insert into b values (';')"]);
    }

    #[test]
    fn counts_what_a_statement_would_change() {
        let count = |s: &str, d| match affected(s, d) {
            Some(Affected::Count(c)) => c,
            Some(Affected::AtMost(n)) => format!("<= {n}"),
            None => String::new(),
        };
        let pg = |s: &str| count(s, Driver::Postgres);
        assert_eq!(pg("DELETE FROM a.\"T 1\" WHERE x IN (SELECT id FROM b LIMIT 3) RETURNING *;"), "SELECT count(*) FROM a.\"T 1\" WHERE x IN (SELECT id FROM b LIMIT 3)");
        assert_eq!(pg("update t as q set a = (select max(x) from b where 1=1), b = 2 where q.id = 'where'"), "SELECT count(*) FROM t as q where q.id = 'where'");
        assert_eq!(pg("update t set a = 1"), "SELECT count(*) FROM t");
        assert_eq!((pg("TRUNCATE TABLE a.b CASCADE"), pg("drop table if exists t")), ("SELECT count(*) FROM a.b".into(), "SELECT count(*) FROM t".into()));
        for no in ["delete from a using b where a.x = b.x", "update a set x = 1 from b where a.i = b.i", "truncate a, b", "insert into t values (1)", "delete from t where id = $1", "update t set", "delete", "update a, b set x = 1", "delete from t where nextval('s') = 1", "with x as (select 1) delete from t"] {
            assert_eq!(pg(no), "", "{no}");
        }
        assert_eq!(count("delete top (5) from t", Driver::SqlServer), "");
        assert_eq!(count("delete t where a = 1", Driver::SqlServer), "SELECT count(*) FROM t where a = 1");
        assert_eq!((count("DEL a \"b c\"", Driver::Redis), count("flushdb", Driver::Redis), count("set a 1", Driver::Redis)), ("EXISTS a \"b c\"".into(), "DBSIZE".into(), "".into()));
        let m = |s: &str| count(s, Driver::MongoDb);
        assert_eq!(m("db.getSiblingDB('s').orders.deleteMany({total: {$gt: 5}})"), "db.getSiblingDB(\"s\").getCollection(\"orders\").countDocuments({\"total\":{\"$gt\":5}})");
        assert_eq!((m("db.a.updateOne({a: 1}, {$set: {b: 2}})"), m("db.a.drop()"), m("db.a.insertOne({})")), ("<= 1".into(), "db.getCollection(\"a\").countDocuments({})".into(), "".into()));
        let o = |v: &str| QueryOutput { rows: vec![vec![Some(v.into())]], ..Default::default() };
        assert_eq!((counted(&o("12")), counted(&o("(integer) 3")), counted(&o("x"))), (Some(12), Some(3), None));
    }

    #[test]
    fn a_read_only_file_is_not_changed() {
        let file = std::env::temp_dir().join(format!("litebrisk-guard Ж {}.db", crate::new_id()));
        let mut ds = DataSource::new(Driver::Sqlite);
        ds.file = file.to_string_lossy().into_owned();
        let open = |ds: &DataSource| crate::connect(ds, "", std::path::Path::new(""), None).unwrap();
        let mut c = open(&ds);
        let failed = crate::execute(c.as_mut(), "create table t(a, readonly); insert into t values (1, 2), (3, 4)", 1).1;
        assert!(failed.is_none(), "{failed:?}");
        ds.read_only = true;
        let mut c = open(&ds);
        assert_eq!(c.run("select readonly from t", 9).unwrap().rows.len(), 2);
        assert_eq!(c.run("delete from t", 9).unwrap_err(), READ_ONLY);
        assert_eq!(c.run("pragma query_only", 9).unwrap_err(), READ_ONLY);
        assert_eq!(c.execute_params("delete from t", &[]).unwrap_err(), READ_ONLY);
        assert!(crate::execute(c.as_mut(), "begin; delete from t; commit", 9).1.is_some());
        assert_eq!(crate::introspect(c.as_mut()).unwrap()[0].tables.len(), 1);
        drop(c);
        // The session itself refuses, whatever is not seen in the text.
        assert!(crate::sqlite::connect(&file, true).unwrap().run("delete from t", 9).unwrap_err().contains("readonly"));
        for d in [Driver::Postgres, Driver::Mysql] {
            for s in ["set transaction read write", "SET SESSION transaction_read_only = off", "reset all", "select set_config('transaction_read_only', 'off', false)", "begin read write"] {
                assert!(lifts(s, d), "{s}");
            }
            assert!(!lifts("set search_path to a", d) && !lifts("select 'read write'", d));
        }
        let _ = std::fs::remove_file(&file);
    }
}
