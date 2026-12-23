//! MongoDB: OP_MSG with BSON (bson.rs), SCRAM-SHA-256, and the part of the shell's language a
//! console needs: `db.orders.find({total: {$gt: 5}}).sort({total: -1})`, the commands that
//! insert, update and delete, and any database command as a document.

use crate::bson::{decode, encode, get, Doc, Parser, Value};
use crate::net::Wire;
use crate::{Canceller, Connection, DataSource, Driver, Index, QueryOutput, Row, Schema, Table, TableDetails, TableKind};
use base64::Engine;
use sha2::{Digest, Sha256};
use std::hash::{BuildHasher, Hasher};
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

const OP_MSG: i32 = 2013;
/// What the server sends or takes at most in one message.
const MAX_MESSAGE: usize = 48_000_000;
/// The most columns the fields of documents are laid out in.
const MAX_COLUMNS: usize = 300;
/// Rounds of the password's hash a server may ask for; more would hang the sign-in.
const MAX_ROUNDS: u32 = 1_000_000;

pub fn base64(b: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(b)
}

pub fn unbase64(s: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::STANDARD.decode(s).ok()
}

pub struct Mongo {
    ds: DataSource,
    password: String,
    root_cert: Option<PathBuf>,
    /// None after a cancel or a broken connection: the next command connects again.
    wire: Option<BufReader<Wire>>,
    cancel: Arc<AtomicBool>,
    next_id: i32,
    /// The database `db` means.
    db: String,
}

pub fn connect(ds: &DataSource, password: &str, root_cert: Option<&Path>) -> Result<Mongo, String> {
    let mut c = Mongo {
        ds: ds.clone(),
        password: password.to_string(),
        root_cert: root_cert.map(Path::to_path_buf),
        wire: None,
        cancel: Arc::default(),
        next_id: 0,
        db: if ds.database.trim().is_empty() { "test".into() } else { ds.database.trim().into() },
    };
    c.command("admin", doc([("ping", Value::Int32(1))]))?;
    Ok(c)
}

fn doc<const N: usize>(items: [(&str, Value); N]) -> Doc {
    items.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

// ---- SCRAM-SHA-256 (RFC 5802, 7677) ----

fn hmac(key: &[u8], message: &[u8]) -> [u8; 32] {
    let mut block = [0u8; 64];
    if key.len() > 64 {
        block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let inner = Sha256::new().chain_update(block.map(|b| b ^ 0x36)).chain_update(message).finalize();
    Sha256::new().chain_update(block.map(|b| b ^ 0x5c)).chain_update(inner).finalize().into()
}

/// PBKDF2, one block.
fn salted(password: &[u8], salt: &[u8], rounds: u32) -> [u8; 32] {
    let mut u = hmac(password, &[salt, &[0, 0, 0, 1]].concat());
    let mut out = u;
    for _ in 1..rounds {
        u = hmac(password, &u);
        out.iter_mut().zip(u).for_each(|(o, u)| *o ^= u);
    }
    out
}

/// The client's last message and the signature the server must answer with.
pub(crate) fn scram_proof(password: &str, first_bare: &str, server_first: &str) -> Option<(String, [u8; 32])> {
    let field = |k: &str| server_first.split(',').find_map(|f| f.strip_prefix(k)?.strip_prefix('='));
    let (nonce, salt, rounds) = (field("r")?, unbase64(field("s")?)?, field("i")?.parse::<u32>().ok()?);
    let ours = first_bare.rsplit_once("r=")?.1;
    if !nonce.starts_with(ours) || nonce.len() == ours.len() || !(4096..=MAX_ROUNDS).contains(&rounds) {
        return None;
    }
    let key = salted(password.as_bytes(), &salt, rounds);
    let client = hmac(&key, b"Client Key");
    let without_proof = format!("c=biws,r={nonce}");
    let message = format!("{first_bare},{server_first},{without_proof}");
    let mut proof = hmac(&Sha256::digest(client), message.as_bytes());
    proof.iter_mut().zip(client).for_each(|(p, c)| *p ^= c);
    Some((format!("{without_proof},p={}", base64(&proof)), hmac(&hmac(&key, b"Server Key"), message.as_bytes())))
}

/// Random text; the hasher's keys come from the system's random numbers.
fn nonce() -> String {
    let part = || std::collections::hash_map::RandomState::new().build_hasher().finish().to_le_bytes();
    base64(&[part(), part(), part()].concat())
}

impl Mongo {
    fn open(&mut self) -> Result<(), String> {
        self.cancel.store(false, Ordering::Relaxed);
        self.wire = Some(crate::net::connect(&self.ds, self.root_cert.as_deref(), self.cancel.clone())?);
        let r = self.sign_in();
        if r.is_err() {
            self.wire = None;
        }
        r
    }

    fn sign_in(&mut self) -> Result<(), String> {
        let os = doc([("type", std::env::consts::OS.into())]);
        let client = doc([("application", Value::Doc(doc([("name", "Litebrisk IDE".into())]))), ("driver", Value::Doc(doc([("name", "litebrisk".into()), ("version", env!("CARGO_PKG_VERSION").into())]))), ("os", Value::Doc(os))]);
        self.exchange("admin", doc([("hello", Value::Int32(1)), ("client", Value::Doc(client))]))?;
        if self.ds.user.is_empty() {
            return Ok(());
        }
        let source = if self.ds.auth_database.trim().is_empty() { "admin".to_string() } else { self.ds.auth_database.trim().to_string() };
        let first = format!("n={},r={}", self.ds.user.replace('=', "=3D").replace(',', "=2C"), nonce());
        let start = doc([("saslStart", Value::Int32(1)), ("mechanism", "SCRAM-SHA-256".into()), ("payload", Value::Binary(0, format!("n,,{first}").into_bytes())), ("options", Value::Doc(doc([("skipEmptyExchange", Value::Bool(true))])))]);
        let text = |d: &Doc| match get(d, "payload") {
            Some(Value::Binary(_, b)) => String::from_utf8_lossy(b).into_owned(),
            _ => String::new(),
        };
        let mut r = self.exchange(&source, start)?;
        let (last, signature) = scram_proof(&self.password, &first, &text(&r)).ok_or("The server gave a wrong answer to the sign-in")?;
        let mut payload = last.into_bytes();
        // Some servers end with an empty exchange.
        for _ in 0..3 {
            let id = get(&r, "conversationId").cloned().unwrap_or(Value::Int32(1));
            r = self.exchange(&source, doc([("saslContinue", Value::Int32(1)), ("conversationId", id), ("payload", Value::Binary(0, payload))]))?;
            let answer = text(&r);
            if let Some(v) = answer.strip_prefix("v=") {
                if unbase64(v).as_deref() != Some(&signature) {
                    return Err("The server did not prove that it knows the password".into());
                }
            }
            if get(&r, "done") == Some(&Value::Bool(true)) {
                return Ok(());
            }
            payload = Vec::new();
        }
        Err("The server did not end the sign-in".into())
    }

    /// Sends one message and reads its answer.
    fn exchange(&mut self, db: &str, mut command: Doc) -> Result<Doc, String> {
        let wire = self.wire.as_mut().ok_or("Not connected")?;
        command.push(("$db".into(), db.into()));
        let body = encode(&command);
        if body.len() > MAX_MESSAGE - 1024 {
            return Err("The command is bigger than MongoDB takes".into());
        }
        self.next_id = self.next_id.wrapping_add(1);
        let mut m = Vec::with_capacity(body.len() + 21);
        for n in [body.len() as i32 + 21, self.next_id, 0, OP_MSG, 0] {
            m.extend(n.to_le_bytes());
        }
        // Section kind 0: one document.
        m.push(0);
        m.extend(body);
        let mut talk = || -> Result<Doc, String> {
            let e = |e: std::io::Error| e.to_string();
            wire.get_mut().write_all(&m).and_then(|()| wire.get_mut().flush()).map_err(e)?;
            let mut head = [0u8; 16];
            wire.read_exact(&mut head).map_err(|x| if x.kind() == std::io::ErrorKind::UnexpectedEof { "The server closed the connection".into() } else { x.to_string() })?;
            let int = |i: usize| i32::from_le_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]);
            let wrong = || "The server does not speak the MongoDB protocol".to_string();
            let len = usize::try_from(int(0)).ok().filter(|n| (21..=MAX_MESSAGE + 16 * 1024).contains(n)).ok_or_else(wrong)?;
            if int(12) != OP_MSG || int(8) != self.next_id {
                return Err(wrong());
            }
            let mut body = vec![0; len - 16];
            wire.read_exact(&mut body).map_err(e)?;
            // Flags, then the sections; an answer is one document.
            let (d, _) = body.get(5..).filter(|_| body[4] == 0).and_then(decode).ok_or_else(wrong)?;
            Ok(d)
        };
        let d = match talk() {
            Ok(d) => d,
            Err(e) => {
                // What comes next would be the answer to something else.
                self.wire = None;
                return Err(e);
            }
        };
        if get(&d, "ok").and_then(Value::number) != Some(1.0) {
            let text = get(&d, "errmsg").and_then(Value::str).unwrap_or("The command failed");
            let code = get(&d, "codeName").and_then(Value::str).map(|c| format!("[{c}] ")).unwrap_or_default();
            return Err(format!("{code}{text}"));
        }
        let errors = [get(&d, "writeErrors"), get(&d, "writeConcernError")];
        if let Some(first) = errors.into_iter().flatten().find_map(|e| match e {
            Value::Array(a) => a.first().and_then(Value::doc),
            v => v.doc(),
        }) {
            let done = get(&d, "n").and_then(Value::int).filter(|n| *n > 0).map(|n| format!(" ({n} done before it)")).unwrap_or_default();
            return Err(format!("{}{done}", get(first, "errmsg").and_then(Value::str).unwrap_or("The write failed")));
        }
        Ok(d)
    }

    fn command(&mut self, db: &str, command: Doc) -> Result<Doc, String> {
        if self.wire.is_none() || self.cancel.load(Ordering::Relaxed) {
            self.open()?;
        }
        self.exchange(db, command)
    }

    /// Runs a command that answers with a cursor and reads up to `limit` documents of it.
    fn documents(&mut self, db: &str, command: Doc, limit: usize) -> Result<(Vec<Doc>, bool), String> {
        let mut r = self.command(db, command)?;
        let (mut out, mut size) = (Vec::new(), 0);
        loop {
            let cursor = get(&r, "cursor").and_then(Value::doc).cloned().unwrap_or_default();
            let batch = cursor.iter().find(|(k, _)| k == "firstBatch" || k == "nextBatch").map(|(_, v)| v.clone());
            for v in if let Some(Value::Array(a)) = batch { a } else { Vec::new() } {
                if let Value::Doc(d) = v {
                    size += encode(&d).len() * 3;
                    out.push(d);
                }
            }
            let id = get(&cursor, "id").and_then(Value::int).unwrap_or(0);
            let full = out.len() > limit || size > crate::MAX_RESULT;
            if id == 0 || full {
                if id != 0 {
                    let collection = cursor_collection(&cursor);
                    // The server forgets it by itself in ten minutes if this fails.
                    let _ = self.command(db, doc([("killCursors", collection), ("cursors", Value::Array(vec![Value::Int64(id)]))]));
                }
                out.truncate(limit);
                return Ok((out, full));
            }
            r = self.command(db, doc([("getMore", Value::Int64(id)), ("collection", cursor_collection(&cursor))]))?;
        }
    }

    fn execute(&mut self, c: Command, offset: usize, limit: usize) -> Result<QueryOutput, String> {
        let page = |skip: usize| (i64::try_from(offset.saturating_add(skip)).unwrap_or(i64::MAX), limit.saturating_add(1).min(1 << 30) as i64);
        let table = |r: (Vec<Doc>, bool), pretty: bool| {
            let mut o = if pretty { pretty_rows(&r.0) } else { rows(&r.0) };
            o.truncated = r.1;
            o
        };
        let changed = |n: i64| QueryOutput { affected: Some(n.max(0) as u64), ..Default::default() };
        let n = |d: &Doc, key: &str| get(d, key).and_then(Value::int).unwrap_or(0);
        Ok(match c {
            Command::Use(db) => {
                self.db = db;
                changed(0)
            }
            Command::ShowDatabases => {
                let all = self.command("admin", doc([("listDatabases", Value::Int32(1))]))?;
                let list = if let Some(Value::Array(a)) = get(&all, "databases") { a.iter().filter_map(|d| d.doc().cloned()).collect() } else { Vec::new() };
                rows(&list)
            }
            Command::ShowCollections => {
                let db = self.db.clone();
                let names = self.collections(&db)?;
                QueryOutput { columns: vec!["name".into()], rows: names.into_iter().map(|(n, _)| vec![Some(n)]).collect(), ..Default::default() }
            }
            Command::Find(f) => {
                let db = f.db.unwrap_or_else(|| self.db.clone());
                let (skip, most) = page(f.skip);
                // The statement's own limit counts from its start, not from the page's.
                let most = f.limit.map_or(most, |l| most.min(l as i64 - offset as i64));
                if most <= 0 {
                    return Ok(QueryOutput::default());
                }
                let mut find = doc([("find", Value::String(f.collection)), ("filter", Value::Doc(f.filter)), ("skip", Value::Int64(skip)), ("limit", Value::Int64(most))]);
                for (k, v) in [("sort", f.sort), ("projection", f.projection)] {
                    find.extend(v.map(|v| (k.to_string(), Value::Doc(v))));
                }
                table(self.documents(&db, find, limit)?, f.pretty)
            }
            Command::Aggregate { db, collection, mut stages } => {
                let db = db.unwrap_or_else(|| self.db.clone());
                let writes = stages_write(&stages);
                if !writes {
                    let (skip, most) = page(0);
                    for (k, v) in [("$skip", skip), ("$limit", most)] {
                        stages.push(Value::Doc(doc([(k, Value::Int64(v))])));
                    }
                }
                let command = doc([("aggregate", Value::String(collection)), ("pipeline", Value::Array(stages)), ("cursor", Value::Doc(Vec::new()))]);
                table(self.documents(&db, command, limit)?, false)
            }
            Command::Count { db, collection, filter } => {
                let db = db.unwrap_or_else(|| self.db.clone());
                let r = self.command(&db, doc([("count", Value::String(collection)), ("query", Value::Doc(filter))]))?;
                QueryOutput { columns: vec!["count".into()], rows: vec![vec![Some(n(&r, "n").to_string())]], ..Default::default() }
            }
            Command::Distinct { db, collection, field, filter } => {
                let db = db.unwrap_or_else(|| self.db.clone());
                let r = self.command(&db, doc([("distinct", Value::String(collection)), ("key", field.as_str().into()), ("query", Value::Doc(filter))]))?;
                let values = if let Some(Value::Array(a)) = get(&r, "values") { a.as_slice() } else { &[] };
                let rest = values.get(offset..).unwrap_or_default();
                QueryOutput { columns: vec![field], rows: rest.iter().take(limit).map(|v| vec![cell(v)]).collect(), truncated: rest.len() > limit, ..Default::default() }
            }
            Command::Write { db, command } => {
                let db = db.unwrap_or_else(|| self.db.clone());
                let r = self.command(&db, command)?;
                changed(get(&r, "nModified").and_then(Value::int).unwrap_or_else(|| n(&r, "n")))
            }
            Command::Run { db, command } => {
                let db = db.unwrap_or_else(|| self.db.clone());
                if ["find", "aggregate", "listCollections", "listIndexes"].iter().any(|k| command.first().is_some_and(|(c, _)| c == k)) {
                    return Ok(table(self.documents(&db, command, offset.saturating_add(limit))?, false)).map(|mut o| {
                        o.rows.drain(..offset.min(o.rows.len()));
                        o
                    });
                }
                pretty_rows(&[self.command(&db, command)?])
            }
        })
    }

    /// The collections of a database and whether each is a view.
    fn collections(&mut self, db: &str) -> Result<Vec<(String, bool)>, String> {
        let (list, _) = self.documents(db, doc([("listCollections", Value::Int32(1)), ("nameOnly", Value::Bool(true)), ("authorizedCollections", Value::Bool(true))]), 10_000)?;
        let mut out: Vec<(String, bool)> = list
            .iter()
            .filter_map(|c| Some((get(c, "name")?.str()?.to_string(), get(c, "type").and_then(Value::str) == Some("view"))))
            .filter(|(n, _)| !n.starts_with("system."))
            .collect();
        out.sort();
        Ok(out)
    }
}

/// `ns` of a cursor without its database.
fn cursor_collection(cursor: &Doc) -> Value {
    get(cursor, "ns").and_then(Value::str).and_then(|n| n.split_once('.')).map_or("", |n| n.1).into()
}

fn stages_write(stages: &[Value]) -> bool {
    stages.iter().filter_map(Value::doc).any(|d| d.iter().any(|(k, _)| k == "$out" || k == "$merge"))
}

/// A value in a grid: text as it is, everything else as JSON. Text that would read as something
/// else is in quotes, so `"5"` and `5` differ and [`cell_value`] gives back what it was.
fn cell(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::String(s) if crate::bson::parse(s).is_err() => Some(s.clone()),
        v => Some(v.json().to_string()),
    }
}

fn cell_value(s: Option<&str>) -> Value {
    s.map_or(Value::Null, |s| crate::bson::parse(s).unwrap_or_else(|_| s.into()))
}

/// Documents as a table: a column for each field any of them has, in the order they come.
fn rows(docs: &[Doc]) -> QueryOutput {
    let mut at = std::collections::HashMap::new();
    let mut columns: Vec<String> = Vec::new();
    for (k, _) in docs.iter().flatten() {
        if columns.len() < MAX_COLUMNS && !at.contains_key(k.as_str()) {
            at.insert(k.as_str(), columns.len());
            columns.push(k.clone());
        }
    }
    let row = |d: &Doc| {
        let mut r: Row = vec![None; columns.len()];
        for (k, v) in d {
            if let Some(&i) = at.get(k.as_str()) {
                r[i] = cell(v);
            }
        }
        r
    };
    QueryOutput { rows: docs.iter().map(row).collect(), columns, ..Default::default() }
}

fn pretty_rows(docs: &[Doc]) -> QueryOutput {
    let text = |d: &Doc| serde_json::to_string_pretty(&Value::Doc(d.clone()).json()).ok();
    QueryOutput { columns: vec!["document".into()], rows: docs.iter().map(|d| vec![text(d)]).collect(), ..Default::default() }
}

/// The command that shows one document whole, by the `_id` in a cell of a grid.
pub fn document_command(db: &str, collection: &str, id: Option<&str>) -> String {
    let q = |s: &str| serde_json::Value::from(s).to_string();
    let id = cell_value(id).json();
    format!("db.getSiblingDB({}).getCollection({}).find({{\"_id\": {id}}}).pretty()", q(db), q(collection))
}

/// The query of a collection's data tab.
pub fn find_command(db: &str, collection: &str, filter: &str, sort: Option<&(String, bool)>) -> String {
    let q = |s: &str| serde_json::Value::from(s).to_string();
    let filter = if filter.trim().is_empty() { "{}" } else { filter.trim() };
    let sort = sort.map(|(c, asc)| format!(".sort({{{}: {}}})", q(c), if *asc { 1 } else { -1 })).unwrap_or_default();
    format!("db.getSiblingDB({}).getCollection({}).find({filter}){sort}", q(db), q(collection))
}

/// Checks what was typed as a filter: a document.
pub fn parse_filter(text: &str) -> Result<(), String> {
    match crate::bson::parse(if text.trim().is_empty() { "{}" } else { text })? {
        Value::Doc(_) => Ok(()),
        _ => Err("A filter is a document, such as {name: \"x\"}".into()),
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Find {
    db: Option<String>,
    collection: String,
    filter: Doc,
    projection: Option<Doc>,
    sort: Option<Doc>,
    skip: usize,
    limit: Option<usize>,
    pretty: bool,
}

/// What a line of a console means.
#[derive(Clone, Debug, PartialEq)]
enum Command {
    Use(String),
    ShowDatabases,
    ShowCollections,
    Find(Find),
    Aggregate { db: Option<String>, collection: String, stages: Vec<Value> },
    Count { db: Option<String>, collection: String, filter: Doc },
    Distinct { db: Option<String>, collection: String, field: String, filter: Doc },
    /// Changes documents or collections.
    Write { db: Option<String>, command: Doc },
    /// Any database command.
    Run { db: Option<String>, command: Doc },
}

const READ_COMMANDS: &[&str] = &[
    "find", "count", "distinct", "listCollections", "listDatabases", "listIndexes", "ping", "hello", "isMaster", "buildInfo", "serverStatus", "dbStats", "collStats", "explain",
    "getParameter", "hostInfo", "connectionStatus", "currentOp", "usersInfo", "rolesInfo", "top", "validate", "dataSize", "getLog", "whatsmyuri", "replSetGetStatus", "getCmdLineOpts",
];

impl Command {
    fn reads(&self) -> bool {
        match self {
            Command::Write { .. } => false,
            Command::Aggregate { stages, .. } => !stages_write(stages),
            Command::Run { command, .. } => match command.first().map(|(k, v)| (k.as_str(), v)) {
                Some(("aggregate", _)) => matches!(get(command, "pipeline"), Some(Value::Array(a)) if !stages_write(a)),
                Some((k, _)) => READ_COMMANDS.contains(&k),
                None => true,
            },
            _ => true,
        }
    }
}

/// Whether a line of a console only reads. One that is not understood is never sent.
pub fn only_reads(line: &str) -> bool {
    parse(line).map_or(true, |c| c.reads())
}

/// The documents the filter of a change finds, or all of a collection that is dropped.
pub fn affected(line: &str) -> Option<crate::Affected> {
    let Command::Write { db, command } = parse(line).ok()? else { return None };
    let (name, collection) = command.first()?;
    let part = |list: &str| match get(&command, list) {
        Some(Value::Array(a)) => a.first()?.doc().cloned(),
        _ => None,
    };
    let filter = match name.as_str() {
        "drop" => "{}".to_string(),
        "update" => {
            let u = part("updates")?;
            if !matches!(get(&u, "multi"), Some(Value::Bool(true))) {
                return Some(crate::Affected::AtMost(1));
            }
            get(&u, "q")?.json().to_string()
        }
        "delete" => {
            let d = part("deletes")?;
            if get(&d, "limit").and_then(Value::int) == Some(1) {
                return Some(crate::Affected::AtMost(1));
            }
            get(&d, "q")?.json().to_string()
        }
        _ => return None,
    };
    let q = |s: &str| serde_json::Value::from(s).to_string();
    let db = db.map(|d| format!(".getSiblingDB({})", q(&d))).unwrap_or_default();
    Some(crate::Affected::Count(format!("db{db}.getCollection({}).countDocuments({filter})", q(collection.str()?))))
}

/// The arguments of a call, `(` already eaten.
fn arguments(p: &mut Parser) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    while !p.eat(')') {
        out.push(p.value()?);
        if !p.eat(',') {
            p.expect(')')?;
            break;
        }
    }
    Ok(out)
}

fn string_argument(p: &mut Parser) -> Result<String, String> {
    p.expect('(')?;
    let s = p.string()?;
    p.expect(')')?;
    Ok(s)
}

fn parse(line: &str) -> Result<Command, String> {
    let mut p = Parser::new(line.trim().trim_end_matches(';'));
    let c = command(&mut p)?;
    if p.peek().is_some() {
        return Err(p.error("Nothing expected here"));
    }
    Ok(c)
}

fn command(p: &mut Parser) -> Result<Command, String> {
    if p.peek() == Some('{') {
        let Value::Doc(command) = p.value()? else { return Err(p.error("A command is a document")) };
        return Ok(Command::Run { db: None, command });
    }
    match p.word() {
        "use" => match p.word() {
            "" => Err(p.error("The name of a database expected")),
            name => Ok(Command::Use(name.into())),
        },
        "show" => match p.word() {
            "dbs" | "databases" => Ok(Command::ShowDatabases),
            "collections" | "tables" => Ok(Command::ShowCollections),
            _ => Err(p.error("show dbs, or show collections")),
        },
        "db" => on_database(p),
        _ => Err("Commands are db.collection.find({…}), db.runCommand({…}), show dbs, show collections, use NAME, or a command as a document".into()),
    }
}

/// After `db`: the collection and what to do with it.
fn on_database(p: &mut Parser) -> Result<Command, String> {
    let mut db = None;
    let mut collection: Option<String> = None;
    loop {
        if collection.is_none() && p.eat('[') {
            collection = Some(p.string()?);
            p.expect(']')?;
            continue;
        }
        p.expect('.')?;
        let name = p.word().to_string();
        let called = p.peek() == Some('(');
        match (name.as_str(), &collection) {
            ("", _) => return Err(p.error("A name expected")),
            ("getSiblingDB", None) if called => db = Some(string_argument(p)?),
            ("getCollection", None) if called => collection = Some(string_argument(p)?),
            ("runCommand" | "adminCommand", None) if called => {
                p.expect('(')?;
                let command = match arguments(p)?.into_iter().next() {
                    Some(Value::Doc(d)) => d,
                    Some(Value::String(s)) => vec![(s, Value::Int32(1))],
                    _ => return Err(p.error("A command as a document expected")),
                };
                return Ok(Command::Run { db: if name == "adminCommand" { Some("admin".into()) } else { db }, command });
            }
            ("dropDatabase", None) if called => {
                p.expect('(')?;
                arguments(p)?;
                return Ok(Command::Write { db, command: doc([("dropDatabase", Value::Int32(1))]) });
            }
            ("createCollection", None) if called => return Ok(Command::Write { db, command: doc([("create", Value::String(string_argument(p)?))]) }),
            (_, None) if !called => collection = Some(name),
            (_, None) => return Err(p.error(&format!("db.{name}() is not known here; db.runCommand({{…}}) runs any command"))),
            // `db.a.b` is the collection `a.b`.
            (_, Some(c)) if !called => collection = Some(format!("{c}.{name}")),
            (method, Some(c)) => {
                let (method, c) = (method.to_string(), c.clone());
                return on_collection(p, db, c, &method);
            }
        }
    }
}

fn on_collection(p: &mut Parser, db: Option<String>, collection: String, method: &str) -> Result<Command, String> {
    p.expect('(')?;
    let mut args = arguments(p)?.into_iter();
    let name = Value::String(collection.clone());
    let as_doc = |v: Option<Value>| match v {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Doc(d)) => Ok(d),
        Some(_) => Err(format!("{method}() wants a document")),
    };
    let write = |command| Ok(Command::Write { db: db.clone(), command });
    let one = |many: bool| Value::Int32(i32::from(!many));
    match method {
        "find" | "findOne" => {
            let mut f = Find { db, collection, filter: as_doc(args.next())?, projection: args.next().map(|v| as_doc(Some(v))).transpose()?, sort: None, skip: 0, limit: None, pretty: false };
            if method == "findOne" {
                (f.limit, f.pretty) = (Some(1), true);
            }
            while p.eat('.') {
                let m = p.word().to_string();
                p.expect('(')?;
                let arg = arguments(p)?.into_iter().next();
                let number = || arg.as_ref().and_then(Value::int).and_then(|i| usize::try_from(i).ok()).ok_or_else(|| format!("{m}() wants a number"));
                match m.as_str() {
                    "sort" => f.sort = Some(as_doc(arg)?),
                    "skip" => f.skip = number()?,
                    // 0 is no limit, as in the shell.
                    "limit" => f.limit = Some(number()?).filter(|n| *n > 0),
                    "projection" => f.projection = Some(as_doc(arg)?),
                    "pretty" => f.pretty = true,
                    "toArray" => {}
                    "count" => return Ok(Command::Count { db: f.db, collection: f.collection, filter: f.filter }),
                    _ => return Err(p.error(&format!("find().{m}() is not known here"))),
                }
            }
            Ok(Command::Find(f))
        }
        "aggregate" => match args.next() {
            Some(Value::Array(stages)) => Ok(Command::Aggregate { db, collection, stages }),
            Some(Value::Doc(stage)) => Ok(Command::Aggregate { db, collection, stages: vec![Value::Doc(stage)] }),
            _ => Err("aggregate() wants an array of stages".into()),
        },
        "count" | "countDocuments" | "estimatedDocumentCount" => Ok(Command::Count { db, collection, filter: as_doc(args.next())? }),
        "distinct" => match args.next() {
            Some(Value::String(field)) => Ok(Command::Distinct { db, collection, field, filter: as_doc(args.next())? }),
            _ => Err("distinct() wants the name of a field".into()),
        },
        "getIndexes" => Ok(Command::Run { db, command: doc([("listIndexes", name)]) }),
        "stats" => Ok(Command::Run { db, command: doc([("collStats", name)]) }),
        "insertOne" | "insertMany" | "insert" => {
            let docs = match args.next() {
                Some(Value::Array(a)) if method != "insertOne" => a,
                Some(d @ Value::Doc(_)) if method != "insertMany" => vec![d],
                _ => return Err(format!("{method}() wants {}", if method == "insertMany" { "an array of documents" } else { "a document" })),
            };
            write(doc([("insert", name), ("documents", Value::Array(docs))]))
        }
        "updateOne" | "updateMany" | "replaceOne" => {
            let (Some(filter @ Value::Doc(_)), Some(change)) = (args.next(), args.next()) else { return Err(format!("{method}() wants a filter and a change")) };
            // A change without operators replaces the whole document: only replaceOne does that.
            let operators = change.doc().is_none_or(|d| d.first().is_some_and(|(k, _)| k.starts_with('$')));
            if operators == (method == "replaceOne") {
                return Err(if operators { "replaceOne() wants a document without operators" } else { "The change needs operators, such as {$set: {…}}" }.into());
            }
            let options = as_doc(args.next())?;
            let mut u = doc([("q", filter), ("u", change), ("multi", Value::Bool(method == "updateMany"))]);
            u.extend(options.into_iter().filter(|(k, _)| k == "upsert" || k == "arrayFilters"));
            write(doc([("update", name), ("updates", Value::Array(vec![Value::Doc(u)]))]))
        }
        "deleteOne" | "deleteMany" => {
            // Without a filter it would mean every document: that has to be said with {}.
            let Some(filter @ Value::Doc(_)) = args.next() else { return Err(format!("{method}() wants a filter; {{}} means every document")) };
            let d = doc([("q", filter), ("limit", one(method == "deleteMany"))]);
            write(doc([("delete", name), ("deletes", Value::Array(vec![Value::Doc(d)]))]))
        }
        "drop" => write(doc([("drop", name)])),
        "createIndex" => {
            let keys = as_doc(args.next())?;
            let title = keys.iter().map(|(k, v)| format!("{k}_{}", cell(v).unwrap_or_default())).collect::<Vec<_>>().join("_");
            let mut index = doc([("key", Value::Doc(keys)), ("name", Value::String(title))]);
            for (k, v) in as_doc(args.next())? {
                index.retain(|(have, _)| *have != k);
                index.push((k, v));
            }
            write(doc([("createIndexes", name), ("indexes", Value::Array(vec![Value::Doc(index)]))]))
        }
        "dropIndex" => match args.next() {
            Some(index) => write(doc([("dropIndexes", name), ("index", index)])),
            None => Err("dropIndex() wants the name of an index".into()),
        },
        _ => Err(p.error(&format!("{method}() is not known here; db.runCommand({{…}}) runs any command"))),
    }
}

impl Connection for Mongo {
    fn driver(&self) -> Driver {
        Driver::MongoDb
    }

    fn run(&mut self, sql: &str, limit: usize) -> Result<QueryOutput, String> {
        self.page(sql, 0, limit)
    }

    fn page(&mut self, sql: &str, offset: usize, limit: usize) -> Result<QueryOutput, String> {
        let t0 = Instant::now();
        let mut o = self.execute(parse(sql)?, offset, limit)?;
        o.statement = sql.to_string();
        o.elapsed = t0.elapsed();
        Ok(o)
    }

    fn canceller(&self) -> Canceller {
        let c = self.cancel.clone();
        Canceller::new(move || c.store(true, Ordering::Relaxed))
    }

    fn server_version(&mut self) -> String {
        let info = self.command("admin", doc([("buildInfo", Value::Int32(1))])).unwrap_or_default();
        format!("MongoDB {}", get(&info, "version").and_then(Value::str).unwrap_or_default()).trim().to_string()
    }

    fn schemas(&mut self) -> Result<Vec<Schema>, String> {
        let list = self.command("admin", doc([("listDatabases", Value::Int32(1)), ("nameOnly", Value::Bool(true)), ("authorizedDatabases", Value::Bool(true))]));
        let mut names: Vec<String> = match list.as_ref().map(|l| get(l, "databases")) {
            Ok(Some(Value::Array(a))) => a.iter().filter_map(|d| get(d.doc()?, "name")?.str().map(str::to_string)).collect(),
            // No right to list them: the one of the data source is still there.
            _ => Vec::new(),
        };
        names.retain(|n| !matches!(n.as_str(), "admin" | "local" | "config"));
        if !names.contains(&self.db) {
            names.push(self.db.clone());
        }
        let mut out = Vec::new();
        for name in names {
            let tables = self.collections(&name)?.into_iter().map(|(name, view)| Table { name, kind: if view { TableKind::View } else { TableKind::Table }, columns: Vec::new() });
            out.push(Schema { name, tables: tables.collect() });
        }
        Ok(out)
    }

    fn details(&mut self, schema: &str, table: &str) -> Result<TableDetails, String> {
        // A view has no indexes, and says so with an error.
        let (list, _) = self.documents(schema, doc([("listIndexes", table.into())]), 1000).unwrap_or_default();
        let index = |d: &Doc| {
            let keys = get(d, "key")?.doc()?;
            let columns = keys.iter().map(|(k, v)| if v.int() == Some(1) { k.clone() } else { format!("{k} ({})", cell(v).unwrap_or_default()) }).collect();
            Some(Index { name: get(d, "name")?.str()?.into(), columns, unique: get(d, "unique") == Some(&Value::Bool(true)) })
        };
        Ok(TableDetails { indexes: list.iter().filter_map(index).collect(), ..Default::default() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The example of RFC 7677.
    #[test]
    fn scram_of_the_rfc() {
        let first = "n=user,r=rOprNGfwEbeRWgbNEkqO";
        let server = "r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096";
        let (last, signature) = scram_proof("pencil", first, server).unwrap();
        assert_eq!(last, "c=biws,r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,p=dHzbZapWIk4jUhN+Ute9ytag9zjfMHgsqmmiz7AndVQ=");
        assert_eq!(base64(&signature), "6rriTRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G4=");
        // Another nonce, or too few rounds: not the server's.
        assert!(scram_proof("pencil", "n=user,r=other", server).is_none());
        assert!(scram_proof("pencil", first, &server.replace("4096", "1")).is_none());
    }

    #[test]
    fn reads_the_shell() {
        let f = |s: &str| match parse(s) {
            Ok(Command::Find(f)) => f,
            other => panic!("{s}: {other:?}"),
        };
        let q = f("db.getSiblingDB('shop').orders.old.find({total: {$gt: 5}}, {total: 1})\n  .sort({total: -1}).skip(2).limit(10);");
        assert_eq!((q.db.as_deref(), q.collection.as_str(), q.skip, q.limit), (Some("shop"), "orders.old", 2, Some(10)));
        assert_eq!(f("db['a b'].findOne()").limit, Some(1));
        // A filter typed in the grid cannot become another command.
        assert!(parse(&find_command("d", "c", "{}).deleteMany({}", None)).is_err());
        assert!(parse_filter("{a: 1}").is_ok() && parse_filter("5").is_err() && parse_filter("{}).drop(").is_err());
        assert_eq!(f(&find_command("d", "c", "", Some(&("x\"y".into(), false)))).sort, Some(vec![("x\"y".to_string(), Value::Int32(-1))]));
        for r in ["db.a.find()", "db.a.count({})", "show dbs", "db.a.aggregate([{$match: {}}])", "{ping: 1}", "nonsense"] {
            assert!(only_reads(r), "{r}");
        }
        for w in ["db.a.drop()", "db.a.deleteMany({})", "db.a.insertOne({a: 1})", "db.a.aggregate([{$out: 'b'}])", "db.runCommand({drop: 'a'})", "db.dropDatabase()", "db.adminCommand({shutdown: 1})"] {
            assert!(!only_reads(w), "{w}");
        }
        for bad in ["db.a.updateOne({}, {a: 1})", "db.a.deleteMany()", "db.a.replaceOne({}, {$set: {}})", "db.a.foo()", "db.a.find(", "db"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn cells_give_back_the_value() {
        for v in [Value::from("abc"), Value::from("5"), Value::from("{\"a\": 1}"), Value::Int32(5), Value::ObjectId([7; 12]), Value::Bool(true), Value::from(""), Value::from("true")] {
            assert_eq!(cell_value(cell(&v).as_deref()), v, "{v:?}");
        }
    }

    #[test]
    fn talks_to_a_server() {
        let port = crate::fakes::mongo("app", "s3cret");
        let mut ds = DataSource::new(Driver::MongoDb);
        (ds.host, ds.port, ds.user, ds.database) = ("127.0.0.1".into(), port, "app".into(), "shop".into());
        assert!(connect(&ds, "wrong", None).err().unwrap().contains("Authentication failed"));
        let mut c = connect(&ds, "s3cret", None).unwrap();
        assert_eq!(c.server_version(), "MongoDB 7.0.0");
        let schemas = c.schemas().unwrap();
        assert_eq!(schemas[0].name, "shop");
        assert_eq!(schemas[0].tables[0].name, "orders");
        // 250 documents come in batches of 101.
        let o = c.page("db.orders.find()", 0, 200).unwrap();
        assert_eq!((o.rows.len(), o.truncated, o.columns.clone()), (200, true, vec!["_id".to_string(), "total".into(), "note".into()]));
        let last = c.page("db.orders.find()", 200, 200).unwrap();
        assert_eq!((last.rows.len(), last.truncated), (50, false));
        assert_eq!(c.page("db.orders.find().limit(210)", 200, 200).unwrap().rows.len(), 10);
        let one = c.run(&document_command("shop", "orders", o.rows[3][0].as_deref()), 10).unwrap();
        assert!(one.rows[0][0].as_deref().unwrap().contains("\"total\": 3"));
        assert_eq!(c.run("db.orders.insertMany([{a: 1}, {a: 2}])", 10).unwrap().affected, Some(2));
        assert_eq!(c.run("db.orders.countDocuments({})", 10).unwrap().rows[0][0].as_deref(), Some("252"));
        assert!(c.run("{boom: 1}", 10).unwrap_err().contains("no such command"));
        assert_eq!(c.details("shop", "orders").unwrap().indexes[0].name, "_id_");
    }
}
