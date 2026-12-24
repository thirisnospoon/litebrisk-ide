//! Database access for the Database tool window: data sources, connections, queries and
//! schema introspection. UI-free; every call here blocks, so the app runs them off the UI thread.
//!
//! No JDBC, no JVM: SQLite is bundled, PostgreSQL and MySQL/MariaDB have Rust crates,
//! ClickHouse, Redis and MongoDB are spoken to here, SQL Server and everything else go through
//! the system's ODBC, and DuckDB through the project's Python. [`Driver`] says what each can do.
//! Results come back as text, which is what a grid shows anyway.

mod bson;
mod clickhouse;
mod complete;
#[cfg(test)]
mod complete_tests;
mod config;
mod data;
mod dialect;
mod driver;
mod duck;
mod env;
mod guard;
#[cfg(any(test, feature = "fakes"))]
pub mod fakes;
pub mod import;
pub mod kinds;
#[cfg(test)]
mod live_tests;
pub mod log;
mod meta;
mod mongo;
mod mssql;
mod my;
mod net;
mod odbc;
mod params;
mod pg;
pub mod plan;
mod redis;
pub mod sample;
mod split;
mod sqlite;
pub mod sync;
#[cfg(test)]
mod tests;
mod tokens;

pub use complete::{complete, Catalog, Completion, ForeignKey, Item, ItemKind};
pub use config::{config_dir, load as load_sources, save as save_sources, CONFIG_FILE};
pub use data::{apply_changes, change_sql, sql_literal, table_name, to_csv, to_inserts, to_json, to_tsv, RowChange, Statement};
pub use driver::{Driver, Place, Quote, Spec};
pub use duck::NO_DUCKDB;
pub use guard::{affected, count_affected, changes, changing, counted, Affected, READ_ONLY};
pub use env::{env_id, env_value, find_env_source, EnvSource, ENV_FILES, URL_VARS};
pub use meta::{error_position, foreign_keys, line_col, run_page, table_ddl, table_details, Index, Key, KeyKind, TableDetails, TableView, Trigger};
pub use mongo::{document_command, parse_filter};
pub use mssql::{has_driver as has_mssql_driver, DRIVER_LINK as MSSQL_DRIVER_LINK, NO_DRIVER as NO_MSSQL_DRIVER};
pub use odbc::{drivers as odbc_drivers, sources as odbc_sources};
pub use redis::value_command;
pub use params::{blanks, fill, Blank};
pub use platform::secrets::{forget_password, load_password, store_password};
pub use split::{split_statements, statement_at};
pub use tokens::HOLE;

use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Default page size for result sets.
pub const DEFAULT_LIMIT: usize = 500;

/// TLS mode, libpq semantics: `Prefer` tries TLS and falls back to plain only when the
/// server has no TLS; `Require` insists on TLS but, like libpq's `require`, does not verify
/// the certificate (self-signed dev servers work). `VerifyCa` also checks that the
/// certificate chains to a root Windows trusts; `VerifyFull` checks that and that it is
/// for the host name connected to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Ssl {
    Disable,
    #[default]
    Prefer,
    Require,
    VerifyCa,
    VerifyFull,
}

impl Ssl {
    pub const ALL: [Ssl; 5] = [Ssl::Disable, Ssl::Prefer, Ssl::Require, Ssl::VerifyCa, Ssl::VerifyFull];

    pub fn title(self) -> &'static str {
        match self {
            Ssl::Disable => "disable",
            Ssl::Prefer => "prefer",
            Ssl::Require => "require",
            Ssl::VerifyCa => "verify-ca",
            Ssl::VerifyFull => "verify-full",
        }
    }
    /// The server's certificate must chain to a trusted root.
    pub fn verify_cert(self) -> bool {
        matches!(self, Ssl::VerifyCa | Ssl::VerifyFull)
    }
    /// The certificate must be for the host name.
    pub fn verify_host(self) -> bool {
        self == Ssl::VerifyFull
    }
}

/// A configured connection. Stored in `.litebrisk-ide/dataSources.json` without the password.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DataSource {
    pub id: String,
    pub name: String,
    pub driver: Driver,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub database: String,
    /// The database file of SQLite or DuckDB; relative paths are relative to the project root.
    #[serde(default)]
    pub file: String,
    /// An ODBC connection string (`DSN=…;UID=…`), without the password.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub connection: String,
    /// SQL Server: sign in as the Windows user instead of with a user and a password.
    #[serde(default, rename = "windowsSignIn", skip_serializing_if = "std::ops::Not::not")]
    pub windows_sign_in: bool,
    /// MongoDB: the database the user is defined in; empty for `admin`.
    #[serde(default, rename = "authDatabase", skip_serializing_if = "String::is_empty")]
    pub auth_database: String,
    #[serde(default)]
    pub ssl: Ssl,
    /// The CA certificate(s) the server's certificate is checked against in the verifying
    /// modes (libpq's `sslrootcert`, MySQL's `ssl-ca`), PEM or DER; relative to the project.
    /// Empty: the system's trusted roots.
    #[serde(default, rename = "sslRootCert", skip_serializing_if = "String::is_empty")]
    pub ssl_root_cert: String,
    /// "Save: Forever" (true) or "Never" (false, asked once per session).
    #[serde(default = "yes")]
    pub save_password: bool,
    /// Changes in it are asked about, and its consoles and tables have a red frame. `None`:
    /// nobody has said ([`DataSource::looks_like_production`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub production: Option<bool>,
    /// Nothing that changes data is sent to it.
    #[serde(default, rename = "readOnly", skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
}

fn yes() -> bool {
    true
}

impl DataSource {
    pub fn new(driver: Driver) -> Self {
        let spec = driver.spec();
        Self {
            id: new_id(),
            name: String::new(),
            driver,
            host: "localhost".into(),
            port: spec.port,
            user: spec.user.into(),
            database: spec.database.into(),
            file: String::new(),
            connection: String::new(),
            windows_sign_in: false,
            auth_database: String::new(),
            ssl: spec.ssl.first().copied().unwrap_or_default(),
            ssl_root_cert: String::new(),
            save_password: true,
            production: None,
            read_only: false,
        }
    }

    /// Switch driver, swapping in that driver's defaults for the values that were defaults.
    pub fn set_driver(&mut self, driver: Driver) {
        let (old, new) = (self.driver.spec(), driver.spec());
        if self.port == 0 || self.port == old.port {
            self.port = new.port;
        }
        if self.user.is_empty() || self.user == old.user {
            self.user = new.user.into();
        }
        if self.database.is_empty() || self.database == old.database {
            self.database = new.database.into();
        }
        if new.place == Place::Server && self.host.is_empty() {
            self.host = "localhost".into();
        }
        if !new.ssl.contains(&self.ssl) || old.ssl.first() == Some(&self.ssl) {
            self.ssl = new.ssl.first().copied().unwrap_or_default();
        }
        self.driver = driver;
    }

    /// The name shown in the tree when the user left Name empty: `postgres@localhost`, `app.db`.
    pub fn display_name(&self) -> String {
        if !self.name.trim().is_empty() {
            return self.name.trim().to_string();
        }
        let spec = self.driver.spec();
        match spec.place {
            Place::File => Path::new(&self.file).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| spec.id.into()),
            Place::Connection => odbc::source_name(&self.connection).unwrap_or_else(|| spec.id.into()),
            Place::Server => {
                let db = if self.database.is_empty() { self.user.as_str() } else { self.database.as_str() };
                format!("{db}@{}", if self.host.is_empty() { "localhost" } else { &self.host })
            }
        }
    }

    /// Connection URL without the password, shown under the fields.
    pub fn url(&self) -> String {
        let spec = self.driver.spec();
        let scheme = spec.schemes[0];
        match spec.place {
            Place::File => format!("{scheme}:{}", self.file),
            Place::Connection => self.connection.clone(),
            Place::Server => {
                let user = if self.user.is_empty() || self.windows_sign_in { String::new() } else { format!("{}@", self.user) };
                format!("{scheme}://{user}{}:{}/{}", self.host, self.port, self.database)
            }
        }
    }

    /// Fill fields from a pasted URL (`postgresql://u:p@host:5432/db?sslmode=require`,
    /// `jdbc:mysql://host/db`, `sqlite:path`, `jdbc:sqlserver://h:1433;databaseName=db`).
    /// Returns the password if the URL has one.
    pub fn apply_url(&mut self, url: &str) -> Option<Option<String>> {
        let u = url.trim();
        let u = u.strip_prefix("jdbc:").unwrap_or(u);
        let (full_scheme, rest) = u.split_once(':')?;
        // SQLAlchemy names the driver after a `+`: `postgresql+psycopg2://`.
        let (scheme, variant) = full_scheme.split_once('+').unwrap_or((full_scheme, ""));
        let driver = Driver::of_scheme(scheme)?;
        // The hosts of a `mongodb+srv` address are in DNS records nothing here can read.
        if driver == Driver::MongoDb && !variant.is_empty() {
            return None;
        }
        self.set_driver(driver);
        if driver.spec().place == Place::Connection {
            self.connection = rest.to_string();
            return Some(self.take_connection_password());
        }
        if driver.spec().place == Place::File {
            // `sqlite:///app.db` is relative, `sqlite:////srv/app.db` absolute (SQLAlchemy);
            // `sqlite:app.db` and `sqlite://app.db` as JDBC and others write them.
            let f = rest.strip_prefix("///").or_else(|| rest.strip_prefix("//")).unwrap_or(rest);
            let f = f.split('?').next().unwrap_or(f);
            self.file = f.replace("$PROJECT_DIR$/", "").replace("$PROJECT_DIR$\\", "");
            return Some(None);
        }
        let rest = rest.strip_prefix("//")?;
        // JDBC writes the options of SQL Server after semicolons.
        let (main, query) = rest.split_once(['?', ';']).unwrap_or((rest, ""));
        let (auth, hostpart) = match main.rsplit_once('@') {
            Some((a, h)) => (Some(a), h),
            None => (None, main),
        };
        let (hostport, db) = hostpart.split_once('/').unwrap_or((hostpart, ""));
        // Of a replica set the first host is taken.
        let hostport = hostport.split(',').next().unwrap_or(hostport);
        let (host, port) = match hostport.rsplit_once(':') {
            Some((h, p)) if p.parse::<u16>().is_ok() => (h, p.parse().unwrap()),
            _ => (hostport, driver.default_port()),
        };
        self.host = if host.is_empty() { "localhost".into() } else { host.to_string() };
        self.port = port;
        self.database = percent_decode(db);
        let mut password = None;
        if let Some(a) = auth {
            let (user, pass) = a.split_once(':').unwrap_or((a, ""));
            self.user = percent_decode(user);
            if a.contains(':') {
                password = Some(percent_decode(pass));
            }
        }
        if scheme.eq_ignore_ascii_case("rediss") {
            self.ssl = Ssl::VerifyFull;
        }
        for kv in query.split(['&', ';']) {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            let on = v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("yes") || v == "1";
            match k {
                "databaseName" | "database" => self.database = percent_decode(v),
                "authSource" => self.auth_database = percent_decode(v),
                "integratedSecurity" | "trusted_connection" | "Trusted_Connection" => self.windows_sign_in = on,
                "tls" | "ssl" | "secure" | "encrypt" => {
                    if driver != Driver::Postgres && driver != Driver::Mysql {
                        self.ssl = if on { Ssl::VerifyFull } else { Ssl::Disable };
                    }
                }
                "trustServerCertificate" | "TrustServerCertificate" if on && self.ssl != Ssl::Disable => self.ssl = Ssl::Require,
                "sslmode" | "ssl-mode" => {
                    // libpq's sslmode and MySQL's ssl-mode; the verifying modes stay verifying.
                    self.ssl = match v.to_ascii_lowercase().replace('_', "-").as_str() {
                        "disable" | "disabled" => Ssl::Disable,
                        "require" | "required" => Ssl::Require,
                        "verify-ca" => Ssl::VerifyCa,
                        "verify-full" | "verify-identity" => Ssl::VerifyFull,
                        _ => Ssl::Prefer,
                    }
                }
                "sslrootcert" | "ssl-ca" | "sslca" => self.ssl_root_cert = percent_decode(v),
                "user" => self.user = percent_decode(v),
                "password" => password = Some(percent_decode(v)),
                _ => {}
            }
        }
        Some(password)
    }

    /// Where its password is kept in the secret store. The id comes from the project's
    /// `.litebrisk-ide/dataSources.json`, which anyone with commit access can edit: the key also
    /// holds the driver, user, host, port and SSL mode, so a data source whose server was
    /// changed, or whose TLS was turned down (to read the password off the wire), does not
    /// get the password saved for the old one.
    pub fn secret_key(&self) -> String {
        if self.driver.spec().place == Place::Connection {
            return format!("db:{}|odbc|{}", self.id, self.connection.trim());
        }
        let key = format!("db:{}|{:?}|{}@{}:{}|{:?}", self.id, self.driver, self.user, self.host.trim().to_ascii_lowercase(), self.port, self.ssl);
        // A CA of someone else's choosing verifies their server just as well.
        match self.ssl_root_cert.trim() {
            "" => key,
            ca => format!("{key}|{ca}"),
        }
    }

    /// [`Self::ssl_root_cert`] as a path (relative ones are in the project), when it is set
    /// and the mode checks the certificate.
    pub fn root_cert_path(&self, project_root: &Path) -> Option<std::path::PathBuf> {
        let ca = self.ssl_root_cert.trim();
        (self.ssl.verify_cert() && !ca.is_empty()).then(|| project_root.join(ca))
    }

    /// The password saved for it, if any. One saved before passwords were keyed by the server
    /// too (under the bare id) is moved to [`Self::secret_key`] the first time it is read.
    /// That old entry says nothing about the server it was saved for, so it is trusted once,
    /// as the version that saved it did.
    pub fn saved_password(&self) -> Option<String> {
        self.saved_password_in(load_password, store_password, forget_password)
    }

    fn saved_password_in(
        &self,
        load: impl Fn(&str) -> Option<String>,
        store: impl Fn(&str, &str) -> std::io::Result<()>,
        forget: impl Fn(&str),
    ) -> Option<String> {
        let key = self.secret_key();
        if let Some(p) = load(&key) {
            return Some(p);
        }
        let old = load(&self.id)?;
        // Removed only once it is safe under the new key: a failed save keeps the old one.
        if store(&key, &old).is_ok() {
            forget(&self.id);
        }
        Some(old)
    }

    /// Moves the password out of the connection string, which is saved with the project.
    pub fn take_connection_password(&mut self) -> Option<String> {
        let (rest, password) = odbc::split_password(&self.connection);
        self.connection = rest;
        password
    }

    /// Whether it needs a password at all.
    pub fn has_password(&self) -> bool {
        self.driver.spec().place != Place::File && !self.windows_sign_in
    }

    pub fn file_path(&self, project_root: &Path) -> std::path::PathBuf {
        let p = Path::new(self.file.trim());
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            project_root.join(p)
        }
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Whether `id` can name a folder (consoles and DDL files live in `<config>/consoles/<id>/`):
/// letters, digits, `-` and `_` only.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

/// `id` itself when it is [`valid_id`], else a stable stand-in made from it (the same on
/// every load, so a data source keeps its consoles).
pub fn safe_id(id: &str) -> String {
    if valid_id(id) {
        return id.to_string();
    }
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in id.bytes() {
        h = (h ^ b as u64).wrapping_mul(0x100_0000_01b3);
    }
    format!("x{h:016x}")
}

pub fn new_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let x = t ^ (std::process::id() as u64).rotate_left(32) ^ n.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    format!("{:016x}", x)
}

/// Output of one statement.
#[derive(Clone, Debug, Default)]
pub struct QueryOutput {
    pub statement: String,
    /// Empty for statements that return no rows (DDL, DML).
    pub columns: Vec<String>,
    /// `None` is SQL NULL.
    pub rows: Vec<Vec<Option<String>>>,
    pub affected: Option<u64>,
    /// More rows exist beyond the limit.
    pub truncated: bool,
    /// Rows skipped before the first one here: the page's start (see [`run_page`]).
    pub offset: usize,
    pub elapsed: Duration,
}

impl QueryOutput {
    pub fn has_rows(&self) -> bool {
        !self.columns.is_empty()
    }

    /// Summary for the output pane.
    pub fn summary(&self) -> String {
        let ms = self.elapsed.as_millis();
        if self.has_rows() {
            let n = self.rows.len();
            let more = if self.truncated { "+" } else { "" };
            format!("{n}{more} row{} retrieved starting from {} in {ms} ms", if n == 1 && !self.truncated { "" } else { "s" }, self.offset + 1)
        } else {
            match self.affected {
                Some(n) => format!("{n} row{} affected in {ms} ms", if n == 1 { "" } else { "s" }),
                None => format!("completed in {ms} ms"),
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableKind {
    Table,
    View,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    pub name: String,
    pub type_name: String,
    pub nullable: bool,
    pub primary_key: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    pub name: String,
    pub kind: TableKind,
    pub columns: Vec<Column>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Schema {
    pub name: String,
    pub tables: Vec<Table>,
}

/// Cancels the statement currently running on a connection, from any thread (Ctrl+F2). It is
/// given what tells the work around the statement to end, and calls that first.
#[derive(Clone)]
pub struct Canceller(Arc<CancelFn>);

type CancelFn = dyn Fn(&dyn Fn()) + Send + Sync;

impl Canceller {
    pub fn new(cancel: impl Fn() + Send + Sync + 'static) -> Self {
        Self(Arc::new(move |mark| {
            mark();
            cancel()
        }))
    }

    /// Cancels on both of two different connections.
    pub fn and(self, other: Canceller) -> Canceller {
        // Each is ready before the work is told to end, whichever it is busy with.
        Canceller(Arc::new(move |mark| (self.0)(&|| (other.0)(mark))))
    }

    /// Can wait for the server.
    pub fn cancel(&self) {
        (self.0)(&|| ())
    }

    /// Does not wait, for the UI thread. `mark` is what the work looks at between statements.
    pub fn start(&self, mark: impl Fn() + Send + 'static) {
        let cancel = self.0.clone();
        std::thread::spawn(move || cancel(&mark));
    }
}

/// Servers that take a cancel over another connection stop whatever statement runs when it
/// arrives. The next one, perhaps the ROLLBACK of the cancelled work, has to wait for that.
/// The time until which it waits.
#[derive(Clone, Default)]
pub(crate) struct Gate(Arc<Mutex<Option<Instant>>>);

impl Gate {
    /// Before each statement.
    pub fn pass(&self) {
        let until = self.0.lock().unwrap_or_else(|p| p.into_inner()).take();
        if let Some(left) = until.and_then(|u| u.checked_duration_since(Instant::now())) {
            std::thread::sleep(left);
        }
    }

    /// `send` gives the time the cancel may still need to arrive.
    pub fn canceller(&self, send: impl Fn() -> Duration + Send + Sync + 'static) -> Canceller {
        let gate = self.clone();
        Canceller(Arc::new(move |mark| {
            let mut until = gate.0.lock().unwrap_or_else(|p| p.into_inner());
            // Not before: work that ends itself would go past the gate.
            mark();
            let late = send();
            *until = Some(Instant::now() + late);
        }))
    }
}

/// A step of a transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tx {
    Begin,
    Commit,
    Rollback,
}

/// A row of a result.
pub type Row = Vec<Option<String>>;

/// What one result may take in memory: rows after that are cut, as those over the limit are.
const MAX_RESULT: usize = 256 * 1024 * 1024;

fn row_size(r: &Row) -> usize {
    r.iter().map(|c| std::mem::size_of::<Option<String>>() + c.as_ref().map_or(0, String::len)).sum()
}

/// A Python to run, for DuckDB.
#[derive(Clone, Debug)]
pub struct Python {
    pub exe: std::path::PathBuf,
    pub env: std::collections::HashMap<String, String>,
}

/// A live connection. Calls block; one statement at a time per connection.
pub trait Connection: Send {
    fn driver(&self) -> Driver;
    /// Run one statement and return at most `limit` rows.
    fn run(&mut self, sql: &str, limit: usize) -> Result<QueryOutput, String>;
    /// Run one statement that returns no rows, with bind parameters (placeholders as
    /// [`Statement`] writes them; each value text or NULL). Returns the rows affected.
    fn execute_params(&mut self, _sql: &str, _params: &[Option<String>]) -> Result<u64, String> {
        Err(format!("Rows cannot be edited one by one in {}", self.driver().title()))
    }
    fn canceller(&self) -> Canceller;
    /// e.g. "PostgreSQL 16.2".
    fn server_version(&mut self) -> String;
    /// The schemas with their tables and columns; [`introspect`] puts them in order.
    fn schemas(&mut self) -> Result<Vec<Schema>, String>;
    /// Keys, indexes and triggers of one table.
    fn details(&mut self, _schema: &str, _table: &str) -> Result<TableDetails, String> {
        Ok(TableDetails::default())
    }
    /// Every foreign key, a row per column: schema, table, key, column, target schema, target
    /// table, target column.
    fn key_columns(&mut self) -> Result<Vec<Row>, String> {
        Ok(Vec::new())
    }
    /// The statements that make a table or view, its indexes and triggers.
    fn ddl(&mut self, _schema: &str, _table: &str) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
    fn transaction(&mut self, step: Tx) -> Result<(), String> {
        let sql = match step {
            Tx::Begin if self.driver() == Driver::Mysql => "START TRANSACTION",
            Tx::Begin => "BEGIN",
            Tx::Commit => "COMMIT",
            Tx::Rollback => "ROLLBACK",
        };
        self.run(sql, 0).map(drop)
    }
    /// Every result of a statement that gives several, at most `keep` rows of each.
    fn results(&mut self, sql: &str, keep: usize) -> Result<Vec<Vec<Row>>, String> {
        Ok(vec![self.run(sql, keep)?.rows])
    }
    /// The rows `offset + 1 ..= offset + limit` of a read. Here the statement runs with room for
    /// the rows before them (PostgreSQL and MySQL still cap it on the server), so it needs no
    /// rewriting and works for any read.
    fn page(&mut self, sql: &str, offset: usize, limit: usize) -> Result<QueryOutput, String> {
        let mut o = self.run(sql, offset.saturating_add(limit))?;
        o.rows.drain(..offset.min(o.rows.len()));
        Ok(o)
    }
}

/// Open a connection. `project_root` resolves relative paths; `python` is the project's
/// interpreter, for the driver that needs one. A read-only data source gives one that sends no
/// changes, in a session that takes none where the database has such ([`Spec::read_only`]).
pub fn connect(ds: &DataSource, password: &str, project_root: &Path, python: Option<&Python>) -> Result<Box<dyn Connection>, String> {
    let ca = ds.root_cert_path(project_root);
    let ca = ca.as_deref();
    let c: Box<dyn Connection> = match ds.driver {
        Driver::Sqlite => Box::new(sqlite::connect(&ds.file_path(project_root), ds.read_only)?),
        Driver::Postgres => Box::new(pg::connect(ds, password, ca)?),
        Driver::Mysql => Box::new(my::connect(ds, password, ca.map(Path::to_path_buf))?),
        Driver::SqlServer => Box::new(mssql::connect(ds, password)?),
        Driver::Odbc(_) => Box::new(odbc::connect(&ds.connection, password)?),
        Driver::Clickhouse => Box::new(clickhouse::connect(ds, password, ca)?),
        Driver::DuckDb => Box::new(duck::connect(&ds.file_path(project_root), project_root, python, ds.read_only)?),
        Driver::Redis => Box::new(redis::connect(ds, password, ca)?),
        Driver::MongoDb => Box::new(mongo::connect(ds, password, ca)?),
    };
    Ok(if ds.read_only { Box::new(guard::ReadOnly(c)) } else { c })
}

/// The certificates of a CA file: every `BEGIN CERTIFICATE` block of a PEM file, or one DER
/// certificate.
fn root_certs(path: &Path) -> Result<Vec<native_tls::Certificate>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("Cannot read the CA certificate {}: {e}", path.display()))?;
    let bad = |e: native_tls::Error| format!("{} is not a certificate: {e}", path.display());
    const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
    const END: &str = "-----END CERTIFICATE-----";
    let text = String::from_utf8_lossy(&bytes);
    if !text.contains(BEGIN) {
        return Ok(vec![native_tls::Certificate::from_der(&bytes).map_err(bad)?]);
    }
    let mut certs = Vec::new();
    for block in text.split(BEGIN).skip(1) {
        let body = block.split(END).next().unwrap_or("");
        certs.push(native_tls::Certificate::from_pem(format!("{BEGIN}{body}{END}\n").as_bytes()).map_err(bad)?);
    }
    Ok(certs)
}

/// Run a script: every statement in order, stopping at the first error.
/// Returns the outputs so far and the error, if any.
pub fn execute(conn: &mut dyn Connection, script: &str, limit: usize) -> (Vec<QueryOutput>, Option<String>) {
    let mut out = Vec::new();
    for r in split_statements(script, conn.driver()) {
        let stmt = &script[r];
        let t0 = Instant::now();
        match conn.run(stmt, limit) {
            Ok(mut o) => {
                o.statement = stmt.to_string();
                o.elapsed = t0.elapsed();
                out.push(o);
            }
            // The position in the message counts from the script's start, not the statement's.
            Err(e) => return (out, Some(meta::shift_position(&e, script[..stmt_start(script, stmt)].chars().count()))),
        }
    }
    (out, None)
}

fn stmt_start(script: &str, stmt: &str) -> usize {
    stmt.as_ptr() as usize - script.as_ptr() as usize
}

/// Does running this statement change the schema (so the tree should be refreshed)?
pub fn is_ddl(stmt: &str) -> bool {
    let first = first_keyword(stmt);
    matches!(first.as_str(), "create" | "alter" | "drop" | "rename" | "truncate" | "comment") || (first == "attach" || first == "detach")
}

/// Can this statement run again to show another page, a sort or a filter of its results, or
/// to export them all? Only reads: a plain SELECT / WITH / VALUES / TABLE (see
/// `pg::wrappable`), SHOW, DESCRIBE and EXPLAIN without ANALYZE. An `INSERT … RETURNING`
/// run twice inserts twice, and `nextval()` advances the sequence again.
pub fn safe_to_rerun(stmt: &str, driver: Driver) -> bool {
    match driver {
        Driver::Redis => return redis::only_reads(stmt),
        Driver::MongoDb => return mongo::only_reads(stmt),
        _ => {}
    }
    if guard::runs_comments(stmt, driver) {
        return false;
    }
    let code = split::code_only(stmt, driver).to_ascii_lowercase();
    let words: Vec<&str> = code.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| !w.is_empty()).collect();
    if words.iter().any(|w| matches!(*w, "nextval" | "setval")) || words.windows(3).any(|w| w == ["next", "value", "for"]) {
        return false;
    }
    match first_keyword(stmt).as_str() {
        "show" | "describe" | "desc" => true,
        "explain" => !words.iter().any(|w| matches!(*w, "analyze" | "analyse")),
        _ => pg::wrappable(stmt, driver),
    }
}

/// First keyword of a statement, lowercase, skipping comments and parentheses.
pub fn first_keyword(stmt: &str) -> String {
    let mut s = stmt.trim_start();
    loop {
        if let Some(r) = s.strip_prefix("--") {
            s = r.split_once('\n').map(|x| x.1).unwrap_or("").trim_start();
        } else if let Some(r) = s.strip_prefix("/*") {
            s = r.split_once("*/").map(|x| x.1).unwrap_or("").trim_start();
        } else if let Some(r) = s.strip_prefix('(') {
            s = r.trim_start();
        } else {
            break;
        }
    }
    s.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect::<String>().to_ascii_lowercase()
}

/// Quote an identifier for this driver.
pub fn quote_ident(driver: Driver, name: &str) -> String {
    match driver.quote() {
        Quote::Double => format!("\"{}\"", name.replace('"', "\"\"")),
        // ClickHouse reads a backslash in a name as MySQL does in a string.
        Quote::Tick if driver == Driver::Clickhouse => format!("`{}`", name.replace('\\', "\\\\").replace('`', "``")),
        Quote::Tick => format!("`{}`", name.replace('`', "``")),
        Quote::Bracket => format!("[{}]", name.replace(']', "]]")),
    }
}

/// The query behind "Edit Data" (F4 on a table).
pub fn select_all(driver: Driver, schema: &str, table: &str) -> String {
    format!("SELECT * FROM {}", table_name(driver, schema, table))
}

/// Read the schema tree: schemas, tables/views, columns. Tables first, then views, alphabetical.
pub fn introspect(conn: &mut dyn Connection) -> Result<Vec<Schema>, String> {
    let mut schemas = conn.schemas()?;
    for sc in &mut schemas {
        sc.tables.sort_by_cached_key(|t| (t.kind == TableKind::View, t.name.to_lowercase()));
    }
    schemas.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(schemas)
}

/// The tree out of rows of columns: schema, table, kind (`…VIEW…` for a view), column, type,
/// nullable (`yes`), in the primary key. `names` are the schemas, also those without tables.
fn schemas_from(names: &[Row], columns: &[Row]) -> Vec<Schema> {
    let s = |r: &Row, i: usize| r.get(i).cloned().flatten().unwrap_or_default();
    let yes = |v: &str| matches!(v.to_ascii_lowercase().as_str(), "t" | "true" | "1" | "yes");
    let mut schemas: Vec<Schema> = names.iter().map(|r| Schema { name: s(r, 0), tables: Vec::new() }).collect();
    for r in columns {
        let (sn, tn, tt) = (s(r, 0), s(r, 1), s(r, 2));
        let col = Column { name: s(r, 3), type_name: s(r, 4), nullable: yes(&s(r, 5)), primary_key: yes(&s(r, 6)) };
        let si = schemas.iter().position(|x| x.name == sn).unwrap_or_else(|| {
            schemas.push(Schema { name: sn, tables: Vec::new() });
            schemas.len() - 1
        });
        let tables = &mut schemas[si].tables;
        match tables.last_mut().filter(|t| t.name == tn) {
            Some(t) => t.columns.push(col),
            None => {
                let kind = if tt.to_ascii_uppercase().contains("VIEW") { TableKind::View } else { TableKind::Table };
                tables.push(Table { name: tn, kind, columns: vec![col] });
            }
        }
    }
    schemas
}

/// Connect, read the server version and close: the "Test Connection" button.
pub fn test_connection(ds: &DataSource, password: &str, project_root: &Path, python: Option<&Python>) -> Result<String, String> {
    let t0 = Instant::now();
    let mut c = connect(ds, password, project_root, python)?;
    let v = c.server_version();
    Ok(format!("{v} · {} ms", t0.elapsed().as_millis()))
}
