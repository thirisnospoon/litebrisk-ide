//! Any database through the system's ODBC: the driver manager is loaded when first needed
//! (`platform::odbc`) and driven through its wide-character API. All `unsafe` calls of ODBC are
//! in this module.
//!
//! What every call relies on:
//! - A handle is only used while its [`Handle`] lives: a statement is dropped before its
//!   connection, a connection before the environment (the order of fields and locals).
//! - One thread works on a connection at a time (`&mut`). Only `SQLCancel` comes from another
//!   thread, which ODBC allows, and [`Running`] makes sure the statement still exists then.
//! - Every buffer is given with its real size, in the unit the function wants, and outlives the
//!   call; bound parameters outlive the execution.
//! - `SQLWCHAR` is UTF-16 on both systems (unixODBC too).

use crate::{Canceller, Column, Connection, Driver, Index, Key, KeyKind, Quote, QueryOutput, Row, Schema, Table, TableDetails, TableKind, Tx};
use platform::odbc::Manager;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

type Raw = *mut c_void;
type Ret = i16;
/// A name argument of a catalog function: text and its length.
type Name = *const u16;

const NTS: i16 = -3;
const NULL_DATA: isize = -1;
const NO_TOTAL: isize = -4;
const SUCCESS: Ret = 0;
const SUCCESS_WITH_INFO: Ret = 1;
const NO_DATA: Ret = 100;

const ENV: i16 = 1;
const DBC: i16 = 2;
const STMT: i16 = 3;

const C_WCHAR: i16 = -8;
const C_BINARY: i16 = -2;
const WVARCHAR: i16 = -9;
const WLONGVARCHAR: i16 = -10;

const ATTR_ODBC_VERSION: i32 = 200;
const ATTR_MAX_ROWS: i32 = 1;
const ATTR_AUTOCOMMIT: i32 = 102;
const ATTR_LOGIN_TIMEOUT: i32 = 103;
const ATTR_CURRENT_CATALOG: i32 = 109;

const INFO_DBMS_NAME: u16 = 17;
const INFO_DBMS_VERSION: u16 = 18;
const INFO_QUOTE: u16 = 29;

/// Seconds a driver may take to connect.
const LOGIN_TIMEOUT: usize = 15;
/// The longest value read whole; longer ones are cut, so a page of them fits in memory.
const MAX_VALUE: usize = 1024 * 1024;
/// What of a binary value is shown.
const MAX_BINARY: usize = 64;
/// UTF-16 units read at once.
const CHUNK: usize = 4096;

/// The functions of the driver manager, by address. In the tests, a driver written in Rust.
macro_rules! api {
    ($($field:ident $symbol:literal ($($arg:ty),*);)*) => {
        #[derive(Clone, Copy)]
        pub(crate) struct Api { $(pub $field: unsafe extern "system" fn($($arg),*) -> Ret,)* }

        impl Api {
            fn load(m: &Manager) -> Result<Api, String> {
                Ok(Api { $($field: {
                    let f = m.symbol($symbol).ok_or_else(|| format!("The ODBC driver manager has no {}", $symbol.to_string_lossy()))?;
                    // SAFETY: the address of the function of this name, whose arguments ODBC 3 defines so.
                    unsafe { std::mem::transmute::<*const c_void, unsafe extern "system" fn($($arg),*) -> Ret>(f) }
                },)* })
            }
        }
    };
}

api! {
    alloc c"SQLAllocHandle" (i16, Raw, *mut Raw);
    free c"SQLFreeHandle" (i16, Raw);
    set_env c"SQLSetEnvAttr" (Raw, i32, Raw, i32);
    set_dbc c"SQLSetConnectAttrW" (Raw, i32, Raw, i32);
    get_dbc c"SQLGetConnectAttrW" (Raw, i32, Raw, i32, *mut i32);
    set_stmt c"SQLSetStmtAttrW" (Raw, i32, Raw, i32);
    connect c"SQLDriverConnectW" (Raw, Raw, *const u16, i16, *mut u16, i16, *mut i16, u16);
    disconnect c"SQLDisconnect" (Raw);
    info c"SQLGetInfoW" (Raw, u16, Raw, i16, *mut i16);
    end_tran c"SQLEndTran" (i16, Raw, i16);
    execute_direct c"SQLExecDirectW" (Raw, *const u16, i32);
    bind c"SQLBindParameter" (Raw, u16, i16, i16, i16, usize, i16, Raw, isize, *mut isize);
    columns_of_result c"SQLNumResultCols" (Raw, *mut i16);
    describe c"SQLDescribeColW" (Raw, u16, *mut u16, i16, *mut i16, *mut i16, *mut usize, *mut i16, *mut i16);
    fetch c"SQLFetch" (Raw);
    get_data c"SQLGetData" (Raw, u16, i16, Raw, isize, *mut isize);
    row_count c"SQLRowCount" (Raw, *mut isize);
    more_results c"SQLMoreResults" (Raw);
    cancel c"SQLCancel" (Raw);
    diagnostic c"SQLGetDiagRecW" (i16, Raw, i16, *mut u16, *mut i32, *mut u16, i16, *mut i16);
    tables c"SQLTablesW" (Raw, Name, i16, Name, i16, Name, i16, Name, i16);
    columns c"SQLColumnsW" (Raw, Name, i16, Name, i16, Name, i16, Name, i16);
    primary_keys c"SQLPrimaryKeysW" (Raw, Name, i16, Name, i16, Name, i16);
    foreign_keys c"SQLForeignKeysW" (Raw, Name, i16, Name, i16, Name, i16, Name, i16, Name, i16, Name, i16);
    statistics c"SQLStatisticsW" (Raw, Name, i16, Name, i16, Name, i16, u16, u16);
    drivers c"SQLDriversW" (Raw, u16, *mut u16, i16, *mut i16, *mut u16, i16, *mut i16);
    data_sources c"SQLDataSourcesW" (Raw, u16, *mut u16, i16, *mut i16, *mut u16, i16, *mut i16);
}

pub(crate) fn system() -> Result<&'static Api, String> {
    static API: OnceLock<Result<Api, String>> = OnceLock::new();
    API.get_or_init(|| Api::load(&Manager::load()?)).as_ref().map_err(Clone::clone)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn ok(r: Ret) -> bool {
    matches!(r, SUCCESS | SUCCESS_WITH_INFO)
}

/// An allocated handle, freed when dropped.
struct Handle {
    api: &'static Api,
    kind: i16,
    raw: Raw,
}

// SAFETY: ODBC handles are not tied to a thread; the types that hold one give it out to one
// thread at a time.
unsafe impl Send for Handle {}

impl Handle {
    fn new(api: &'static Api, kind: i16, parent: Option<&Handle>) -> Result<Handle, String> {
        let mut raw = null_mut();
        // SAFETY: the parent is alive, `raw` receives the handle.
        let r = unsafe { (api.alloc)(kind, parent.map_or(null_mut(), |p| p.raw), &mut raw) };
        if ok(r) {
            Ok(Handle { api, kind, raw })
        } else {
            Err(parent.map_or_else(|| "ODBC cannot be started".into(), Handle::error))
        }
    }

    fn environment(api: &'static Api) -> Result<Handle, String> {
        let env = Handle::new(api, ENV, None)?;
        // SAFETY: an integer attribute, passed in the pointer.
        env.check(unsafe { (api.set_env)(env.raw, ATTR_ODBC_VERSION, 3usize as Raw, 0) })?;
        Ok(env)
    }

    fn check(&self, r: Ret) -> Result<Ret, String> {
        if ok(r) || r == NO_DATA {
            Ok(r)
        } else {
            Err(self.error())
        }
    }

    /// The first diagnostic records of the last call: `[state] message`.
    fn error(&self) -> String {
        let mut out: Vec<String> = Vec::new();
        for n in 1..=4 {
            let (mut state, mut native, mut text, mut len) = ([0u16; 6], 0i32, [0u16; 1024], 0i16);
            // SAFETY: sizes in characters, as the function wants them.
            let r = unsafe { (self.api.diagnostic)(self.kind, self.raw, n, state.as_mut_ptr(), &mut native, text.as_mut_ptr(), text.len() as i16, &mut len) };
            if !ok(r) {
                break;
            }
            let line = format!("[{}] {}", until_nul(&state), strip_origin(&until_nul(&text)));
            if !out.contains(&line) {
                out.push(line);
            }
        }
        if out.is_empty() {
            "The ODBC driver gave no reason".into()
        } else {
            out.join("\n")
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: allocated by `new`, freed once. A connection is disconnected by `Odbc` first.
        unsafe { (self.api.free)(self.kind, self.raw) };
    }
}

fn until_nul(s: &[u16]) -> String {
    String::from_utf16_lossy(&s[..s.iter().position(|&c| c == 0).unwrap_or(s.len())])
}

/// `[Vendor][Driver][Database]message` without where it came from.
fn strip_origin(m: &str) -> &str {
    let mut m = m.trim();
    while let Some((_, rest)) = m.strip_prefix('[').and_then(|r| r.split_once(']')) {
        if rest.trim().is_empty() {
            break;
        }
        m = rest.trim_start();
    }
    m
}

/// The statement being executed, for `SQLCancel` from another thread.
#[derive(Clone)]
struct Running {
    api: &'static Api,
    stmt: Arc<Mutex<Option<usize>>>,
}

impl Running {
    fn cancel(&self) {
        // The lock is held during the call: the statement cannot be freed meanwhile.
        if let Some(s) = *self.stmt.lock().unwrap_or_else(|e| e.into_inner()) {
            // SAFETY: the statement is alive, see `Stmt`.
            unsafe { (self.api.cancel)(s as Raw) };
        }
    }

    fn set(&self, s: Option<usize>) {
        *self.stmt.lock().unwrap_or_else(|e| e.into_inner()) = s;
    }
}

/// A statement; while it lives, a cancel reaches it.
struct Stmt {
    h: Handle,
    running: Running,
}

impl Drop for Stmt {
    fn drop(&mut self) {
        // Before the handle is freed, which happens after this.
        self.running.set(None);
    }
}

struct ColumnInfo {
    name: String,
    sql_type: i16,
}

impl Stmt {
    fn set(&self, attr: i32, value: usize) {
        // SAFETY: an integer attribute. A driver without it fetches more than is shown.
        unsafe { (self.h.api.set_stmt)(self.h.raw, attr, value as Raw, 0) };
    }

    fn execute(&self, sql: &str) -> Result<Ret, String> {
        let sql = wide(sql);
        let len = i32::try_from(sql.len() - 1).map_err(|_| "The statement is too long")?;
        // SAFETY: the text and its length in characters.
        self.h.check(unsafe { (self.h.api.execute_direct)(self.h.raw, sql.as_ptr(), len) })
    }

    fn columns(&self) -> Result<Vec<ColumnInfo>, String> {
        let mut n = 0i16;
        // SAFETY: `n` receives the count.
        self.h.check(unsafe { (self.h.api.columns_of_result)(self.h.raw, &mut n) })?;
        (1..=n.max(0) as u16)
            .map(|i| {
                let (mut name, mut len, mut sql_type, mut size, mut digits, mut nullable) = ([0u16; 256], 0i16, 0i16, 0usize, 0i16, 0i16);
                // SAFETY: the name buffer with its size in characters, and a place for each answer.
                self.h.check(unsafe {
                    (self.h.api.describe)(self.h.raw, i, name.as_mut_ptr(), name.len() as i16, &mut len, &mut sql_type, &mut size, &mut digits, &mut nullable)
                })?;
                Ok(ColumnInfo { name: until_nul(&name), sql_type })
            })
            .collect()
    }

    /// The next row; None after the last.
    fn row(&self, columns: &[ColumnInfo]) -> Result<Option<Row>, String> {
        // SAFETY: an executed statement.
        if self.h.check(unsafe { (self.h.api.fetch)(self.h.raw) })? == NO_DATA {
            return Ok(None);
        }
        // Columns in order: many drivers give each only once, from left to right.
        let row = columns.iter().enumerate().map(|(i, c)| if matches!(c.sql_type, -4..=-2) { self.binary(i as u16 + 1) } else { self.text(i as u16 + 1) });
        row.collect::<Result<Row, String>>().map(Some)
    }

    /// A value as text, piece by piece: its length may be unknown (`SQL_NO_TOTAL`).
    fn text(&self, column: u16) -> Result<Option<String>, String> {
        let mut out: Vec<u16> = Vec::new();
        let mut buf = [0u16; CHUNK];
        loop {
            let mut len = 0isize;
            // SAFETY: the buffer with its size in bytes; the driver ends what it writes with a NUL.
            let r = self.h.check(unsafe {
                (self.h.api.get_data)(self.h.raw, column, C_WCHAR, buf.as_mut_ptr().cast(), std::mem::size_of_val(&buf) as isize, &mut len)
            })?;
            if r == NO_DATA {
                break;
            }
            if len == NULL_DATA {
                return Ok(None);
            }
            // `len` is what was left before this piece, or unknown; a full buffer has a NUL.
            let units = if len == NO_TOTAL || len < 0 { CHUNK - 1 } else { (len as usize / 2).min(CHUNK - 1) };
            let cut = len == NO_TOTAL || len as usize / 2 > CHUNK - 1;
            out.extend_from_slice(if len == NO_TOTAL { &buf[..buf[..units].iter().position(|&c| c == 0).unwrap_or(units)] } else { &buf[..units] });
            if !(cut && r == SUCCESS_WITH_INFO) {
                break;
            }
            if out.len() > MAX_VALUE {
                out.push('…' as u16);
                break;
            }
        }
        Ok(Some(String::from_utf16_lossy(&out)))
    }

    /// `0x…`, the first bytes of a binary value.
    fn binary(&self, column: u16) -> Result<Option<String>, String> {
        let (mut buf, mut len) = ([0u8; MAX_BINARY], 0isize);
        // SAFETY: the buffer with its size in bytes.
        let r = self.h.check(unsafe { (self.h.api.get_data)(self.h.raw, column, C_BINARY, buf.as_mut_ptr().cast(), buf.len() as isize, &mut len) })?;
        if r == NO_DATA {
            return Ok(Some(String::new()));
        }
        if len == NULL_DATA {
            return Ok(None);
        }
        let shown = if len < 0 { MAX_BINARY } else { (len as usize).min(MAX_BINARY) };
        let more = if r == SUCCESS_WITH_INFO { "…" } else { "" };
        Ok(Some(format!("0x{}{more}", buf[..shown].iter().map(|b| format!("{b:02X}")).collect::<String>())))
    }

    fn all_rows(&self) -> Result<Vec<Row>, String> {
        let columns = self.columns()?;
        let mut rows = Vec::new();
        while let Some(r) = self.row(&columns)? {
            rows.push(r);
        }
        Ok(rows)
    }
}

/// A connection through an ODBC driver.
pub struct Odbc {
    driver: Driver,
    /// Dropped (disconnected) before the environment.
    dbc: Handle,
    _env: Handle,
    running: Running,
    /// Name and version of the database.
    product: String,
}

impl Drop for Odbc {
    fn drop(&mut self) {
        // SAFETY: a connected handle without statements; what is open is rolled back first,
        // or a driver may refuse to disconnect.
        unsafe {
            (self.dbc.api.end_tran)(DBC, self.dbc.raw, 1);
            (self.dbc.api.disconnect)(self.dbc.raw);
        }
    }
}

pub fn connect(connection: &str, password: &str) -> Result<Odbc, String> {
    connect_with(system()?, &with_password(connection, password)?, None)
}

/// `driver`: what is known to be behind the connection, else a generic one.
pub(crate) fn connect_with(api: &'static Api, connection: &str, driver: Option<Driver>) -> Result<Odbc, String> {
    let env = Handle::environment(api)?;
    let dbc = Handle::new(api, DBC, Some(&env))?;
    // SAFETY: an integer attribute; a driver that does not have it uses its own time.
    unsafe { (api.set_dbc)(dbc.raw, ATTR_LOGIN_TIMEOUT, LOGIN_TIMEOUT as Raw, 0) };
    let text = wide(connection);
    let len = i16::try_from(text.len() - 1).map_err(|_| "The connection string is too long")?;
    // SAFETY: no window and SQL_DRIVER_NOPROMPT (0): the driver asks nothing. The completed
    // string, which has the password, is not taken.
    dbc.check(unsafe { (api.connect)(dbc.raw, null_mut(), text.as_ptr(), len, null_mut(), 0, null_mut(), 0) })?;
    let running = Running { api, stmt: Arc::default() };
    let mut c = Odbc { driver: Driver::Odbc(Quote::Double), dbc, _env: env, running, product: String::new() };
    c.product = [c.info(INFO_DBMS_NAME), c.info(INFO_DBMS_VERSION)].join(" ").trim().to_string();
    c.driver = driver.unwrap_or_else(|| {
        Driver::Odbc(match c.info(INFO_QUOTE).trim() {
            "`" => Quote::Tick,
            "[" => Quote::Bracket,
            _ => Quote::Double,
        })
    });
    Ok(c)
}

impl Odbc {
    fn info(&self, what: u16) -> String {
        let (mut buf, mut len) = ([0u16; 256], 0i16);
        // SAFETY: the buffer with its size in bytes.
        let r = unsafe { (self.dbc.api.info)(self.dbc.raw, what, buf.as_mut_ptr().cast(), std::mem::size_of_val(&buf) as i16, &mut len) };
        if ok(r) {
            until_nul(&buf)
        } else {
            String::new()
        }
    }

    fn statement(&self) -> Result<Stmt, String> {
        let h = Handle::new(self.dbc.api, STMT, Some(&self.dbc))?;
        self.running.set(Some(h.raw as usize));
        Ok(Stmt { h, running: self.running.clone() })
    }

    /// The database in use; catalog functions answer for all of them otherwise.
    fn catalog(&self) -> Option<Vec<u16>> {
        let (mut buf, mut len) = ([0u16; 256], 0i32);
        // SAFETY: the buffer with its size in bytes.
        let r = unsafe { (self.dbc.api.get_dbc)(self.dbc.raw, ATTR_CURRENT_CATALOG, buf.as_mut_ptr().cast(), std::mem::size_of_val(&buf) as i32, &mut len) };
        let name = until_nul(&buf);
        (ok(r) && !name.is_empty()).then(|| wide(&name))
    }

    /// The rows of a catalog function; one a driver does not have gives none.
    fn catalog_rows(&self, call: impl Fn(&Api, Raw) -> Ret) -> Result<Vec<Row>, String> {
        let s = self.statement()?;
        match s.h.check(call(s.h.api, s.h.raw)) {
            Ok(_) => s.all_rows(),
            // Not implemented, or not by this driver version.
            Err(e) if ["[IM001]", "[HYC00]", "[S1C00]", "[HY000]"].iter().any(|c| e.starts_with(c)) => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    }
}

/// A catalog argument: none is any.
fn name(n: &Option<Vec<u16>>) -> (Name, i16) {
    n.as_ref().map_or((null(), 0), |n| (n.as_ptr(), NTS))
}

fn cell(r: &Row, i: usize) -> String {
    r.get(i).cloned().flatten().unwrap_or_default()
}

/// Schemas nobody keeps tables in.
fn is_system_schema(s: &str) -> bool {
    matches!(s.to_ascii_uppercase().as_str(), "INFORMATION_SCHEMA" | "SYS" | "SYSTEM" | "SYSIBM" | "SYSCAT" | "SYSSTAT" | "SYSTOOLS" | "XDB" | "CTXSYS" | "MDSYS" | "WMSYS")
}

impl Connection for Odbc {
    fn driver(&self) -> Driver {
        self.driver
    }

    fn run(&mut self, sql: &str, limit: usize) -> Result<QueryOutput, String> {
        let t0 = Instant::now();
        let s = self.statement()?;
        // Only for a read: SQL Server applies the limit to the rows a statement changes too.
        if limit != usize::MAX && crate::safe_to_rerun(sql, self.driver) {
            s.set(ATTR_MAX_ROWS, limit.saturating_add(1));
        }
        s.execute(sql)?;
        // A batch may count rows before it returns some: the first result with columns is shown.
        let mut affected = None;
        loop {
            let columns = s.columns()?;
            if !columns.is_empty() {
                let (mut rows, mut truncated, mut size) = (Vec::new(), false, 0);
                while let Some(r) = s.row(&columns)? {
                    size += crate::row_size(&r);
                    if rows.len() == limit || size > crate::MAX_RESULT {
                        truncated = true;
                        break;
                    }
                    rows.push(r);
                }
                let columns = columns.into_iter().map(|c| c.name).collect();
                return Ok(QueryOutput { statement: sql.to_string(), columns, rows, truncated, elapsed: t0.elapsed(), ..Default::default() });
            }
            let mut n = -1isize;
            // SAFETY: an executed statement; `n` receives the count, -1 when unknown.
            if ok(unsafe { (s.h.api.row_count)(s.h.raw, &mut n) }) && n >= 0 {
                affected = Some(affected.unwrap_or(0) + n as u64);
            }
            // SAFETY: as above.
            if s.h.check(unsafe { (s.h.api.more_results)(s.h.raw) })? == NO_DATA {
                return Ok(QueryOutput { statement: sql.to_string(), affected, elapsed: t0.elapsed(), ..Default::default() });
            }
        }
    }

    fn execute_params(&mut self, sql: &str, params: &[Option<String>]) -> Result<u64, String> {
        let mut values: Vec<Vec<u16>> = params.iter().map(|p| p.as_deref().unwrap_or("").encode_utf16().collect()).collect();
        let mut lengths: Vec<isize> = params.iter().zip(&values).map(|(p, v)| if p.is_some() { v.len() as isize * 2 } else { NULL_DATA }).collect();
        // Declared after the values it points to, so dropped before them.
        let s = self.statement()?;
        for (i, (v, len)) in values.iter_mut().zip(&mut lengths).enumerate() {
            let sql_type = if v.len() > 4000 { WLONGVARCHAR } else { WVARCHAR };
            // SAFETY: the value and its length live until the statement is dropped; the database
            // converts the text to the type of the column.
            s.h.check(unsafe {
                (s.h.api.bind)(s.h.raw, i as u16 + 1, 1, C_WCHAR, sql_type, v.len().max(1), 0, v.as_mut_ptr().cast(), v.len() as isize * 2, len)
            })?;
        }
        s.execute(sql)?;
        let mut n = 0isize;
        // SAFETY: an executed statement; `n` receives the count.
        s.h.check(unsafe { (s.h.api.row_count)(s.h.raw, &mut n) })?;
        Ok(n.max(0) as u64)
    }

    fn results(&mut self, sql: &str, keep: usize) -> Result<Vec<Vec<Row>>, String> {
        let s = self.statement()?;
        s.execute(sql)?;
        let mut out = Vec::new();
        loop {
            let columns = s.columns()?;
            if !columns.is_empty() {
                let mut rows = Vec::new();
                // Read to the end, or the results after it do not come.
                while let Some(r) = s.row(&columns)? {
                    if rows.len() < keep {
                        rows.push(r);
                    }
                }
                out.push(rows);
            }
            // SAFETY: an executed statement.
            if s.h.check(unsafe { (s.h.api.more_results)(s.h.raw) })? == NO_DATA {
                return Ok(out);
            }
        }
    }

    fn canceller(&self) -> Canceller {
        let r = self.running.clone();
        Canceller(Arc::new(move || r.cancel()))
    }

    fn server_version(&mut self) -> String {
        if self.product.is_empty() { "ODBC".into() } else { self.product.clone() }
    }

    fn schemas(&mut self) -> Result<Vec<Schema>, String> {
        let catalog = self.catalog();
        let (c, cl) = name(&catalog);
        let (any, types) = (wide("%"), wide("TABLE,VIEW"));
        // SAFETY: zero-terminated names that outlive the calls.
        let tables = self.catalog_rows(|api, s| unsafe { (api.tables)(s, c, cl, null(), 0, any.as_ptr(), NTS, types.as_ptr(), NTS) })?;
        let columns = self.catalog_rows(|api, s| unsafe { (api.columns)(s, c, cl, null(), 0, any.as_ptr(), NTS, any.as_ptr(), NTS) })?;
        let mut schemas: Vec<Schema> = Vec::new();
        for r in &tables {
            let (schema, table) = (cell(r, 1), cell(r, 2));
            if is_system_schema(&schema) || table.is_empty() {
                continue;
            }
            let kind = if cell(r, 3).to_ascii_uppercase().contains("VIEW") { TableKind::View } else { TableKind::Table };
            let i = schemas.iter().position(|s| s.name == schema).unwrap_or_else(|| {
                schemas.push(Schema { name: schema, tables: Vec::new() });
                schemas.len() - 1
            });
            schemas[i].tables.push(Table { name: table, kind, columns: Vec::new() });
        }
        let mut at = std::collections::HashMap::new();
        for (i, s) in schemas.iter().enumerate() {
            for (j, t) in s.tables.iter().enumerate() {
                at.insert((s.name.clone(), t.name.clone()), (i, j));
            }
        }
        for r in &columns {
            let Some(&(i, j)) = at.get(&(cell(r, 1), cell(r, 2))) else { continue };
            schemas[i].tables[j].columns.push(Column {
                name: cell(r, 3),
                type_name: column_type(r),
                nullable: cell(r, 10) != "0",
                primary_key: false,
            });
        }
        Ok(schemas)
    }

    fn details(&mut self, schema: &str, table: &str) -> Result<TableDetails, String> {
        let catalog = self.catalog();
        let (c, cl) = name(&catalog);
        let schema = (!schema.is_empty()).then(|| wide(schema));
        let (s, sl) = name(&schema);
        let table = wide(table);
        let t = table.as_ptr();
        // SAFETY: zero-terminated names that outlive the calls.
        let primary = self.catalog_rows(|api, h| unsafe { (api.primary_keys)(h, c, cl, s, sl, t, NTS) })?;
        let foreign = self.catalog_rows(|api, h| unsafe { (api.foreign_keys)(h, null(), 0, null(), 0, null(), 0, c, cl, s, sl, t, NTS) })?;
        // Every index (1), from the statistics at hand (0).
        let stats = self.catalog_rows(|api, h| unsafe { (api.statistics)(h, c, cl, s, sl, t, NTS, 1, 0) })?;
        let mut d = TableDetails::default();
        let mut primary: Vec<(i32, String, String)> = primary.iter().map(|r| (cell(r, 4).parse().unwrap_or(0), cell(r, 3), cell(r, 5))).collect();
        primary.sort();
        if let Some((_, _, key)) = primary.first() {
            d.keys.push(Key { name: key.clone(), kind: KeyKind::Primary, columns: primary.iter().map(|p| p.1.clone()).collect(), references: None });
        }
        for r in &foreign {
            let (target, column, to, first) = ([cell(r, 1), cell(r, 2)].join("."), cell(r, 7), cell(r, 3), cell(r, 8) == "1");
            let target = target.trim_start_matches('.').to_string();
            match d.keys.last_mut().filter(|k| k.kind == KeyKind::Foreign && !first) {
                Some(Key { columns, references: Some((_, cols)), .. }) => {
                    columns.push(column);
                    cols.push(to);
                }
                _ => d.keys.push(Key { name: cell(r, 11), kind: KeyKind::Foreign, columns: vec![column], references: Some((target, vec![to])) }),
            }
        }
        // Type 0 is a row of statistics about the table itself.
        for r in stats.iter().filter(|r| cell(r, 6) != "0" && !cell(r, 5).is_empty()) {
            match d.indexes.iter_mut().find(|i| i.name == cell(r, 5)) {
                Some(i) => i.columns.push(cell(r, 8)),
                None => d.indexes.push(Index { name: cell(r, 5), columns: vec![cell(r, 8)], unique: cell(r, 3) == "0" }),
            }
        }
        Ok(d)
    }

    fn key_columns(&mut self) -> Result<Vec<Row>, String> {
        // The function wants a table: ask for each, which is why this is not part of `schemas`.
        let tables: Vec<(String, String)> =
            self.schemas()?.into_iter().flat_map(|s| s.tables.into_iter().filter(|t| t.kind == TableKind::Table).map(move |t| (s.name.clone(), t.name))).collect();
        let mut out = Vec::new();
        for (schema, table) in tables {
            for (n, k) in self.details(&schema, &table)?.keys.into_iter().filter(|k| k.kind == KeyKind::Foreign).enumerate() {
                let Some((target, to)) = k.references else { continue };
                let (rs, rt) = target.split_once('.').unwrap_or(("", &target));
                for (c, t) in k.columns.iter().zip(&to) {
                    out.push([&schema, &table, &format!("{n} {}", k.name), c, rs, rt, t].map(|v| Some(v.to_string())).to_vec());
                }
            }
        }
        Ok(out)
    }

    fn transaction(&mut self, step: Tx) -> Result<(), String> {
        let auto = |on: usize| {
            // SAFETY: an integer attribute.
            self.dbc.check(unsafe { (self.dbc.api.set_dbc)(self.dbc.raw, ATTR_AUTOCOMMIT, on as Raw, 0) }).map(drop)
        };
        if step == Tx::Begin {
            return auto(0);
        }
        // SAFETY: a connected handle; 0 commits, 1 rolls back.
        let done = self.dbc.check(unsafe { (self.dbc.api.end_tran)(DBC, self.dbc.raw, i16::from(step == Tx::Rollback)) }).map(drop);
        if done.is_err() && step == Tx::Commit {
            // Still open: the caller rolls back.
            return done;
        }
        done.and(auto(1))
    }
}

/// `varchar(40)`, `decimal(10,2)`, `int` out of a row of SQLColumns.
fn column_type(r: &Row) -> String {
    let (name, size, digits) = (cell(r, 5), cell(r, 6), cell(r, 8));
    let kind: i16 = cell(r, 4).parse().unwrap_or(0);
    match kind {
        _ if name.contains('(') => name,
        2 | 3 if !digits.is_empty() => format!("{name}({size},{digits})"),
        1 | 12 | -8 | -9 | -2 | -3 if !size.is_empty() && size != "0" => format!("{name}({size})"),
        _ => name,
    }
}

type ListFn = unsafe extern "system" fn(Raw, u16, *mut u16, i16, *mut i16, *mut u16, i16, *mut i16) -> Ret;

/// The names an enumeration of the driver manager gives, with what it says about each.
fn list(api: &'static Api, f: impl Fn(&Api) -> ListFn) -> Result<Vec<(String, String)>, String> {
    let env = Handle::environment(api)?;
    let mut out = Vec::new();
    // SQL_FETCH_FIRST, then SQL_FETCH_NEXT.
    let mut direction = 2;
    loop {
        let (mut name, mut about, mut nl, mut al) = ([0u16; 256], [0u16; 1024], 0i16, 0i16);
        // SAFETY: both buffers with their sizes in characters.
        let r = unsafe { f(api)(env.raw, direction, name.as_mut_ptr(), name.len() as i16, &mut nl, about.as_mut_ptr(), about.len() as i16, &mut al) };
        if env.check(r)? == NO_DATA {
            out.sort_by_key(|(n, _): &(String, String)| n.to_lowercase());
            return Ok(out);
        }
        out.push((until_nul(&name), until_nul(&about)));
        direction = 1;
    }
}

/// The ODBC drivers installed here, by name.
pub fn drivers() -> Result<Vec<String>, String> {
    Ok(list(system()?, |a| a.drivers)?.into_iter().map(|d| d.0).collect())
}

/// The system's and the user's data sources: name and driver.
pub fn sources() -> Result<Vec<(String, String)>, String> {
    list(system()?, |a| a.data_sources)
}

/// The `key=value` pairs of a connection string. A value in braces may have `;`, and `}}`.
fn pairs(connection: &str) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    let mut rest = connection;
    while !rest.trim().is_empty() {
        let Some(eq) = rest.find('=').filter(|&eq| !rest[..eq].contains(';')) else {
            // Not a pair: keep it, so nothing the user typed is lost.
            let end = rest.find(';').unwrap_or(rest.len());
            if !rest[..end].trim().is_empty() {
                out.push((rest[..end].trim(), ""));
            }
            rest = rest.get(end + 1..).unwrap_or("");
            continue;
        };
        let value = &rest[eq + 1..];
        let end = if value.trim_start().starts_with('{') {
            let b = value.as_bytes();
            let mut i = value.find('{').unwrap_or(0) + 1;
            while i < b.len() && !(b[i] == b'}' && b.get(i + 1) != Some(&b'}')) {
                i += if b[i] == b'}' { 2 } else { 1 };
            }
            value[i.min(b.len())..].find(';').map_or(b.len(), |n| i + n)
        } else {
            value.find(';').unwrap_or(value.len())
        };
        out.push((rest[..eq].trim(), value[..end].trim()));
        rest = value.get(end + 1..).unwrap_or("");
    }
    out
}

/// A value for a connection string: in braces when it has characters with a meaning.
pub(crate) fn escape(value: &str) -> String {
    if value.is_empty() || value.contains([';', '{', '}', '[', ']', '(', ')', ',', '?', '*', '=', '!', '@']) || value.trim() != value {
        format!("{{{}}}", value.replace('}', "}}"))
    } else {
        value.to_string()
    }
}

fn is_password(key: &str) -> bool {
    key.eq_ignore_ascii_case("pwd") || key.eq_ignore_ascii_case("password")
}

/// The connection string without its password, and the password.
pub fn split_password(connection: &str) -> (String, Option<String>) {
    let pairs = pairs(connection);
    if !pairs.iter().any(|p| is_password(p.0)) {
        return (connection.trim().to_string(), None);
    }
    let password = pairs.iter().find(|p| is_password(p.0)).map(|p| match p.1.strip_prefix('{') {
        Some(v) => v.strip_suffix('}').unwrap_or(v).replace("}}", "}"),
        None => p.1.to_string(),
    });
    let rest = pairs.iter().filter(|p| !is_password(p.0)).map(|(k, v)| if v.is_empty() { k.to_string() } else { format!("{k}={v}") });
    (rest.collect::<Vec<_>>().join(";"), password)
}

fn with_password(connection: &str, password: &str) -> Result<String, String> {
    let c = connection.trim().trim_end_matches(';');
    if c.is_empty() {
        return Err("Enter a connection string, such as DSN=name or Driver={…};Server=…".into());
    }
    // A bare name is a data source.
    let c = if c.contains('=') { c.to_string() } else { format!("DSN={}", escape(c)) };
    Ok(if password.is_empty() { c } else { format!("{c};PWD={}", escape(password)) })
}

/// What to call a data source with this connection string: its DSN, database or server.
pub fn source_name(connection: &str) -> Option<String> {
    let pairs = pairs(connection);
    let get = |keys: &[&str]| pairs.iter().find(|p| keys.iter().any(|k| p.0.eq_ignore_ascii_case(k)) && !p.1.is_empty()).map(|p| p.1.trim_matches(['{', '}']));
    let name = get(&["dsn"]).or_else(|| get(&["database"])).or_else(|| get(&["dbq"]).map(|p| p.rsplit(['/', '\\']).next().unwrap_or(p))).or_else(|| get(&["server"]));
    name.or_else(|| pairs.first().filter(|p| p.1.is_empty()).map(|p| p.0)).map(str::to_string)
}

#[cfg(test)]
#[path = "odbc_tests.rs"]
mod tests;
