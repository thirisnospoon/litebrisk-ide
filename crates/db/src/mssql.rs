//! SQL Server through Microsoft's ODBC driver: how to connect, what its catalog says, its pages.

use crate::meta::{cell, indexes_from, keys_from, lit, texts, trigger_when};
use crate::odbc::{connect_with, escape, Odbc};
use crate::{quote_ident, table_name, Canceller, Connection, DataSource, Driver, KeyKind, QueryOutput, Row, Schema, Ssl, TableDetails, Trigger, Tx};
use std::time::Instant;

/// Starts the error shown when Microsoft's driver is not installed.
pub const NO_DRIVER: &str = "No Microsoft ODBC driver for SQL Server is installed";
pub const DRIVER_LINK: &str = "https://learn.microsoft.com/sql/connect/odbc/download-odbc-driver-for-sql-server";

pub struct MsSql(Odbc);

/// Whether one of these installed drivers can be used for SQL Server.
pub fn has_driver(drivers: &[String]) -> bool {
    newest(drivers).is_some()
}

/// The newest of Microsoft's drivers among those installed. Not the "SQL Server" one that comes
/// with Windows: it is from 2000 and knows neither today's types nor today's encryption.
fn newest(drivers: &[String]) -> Option<&String> {
    let version = |d: &&String| {
        let v = d.strip_prefix("ODBC Driver ")?.strip_suffix(" for SQL Server")?;
        v.parse::<f32>().ok().map(|v| (v * 10.0) as u32)
    };
    drivers.iter().filter(|d| version(d).is_some()).max_by_key(version)
}

fn connection_string(ds: &DataSource, password: &str, driver: &str) -> String {
    let host = if ds.host.trim().is_empty() { "localhost" } else { ds.host.trim() };
    // A named instance (`host\name`) says its port itself, unless another one is given.
    let port = if ds.port == 0 || (host.contains('\\') && ds.port == Driver::SqlServer.default_port()) { String::new() } else { format!(",{}", ds.port) };
    // The comma before the port is part of the driver's own syntax and is not put in braces.
    let server = if escape(host) == *host { format!("{host}{port}") } else { escape(&format!("{host}{port}")) };
    let mut out = format!("Driver={{{driver}}};Server={server};APP=Litebrisk IDE");
    if !ds.database.is_empty() {
        out.push_str(&format!(";Database={}", escape(&ds.database)));
    }
    if ds.windows_sign_in {
        out.push_str(";Trusted_Connection=Yes");
    } else {
        out.push_str(&format!(";UID={};PWD={}", escape(&ds.user), escape(password)));
    }
    out.push_str(match ds.ssl {
        Ssl::Disable => ";Encrypt=no",
        Ssl::VerifyCa | Ssl::VerifyFull => ";Encrypt=yes;TrustServerCertificate=no",
        Ssl::Prefer | Ssl::Require => ";Encrypt=yes;TrustServerCertificate=yes",
    });
    out
}

pub fn connect(ds: &DataSource, password: &str) -> Result<MsSql, String> {
    let drivers = crate::odbc::drivers()?;
    let driver = newest(&drivers).ok_or_else(|| format!("{NO_DRIVER}. Install \"ODBC Driver 18 for SQL Server\"."))?;
    let c = connect_with(crate::odbc::system()?, &connection_string(ds, password, driver), Some(Driver::SqlServer))?;
    Ok(MsSql(c))
}

const TYPE: &str = "\
ty.name + CASE WHEN ty.name IN ('varchar', 'char', 'varbinary', 'binary') THEN '(' + CASE c.max_length WHEN -1 THEN 'max' ELSE CAST(c.max_length AS varchar(5)) END + ')'
  WHEN ty.name IN ('nvarchar', 'nchar') THEN '(' + CASE c.max_length WHEN -1 THEN 'max' ELSE CAST(c.max_length / 2 AS varchar(5)) END + ')'
  WHEN ty.name IN ('decimal', 'numeric') THEN '(' + CAST(c.precision AS varchar(5)) + ',' + CAST(c.scale AS varchar(5)) + ')'
  WHEN ty.name IN ('datetime2', 'datetimeoffset', 'time') THEN '(' + CAST(c.scale AS varchar(5)) + ')' ELSE '' END";

const SCHEMAS: &str = "SELECT name FROM sys.schemas WHERE name NOT IN ('sys', 'INFORMATION_SCHEMA', 'guest') AND name NOT LIKE 'db[_]%'";

fn columns_query() -> String {
    format!(
        "SELECT s.name, o.name, CASE o.type WHEN 'V' THEN 'VIEW' ELSE 'TABLE' END, c.name, {TYPE}, c.is_nullable,
  CASE WHEN EXISTS (SELECT 1 FROM sys.indexes i JOIN sys.index_columns ic ON ic.object_id = i.object_id AND ic.index_id = i.index_id
    WHERE i.object_id = o.object_id AND i.is_primary_key = 1 AND ic.column_id = c.column_id) THEN 1 ELSE 0 END
FROM sys.objects o JOIN sys.schemas s ON s.schema_id = o.schema_id JOIN sys.columns c ON c.object_id = o.object_id
JOIN sys.types ty ON ty.user_type_id = c.user_type_id
WHERE o.type IN ('U', 'V') AND o.is_ms_shipped = 0 ORDER BY s.name, o.name, c.column_id"
    )
}

const KEYS: &str = "\
SELECT s.name, t.name, k.object_id, c.name, rs.name, rt.name, rc.name FROM sys.foreign_keys k
JOIN sys.foreign_key_columns fc ON fc.constraint_object_id = k.object_id
JOIN sys.tables t ON t.object_id = k.parent_object_id JOIN sys.schemas s ON s.schema_id = t.schema_id
JOIN sys.tables rt ON rt.object_id = k.referenced_object_id JOIN sys.schemas rs ON rs.schema_id = rt.schema_id
JOIN sys.columns c ON c.object_id = t.object_id AND c.column_id = fc.parent_column_id
JOIN sys.columns rc ON rc.object_id = rt.object_id AND rc.column_id = fc.referenced_column_id
ORDER BY s.name, t.name, k.object_id, fc.constraint_column_id";

/// The columns of an index (or of a side of a foreign key) in order, `a, b`; without
/// STRING_AGG, which came with SQL Server 2017.
fn joined(select: &str) -> String {
    format!("STUFF(({select} FOR XML PATH(''), TYPE).value('.', 'nvarchar(max)'), 1, 2, '')")
}

/// The object, as an expression: names are data here, not SQL.
fn object(schema: &str, table: &str) -> String {
    format!("OBJECT_ID({})", n_lit(&table_name(Driver::SqlServer, schema, table)))
}

fn n_lit(s: &str) -> String {
    format!("N{}", lit(s))
}

/// The read with `OFFSET … FETCH` after it: only where it already ends in an ORDER BY, which
/// SQL Server insists on, and has no limit of its own.
fn paged(sql: &str, offset: usize, limit: usize) -> Option<String> {
    if limit == usize::MAX || !crate::pg::wrappable(sql, Driver::SqlServer) {
        return None;
    }
    let code = crate::split::code_only(sql, Driver::SqlServer).to_ascii_lowercase();
    let mut depth = 0i32;
    let mut top = String::new();
    for c in code.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ if depth == 0 => top.push(c),
            _ => {}
        }
    }
    let words: Vec<&str> = top.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| !w.is_empty()).collect();
    let ordered = words.windows(2).any(|w| w == ["order", "by"]);
    (ordered && !words.iter().any(|w| matches!(*w, "top" | "offset" | "for" | "option"))).then(|| format!("{sql}\nOFFSET {offset} ROWS FETCH NEXT {} ROWS ONLY", limit.saturating_add(1)))
}

impl Connection for MsSql {
    fn driver(&self) -> Driver {
        Driver::SqlServer
    }

    fn run(&mut self, sql: &str, limit: usize) -> Result<QueryOutput, String> {
        self.0.run(sql, limit)
    }

    fn execute_params(&mut self, sql: &str, params: &[Option<String>]) -> Result<u64, String> {
        self.0.execute_params(sql, params)
    }

    fn results(&mut self, sql: &str, keep: usize) -> Result<Vec<Vec<Row>>, String> {
        self.0.results(sql, keep)
    }

    fn canceller(&self) -> Canceller {
        self.0.canceller()
    }

    fn server_version(&mut self) -> String {
        match self.0.run("SELECT CAST(SERVERPROPERTY('ProductVersion') AS varchar(40)) + ' ' + CAST(SERVERPROPERTY('Edition') AS varchar(80))", 1) {
            Ok(o) => format!("SQL Server {}", o.rows.first().map(|r| cell(r, 0)).unwrap_or_default()),
            Err(_) => self.0.server_version(),
        }
    }

    fn schemas(&mut self) -> Result<Vec<Schema>, String> {
        let columns = self.0.run(&columns_query(), usize::MAX)?.rows;
        Ok(crate::schemas_from(&self.0.run(SCHEMAS, usize::MAX)?.rows, &columns))
    }

    fn details(&mut self, schema: &str, table: &str) -> Result<TableDetails, String> {
        let o = object(schema, table);
        let index_columns = joined(
            "SELECT ', ' + c.name FROM sys.index_columns ic JOIN sys.columns c ON c.object_id = ic.object_id AND c.column_id = ic.column_id \
             WHERE ic.object_id = i.object_id AND ic.index_id = i.index_id AND ic.is_included_column = 0 ORDER BY ic.key_ordinal",
        );
        let side = |table: &str, column: &str| {
            joined(&format!(
                "SELECT ', ' + c.name FROM sys.foreign_key_columns fc JOIN sys.columns c ON c.object_id = fc.{table} AND c.column_id = fc.{column} \
                 WHERE fc.constraint_object_id = k.object_id ORDER BY fc.constraint_column_id"
            ))
        };
        let keys = format!(
            "SELECT i.name, CASE i.is_primary_key WHEN 1 THEN 'PRIMARY KEY' ELSE 'UNIQUE' END, {index_columns}, NULL, NULL, 1 - i.is_primary_key AS o FROM sys.indexes i \
             WHERE i.object_id = {o} AND (i.is_primary_key = 1 OR i.is_unique_constraint = 1) \
             UNION ALL SELECT k.name, 'FOREIGN KEY', {}, SCHEMA_NAME(t.schema_id) + '.' + t.name, {}, 2 FROM sys.foreign_keys k JOIN sys.tables t ON t.object_id = k.referenced_object_id \
             WHERE k.parent_object_id = {o} ORDER BY o, 1",
            side("parent_object_id", "parent_column_id"),
            side("referenced_object_id", "referenced_column_id"),
        );
        let indexes = format!("SELECT i.name, i.is_unique, {index_columns} FROM sys.indexes i WHERE i.object_id = {o} AND i.name IS NOT NULL ORDER BY i.name");
        let triggers = self.0.run(&format!("SELECT t.name, OBJECT_DEFINITION(t.object_id) FROM sys.triggers t WHERE t.parent_id = {o} ORDER BY t.name"), usize::MAX)?;
        Ok(TableDetails {
            keys: keys_from(self.0.run(&keys, usize::MAX)?),
            indexes: indexes_from(self.0.run(&indexes, usize::MAX)?),
            triggers: triggers.rows.iter().map(|r| Trigger { name: cell(r, 0), when: trigger_when(&cell(r, 1)) }).collect(),
        })
    }

    fn key_columns(&mut self) -> Result<Vec<Row>, String> {
        Ok(self.0.run(KEYS, usize::MAX)?.rows)
    }

    /// Views and triggers are kept as they were written; a table is put together.
    fn ddl(&mut self, schema: &str, table: &str) -> Result<Vec<String>, String> {
        let o = object(schema, table);
        let mut out = texts(&self.0.run(&format!("SELECT OBJECT_DEFINITION({o})"), 1)?, 0);
        if !out.is_empty() {
            return Ok(out);
        }
        let columns = self.0.run(
            &format!(
                "SELECT c.name, {TYPE}, c.is_nullable, d.definition, i.seed_value, i.increment_value, cc.definition \
                 FROM sys.columns c JOIN sys.types ty ON ty.user_type_id = c.user_type_id LEFT JOIN sys.default_constraints d ON d.object_id = c.default_object_id \
                 LEFT JOIN sys.identity_columns i ON i.object_id = c.object_id AND i.column_id = c.column_id \
                 LEFT JOIN sys.computed_columns cc ON cc.object_id = c.object_id AND cc.column_id = c.column_id WHERE c.object_id = {o} ORDER BY c.column_id"
            ),
            usize::MAX,
        )?;
        if columns.rows.is_empty() {
            return Ok(out);
        }
        let checks = self.0.run(&format!("SELECT name, definition FROM sys.check_constraints WHERE parent_object_id = {o} ORDER BY name"), usize::MAX)?;
        let d = self.details(schema, table)?;
        out.push(create_table(&table_name(Driver::SqlServer, schema, table), &columns.rows, &checks.rows, &d));
        let of_key = |name: &str| d.keys.iter().any(|k| k.name == name);
        out.extend(d.indexes.iter().filter(|i| !of_key(&i.name)).map(|i| crate::sync::create_index(Driver::SqlServer, schema, table, i)));
        out.extend(texts(&self.0.run(&format!("SELECT OBJECT_DEFINITION(object_id) FROM sys.triggers WHERE parent_id = {o} ORDER BY name"), usize::MAX)?, 0));
        Ok(out)
    }

    fn transaction(&mut self, step: Tx) -> Result<(), String> {
        self.0.transaction(step)
    }

    fn page(&mut self, sql: &str, offset: usize, limit: usize) -> Result<QueryOutput, String> {
        let t0 = Instant::now();
        let mut o = match paged(sql, offset, limit) {
            Some(q) => self.0.run(&q, limit)?,
            None => {
                let mut o = self.0.run(sql, offset.saturating_add(limit))?;
                o.rows.drain(..offset.min(o.rows.len()));
                o
            }
        };
        o.elapsed = t0.elapsed();
        Ok(o)
    }
}

/// `columns`: name, type, nullable, default, identity seed and step, formula.
fn create_table(name: &str, columns: &[Row], checks: &[Row], d: &TableDetails) -> String {
    let q = |n: &str| quote_ident(Driver::SqlServer, n);
    let list = |v: &[String]| v.iter().map(|c| q(c)).collect::<Vec<_>>().join(", ");
    let mut lines: Vec<String> = columns
        .iter()
        .map(|c| {
            let formula = cell(c, 6);
            if !formula.is_empty() {
                return format!("{} AS {formula}", q(&cell(c, 0)));
            }
            let mut l = format!("{} {}", q(&cell(c, 0)), cell(c, 1));
            if !cell(c, 4).is_empty() {
                l.push_str(&format!(" IDENTITY({},{})", cell(c, 4), cell(c, 5)));
            }
            if !cell(c, 3).is_empty() {
                l.push_str(&format!(" DEFAULT {}", cell(c, 3)));
            }
            l.push_str(if cell(c, 2) == "1" { " NULL" } else { " NOT NULL" });
            l
        })
        .collect();
    for k in &d.keys {
        let kind = match k.kind {
            KeyKind::Primary => "PRIMARY KEY",
            KeyKind::Unique => "UNIQUE",
            KeyKind::Foreign => "FOREIGN KEY",
        };
        let mut l = format!("CONSTRAINT {} {kind} ({})", q(&k.name), list(&k.columns));
        if let Some((target, to)) = &k.references {
            let (s, t) = target.split_once('.').unwrap_or(("", target));
            l.push_str(&format!(" REFERENCES {} ({})", table_name(Driver::SqlServer, s, t), list(to)));
        }
        lines.push(l);
    }
    lines.extend(checks.iter().map(|c| format!("CONSTRAINT {} CHECK {}", q(&cell(c, 0)), cell(c, 1))));
    format!("CREATE TABLE {name} (\n    {}\n)", lines.join(",\n    "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_newest_driver() {
        let v = |d: &[&str]| newest(&d.iter().map(|s| s.to_string()).collect::<Vec<_>>()).cloned();
        assert_eq!(v(&["SQL Server", "SQLite3 ODBC Driver"]), None);
        assert_eq!(v(&["ODBC Driver 13.1 for SQL Server", "SQL Server", "ODBC Driver 18 for SQL Server", "ODBC Driver 17 for SQL Server"]).as_deref(), Some("ODBC Driver 18 for SQL Server"));
    }

    #[test]
    fn connection_strings() {
        let mut ds = DataSource::new(Driver::SqlServer);
        (ds.host, ds.database) = ("db.local".into(), "shop;x".into());
        let c = connection_string(&ds, "p}w;d", "ODBC Driver 18 for SQL Server");
        assert_eq!(c, "Driver={ODBC Driver 18 for SQL Server};Server=db.local,1433;APP=Litebrisk IDE;Database={shop;x};UID=sa;PWD={p}}w;d};Encrypt=yes;TrustServerCertificate=yes");
        (ds.host, ds.windows_sign_in, ds.ssl) = ("srv\\dev".into(), true, Ssl::VerifyFull);
        let c = connection_string(&ds, "never", "D");
        assert!(c.contains("Server=srv\\dev;") && c.contains("Trusted_Connection=Yes") && !c.contains("never") && c.ends_with("TrustServerCertificate=no"), "{c}");
    }

    #[test]
    fn pages_need_an_order() {
        assert_eq!(paged("select * from t order by a", 20, 10).unwrap(), "select * from t order by a\nOFFSET 20 ROWS FETCH NEXT 11 ROWS ONLY");
        for no in ["select * from t", "select top 5 * from t order by a", "select row_number() over (order by a) from t", "select a from t order by a for json auto", "update t set a = 1"] {
            assert_eq!(paged(no, 0, 10), None, "{no}");
        }
    }

    #[test]
    fn table_ddl() {
        let r = |v: &[&str]| v.iter().map(|s| (!s.is_empty()).then(|| s.to_string())).collect::<Row>();
        let d = TableDetails {
            keys: vec![
                crate::Key { name: "pk".into(), kind: KeyKind::Primary, columns: vec!["id".into()], references: None },
                crate::Key { name: "fk".into(), kind: KeyKind::Foreign, columns: vec!["a]b".into()], references: Some(("dbo.o".into(), vec!["id".into()])) },
            ],
            ..Default::default()
        };
        let ddl = create_table("[dbo].[t]", &[r(&["id", "int", "0", "", "1", "1", ""]), r(&["a]b", "int", "1", "((0))", "", "", ""]), r(&["s", "int", "1", "", "", "", "([id]*(2))"])], &[], &d);
        assert_eq!(
            ddl,
            "CREATE TABLE [dbo].[t] (\n    [id] int IDENTITY(1,1) NOT NULL,\n    [a]]b] int DEFAULT ((0)) NULL,\n    [s] AS ([id]*(2)),\n    \
             CONSTRAINT [pk] PRIMARY KEY ([id]),\n    CONSTRAINT [fk] FOREIGN KEY ([a]]b]) REFERENCES [dbo].[o] ([id])\n)"
        );
    }
}
