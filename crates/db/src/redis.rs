//! Redis: its protocol (RESP2), the commands a console sends, and the browsing of keys, which
//! goes by `SCAN` a page at a time and never by `KEYS`.
//!
//! Two commands are the IDE's own: `@keys DB [PATTERN]` lists keys with type, time to live and
//! size, `@value DB KEY` the content of one, whatever its type.

use crate::net::Wire;
use crate::{Canceller, Connection, DataSource, Driver, QueryOutput, Row, Schema, Table, TableKind};
use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

/// The one "table" of a database.
pub const KEYS_TABLE: &str = "keys";
/// How many keys the server looks at in one SCAN: enough to be quick, few enough not to hold
/// up its other clients.
const SCAN: &str = "500";
/// What of a string value is read.
const MAX_STRING: usize = 1024 * 1024;
/// How deep a reply may nest.
const MAX_DEPTH: usize = 32;

#[derive(Clone, Debug, PartialEq)]
enum Reply {
    Text(Vec<u8>),
    Int(i64),
    Null,
    Array(Vec<Reply>),
    Error(String),
}

/// A listing that goes on from page to page: SCAN gives a cursor, not positions.
struct Listing {
    of: String,
    cursor: Vec<u8>,
    rows: Vec<Row>,
    seen: HashSet<String>,
    size: usize,
    done: bool,
}

pub struct Redis {
    ds: DataSource,
    password: String,
    root_cert: Option<PathBuf>,
    /// None after a cancel or a broken connection: the next command connects again.
    wire: Option<BufReader<Wire>>,
    cancel: Arc<AtomicBool>,
    db: String,
    listing: Option<Listing>,
}

pub fn connect(ds: &DataSource, password: &str, root_cert: Option<&Path>) -> Result<Redis, String> {
    let db = if ds.database.trim().is_empty() { "0" } else { ds.database.trim() };
    let mut c = Redis {
        ds: ds.clone(),
        password: password.to_string(),
        root_cert: root_cert.map(Path::to_path_buf),
        wire: None,
        cancel: Arc::default(),
        db: db.to_string(),
        listing: None,
    };
    c.command(&["PING"])?;
    Ok(c)
}

/// The words of a command line, as redis-cli reads them: `"…"` with `\n`, `\xFF` and the like,
/// `'…'` as it stands.
fn words(line: &str) -> Result<Vec<Vec<u8>>, String> {
    let b = line.trim().as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        if b[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let mut w = Vec::new();
        while i < b.len() && !b[i].is_ascii_whitespace() {
            let q = b[i];
            if q != b'"' && q != b'\'' {
                w.push(q);
                i += 1;
                continue;
            }
            i += 1;
            loop {
                match b.get(i) {
                    None => return Err("A quote is not closed".into()),
                    Some(&c) if c == q => break,
                    Some(b'\\') if q == b'\'' && b.get(i + 1) == Some(&b'\'') => {
                        w.push(b'\'');
                        i += 2;
                    }
                    Some(b'\\') if q == b'"' && i + 1 < b.len() => {
                        let hex = b.get(i + 2..i + 4).filter(|_| b[i + 1] == b'x').and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok());
                        w.push(hex.unwrap_or(match b[i + 1] {
                            b'n' => b'\n',
                            b'r' => b'\r',
                            b't' => b'\t',
                            b'a' => 7,
                            b'b' => 8,
                            c => c,
                        }));
                        i += if hex.is_some() { 4 } else { 2 };
                    }
                    Some(&c) => {
                        w.push(c);
                        i += 1;
                    }
                }
            }
            i += 1;
        }
        out.push(w);
    }
    Ok(out)
}

/// A word for a command line that [`words`] reads back.
pub fn quoted(word: &str) -> String {
    format!("\"{}\"", word.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\r', "\\r").replace('\t', "\\t"))
}

/// Bytes as text; those that are not UTF-8 as redis-cli shows them, so they can be typed back.
fn shown(b: &[u8]) -> String {
    match std::str::from_utf8(b) {
        Ok(s) => s.to_string(),
        Err(_) => {
            let body: String = b.iter().map(|&c| if matches!(c, b' '..=b'~') && c != b'"' && c != b'\\' { (c as char).to_string() } else { format!("\\x{c:02x}") }).collect();
            format!("\"{body}\"")
        }
    }
}

/// The command that shows the content of the key in a cell of the list of keys.
pub fn value_command(db: &str, key: &str) -> String {
    let typed = key.len() > 1 && key.starts_with('"') && key.ends_with('"') && key.contains("\\x");
    format!("@value {} {}", quoted(db), if typed { key.to_string() } else { quoted(key) })
}

const READS: &str = "@keys @value ping echo get mget getrange strlen exists type ttl pttl expiretime pexpiretime object memory scan keys randomkey dbsize info time \
hget hmget hgetall hkeys hvals hlen hexists hscan hstrlen hrandfield lrange llen lindex lpos smembers sismember smismember scard sscan srandmember sinter sunion sdiff sintercard \
zrange zrangebyscore zrangebylex zrevrange zrevrangebyscore zrevrangebylex zscore zmscore zcard zcount zlexcount zrank zrevrank zscan zinter zunion zdiff zintercard zrandmember \
xrange xrevrange xlen xinfo xpending getbit bitcount bitpos bitfield_ro geodist geohash geopos geosearch pfcount command select lolwut touch dump lcs \
json.get json.mget json.type json.objkeys json.objlen json.arrlen json.strlen ft.search ft.info ft._list ft.aggregate ts.get ts.range ts.info";

/// Whether a command only reads. An unknown one counts as one that changes something.
pub fn only_reads(line: &str) -> bool {
    let words: Vec<String> = line.split_whitespace().take(2).map(str::to_ascii_lowercase).collect();
    match words.first().map(String::as_str) {
        None => true,
        Some("config" | "client" | "slowlog" | "acl" | "cluster" | "latency") => {
            matches!(words.get(1).map(String::as_str), Some("get" | "list" | "info" | "id" | "getname" | "whoami" | "cat" | "slots" | "nodes" | "latest" | "history"))
        }
        // Counts of a cardinality are cached in the key.
        Some("pfcount") => false,
        Some(w) => READS.split_whitespace().any(|r| r == w),
    }
}

/// The keys that `DEL` and `UNLINK` find, or all of a database.
pub fn affected(line: &str) -> Option<crate::Affected> {
    let line = line.trim();
    let (command, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    Some(crate::Affected::Count(match command.to_ascii_lowercase().as_str() {
        "del" | "unlink" if !rest.trim().is_empty() => format!("EXISTS {rest}"),
        "flushdb" => "DBSIZE".into(),
        _ => return None,
    }))
}

impl Redis {
    fn open(&mut self) -> Result<(), String> {
        self.cancel.store(false, Ordering::Relaxed);
        self.listing = None;
        self.wire = Some(crate::net::connect(&self.ds, self.root_cert.as_deref(), self.cancel.clone())?);
        let ok = |r: Reply| if let Reply::Error(e) = r { Err(e) } else { Ok(()) };
        let sign_in = if self.password.is_empty() {
            Ok(())
        } else if self.ds.user.is_empty() {
            self.exchange(&[vec![b"AUTH".to_vec(), self.password.clone().into_bytes()]]).and_then(|mut r| ok(r.remove(0)))
        } else {
            self.exchange(&[vec![b"AUTH".to_vec(), self.ds.user.clone().into_bytes(), self.password.clone().into_bytes()]]).and_then(|mut r| ok(r.remove(0)))
        };
        let db = self.db.clone().into_bytes();
        let ready = sign_in.and_then(|()| self.exchange(&[vec![b"SELECT".to_vec(), db]])).and_then(|mut r| ok(r.remove(0)));
        if ready.is_err() {
            self.wire = None;
        }
        ready
    }

    /// Sends the commands together and reads the answer to each.
    fn exchange(&mut self, commands: &[Vec<Vec<u8>>]) -> Result<Vec<Reply>, String> {
        let wire = self.wire.as_mut().ok_or("Not connected")?;
        let mut out = Vec::new();
        for c in commands {
            out.extend(format!("*{}\r\n", c.len()).bytes());
            for w in c {
                out.extend(format!("${}\r\n", w.len()).bytes());
                out.extend(w);
                out.extend(b"\r\n");
            }
        }
        let mut budget = crate::MAX_RESULT;
        let sent = wire.get_mut().write_all(&out).and_then(|()| wire.get_mut().flush()).map_err(|e| e.to_string());
        let r = sent.and_then(|()| commands.iter().map(|_| read(wire, &mut budget, 0)).collect::<Result<Vec<_>, _>>());
        if r.is_err() {
            // What comes next would be the answer to something else.
            self.wire = None;
        }
        r
    }

    fn many(&mut self, commands: &[Vec<Vec<u8>>]) -> Result<Vec<Reply>, String> {
        if self.wire.is_none() || self.cancel.load(Ordering::Relaxed) {
            self.open()?;
        }
        self.exchange(commands)
    }

    fn command(&mut self, words: &[&str]) -> Result<Reply, String> {
        self.send(words.iter().map(|w| w.as_bytes().to_vec()).collect())
    }

    fn send(&mut self, words: Vec<Vec<u8>>) -> Result<Reply, String> {
        match self.many(&[words])?.remove(0) {
            Reply::Error(e) => Err(e),
            r => Ok(r),
        }
    }

    fn select(&mut self, db: &[u8]) -> Result<(), String> {
        let db = String::from_utf8_lossy(db).into_owned();
        if db != self.db {
            self.command(&["SELECT", &db])?;
            self.db = db;
            self.listing = None;
        }
        Ok(())
    }

    /// Reads on a SCAN until there are `want` rows. `head` are the words before the cursor,
    /// `tail` those after it, `pairs`: the items come two by two.
    fn scan(&mut self, of: &str, head: &[&[u8]], tail: &[&[u8]], pairs: bool, want: usize, again: bool) -> Result<bool, String> {
        if again || self.listing.as_ref().is_none_or(|l| l.of != of) {
            self.listing = Some(Listing { of: of.to_string(), cursor: b"0".to_vec(), rows: Vec::new(), seen: HashSet::new(), size: 0, done: false });
        }
        while let Some(l) = self.listing.as_ref().filter(|l| !l.done && l.rows.len() < want) {
            if l.size > crate::MAX_RESULT {
                return Err("There are more items than fit in memory: narrow the pattern".into());
            }
            let words = head.iter().copied().chain([l.cursor.as_slice()]).chain(tail.iter().copied()).map(<[u8]>::to_vec).collect();
            let Reply::Array(r) = self.send(words)? else { return Err("SCAN gave a wrong answer".into()) };
            let [Reply::Text(cursor), Reply::Array(items)] = r.as_slice() else { return Err("SCAN gave a wrong answer".into()) };
            let Some(l) = self.listing.as_mut() else { break };
            for item in items.chunks(if pairs { 2 } else { 1 }) {
                let row: Row = item.iter().map(text).collect();
                // The same item may come twice while the server moves its table.
                if l.seen.insert(row[0].clone().unwrap_or_default()) {
                    l.size += crate::row_size(&row) * 2;
                    l.rows.push(row);
                }
            }
            l.done = cursor.as_slice() == b"0";
            l.cursor = cursor.clone();
        }
        Ok(self.listing.as_ref().is_some_and(|l| !l.done || l.rows.len() > want))
    }

    fn listed(&self, offset: usize, limit: usize) -> Vec<Row> {
        self.listing.iter().flat_map(|l| l.rows.iter().skip(offset).take(limit)).cloned().collect()
    }

    fn keys(&mut self, db: &[u8], pattern: &[u8], offset: usize, limit: usize) -> Result<QueryOutput, String> {
        self.select(db)?;
        let tail: &[&[u8]] = if pattern.is_empty() { &[b"COUNT", SCAN.as_bytes()] } else { &[b"MATCH", pattern, b"COUNT", SCAN.as_bytes()] };
        let of = format!("keys {}", shown(pattern));
        let truncated = self.scan(&of, &[b"SCAN"], tail, false, offset.saturating_add(limit), offset == 0)?;
        let names: Vec<String> = self.listed(offset, limit).into_iter().filter_map(|mut r| r.remove(0)).collect();
        // The words of a key are what it was shown as, read back.
        let bytes = |k: &String| words(&value_command("", k)).ok().and_then(|mut w| w.pop()).unwrap_or_default();
        let ask: Vec<Vec<Vec<u8>>> = names.iter().map(bytes).flat_map(|k| [vec![b"TYPE".to_vec(), k.clone()], vec![b"PTTL".to_vec(), k]]).collect();
        let about = if ask.is_empty() { Vec::new() } else { self.many(&ask)? };
        let kinds: Vec<String> = about.iter().step_by(2).map(|t| text(t).unwrap_or_default()).collect();
        let sizes = names.iter().zip(&kinds).filter_map(|(k, kind)| Some(vec![size_command(kind)?.as_bytes().to_vec(), bytes(k)])).collect::<Vec<_>>();
        let mut sizes = if sizes.is_empty() { Vec::new() } else { self.many(&sizes)? }.into_iter();
        let mut o = QueryOutput { columns: ["key", "type", "ttl", "size"].map(String::from).to_vec(), truncated, ..Default::default() };
        for ((name, kind), ttl) in names.into_iter().zip(kinds).zip(about.iter().skip(1).step_by(2)) {
            let size = size_command(&kind).and_then(|_| text(&sizes.next()?));
            // Expired since it was listed.
            if kind != "none" {
                o.rows.push(vec![Some(name), Some(kind), ttl_text(ttl), size]);
            }
        }
        Ok(o)
    }

    fn value(&mut self, db: &[u8], key: &[u8], offset: usize, limit: usize) -> Result<QueryOutput, String> {
        self.select(db)?;
        let kind = text(&self.send(vec![b"TYPE".to_vec(), key.to_vec()])?).unwrap_or_default();
        let range = |command: &str, more: &[&str]| {
            let last = offset.saturating_add(limit).min(i64::MAX as usize);
            let mut w = vec![command.as_bytes().to_vec(), key.to_vec(), offset.to_string().into_bytes(), last.to_string().into_bytes()];
            w.extend(more.iter().map(|m| m.as_bytes().to_vec()));
            w
        };
        let columns = |c: &[&str]| c.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let mut o = QueryOutput::default();
        let page = |r: Reply, width: usize, o: &mut QueryOutput| {
            let Reply::Array(items) = r else { return };
            o.rows = items.chunks(width).take(limit).map(|c| c.iter().map(text).collect()).collect();
            o.truncated = items.len() / width > limit;
        };
        match kind.as_str() {
            "none" => return Err("There is no such key (it may have expired)".into()),
            "string" => {
                o.columns = columns(&["value"]);
                let r = self.send(vec![b"GETRANGE".to_vec(), key.to_vec(), b"0".to_vec(), (MAX_STRING - 1).to_string().into_bytes()])?;
                let cut = matches!(&r, Reply::Text(t) if t.len() == MAX_STRING);
                o.rows = vec![vec![text(&r).map(|t| if cut { t + "…" } else { t })]];
                o.rows.drain(..offset.min(1));
            }
            "list" => {
                o.columns = columns(&["value"]);
                let r = self.send(range("LRANGE", &[]))?;
                page(r, 1, &mut o);
            }
            "zset" => {
                o.columns = columns(&["member", "score"]);
                let r = self.send(range("ZRANGE", &["WITHSCORES"]))?;
                page(r, 2, &mut o);
            }
            "hash" | "set" => {
                let hash = kind == "hash";
                o.columns = columns(if hash { &["field", "value"] } else { &["member"] });
                let head: [&[u8]; 2] = [if hash { b"HSCAN" } else { b"SSCAN" }, key];
                o.truncated = self.scan(&format!("value {}", shown(key)), &head, &[b"COUNT", SCAN.as_bytes()], hash, offset.saturating_add(limit), offset == 0)?;
                o.rows = self.listed(offset, limit);
            }
            "stream" => {
                o.columns = columns(&["id", "fields"]);
                let count = offset.saturating_add(limit).saturating_add(1).min(i64::MAX as usize).to_string();
                let r = self.send(["XRANGE".as_bytes(), key, b"-", b"+", b"COUNT", count.as_bytes()].map(<[u8]>::to_vec).to_vec())?;
                if let Reply::Array(items) = r {
                    let entries = items.iter().skip(offset).map(|e| if let Reply::Array(e) = e { e.iter().map(text).collect() } else { vec![text(e)] });
                    o.rows = entries.collect();
                    o.truncated = o.rows.len() > limit;
                    o.rows.truncate(limit);
                }
            }
            other => return Err(format!("Values of the type {other} are shown by their own commands")),
        }
        Ok(o)
    }
}

fn size_command(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "string" => "STRLEN",
        "list" => "LLEN",
        "hash" => "HLEN",
        "set" => "SCARD",
        "zset" => "ZCARD",
        "stream" => "XLEN",
        _ => return None,
    })
}

/// `1 d 02:03:04`, `00:00:12`; none for a key that does not expire.
fn ttl_text(r: &Reply) -> Option<String> {
    let Reply::Int(ms @ 0..) = r else { return None };
    let s = (ms + 999) / 1000;
    let time = format!("{:02}:{:02}:{:02}", s / 3600 % 24, s / 60 % 60, s % 60);
    Some(if s >= 86_400 { format!("{} d {time}", s / 86_400) } else { time })
}

fn read(r: &mut impl BufRead, budget: &mut usize, depth: usize) -> Result<Reply, String> {
    let mut line = Vec::new();
    let n = r.by_ref().take(64 * 1024).read_until(b'\n', &mut line).map_err(|e| e.to_string())?;
    if n == 0 {
        return Err("The server closed the connection".into());
    }
    let wrong = || "The server does not speak the Redis protocol".to_string();
    let line = line.strip_suffix(b"\r\n").ok_or_else(wrong)?;
    let (kind, rest) = line.split_first().ok_or_else(wrong)?;
    let number = || std::str::from_utf8(rest).ok().and_then(|s| s.parse::<i64>().ok()).ok_or_else(wrong);
    let mut spend = |n: usize| {
        *budget = budget.checked_sub(n).ok_or("The answer is too big to show")?;
        Ok::<_, String>(())
    };
    Ok(match kind {
        b'+' => Reply::Text(rest.to_vec()),
        b'-' => Reply::Error(String::from_utf8_lossy(rest).into_owned()),
        b':' => Reply::Int(number()?),
        b'$' => match usize::try_from(number()?) {
            Err(_) => Reply::Null,
            Ok(n) => {
                spend(n)?;
                let mut b = vec![0; n + 2];
                r.read_exact(&mut b).map_err(|e| e.to_string())?;
                b.truncate(n);
                Reply::Text(b)
            }
        },
        b'*' => match usize::try_from(number()?) {
            Err(_) => Reply::Null,
            Ok(_) if depth >= MAX_DEPTH => return Err(wrong()),
            Ok(n) => {
                spend(n.saturating_mul(std::mem::size_of::<Reply>()))?;
                (0..n).map(|_| read(r, budget, depth + 1)).collect::<Result<_, _>>().map(Reply::Array)?
            }
        },
        _ => return Err(wrong()),
    })
}

fn text(r: &Reply) -> Option<String> {
    match r {
        Reply::Text(t) => Some(shown(t)),
        Reply::Int(i) => Some(i.to_string()),
        Reply::Null => None,
        Reply::Error(e) => Some(format!("({e})")),
        Reply::Array(_) => Some(json(r).to_string()),
    }
}

fn json(r: &Reply) -> serde_json::Value {
    match r {
        Reply::Array(a) => a.iter().map(json).collect(),
        Reply::Int(i) => (*i).into(),
        r => text(r).into(),
    }
}

impl Connection for Redis {
    fn driver(&self) -> Driver {
        Driver::Redis
    }

    fn run(&mut self, sql: &str, limit: usize) -> Result<QueryOutput, String> {
        self.page(sql, 0, limit)
    }

    fn page(&mut self, sql: &str, offset: usize, limit: usize) -> Result<QueryOutput, String> {
        let t0 = Instant::now();
        let words = words(sql)?;
        let name = words.first().map(|w| String::from_utf8_lossy(w).to_ascii_lowercase()).unwrap_or_default();
        let mut o = match (name.as_str(), &words[1.min(words.len())..]) {
            ("", _) => return Err("Enter a command".into()),
            ("@keys", [db]) => self.keys(db, b"", offset, limit)?,
            ("@keys", [db, pattern]) => self.keys(db, pattern, offset, limit)?,
            ("@value", [db, key]) => self.value(db, key, offset, limit)?,
            ("@keys" | "@value", _) => return Err("Usage: @keys DB [PATTERN], @value DB KEY".into()),
            ("subscribe" | "psubscribe" | "ssubscribe" | "monitor", _) => return Err(format!("{} never ends, so it does not work in a console", name.to_uppercase())),
            ("select", [db]) => {
                self.select(db)?;
                QueryOutput { affected: Some(0), ..Default::default() }
            }
            (_, _) => {
                let pairs = matches!(name.as_str(), "hgetall") || (name == "config" && words.len() > 2);
                let mut o = QueryOutput { columns: if pairs { vec!["field".into(), "value".into()] } else { vec!["reply".into()] }, ..Default::default() };
                match self.send(words)? {
                    Reply::Array(items) => {
                        let rows = items.chunks(if pairs { 2 } else { 1 }).skip(offset);
                        o.truncated = rows.len() > limit;
                        o.rows = rows.take(limit).map(|c| c.iter().map(text).collect()).collect();
                    }
                    // INFO and the like: a line a row.
                    Reply::Text(t) if t.contains(&b'\n') && matches!(name.as_str(), "info" | "client" | "cluster" | "memory" | "latency" | "lolwut") => {
                        o.rows = shown(&t).lines().skip(offset).take(limit).map(|l| vec![Some(l.to_string())]).collect();
                    }
                    r if offset == 0 => o.rows = vec![vec![text(&r)]],
                    _ => {}
                }
                o
            }
        };
        o.statement = sql.to_string();
        o.elapsed = t0.elapsed();
        Ok(o)
    }

    fn canceller(&self) -> Canceller {
        let c = self.cancel.clone();
        Canceller::new(move || c.store(true, Ordering::Relaxed))
    }

    fn server_version(&mut self) -> String {
        let info = self.command(&["INFO", "server"]).ok().and_then(|r| text(&r)).unwrap_or_default();
        let version = info.lines().find_map(|l| l.strip_prefix("redis_version:")).unwrap_or_default();
        format!("Redis {}", version.trim()).trim().to_string()
    }

    /// The databases with keys in them, and the one in use.
    fn schemas(&mut self) -> Result<Vec<Schema>, String> {
        let info = self.command(&["INFO", "keyspace"]).ok().and_then(|r| text(&r)).unwrap_or_default();
        let mut names: Vec<String> = info.lines().filter_map(|l| Some(l.strip_prefix("db")?.split_once(':')?.0.to_string())).collect();
        if !names.contains(&self.db) {
            names.push(self.db.clone());
        }
        let keys = || Table { name: KEYS_TABLE.into(), kind: TableKind::Table, columns: Vec::new() };
        Ok(names.into_iter().map(|name| Schema { name, tables: vec![keys()] }).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(port: u16) -> DataSource {
        let mut ds = DataSource::new(Driver::Redis);
        (ds.host, ds.port, ds.user) = ("127.0.0.1".into(), port, "app".into());
        ds
    }

    #[test]
    fn splits_like_the_client() {
        let w = |s: &str| words(s).unwrap().into_iter().map(|w| String::from_utf8_lossy(&w).into_owned()).collect::<Vec<_>>();
        assert_eq!(w(r#"set "a b\n\x41" 'it\'s' ж"#), ["set", "a b\nA", "it's", "ж"]);
        assert_eq!(words("get \"x\\xff\"").unwrap()[1], [b'x', 0xff]);
        assert!(words("get \"x").is_err());
        assert_eq!(w(&value_command("0", "a \"b\"\\\n")), ["@value", "0", "a \"b\"\\\n"]);
        assert_eq!(words(&value_command("0", &shown(&[0xff, b'"']))).unwrap()[2], [0xff, b'"']);
    }

    #[test]
    fn knows_reads() {
        for r in ["get a", "SCAN 0", "@keys 0", "config get x", "HGETALL h", ""] {
            assert!(only_reads(r), "{r}");
        }
        for w in ["set a 1", "DEL a", "flushall", "config set a b", "eval \"x\" 0", "getdel a", "pfcount a", "unknown"] {
            assert!(!only_reads(w), "{w}");
        }
    }

    #[test]
    fn refuses_wrong_answers() {
        let mut b = 1000;
        let mut r = |s: &str| read(&mut s.as_bytes(), &mut b, 0);
        assert_eq!(r("*2\r\n:1\r\n$-1\r\n").unwrap(), Reply::Array(vec![Reply::Int(1), Reply::Null]));
        assert!(r("HTTP/1.1 400\r\n").is_err());
        assert!(r("$99999\r\n").unwrap_err().contains("too big"));
        assert!(r("*1\r\n").is_err());
        assert!(r(&"*1\r\n".repeat(40)).is_err());
    }

    #[test]
    fn browses_a_server() {
        let port = crate::fakes::redis("app", "s3cret");
        assert!(connect(&source(port), "wrong", None).err().unwrap().contains("WRONGPASS"));
        let mut c = connect(&source(port), "s3cret", None).unwrap();
        assert_eq!(c.server_version(), "Redis 7.2.0");
        let names: Vec<String> = c.schemas().unwrap().into_iter().map(|s| s.name).collect();
        assert_eq!(names, ["0", "1"]);
        // Pages go on from the cursor, each key once.
        let (a, b) = (c.page("@keys 0 key:*", 0, 700).unwrap(), c.page("@keys 0 key:*", 700, 700).unwrap());
        assert_eq!((a.rows.len(), a.truncated, b.rows.len(), b.truncated), (700, true, 500, false));
        let all: HashSet<_> = a.rows.iter().chain(&b.rows).map(|r| r[0].clone()).collect();
        assert_eq!(all.len(), 1200);
        let s = |v: &str| Some(v.to_string());
        let h = c.run("@keys 0 user:*", 10).unwrap();
        assert_eq!(h.rows, [vec![s("user:1"), s("hash"), s("00:01:00"), s("2")]]);
        assert_eq!(c.run("@value 0 user:1", 10).unwrap().rows, [vec![s("name"), s("Іван")], vec![s("age"), s("7")]]);
        assert_eq!(c.run("GET key:5", 10).unwrap().rows, [vec![s("value 5")]]);
        c.run("SET new 1", 10).unwrap();
        assert_eq!(c.run("GET new", 10).unwrap().rows, [vec![s("1")]]);
        assert!(c.run("BOOM", 10).unwrap_err().contains("ERR unknown command"));
        assert!(c.run("MONITOR", 10).is_err());
        // Cancel ends a command that hangs; the next one connects again.
        let k = c.canceller();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            k.cancel();
        });
        assert_eq!(c.run("BLPOP none 0", 10).unwrap_err(), "Cancelled");
        assert_eq!(c.run("GET new", 10).unwrap().rows, [vec![s("1")]]);
    }
}
