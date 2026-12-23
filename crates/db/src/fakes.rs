//! Small servers on 127.0.0.1 and a `duckdb` module, for the tests here and the app's smoke
//! (the `fakes` feature): enough of each protocol to see that the drivers speak it.

use crate::bson::{decode, encode, get, Doc, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Calls `serve` in a thread of its own for each connection; returns the port.
fn listen(serve: impl Fn(TcpStream) + Send + Sync + 'static) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").expect("a local port");
    let port = l.local_addr().expect("its address").port();
    let serve = Arc::new(serve);
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let serve = serve.clone();
            std::thread::spawn(move || serve(s));
        }
    });
    port
}

/// A request a fake HTTP server got.
#[derive(Clone, Debug)]
pub struct Seen {
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Seen {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

/// Status, headers and body.
pub type Answer = (u16, Vec<(&'static str, String)>, Vec<u8>);

/// An HTTP server; also returns the requests it got.
pub fn http(answer: impl Fn(&Seen) -> Answer + Send + Sync + 'static) -> (u16, Arc<Mutex<Vec<Seen>>>) {
    let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
    let log = seen.clone();
    let port = listen(move |mut s| {
        let mut r = BufReader::new(s.try_clone().expect("a second handle"));
        let mut line = String::new();
        let _ = r.read_line(&mut line);
        let target = line.split(' ').nth(1).unwrap_or_default().to_string();
        let mut headers = Vec::new();
        loop {
            let mut l = String::new();
            if r.read_line(&mut l).unwrap_or(0) == 0 {
                return;
            }
            match l.trim_end().split_once(": ") {
                Some((k, v)) => headers.push((k.to_string(), v.to_string())),
                None => break,
            }
        }
        let mut q = Seen { target, headers, body: String::new() };
        let mut body = vec![0; q.header("content-length").and_then(|v| v.parse().ok()).unwrap_or(0)];
        if r.read_exact(&mut body).is_err() {
            return;
        }
        q.body = String::from_utf8_lossy(&body).into_owned();
        log.lock().expect("the log").push(q.clone());
        let (status, headers, body) = answer(&q);
        let head: String = headers.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
        let _ = s.write_all(format!("HTTP/1.1 {status} X\r\n{head}Content-Length: {}\r\n\r\n", body.len()).as_bytes()).and_then(|()| s.write_all(&body));
    });
    (port, seen)
}

/// A PostgreSQL where each statement takes `takes` and answers nothing. A cancel gets to it
/// `late` after it was sent and, as in the real one, stops whatever runs then, ROLLBACK too.
#[cfg(test)]
pub fn postgres(takes: Duration, late: Duration) -> u16 {
    #[derive(Default)]
    struct Now {
        busy: bool,
        cancelled: bool,
    }
    fn message(kind: u8, body: &[u8]) -> Vec<u8> {
        [&[kind][..], &(body.len() as u32 + 4).to_be_bytes(), body].concat()
    }
    fn body(s: &mut TcpStream) -> std::io::Result<Vec<u8>> {
        let mut len = [0; 4];
        s.read_exact(&mut len)?;
        let mut body = vec![0; u32::from_be_bytes(len) as usize - 4];
        s.read_exact(&mut body)?;
        Ok(body)
    }
    let now: Arc<Mutex<Now>> = Arc::default();
    listen(move |mut s| {
        let Ok(hello) = body(&mut s) else { return };
        if hello.starts_with(&80877102u32.to_be_bytes()) {
            std::thread::sleep(late);
            let mut n = now.lock().unwrap();
            n.cancelled = n.busy;
            return;
        }
        let ready = |tx: u8| message(b'Z', &[tx]);
        let mut tx = b'I';
        let _ = s.write_all(&[message(b'R', &[0; 4]), message(b'K', &[0, 0, 0, 1, 0, 0, 0, 2]), ready(tx)].concat());
        let mut kind = [0];
        while s.read_exact(&mut kind).is_ok() && kind[0] == b'Q' {
            let Ok(sql) = body(&mut s) else { return };
            let word = String::from_utf8_lossy(&sql).split([' ', '\0']).next().unwrap_or_default().to_string();
            let error = if tx == b'E' && word != "ROLLBACK" {
                Some(("25P02", "current transaction is aborted"))
            } else {
                *now.lock().unwrap() = Now { busy: true, cancelled: false };
                std::thread::sleep(takes);
                let cancelled = std::mem::take(&mut *now.lock().unwrap()).cancelled;
                cancelled.then_some(("57014", "canceling statement due to user request"))
            };
            let answer = match error {
                Some((code, text)) => {
                    tx = if tx == b'I' { b'I' } else { b'E' };
                    message(b'E', format!("SERROR\0C{code}\0M{text}\0\0").as_bytes())
                }
                None => {
                    tx = match word.as_str() {
                        "BEGIN" => b'T',
                        "COMMIT" | "ROLLBACK" => b'I',
                        _ => tx,
                    };
                    message(b'C', format!("{word}\0").as_bytes())
                }
            };
            if s.write_all(&[answer, ready(tx)].concat()).is_err() {
                return;
            }
        }
    })
}

/// A Redis with 1200 `key:N` strings and a hash `user:1` in database 0, one key in 1.
pub fn redis(user: &'static str, password: &'static str) -> u16 {
    let mut keys: BTreeMap<String, String> = (0..1200).map(|i| (format!("key:{i}"), format!("value {i}"))).collect();
    keys.insert("user:1".into(), String::new());
    let keys = Arc::new(Mutex::new(keys));
    listen(move |mut s| {
        let mut r = BufReader::new(s.try_clone().expect("a second handle"));
        let mut signed_in = false;
        loop {
            let mut line = String::new();
            if r.read_line(&mut line).unwrap_or(0) == 0 {
                return;
            }
            let n: usize = line.trim_end().trim_start_matches('*').parse().unwrap_or(0);
            let mut words = Vec::new();
            for _ in 0..n {
                let mut l = String::new();
                let _ = r.read_line(&mut l);
                let mut b = vec![0; l.trim_end().trim_start_matches('$').parse::<usize>().unwrap_or(0) + 2];
                if r.read_exact(&mut b).is_err() {
                    return;
                }
                b.truncate(b.len() - 2);
                words.push(String::from_utf8_lossy(&b).into_owned());
            }
            let w: Vec<&str> = words.iter().map(String::as_str).collect();
            let bulk = |s: &str| format!("${}\r\n{s}\r\n", s.len());
            let array = |v: &[String]| format!("*{}\r\n{}", v.len(), v.concat());
            let mut keys = keys.lock().expect("the keys");
            let command = w.first().map(|c| c.to_uppercase()).unwrap_or_default();
            let hash = [bulk("name"), bulk("Іван"), bulk("age"), bulk("7")];
            let answer = match (command.as_str(), &w[1.min(w.len())..]) {
                ("AUTH", [u, p]) => {
                    signed_in = *u == user && *p == password;
                    if signed_in { "+OK\r\n".into() } else { "-WRONGPASS invalid username-password pair or user is disabled.\r\n".into() }
                }
                _ if !signed_in => "-NOAUTH Authentication required.\r\n".into(),
                ("PING", _) => "+PONG\r\n".into(),
                ("SELECT", _) => "+OK\r\n".into(),
                ("INFO", ["server"]) => bulk("# Server\r\nredis_version:7.2.0\r\n"),
                ("INFO", _) => bulk("# Keyspace\r\ndb0:keys=1201,expires=1,avg_ttl=0\r\ndb1:keys=1,expires=0,avg_ttl=0\r\n"),
                ("SCAN", [cursor, rest @ ..]) => {
                    let pattern = rest.iter().position(|w| *w == "MATCH").map_or("*", |i| rest[i + 1]).trim_end_matches('*');
                    let from: usize = cursor.parse().unwrap_or(0);
                    // 100 a call, each beginning with a key of the call before it.
                    let part: Vec<String> = keys.keys().skip(from.saturating_sub(1)).take(100).filter(|k| k.starts_with(pattern)).map(|k| bulk(k)).collect();
                    let next = if from + 99 >= keys.len() { 0 } else { from + 99 };
                    format!("*2\r\n{}{}", bulk(&next.to_string()), array(&part))
                }
                ("TYPE", [k]) => if *k == "user:1" { "+hash\r\n" } else if keys.contains_key(*k) { "+string\r\n" } else { "+none\r\n" }.into(),
                ("PTTL", [k]) => if *k == "user:1" { ":59500\r\n" } else { ":-1\r\n" }.into(),
                ("STRLEN", [k]) => format!(":{}\r\n", keys.get(*k).map_or(0, String::len)),
                ("HLEN", _) => ":2\r\n".into(),
                ("HSCAN", _) => format!("*2\r\n{}{}", bulk("0"), array(&hash)),
                ("GET", [k]) | ("GETRANGE", [k, ..]) => keys.get(*k).map_or("$-1\r\n".into(), |v| bulk(v)),
                ("SET", [k, v]) => {
                    keys.insert(k.to_string(), v.to_string());
                    "+OK\r\n".into()
                }
                ("DEL", [k]) => format!(":{}\r\n", u8::from(keys.remove(*k).is_some())),
                ("BLPOP", _) => {
                    drop(keys);
                    std::thread::sleep(Duration::from_secs(20));
                    return;
                }
                _ => format!("-ERR unknown command '{command}'\r\n"),
            };
            if s.write_all(answer.as_bytes()).is_err() {
                return;
            }
        }
    })
}

fn doc(items: &[(&str, Value)]) -> Doc {
    items.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
}

/// A MongoDB with 250 documents in `shop.orders`: enough for a second batch.
pub fn mongo(user: &'static str, password: &'static str) -> u16 {
    let orders: Vec<Value> = (0..250)
        .map(|i| Value::Doc(doc(&[("_id", Value::ObjectId([i as u8; 12])), ("total", Value::Int32(i)), ("note", Value::String(format!("замовлення {i}")))])))
        .collect();
    let orders = Arc::new(Mutex::new(orders));
    listen(move |mut s| {
        let mut first = String::new();
        let mut signature = String::new();
        let mut signed_in = false;
        let mut left: Vec<Value> = Vec::new();
        loop {
            let mut head = [0u8; 16];
            if s.read_exact(&mut head).is_err() {
                return;
            }
            let len = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
            let mut body = vec![0; len - 16];
            if s.read_exact(&mut body).is_err() {
                return;
            }
            let Some((c, _)) = decode(&body[5..]) else { return };
            let ok = |mut d: Doc| {
                d.push(("ok".into(), Value::Double(1.0)));
                d
            };
            let failed = |m: &str, name: &str| doc(&[("ok", Value::Double(0.0)), ("errmsg", m.into()), ("codeName", name.into())]);
            let payload = match get(&c, "payload") {
                Some(Value::Binary(_, b)) => String::from_utf8_lossy(b).into_owned(),
                _ => String::new(),
            };
            let cursor = |id: i64, batch: &str, items: Vec<Value>| {
                doc(&[("cursor", Value::Doc(doc(&[("id", Value::Int64(id)), ("ns", "shop.orders".into()), (batch, Value::Array(items))])))])
            };
            let int = |k: &str| get(&c, k).and_then(Value::int).unwrap_or(0) as usize;
            let mut orders = orders.lock().expect("the documents");
            let command = c.first().map(|(k, _)| k.as_str()).unwrap_or_default();
            let sasl = |payload: String, done: bool| ok(doc(&[("conversationId", Value::Int32(1)), ("done", Value::Bool(done)), ("payload", Value::Binary(0, payload.into_bytes()))]));
            let answer = match command {
                "hello" => ok(doc(&[("maxWireVersion", Value::Int32(21))])),
                "saslStart" => {
                    let bare = payload.trim_start_matches("n,,").to_string();
                    let nonce = bare.rsplit_once("r=").map(|x| x.1).unwrap_or_default();
                    let server = format!("r={nonce}srv,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096");
                    let known = bare.starts_with(&format!("n={user},"));
                    if let Some((proof, sign)) = crate::mongo::scram_proof(password, &bare, &server).filter(|_| known) {
                        (first, signature) = (proof, crate::mongo::base64(&sign));
                    }
                    sasl(server, false)
                }
                "saslContinue" if payload == first => {
                    signed_in = true;
                    sasl(format!("v={signature}"), true)
                }
                "saslContinue" => failed("Authentication failed.", "AuthenticationFailed"),
                _ if !signed_in => failed("command requires authentication", "Unauthorized"),
                "ping" => ok(Vec::new()),
                "buildInfo" => ok(doc(&[("version", "7.0.0".into())])),
                "listDatabases" => ok(doc(&[("databases", Value::Array(["admin", "shop"].map(|n| Value::Doc(doc(&[("name", n.into())]))).to_vec()))])),
                "listCollections" => ok(cursor(0, "firstBatch", vec![Value::Doc(doc(&[("name", "orders".into()), ("type", "collection".into())]))])),
                "listIndexes" => ok(cursor(0, "firstBatch", vec![Value::Doc(doc(&[("name", "_id_".into()), ("key", Value::Doc(doc(&[("_id", Value::Int32(1))])))]))])),
                "find" => {
                    let id = get(&c, "filter").and_then(Value::doc).and_then(|f| get(f, "_id")).cloned();
                    let found = orders.iter().filter(|d| id.is_none() || d.doc().and_then(|d| get(d, "_id")) == id.as_ref()).skip(int("skip")).take(int("limit"));
                    left = found.cloned().collect();
                    let rest = left.split_off(left.len().min(101));
                    let batch = std::mem::replace(&mut left, rest);
                    ok(cursor(i64::from(!left.is_empty()) * 77, "firstBatch", batch))
                }
                "getMore" => ok(cursor(0, "nextBatch", std::mem::take(&mut left))),
                "killCursors" => ok(Vec::new()),
                "count" => ok(doc(&[("n", Value::Int32(orders.len() as i32))])),
                "insert" => {
                    let new = if let Some(Value::Array(a)) = get(&c, "documents") { a.clone() } else { Vec::new() };
                    orders.extend(new.iter().cloned());
                    ok(doc(&[("n", Value::Int32(new.len() as i32))]))
                }
                other => failed(&format!("no such command: '{other}'"), "CommandNotFound"),
            };
            let body = encode(&answer);
            let mut m = Vec::new();
            for n in [body.len() as u32 + 21, 1, u32::from_le_bytes([head[4], head[5], head[6], head[7]]), 2013, 0] {
                m.extend(n.to_le_bytes());
            }
            m.push(0);
            m.extend(body);
            if s.write_all(&m).is_err() {
                return;
            }
        }
    })
}

/// A `duckdb` module over sqlite3, for a machine without the real one.
pub const DUCKDB: &str = r#"
import sqlite3
__version__ = "0-fake"
class Connection:
    def __init__(self, path, read_only):
        self.db = sqlite3.connect(path, isolation_level=None, check_same_thread=False)
        self.db.execute("pragma query_only = " + str(int(read_only)))
    def execute(self, sql, params=()):
        # What the driver reads its tree from: nothing there.
        if "information_schema" in sql or "duckdb_" in sql:
            sql, params = "select null where false", ()
        try:
            c = self.db.execute(sql, params)
        except sqlite3.OperationalError as e:
            raise Exception("INTERRUPT Error: Interrupted!" if "interrupted" in str(e) else "Parser Error: " + str(e))
        if c.description or c.rowcount < 0:
            return c
        return Count(c.rowcount)
    def interrupt(self):
        self.db.interrupt()
    def close(self):
        self.db.close()
class Count:
    description = [("Count",)]
    def __init__(self, n):
        self.rows = [(n,)]
    def fetchmany(self, n):
        rows, self.rows = self.rows, []
        return rows
def connect(path, read_only=False):
    return Connection(path, read_only)
"#;

/// A Python of this machine that runs, for the tests that need one.
pub fn python() -> Option<std::path::PathBuf> {
    let runs = |exe: &std::path::PathBuf| platform::process::command(exe).arg("--version").output().is_ok_and(|o| o.status.success());
    ["python", "python3"].into_iter().filter_map(platform::process::on_path).find(runs)
}
