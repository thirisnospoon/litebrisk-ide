//! ClickHouse over its HTTP interface, http or https. Every statement is a request of its own
//! in one server session, so `USE` and `SET` hold for the ones after it.

use crate::meta::cell;
use crate::{table_name, Canceller, Connection, DataSource, Driver, Index, QueryOutput, Row, Schema, Ssl, TableDetails};
use http_client::client::{send_with, Cancel, Prepared, Response};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Tab-separated text: values exactly as ClickHouse writes them, NULL apart from any string.
const FORMAT: &str = "TabSeparatedWithNamesAndTypes";
const CONNECT: Duration = Duration::from_secs(10);
/// How long the server may take to begin to answer.
const TIMEOUT: Duration = Duration::from_secs(3600);

const COLUMNS: &str = "\
SELECT c.database, c.table, t.engine, c.name, c.type, startsWith(c.type, 'Nullable('), c.is_in_primary_key
FROM system.columns AS c INNER JOIN system.tables AS t ON t.database = c.database AND t.name = c.table
WHERE c.database NOT IN ('system', 'INFORMATION_SCHEMA', 'information_schema') AND NOT t.is_temporary
ORDER BY c.database, c.table, c.position";
const SCHEMAS: &str = "SELECT name FROM system.databases WHERE name NOT IN ('system', 'INFORMATION_SCHEMA', 'information_schema')";

/// What a cancel needs: how to reach the server, and the query now running.
struct Link {
    url: String,
    headers: Vec<(String, String)>,
    tls: Option<native_tls::TlsConnector>,
    running: Mutex<Option<(String, Cancel)>>,
}

pub struct ClickHouse {
    link: Arc<Link>,
    session: String,
    version: String,
    /// Sent with every statement: 2 lets settings be changed, but not this one.
    read_only: bool,
}

pub fn connect(ds: &DataSource, password: &str, root_cert: Option<&Path>) -> Result<ClickHouse, String> {
    let secure = ds.ssl != Ssl::Disable;
    let host = if ds.host.trim().is_empty() { "localhost" } else { ds.host.trim() };
    let host = if host.contains(':') && !host.starts_with('[') { format!("[{host}]") } else { host.to_string() };
    let port = if ds.port == 0 { Driver::Clickhouse.default_port() } else { ds.port };
    let mut headers = vec![("X-ClickHouse-User".to_string(), ds.user.clone())];
    if !password.is_empty() {
        headers.push(("X-ClickHouse-Key".into(), password.into()));
    }
    if !ds.database.is_empty() {
        headers.push(("X-ClickHouse-Database".into(), ds.database.clone()));
    }
    // A line break in one would start another header.
    if headers.iter().any(|(_, v)| v.contains(|c: char| c.is_control())) {
        return Err("The user, the password and the database cannot have control characters".into());
    }
    let link = Link {
        url: format!("{}://{host}:{port}/", if secure { "https" } else { "http" }),
        headers,
        tls: if secure { Some(crate::net::tls(ds.ssl, root_cert)?) } else { None },
        running: Mutex::new(None),
    };
    let mut c = ClickHouse { link: Arc::new(link), session: crate::new_id(), version: String::new(), read_only: ds.read_only };
    c.version = c.run("SELECT version()", 1)?.rows.first().map(|r| cell(r, 0)).unwrap_or_default();
    Ok(c)
}

impl Link {
    fn request(&self, query: &str, sql: &str, timeout: Duration, cancel: &Cancel) -> Result<Response, String> {
        let req = Prepared {
            method: "POST".into(),
            url: format!("{}?{query}", self.url),
            headers: self.headers.clone(),
            body: sql.as_bytes().to_vec(),
            // The password goes to the server the user named and to no other.
            follow_redirects: false,
            timeout,
            connect_timeout: CONNECT,
        };
        send_with(&req, cancel, self.tls.as_ref())
    }

    fn cancel(&self) {
        let running = self.running.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some((id, cancel)) = running {
            cancel.cancel();
            // Closing the connection stops a read only when it next writes, and never an INSERT.
            // The user may not have the right to: then the server goes on, as with any client.
            let _ = self.request("", &format!("KILL QUERY WHERE query_id = {} ASYNC", lit_ch(&id)), CONNECT, &Cancel::default());
        }
    }
}

/// `sql` with a LIMIT of its own after it. None when it cannot have one: not a read, limited
/// already, with a clause that has to stay last, or a UNION, whose last part alone it would cut.
fn limited(sql: &str, offset: usize, limit: usize) -> Option<String> {
    if limit == usize::MAX || !crate::pg::wrappable(sql, Driver::Clickhouse) {
        return None;
    }
    let code = crate::split::code_only(sql, Driver::Clickhouse).to_ascii_lowercase();
    let last = ["limit", "format", "settings", "outfile", "union", "intersect", "except", "offset", "fetch"];
    if code.split(|c: char| !(c.is_alphanumeric() || c == '_')).any(|w| last.contains(&w)) {
        return None;
    }
    let offset = if offset > 0 { format!(" OFFSET {offset}") } else { String::new() };
    Some(format!("{sql}\nLIMIT {}{offset}", limit.saturating_add(1)))
}

impl ClickHouse {
    fn query(&mut self, sent: &str, sql: &str, limit: usize) -> Result<QueryOutput, String> {
        let t0 = Instant::now();
        let id = crate::new_id();
        let cancel = Cancel::default();
        let set = |v| *self.link.running.lock().unwrap_or_else(|e| e.into_inner()) = v;
        set(Some((id.clone(), cancel.clone())));
        // The answer is held back until it is whole, so an error in the middle is still an error.
        let query = format!("query_id={id}&session_id={}&session_timeout=3600&default_format={FORMAT}&wait_end_of_query=1", self.session);
        let query = if self.read_only { query + "&readonly=2" } else { query };
        let r = self.link.request(&query, sent, TIMEOUT, &cancel);
        set(None);
        if cancel.is_cancelled() {
            // The session stays locked until the server has stopped the query.
            self.session = crate::new_id();
            return Err("Cancelled".into());
        }
        let r = r?;
        let failed = r.status != 200 || r.header("X-ClickHouse-Exception-Code").is_some();
        if failed {
            let text = String::from_utf8_lossy(&r.body[..r.body.len().min(16 * 1024)]).into_owned();
            return Err(error(if text.trim().is_empty() { r.reason.as_str() } else { &text }, r.status, sql));
        }
        let mut o = QueryOutput { statement: sql.to_string(), ..Default::default() };
        if r.header("X-ClickHouse-Format").is_none_or(|f| f == FORMAT) {
            read(&r.body, r.truncated, limit, &mut o);
        } else {
            // The statement names a format: its text, line by line.
            o.columns = vec![r.header("X-ClickHouse-Format").unwrap_or_default().to_string()];
            let text = String::from_utf8_lossy(&r.body);
            o.rows = text.lines().take(limit).map(|l| vec![Some(l.to_string())]).collect();
            o.truncated = r.truncated || text.lines().nth(limit).is_some();
        }
        if o.columns.is_empty() {
            o.affected = r.header("X-ClickHouse-Summary").and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok()).and_then(|v| v["written_rows"].as_str()?.parse().ok());
        }
        o.elapsed = t0.elapsed();
        Ok(o)
    }
}

/// `Code: 62. DB::Exception: Syntax error: failed at position 8 …`, without the server's
/// version, and with the position as the other drivers write it.
fn error(text: &str, status: u16, sql: &str) -> String {
    let text = text.trim();
    if !text.starts_with("Code:") {
        return format!("HTTP {status}: {}", text.lines().next().unwrap_or(text));
    }
    let text = text.rfind(" (version ").map_or(text, |i| &text[..i]);
    // Bytes from the start of the statement, from 1.
    let at = text.split_once("failed at position ").and_then(|(_, r)| r.split(|c: char| !c.is_ascii_digit()).next()?.parse::<usize>().ok());
    match at {
        Some(p) => {
            let position = sql.char_indices().take_while(|(i, _)| i + 1 < p).count() + 1;
            format!("{text}\nPosition: {position}")
        }
        None => text.to_string(),
    }
}

/// Names, types and rows out of the tab-separated text. `cut`: the last line is not whole.
fn read(body: &[u8], cut: bool, limit: usize, o: &mut QueryOutput) {
    let body = if cut { &body[..body.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1)] } else { body };
    let mut lines = body.split_inclusive(|&b| b == b'\n').map(|l| l.strip_suffix(b"\n").unwrap_or(l));
    let Some(names) = lines.next() else { return };
    o.columns = names.split(|&b| b == b'\t').map(|n| unescape(n).unwrap_or_default()).collect();
    lines.next();
    for l in lines {
        if o.rows.len() == limit {
            o.truncated = true;
            return;
        }
        o.rows.push(l.split(|&b| b == b'\t').map(unescape).collect());
    }
    o.truncated = cut;
}

fn unescape(v: &[u8]) -> Option<String> {
    if v == b"\\N" {
        return None;
    }
    let mut out = Vec::with_capacity(v.len());
    let mut i = 0;
    while i < v.len() {
        if v[i] == b'\\' && i + 1 < v.len() {
            i += 1;
            out.push(match v[i] {
                b'n' => b'\n',
                b't' => b'\t',
                b'r' => b'\r',
                b'b' => 8,
                b'f' => 12,
                b'0' => 0,
                c => c,
            });
        } else {
            out.push(v[i]);
        }
        i += 1;
    }
    Some(String::from_utf8_lossy(&out).into_owned())
}

impl Connection for ClickHouse {
    fn driver(&self) -> Driver {
        Driver::Clickhouse
    }

    fn run(&mut self, sql: &str, limit: usize) -> Result<QueryOutput, String> {
        let sent = limited(sql, 0, limit);
        self.query(sent.as_deref().unwrap_or(sql), sql, limit)
    }

    fn page(&mut self, sql: &str, offset: usize, limit: usize) -> Result<QueryOutput, String> {
        if let Some(sent) = limited(sql, offset, limit) {
            return self.query(&sent, sql, limit);
        }
        let mut o = self.query(sql, sql, offset.saturating_add(limit))?;
        o.rows.drain(..offset.min(o.rows.len()));
        Ok(o)
    }

    fn canceller(&self) -> Canceller {
        let link = self.link.clone();
        Canceller::new(move || link.cancel())
    }

    fn server_version(&mut self) -> String {
        format!("ClickHouse {}", self.version).trim().to_string()
    }

    fn schemas(&mut self) -> Result<Vec<Schema>, String> {
        let columns = self.run(COLUMNS, usize::MAX)?.rows;
        Ok(crate::schemas_from(&self.run(SCHEMAS, usize::MAX)?.rows, &columns))
    }

    /// The sorting key and the skipping indexes. A primary key of ClickHouse does not make rows
    /// unique, so it is not shown as a key.
    fn details(&mut self, schema: &str, table: &str) -> Result<TableDetails, String> {
        let (s, t) = (lit_ch(schema), lit_ch(table));
        let key = self.run(&format!("SELECT primary_key FROM system.tables WHERE database = {s} AND name = {t}"), 1)?;
        let index = |name: &str, columns: &str| Index { name: name.into(), columns: crate::meta::list(columns), unique: false };
        let mut indexes: Vec<Index> = key.rows.iter().map(|r| cell(r, 0)).filter(|k| !k.is_empty()).map(|k| index("primary key", &k)).collect();
        let skipping = self.run(&format!("SELECT name, expr FROM system.data_skipping_indices WHERE database = {s} AND table = {t} ORDER BY name"), usize::MAX)?;
        indexes.extend(skipping.rows.iter().map(|r| index(&cell(r, 0), &cell(r, 1))));
        Ok(TableDetails { indexes, ..Default::default() })
    }

    fn ddl(&mut self, schema: &str, table: &str) -> Result<Vec<String>, String> {
        let rows: Vec<Row> = self.run(&format!("SHOW CREATE TABLE {}", table_name(Driver::Clickhouse, schema, table)), usize::MAX)?.rows;
        Ok(rows.iter().map(|r| cell(r, 0)).collect())
    }
}

fn lit_ch(s: &str) -> String {
    crate::sql_literal(Driver::Clickhouse, Some(s))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fakes::{http, Seen};

    fn source(port: u16) -> DataSource {
        let mut ds = DataSource::new(Driver::Clickhouse);
        (ds.host, ds.port, ds.user) = ("127.0.0.1".into(), port, "reader".into());
        ds
    }

    /// Answers as a server does: rows for a read, 500 for an error.
    fn answer(r: &Seen) -> (u16, Vec<(&'static str, String)>, Vec<u8>) {
        let tsv = |b: &str| (200, vec![("X-ClickHouse-Format", FORMAT.to_string())], b.as_bytes().to_vec());
        match r.body.as_str() {
            "SELECT version()\nLIMIT 2" => tsv("version()\nString\n24.8.1\n"),
            q if q.starts_with("SELECT * FROM t\nLIMIT 3") => tsv("a\tb\nInt32\tNullable(String)\n1\t\\N\n2\tx\\ty\\\\Ж\n3\t\\\\N\n"),
            "SELEKT 1" => (400, vec![("X-ClickHouse-Exception-Code", "62".into())], "Code: 62. DB::Exception: Syntax error: failed at position 1 ('SELEKT') (line 1, col 1): SELEKT 1. (SYNTAX_ERROR) (version 24.8.1 (official build))\n".into()),
            "INSERT INTO t VALUES (1)" => (200, vec![("X-ClickHouse-Summary", r#"{"read_rows":"0","written_rows":"1"}"#.into())], Vec::new()),
            "SELECT 1 FORMAT JSON" => (200, vec![("X-ClickHouse-Format", "JSON".into())], b"{\n}\n".to_vec()),
            _ => (404, vec![], b"no such page\n".to_vec()),
        }
    }

    #[test]
    fn talks_http() {
        let (port, seen) = http(answer);
        let mut c = connect(&source(port), "s3cret", None).unwrap();
        assert_eq!(c.server_version(), "ClickHouse 24.8.1");
        let o = c.run("SELECT * FROM t", 2).unwrap();
        assert_eq!(o.columns, ["a", "b"]);
        let s = |v: &str| Some(v.to_string());
        assert_eq!(o.rows, [vec![s("1"), None], vec![s("2"), s("x\ty\\Ж")]]);
        assert!(o.truncated);
        assert_eq!(c.page("SELECT * FROM t", 40, 2).unwrap().rows.len(), 2);
        assert_eq!(c.run("INSERT INTO t VALUES (1)", 2).unwrap().affected, Some(1));
        assert_eq!(c.run("SELECT 1 FORMAT JSON", 10).unwrap().rows.len(), 2);
        let e = c.run("SELEKT 1", 10).unwrap_err();
        assert!(e.starts_with("Code: 62.") && !e.contains("version") && e.ends_with("\nPosition: 1"), "{e}");
        assert_eq!(c.run("OTHER", 10).unwrap_err(), "HTTP 404: no such page");
        let seen = seen.lock().unwrap();
        // The password is in a header, never in the address.
        assert!(seen.iter().all(|r| r.header("x-clickhouse-key") == Some("s3cret") && r.header("x-clickhouse-user") == Some("reader") && !r.target.contains("s3cret")));
        assert!(seen.iter().any(|r| r.body.ends_with("LIMIT 3 OFFSET 40")));
        assert!(seen.iter().all(|r| !r.target.contains("readonly")));
        drop(seen);
        let (port, seen) = http(answer);
        connect(&DataSource { read_only: true, ..source(port) }, "", None).unwrap();
        assert!(seen.lock().unwrap().iter().all(|r| r.target.contains("&readonly=2")));
    }

    #[test]
    fn cancel_closes_and_kills() {
        let (port, seen) = http(|r| {
            if r.body.contains("sleep") {
                std::thread::sleep(Duration::from_secs(3));
            }
            answer(r)
        });
        let mut c = connect(&source(port), "", None).unwrap();
        let k = c.canceller();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            k.cancel();
        });
        let t = Instant::now();
        assert_eq!(c.run("SELECT sleep(3)", 1).unwrap_err(), "Cancelled");
        assert!(t.elapsed() < Duration::from_secs(2));
        for _ in 0..50 {
            if seen.lock().unwrap().iter().any(|r| r.body.starts_with("KILL QUERY WHERE query_id = '")) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("no KILL QUERY");
    }

    #[test]
    fn limits_only_what_can_have_one() {
        let l = |s: &str| limited(s, 0, 10).is_some();
        assert!(l("select 'limit' from t -- union"));
        for no in ["select 1 limit 5", "select 1 format JSON", "select 1 union all select 2", "insert into t select 1", "show tables", "select 1 settings a = 1"] {
            assert!(!l(no), "{no}");
        }
    }

    #[test]
    fn position_counts_characters() {
        let e = error("Code: 62. DB::Exception: Syntax error: failed at position 11 ('x')", 400, "-- Жж\nx x");
        assert_eq!(crate::error_position(&e), Some(9));
    }
}
