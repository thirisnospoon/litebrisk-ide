//! SQLite through rusqlite with the bundled library (no system dependency).

use crate::{meta, quote_ident, Canceller, Column, Connection, Driver, QueryOutput, Row, Schema, Table, TableDetails, TableKind};
use rusqlite::types::ValueRef;
use std::path::Path;

const KEYS: &str = "\
SELECT 'main', m.name, f.id, f.\"from\", 'main', f.\"table\", f.\"to\" FROM sqlite_master m, pragma_foreign_key_list(m.name) f
WHERE m.type = 'table' ORDER BY m.name, f.id, f.seq";

pub struct Sqlite {
    conn: rusqlite::Connection,
}

pub fn connect(path: &Path, read_only: bool) -> Result<Sqlite, String> {
    if path.as_os_str().is_empty() {
        return Err("No database file specified".into());
    }
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() && !dir.is_dir() {
            return Err(format!("Directory does not exist: {}", dir.display()));
        }
    }
    let conn = match read_only {
        true => rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX),
        false => rusqlite::Connection::open(path),
    };
    let conn = conn.map_err(|e| e.to_string())?;
    conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(|e| e.to_string())?;
    Ok(Sqlite { conn })
}

/// A syntax error with where it is: `Position: N` in characters, as PostgreSQL reports it.
fn prepare_err(e: rusqlite::Error) -> String {
    match &e {
        rusqlite::Error::SqlInputError { msg, sql, offset, .. } if *offset >= 0 => {
            let at = sql.get(..*offset as usize).map_or(0, |s| s.chars().count());
            format!("{msg}\nPosition: {}", at + 1)
        }
        _ => e.to_string(),
    }
}

pub(crate) fn cell(v: ValueRef<'_>) -> Option<String> {
    match v {
        ValueRef::Null => None,
        ValueRef::Integer(i) => Some(i.to_string()),
        ValueRef::Real(f) => Some(f.to_string()),
        ValueRef::Text(t) => Some(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Blob(b) => {
            let mut s = String::with_capacity(2 + b.len().min(64) * 2);
            s.push_str("0x");
            for x in b.iter().take(64) {
                s.push_str(&format!("{x:02X}"));
            }
            if b.len() > 64 {
                s.push('…');
            }
            Some(s)
        }
    }
}

impl Connection for Sqlite {
    fn driver(&self) -> Driver {
        Driver::Sqlite
    }

    fn run(&mut self, sql: &str, limit: usize) -> Result<QueryOutput, String> {
        let mut st = self.conn.prepare(sql).map_err(prepare_err)?;
        let mut out = QueryOutput::default();
        if st.column_count() == 0 {
            let n = st.execute([]).map_err(|e| e.to_string())?;
            out.affected = Some(n as u64);
            return Ok(out);
        }
        out.columns = st.column_names().into_iter().map(str::to_string).collect();
        let ncol = out.columns.len();
        let mut rows = st.query([]).map_err(|e| e.to_string())?;
        while let Some(r) = rows.next().map_err(|e| e.to_string())? {
            if out.rows.len() >= limit {
                out.truncated = true;
                break;
            }
            out.rows.push((0..ncol).map(|i| r.get_ref(i).map(cell).unwrap_or(None)).collect());
        }
        Ok(out)
    }

    fn execute_params(&mut self, sql: &str, params: &[Option<String>]) -> Result<u64, String> {
        let mut st = self.conn.prepare(sql).map_err(prepare_err)?;
        st.execute(rusqlite::params_from_iter(params.iter())).map(|n| n as u64).map_err(|e| e.to_string())
    }

    fn canceller(&self) -> Canceller {
        let h = self.conn.get_interrupt_handle();
        Canceller::new(move || h.interrupt())
    }

    fn server_version(&mut self) -> String {
        format!("SQLite {}", rusqlite::version())
    }

    fn schemas(&mut self) -> Result<Vec<Schema>, String> {
        let list = self.run("SELECT name, type FROM sqlite_master WHERE type IN ('table','view') AND name NOT LIKE 'sqlite_%' ORDER BY type, name", usize::MAX)?;
        let mut tables = Vec::new();
        for r in list.rows {
            let name = r.first().cloned().flatten().unwrap_or_default();
            let kind = if r.get(1).cloned().flatten().as_deref() == Some("view") { TableKind::View } else { TableKind::Table };
            let info = self.run(&format!("PRAGMA table_info({})", quote_ident(Driver::Sqlite, &name)), usize::MAX)?;
            // cid, name, type, notnull, dflt_value, pk
            let columns = info
                .rows
                .iter()
                .map(|c| {
                    let g = |i: usize| c.get(i).cloned().flatten().unwrap_or_default();
                    Column { name: g(1), type_name: g(2).to_lowercase(), nullable: g(3) == "0", primary_key: g(5) != "0" }
                })
                .collect();
            tables.push(Table { name, kind, columns });
        }
        Ok(vec![Schema { name: "main".into(), tables }])
    }

    fn details(&mut self, _: &str, table: &str) -> Result<TableDetails, String> {
        meta::sqlite_details(self, table)
    }

    fn key_columns(&mut self) -> Result<Vec<Row>, String> {
        Ok(self.run(KEYS, usize::MAX)?.rows)
    }

    fn ddl(&mut self, _: &str, table: &str) -> Result<Vec<String>, String> {
        meta::sqlite_ddl(self, table)
    }
}
