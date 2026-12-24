//! DuckDB through the `duckdb` package of the project's Python: one process per connection,
//! which keeps the file open and answers JSON lines (duck_bridge.py). The package brings the
//! library in the version the project uses, and a file of another version could not be opened.

use crate::meta::{cell, indexes_from, keys_from, lit, texts};
use crate::{Canceller, Connection, Driver, Python, QueryOutput, Row, Schema, TableDetails};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Instant;

const BRIDGE: &str = include_str!("duck_bridge.py");
/// The error when the interpreter has no `duckdb`.
pub const NO_DUCKDB: &str = "The project's Python has no duckdb package";
/// An answer longer than this is not one of the bridge's.
const MAX_ANSWER: u64 = 1 << 30;

const COLUMNS: &str = "\
SELECT c.table_schema, c.table_name, t.table_type, c.column_name, c.data_type, c.is_nullable,
  EXISTS (SELECT 1 FROM duckdb_constraints() k WHERE k.database_name = current_database() AND k.schema_name = c.table_schema AND k.table_name = c.table_name
    AND k.constraint_type = 'PRIMARY KEY' AND list_contains(k.constraint_column_names, c.column_name))
FROM information_schema.columns c JOIN information_schema.tables t
  ON t.table_catalog = c.table_catalog AND t.table_schema = c.table_schema AND t.table_name = c.table_name
WHERE c.table_catalog = current_database() ORDER BY c.table_schema, c.table_name, c.ordinal_position";
const SCHEMAS: &str = "SELECT schema_name FROM duckdb_schemas() WHERE database_name = current_database() AND NOT internal";
const KEYS: &str = "\
SELECT schema_name, table_name, constraint_index, unnest(constraint_column_names), schema_name, referenced_table, unnest(referenced_column_names)
FROM duckdb_constraints() WHERE database_name = current_database() AND constraint_type = 'FOREIGN KEY' ORDER BY 1, 2, 3";

pub struct Duck {
    child: Child,
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    answers: BufReader<ChildStdout>,
    version: String,
}

/// `root`: relative names in statements (`read_csv('data.csv')`) are from there. The caller
/// checks that the project is trusted: its interpreter runs.
pub fn connect(file: &Path, root: &Path, python: Option<&Python>, read_only: bool) -> Result<Duck, String> {
    let python = python.ok_or("DuckDB needs a Python interpreter with the duckdb package: choose one for the project")?;
    if file.as_os_str().is_empty() || file == root {
        return Err("Choose a database file".into());
    }
    let mut cmd = platform::process::command(&python.exe);
    cmd.args(["-X", "utf8", "-c", BRIDGE]).arg(file).args(read_only.then_some("read-only")).envs(&python.env).current_dir(root);
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = cmd.spawn().map_err(|e| format!("{}: {e}", python.exe.display()))?;
    platform::process::adopt(&child);
    let (stdin, stdout) = (child.stdin.take(), child.stdout.take().ok_or("The interpreter has no output")?);
    let mut d = Duck { child, stdin: Arc::new(Mutex::new(stdin)), answers: BufReader::new(stdout), version: String::new() };
    let hello = d.answer()?;
    if hello["missing"] == true {
        return Err(NO_DUCKDB.into());
    }
    d.version = hello["version"].as_str().unwrap_or_default().to_string();
    Ok(d)
}

impl Drop for Duck {
    fn drop(&mut self) {
        // Closing its input lets it close the file properly; one that does not is ended.
        *self.stdin.lock().unwrap_or_else(|e| e.into_inner()) = None;
        for _ in 0..40 {
            if !matches!(self.child.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        platform::process::kill_tree(&mut self.child);
    }
}

fn send(stdin: &Mutex<Option<ChildStdin>>, v: &Value) -> std::io::Result<()> {
    let mut g = stdin.lock().unwrap_or_else(|e| e.into_inner());
    let Some(s) = g.as_mut() else { return Err(std::io::ErrorKind::BrokenPipe.into()) };
    s.write_all(format!("{v}\n").as_bytes())?;
    s.flush()
}

impl Duck {
    fn answer(&mut self) -> Result<Value, String> {
        let mut line = Vec::new();
        let n = (&mut self.answers).take(MAX_ANSWER).read_until(b'\n', &mut line).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("The Python process of DuckDB has ended: connect again".into());
        }
        let mut v: Value = serde_json::from_slice(&line).map_err(|e| format!("The Python process of DuckDB gave a wrong answer: {e}"))?;
        match v["error"].take() {
            Value::String(e) if e.starts_with("INTERRUPT") => Err("Cancelled".into()),
            Value::String(e) => Err(e),
            _ => Ok(v),
        }
    }

    fn ask(&mut self, sql: &str, params: &[Option<String>], limit: usize) -> Result<Value, String> {
        let ask = json!({ "sql": sql, "params": params, "limit": limit, "bytes": crate::MAX_RESULT });
        send(&self.stdin, &ask).map_err(|e| format!("The Python process of DuckDB has ended ({e}): connect again"))?;
        self.answer()
    }
}

fn text(v: Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::String(s) => Some(s),
        v => Some(v.to_string()),
    }
}

/// With the position as the other drivers write it. DuckDB shows the line with a caret under
/// the place: `LINE 1: SELEKT 1` and `        ^`.
fn with_position(e: String, sql: &str) -> String {
    let position = || {
        let lines: Vec<&str> = e.lines().collect();
        let i = lines.iter().position(|l| l.starts_with("LINE "))?;
        let (head, shown) = lines[i].split_once(": ")?;
        let line = sql.lines().nth(head[5..].parse::<usize>().ok()?.checked_sub(1)?)?;
        let caret = lines.get(i + 1)?.chars().position(|c| c == '^')?.checked_sub(head.chars().count() + 2)?;
        // A long line is shown from its middle, with dots.
        let (cut, shown) = shown.strip_prefix("...").map_or((0, shown), |s| (3, s));
        let from = line.find(shown.trim_end_matches("...").trim_end())?;
        let before = sql.lines().take(head[5..].parse::<usize>().ok()? - 1).map(|l| l.chars().count() + 1).sum::<usize>();
        Some(before + line[..from].chars().count() + caret.checked_sub(cut)? + 1)
    };
    match position() {
        Some(p) => format!("{e}\nPosition: {p}"),
        None => e,
    }
}

impl Connection for Duck {
    fn driver(&self) -> Driver {
        Driver::DuckDb
    }

    fn run(&mut self, sql: &str, limit: usize) -> Result<QueryOutput, String> {
        let t0 = Instant::now();
        let mut v = self.ask(sql, &[], limit).map_err(|e| with_position(e, sql))?;
        let list = |v: Value| if let Value::Array(a) = v { a } else { Vec::new() };
        let mut o = QueryOutput { statement: sql.to_string(), truncated: v["truncated"] == true, ..Default::default() };
        o.columns = list(v["columns"].take()).into_iter().filter_map(text).collect();
        o.rows = list(v["rows"].take()).into_iter().map(|r| list(r).into_iter().map(text).collect()).collect();
        // A statement that changes rows answers with their number.
        if o.columns == ["Count"] && !matches!(crate::first_keyword(sql).as_str(), "select" | "with" | "from" | "table") {
            o.affected = o.rows.first().and_then(|r| cell(r, 0).parse().ok());
            (o.columns, o.rows) = (Vec::new(), Vec::new());
        }
        o.elapsed = t0.elapsed();
        Ok(o)
    }

    fn execute_params(&mut self, sql: &str, params: &[Option<String>]) -> Result<u64, String> {
        let v = self.ask(sql, params, 1)?;
        Ok(v["rows"][0][0].as_str().and_then(|n| n.parse().ok()).unwrap_or(0))
    }

    fn canceller(&self) -> Canceller {
        let stdin = self.stdin.clone();
        Canceller::new(move || {
            // A process that has ended has nothing to cancel.
            let _ = send(&stdin, &json!({ "cancel": true }));
        })
    }

    fn server_version(&mut self) -> String {
        format!("DuckDB {}", self.version).trim().to_string()
    }

    fn schemas(&mut self) -> Result<Vec<Schema>, String> {
        let columns = self.run(COLUMNS, usize::MAX)?.rows;
        Ok(crate::schemas_from(&self.run(SCHEMAS, usize::MAX)?.rows, &columns))
    }

    fn details(&mut self, schema: &str, table: &str) -> Result<TableDetails, String> {
        let here = format!("database_name = current_database() AND schema_name = {} AND table_name = {}", lit(schema), lit(table));
        let keys = format!(
            "SELECT table_name || '_' || lower(replace(constraint_type, ' ', '_')) || '_' || constraint_index, constraint_type, array_to_string(constraint_column_names, ', '), \
               schema_name || '.' || referenced_table, array_to_string(referenced_column_names, ', ') FROM duckdb_constraints() \
             WHERE {here} AND constraint_type IN ('PRIMARY KEY', 'UNIQUE', 'FOREIGN KEY') ORDER BY constraint_type = 'FOREIGN KEY', constraint_type, constraint_index"
        );
        let indexes = format!("SELECT index_name, is_unique, trim(CAST(expressions AS varchar), '[]') FROM duckdb_indexes() WHERE {here} ORDER BY index_name");
        Ok(TableDetails { keys: keys_from(self.run(&keys, usize::MAX)?), indexes: indexes_from(self.run(&indexes, usize::MAX)?), ..Default::default() })
    }

    fn key_columns(&mut self) -> Result<Vec<Row>, String> {
        Ok(self.run(KEYS, usize::MAX)?.rows)
    }

    fn ddl(&mut self, schema: &str, table: &str) -> Result<Vec<String>, String> {
        let here = |name: &str| format!("database_name = current_database() AND schema_name = {} AND {name} = {}", lit(schema), lit(table));
        let q = format!(
            "SELECT sql, 0, '' FROM duckdb_tables() WHERE {0} UNION ALL SELECT sql, 0, '' FROM duckdb_views() WHERE {1} \
             UNION ALL SELECT sql, 1, index_name FROM duckdb_indexes() WHERE {0} ORDER BY 2, 3",
            here("table_name"),
            here("view_name")
        );
        Ok(texts(&self.run(&q, usize::MAX)?, 0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caret_to_position() {
        let e = "Parser Error: syntax error at or near \"SELEKT\"\n\nLINE 2: SELEKT 1\n        ^".to_string();
        assert_eq!(crate::error_position(&with_position(e, "-- Ж\nSELEKT 1")), Some(6));
        let plain = "Catalog Error: no table t".to_string();
        assert_eq!(with_position(plain.clone(), "select * from t"), plain);
    }

    /// The bridge against a `duckdb` module of our own over sqlite3.
    #[test]
    fn talks_to_the_bridge() {
        let Some(exe) = crate::fakes::python() else { return platform::skip_test("python", "duck::talks_to_the_bridge") };
        let dir = std::env::temp_dir().join(format!("litebrisk-duck-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("duckdb.py"), crate::fakes::DUCKDB).unwrap();
        let env = [("PYTHONPATH".to_string(), dir.to_string_lossy().into_owned())].into();
        let python = Python { exe: exe.clone(), env };
        let mut c = connect(&dir.join("Ж x.duckdb"), &dir, Some(&python), false).unwrap();
        assert_eq!(c.server_version(), "DuckDB 0-fake");
        c.run("create table t(a, b)", 10).unwrap();
        assert_eq!(c.execute_params("insert into t values (?, ?)", &[Some("я\n\"'".into()), None]).unwrap(), 1);
        c.run("insert into t values (1, x'00FF')", 10).unwrap();
        let o = c.run("select a, b from t", 1).unwrap();
        assert_eq!((o.columns.len(), o.rows.clone(), o.truncated), (2, vec![vec![Some("я\n\"'".into()), None]], true));
        assert!(c.run("selekt", 1).unwrap_err().contains("syntax error"));
        let k = c.canceller();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(400));
            k.cancel();
        });
        let long = "with recursive n(i) as (select 1 union all select i + 1 from n) select count(*) from n";
        assert_eq!(c.run(long, 1).unwrap_err(), "Cancelled");
        assert_eq!(c.run("select 1", 1).unwrap().rows.len(), 1);
        drop(c);
        let mut c = connect(&dir.join("Ж x.duckdb"), &dir, Some(&python), true).unwrap();
        assert_eq!(c.run("select count(*) from t", 1).unwrap().rows, vec![vec![Some("2".into())]]);
        assert!(c.run("delete from t", 1).unwrap_err().contains("readonly"));
        drop(c);
        let none = Python { exe, env: Default::default() };
        // An interpreter that has the package would connect.
        if let Err(e) = connect(&dir.join("y.duckdb"), &dir, Some(&none), false) {
            assert_eq!(e, NO_DUCKDB);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
