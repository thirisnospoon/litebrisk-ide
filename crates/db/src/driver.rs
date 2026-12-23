//! The databases, and what each can do. [`Spec`] is the one place that says it: a feature a
//! database has no use for is off there, and the rest of the code asks instead of matching.

use crate::Ssl;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Driver {
    Postgres,
    Mysql,
    Sqlite,
    SqlServer,
    Clickhouse,
    DuckDb,
    Redis,
    MongoDb,
    /// Any other database, through the system's ODBC. How it quotes names is known once
    /// connected; until then [`Quote::Double`], the standard's.
    Odbc(Quote),
}

/// The marks around a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quote {
    /// `"name"`.
    Double,
    /// `` `name` ``.
    Tick,
    /// `[name]`.
    Bracket,
}

/// How a data source says where its database is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// A host, a port and a user.
    Server,
    /// A file, relative to the project.
    File,
    /// An ODBC connection string.
    Connection,
}

pub struct Spec {
    /// The name in dataSources.json.
    pub id: &'static str,
    pub title: &'static str,
    /// Two letters for the tree.
    pub badge: &'static str,
    /// The schemes of its URLs; the first is the one written.
    pub schemes: &'static [&'static str],
    pub place: Place,
    pub port: u16,
    pub user: &'static str,
    pub database: &'static str,
    /// The TLS modes it can be connected with; the first is the default.
    pub ssl: &'static [Ssl],
    quote: Quote,
    /// Speaks SQL. The others have commands of their own, tables that are not tables, and none
    /// of what is below.
    pub sql: bool,
    /// Tables can refer to each other.
    pub foreign_keys: bool,
    /// Can say how a table was created.
    pub ddl: bool,
    /// Rows of a table with a primary key can be changed one by one.
    pub edit: bool,
    pub transactions: bool,
    /// Part of a transaction can be undone after an error in it.
    pub savepoints: bool,
    /// Explains how it would run a statement.
    pub plan: bool,
    /// Can also run the statement and say what it took.
    pub analyze: bool,
    /// How many rows one INSERT may have.
    pub insert_rows: usize,
    /// Its libraries, or an interpreter of the project, are loaded to connect: only in a
    /// trusted project.
    pub local_code: bool,
    /// Its session can be told to refuse every change.
    pub read_only: bool,
}

const SQL: Spec = Spec {
    id: "",
    title: "",
    badge: "",
    schemes: &[],
    place: Place::Server,
    port: 0,
    user: "",
    database: "",
    ssl: &[Ssl::Prefer, Ssl::Disable, Ssl::Require, Ssl::VerifyCa, Ssl::VerifyFull],
    quote: Quote::Double,
    sql: true,
    foreign_keys: true,
    ddl: true,
    edit: true,
    transactions: true,
    savepoints: true,
    plan: true,
    analyze: true,
    insert_rows: 500,
    local_code: false,
    read_only: true,
};

/// TLS is on another port than plain connections, so there is nothing to prefer.
const TLS_OR_NOT: &[Ssl] = &[Ssl::Disable, Ssl::Require, Ssl::VerifyCa, Ssl::VerifyFull];

const POSTGRES: Spec =
    Spec { id: "postgres", title: "PostgreSQL", badge: "Pg", schemes: &["postgresql", "postgres"], port: 5432, user: "postgres", database: "postgres", ..SQL };
const MYSQL: Spec = Spec { id: "mysql", title: "MySQL", badge: "My", schemes: &["mysql", "mariadb"], port: 3306, user: "root", quote: Quote::Tick, ..SQL };
const SQLITE: Spec = Spec { id: "sqlite", title: "SQLite", badge: "Lt", schemes: &["sqlite", "sqlite3"], place: Place::File, ssl: &[], analyze: false, ..SQL };
const SQL_SERVER: Spec = Spec {
    id: "sqlserver",
    title: "SQL Server",
    badge: "MS",
    schemes: &["sqlserver", "mssql"],
    port: 1433,
    user: "sa",
    database: "master",
    ssl: &[Ssl::Require, Ssl::Disable, Ssl::VerifyFull],
    quote: Quote::Bracket,
    // A value it cannot convert ends the whole transaction, whatever was saved in it.
    savepoints: false,
    local_code: true,
    read_only: false,
    ..SQL
};
const CLICKHOUSE: Spec = Spec {
    id: "clickhouse",
    title: "ClickHouse",
    badge: "Ch",
    schemes: &["clickhouse", "ch"],
    port: 8123,
    user: "default",
    database: "default",
    ssl: TLS_OR_NOT,
    quote: Quote::Tick,
    foreign_keys: false,
    edit: false,
    transactions: false,
    savepoints: false,
    analyze: false,
    insert_rows: 5000,
    ..SQL
};
const DUCKDB: Spec =
    Spec { id: "duckdb", title: "DuckDB", badge: "Dk", schemes: &["duckdb"], place: Place::File, ssl: &[], savepoints: false, local_code: true, ..SQL };
const ODBC: Spec = Spec {
    id: "odbc",
    title: "ODBC",
    badge: "Od",
    schemes: &["odbc"],
    place: Place::Connection,
    ssl: &[],
    ddl: false,
    savepoints: false,
    plan: false,
    analyze: false,
    insert_rows: 1,
    local_code: true,
    read_only: false,
    ..SQL
};
const COMMANDS: Spec =
    Spec { sql: false, foreign_keys: false, ddl: false, edit: false, transactions: false, savepoints: false, plan: false, analyze: false, read_only: false, ssl: TLS_OR_NOT, ..SQL };
const REDIS: Spec = Spec { id: "redis", title: "Redis", badge: "Re", schemes: &["redis", "rediss"], port: 6379, database: "0", ..COMMANDS };
const MONGODB: Spec = Spec { id: "mongodb", title: "MongoDB", badge: "Mo", schemes: &["mongodb"], port: 27017, ..COMMANDS };

impl Driver {
    pub const ALL: [Driver; 9] = [
        Driver::Postgres,
        Driver::Mysql,
        Driver::Sqlite,
        Driver::SqlServer,
        Driver::Clickhouse,
        Driver::DuckDb,
        Driver::Redis,
        Driver::MongoDb,
        Driver::Odbc(Quote::Double),
    ];

    pub fn spec(self) -> &'static Spec {
        match self {
            Driver::Postgres => &POSTGRES,
            Driver::Mysql => &MYSQL,
            Driver::Sqlite => &SQLITE,
            Driver::SqlServer => &SQL_SERVER,
            Driver::Clickhouse => &CLICKHOUSE,
            Driver::DuckDb => &DUCKDB,
            Driver::Redis => &REDIS,
            Driver::MongoDb => &MONGODB,
            Driver::Odbc(_) => &ODBC,
        }
    }

    pub fn title(self) -> &'static str {
        self.spec().title
    }

    pub fn default_port(self) -> u16 {
        self.spec().port
    }

    pub fn quote(self) -> Quote {
        match self {
            Driver::Odbc(q) => q,
            d => d.spec().quote,
        }
    }

    /// The driver a URL scheme is for.
    pub fn of_scheme(scheme: &str) -> Option<Driver> {
        Driver::ALL.into_iter().find(|d| d.spec().schemes.iter().any(|s| s.eq_ignore_ascii_case(scheme)))
    }
}

impl Serialize for Driver {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.spec().id)
    }
}

impl<'de> Deserialize<'de> for Driver {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let id = String::deserialize(d)?;
        Driver::ALL.into_iter().find(|d| d.spec().id == id).ok_or_else(|| serde::de::Error::custom(format!("unknown database driver '{id}'")))
    }
}
