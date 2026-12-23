//! What the types of columns have in common across databases: for reading files into tables,
//! making sample rows and comparing databases of different makes.

use crate::{quote_ident, sql_literal, Driver, Place};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Integer,
    Decimal,
    Bool,
    Date,
    Time,
    DateTime,
    Uuid,
    Json,
    Text,
    /// Bytes, arrays, shapes: nothing here makes a value of it.
    Other,
}

impl Kind {
    /// Out of a type as a database writes it: `varchar(20)`, `Nullable(Int64)`, `timestamp with
    /// time zone`.
    pub fn of(type_name: &str) -> Kind {
        let mut t = type_name.trim().to_ascii_lowercase();
        for wrap in ["nullable(", "lowcardinality("] {
            if let Some(inner) = t.strip_prefix(wrap).and_then(|r| r.strip_suffix(')')) {
                t = inner.to_string();
            }
        }
        if t.ends_with("[]") || ["array", "map(", "tuple(", "struct", "nested"].iter().any(|p| t.starts_with(p)) {
            return Kind::Other;
        }
        // Several bits, not a yes or no.
        if t.starts_with("bit varying") || (t.starts_with("bit(") && t != "bit(1)") {
            return Kind::Other;
        }
        // MySQL's way to say boolean.
        if t == "tinyint(1)" {
            return Kind::Bool;
        }
        let word = t.split(|c: char| !(c.is_alphanumeric() || c == '_')).next().unwrap_or_default();
        match word {
            "bool" | "boolean" | "bit" => Kind::Bool,
            "date" | "date32" => Kind::Date,
            "time" | "timetz" => Kind::Time,
            "datetime" | "datetime2" | "datetime64" | "datetimeoffset" | "smalldatetime" | "timestamp" | "timestamptz" => Kind::DateTime,
            "uuid" | "uniqueidentifier" => Kind::Uuid,
            "json" | "jsonb" => Kind::Json,
            "numeric" | "decimal" | "real" | "double" | "float" | "money" | "smallmoney" | "number" => Kind::Decimal,
            "bytea" | "blob" | "binary" | "varbinary" | "image" | "geometry" | "geography" | "point" | "xml" | "interval" | "inet" | "cidr" | "rowversion" | "bits" => Kind::Other,
            "text" | "name" | "string" | "enum" | "enum8" | "enum16" | "clob" | "character" | "char" | "bpchar" => Kind::Text,
            w if w.starts_with("float") || w.starts_with("decimal") => Kind::Decimal,
            w if w.ends_with("serial") || w.starts_with("int") && w != "interval" || w.starts_with("uint") || w.ends_with("int") => Kind::Integer,
            w if w.ends_with("text") || w.ends_with("char") || w.contains("varchar") || w.ends_with("clob") => Kind::Text,
            w if w.ends_with("blob") => Kind::Other,
            // A column of SQLite without a type.
            "" => Kind::Text,
            _ => Kind::Other,
        }
    }

    /// The type a new column of this kind gets.
    pub fn type_name(self, driver: Driver) -> &'static str {
        use Driver::*;
        match (self, driver) {
            (Kind::Integer, Clickhouse) => "Int64",
            (Kind::Integer, Sqlite) => "integer",
            (Kind::Integer, _) => "bigint",
            (Kind::Decimal, Clickhouse) => "Float64",
            (Kind::Decimal, Sqlite) => "real",
            (Kind::Decimal, SqlServer) => "float",
            (Kind::Decimal, Mysql | DuckDb) => "double",
            (Kind::Decimal, _) => "double precision",
            (Kind::Bool, Clickhouse) => "Bool",
            (Kind::Bool, SqlServer) => "bit",
            (Kind::Bool, _) => "boolean",
            (Kind::Date, Clickhouse) => "Date32",
            (Kind::Date, _) => "date",
            (Kind::Time, Clickhouse) => "String",
            (Kind::Time, _) => "time",
            (Kind::DateTime, Clickhouse) => "DateTime64(3)",
            (Kind::DateTime, SqlServer) => "datetime2",
            (Kind::DateTime, Mysql) => "datetime",
            (Kind::DateTime, _) => "timestamp",
            (Kind::Uuid, Clickhouse) => "UUID",
            (Kind::Uuid, Postgres | DuckDb) => "uuid",
            (Kind::Uuid, SqlServer) => "uniqueidentifier",
            (Kind::Uuid, _) => "varchar(36)",
            (Kind::Json, Postgres) => "jsonb",
            (Kind::Json, Mysql | DuckDb) => "json",
            (Kind::Json | Kind::Text | Kind::Other, Clickhouse) => "String",
            (Kind::Json | Kind::Text | Kind::Other, SqlServer) => "nvarchar(max)",
            (Kind::Json | Kind::Text | Kind::Other, Odbc(_)) => "varchar(4000)",
            (Kind::Json | Kind::Text | Kind::Other, _) => "text",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Kind::Integer => "integer",
            Kind::Decimal => "number",
            Kind::Bool => "yes / no",
            Kind::Date => "date",
            Kind::Time => "time",
            Kind::DateTime => "date and time",
            Kind::Uuid => "UUID",
            Kind::Json => "JSON",
            Kind::Text => "text",
            Kind::Other => "other",
        }
    }
}

/// A plain number: digits with a sign, a point and an exponent; no spaces, hex or `inf`.
pub fn is_number(v: &str) -> bool {
    let v = v.strip_prefix(['-', '+']).unwrap_or(v);
    v.starts_with(|c: char| c.is_ascii_digit() || c == '.') && v.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'-' | b'+')) && v.parse::<f64>().is_ok()
}

fn boolean(v: &str) -> Option<bool> {
    match v.to_ascii_lowercase().as_str() {
        "true" | "t" | "yes" | "y" | "1" => Some(true),
        "false" | "f" | "no" | "n" | "0" => Some(false),
        _ => None,
    }
}

/// Whether text reads as a value of the kind. What it says no to, a database would too, or,
/// like SQLite, would keep as text in a column of numbers.
pub fn fits(kind: Kind, v: &str) -> bool {
    match kind {
        Kind::Integer => {
            let digits = v.strip_prefix(['-', '+']).unwrap_or(v);
            !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
        }
        Kind::Decimal => is_number(v),
        Kind::Bool => boolean(v).is_some(),
        _ => true,
    }
}

/// A value written into a statement for a column of this kind.
pub fn literal(driver: Driver, kind: Kind, v: Option<&str>) -> String {
    let Some(v) = v else { return "NULL".into() };
    match kind {
        Kind::Integer | Kind::Decimal if is_number(v) => v.strip_prefix('+').unwrap_or(v).to_string(),
        Kind::Bool => match boolean(v) {
            Some(b) if matches!(driver, Driver::Postgres | Driver::DuckDb | Driver::Clickhouse) => b.to_string(),
            Some(b) => u8::from(b).to_string(),
            None => sql_literal(driver, Some(v)),
        },
        _ => sql_literal(driver, Some(v)),
    }
}

/// `INSERT INTO t (a, b) VALUES (1, 'x'), (2, NULL)`; `table` as [`crate::table_name`] writes it.
pub fn insert(driver: Driver, table: &str, columns: &[(String, Kind)], rows: &[Vec<Option<String>>]) -> String {
    let names = columns.iter().map(|(n, _)| quote_ident(driver, n)).collect::<Vec<_>>().join(", ");
    let row = |r: &Vec<Option<String>>| {
        let values = columns.iter().enumerate().map(|(i, (_, k))| literal(driver, *k, r.get(i).and_then(|v| v.as_deref())));
        format!("({})", values.collect::<Vec<_>>().join(", "))
    };
    format!("INSERT INTO {table} ({names}) VALUES {}", rows.iter().map(row).collect::<Vec<_>>().join(", "))
}

/// The statement that makes a table: name, type and whether it may be empty of each column.
pub fn create_table(driver: Driver, table: &str, columns: &[(String, String, bool)], primary_key: &[String], constraints: &[String]) -> String {
    let quoted = |v: &[String]| v.iter().map(|c| quote_ident(driver, c)).collect::<Vec<_>>().join(", ");
    let clickhouse = driver == Driver::Clickhouse;
    let mut lines: Vec<String> = columns
        .iter()
        .map(|(n, t, nullable)| match (clickhouse, nullable) {
            // Its columns are never NULL unless the type says so.
            (true, true) if !t.contains("Nullable(") => format!("{} Nullable({t})", quote_ident(driver, n)),
            (true, _) => format!("{} {t}", quote_ident(driver, n)),
            (false, true) => format!("{} {t}", quote_ident(driver, n)),
            (false, false) => format!("{} {t} NOT NULL", quote_ident(driver, n)),
        })
        .collect();
    if !primary_key.is_empty() && !clickhouse {
        lines.push(format!("PRIMARY KEY ({})", quoted(primary_key)));
    }
    lines.extend_from_slice(constraints);
    let order = if primary_key.is_empty() { "tuple()".to_string() } else { format!("({})", quoted(primary_key)) };
    let end = if clickhouse { format!(" ENGINE = MergeTree ORDER BY {order}") } else { String::new() };
    format!("CREATE TABLE {table} (\n    {}\n){end}", lines.join(",\n    "))
}

/// A CREATE TABLE is undone with the transaction it is in.
pub fn ddl_in_transactions(driver: Driver) -> bool {
    driver.spec().transactions && driver.spec().place != Place::Connection && driver != Driver::Mysql
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_of_types() {
        for (t, k) in [
            ("integer", Kind::Integer), ("BIGINT", Kind::Integer), ("bigserial", Kind::Integer), ("Nullable(UInt64)", Kind::Integer), ("int(10) unsigned", Kind::Integer), ("tinyint(1)", Kind::Bool),
            ("numeric(10,2)", Kind::Decimal), ("double precision", Kind::Decimal), ("Float64", Kind::Decimal), ("timestamp without time zone", Kind::DateTime), ("DateTime64(3)", Kind::DateTime),
            ("character varying(20)", Kind::Text), ("nvarchar(max)", Kind::Text), ("enum('a','b')", Kind::Text), ("LowCardinality(String)", Kind::Text), ("", Kind::Text), ("uniqueidentifier", Kind::Uuid),
            ("interval", Kind::Other), ("int[]", Kind::Other), ("Array(Int8)", Kind::Other), ("longblob", Kind::Other), ("mediumtext", Kind::Text), ("bit(1)", Kind::Bool), ("bit(4)", Kind::Other), ("point", Kind::Other),
        ] {
            assert_eq!(Kind::of(t), k, "{t}");
        }
    }

    #[test]
    fn literals_are_safe() {
        assert_eq!(literal(Driver::Postgres, Kind::Integer, Some("-5")), "-5");
        assert_eq!(literal(Driver::Postgres, Kind::Integer, Some("1; drop table t")), "'1; drop table t'");
        assert_eq!(literal(Driver::Mysql, Kind::Text, Some("a\\'")), "'a\\\\'''");
        assert_eq!((literal(Driver::Sqlite, Kind::Bool, Some("Yes")), literal(Driver::Postgres, Kind::Bool, Some("0"))), ("1".into(), "false".into()));
        for no in ["", "1-2", "inf", "NaN", "0x10", " 1", "e5", "--1"] {
            assert!(!is_number(no), "{no}");
        }
        assert!(!fits(Kind::Integer, "1.5") && fits(Kind::Decimal, "1.5e3") && !fits(Kind::Bool, "maybe"));
    }

    #[test]
    fn tables() {
        let c = [("id".to_string(), "Int64".to_string(), false), ("a`b".to_string(), "String".to_string(), true)];
        assert_eq!(create_table(Driver::Clickhouse, "t", &c, &["id".into()], &[]), "CREATE TABLE t (\n    `id` Int64,\n    `a``b` Nullable(String)\n) ENGINE = MergeTree ORDER BY (`id`)");
        assert_eq!(create_table(Driver::Sqlite, "t", &c[..1], &["id".into()], &[]), "CREATE TABLE t (\n    \"id\" Int64 NOT NULL,\n    PRIMARY KEY (\"id\")\n)");
    }
}
