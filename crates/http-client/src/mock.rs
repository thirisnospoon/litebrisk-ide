//! A mock server: answers described in a `*.mock.http` file, served on 127.0.0.1 only.
//!
//! ```text
//! @port = 8090
//!
//! ### One item
//! # @delay 200
//! GET /items/{id}
//!
//! HTTP/1.1 200 OK
//! Content-Type: application/json
//!
//! {"id": "{{id}}"}
//! ```
//!
//! A section is a route and its answer: the method (`ANY` for all) and the path with
//! `{parameters}` (`{rest:path}` takes the rest of it, slashes too) and an optional query that
//! must be there; then the status, headers and body, all of them optional. `{{name}}` in the
//! headers and the body is a path parameter, `query.name`, a file variable or a dynamic one;
//! `< file` puts in a file of the project as it is. The file is read again when it changes.

use crate::body::{self, Kind};
use crate::client::{header, is_credential, read_chunked, read_line, Url, MAX_HEADER_LINES};
use crate::history::{Saved, MAX_SAVED_BODY};
use crate::parse::{self, BodyPart, FileVar, METHODS};
use crate::vars::{now_ms, Envs, Scope};
use std::cmp::Reverse;
use std::io::{BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

const MAX_DELAY: Duration = Duration::from_secs(60);
/// A request is read within this.
const READ_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_CONNECTIONS: usize = 64;
const MAX_REQUEST: usize = 16 << 20;
/// What [`Hit`] keeps of a request's body.
const MAX_KEPT: usize = 64 << 10;

pub fn is_mock_path(p: &Path) -> bool {
    p.file_name().is_some_and(|n| n.to_string_lossy().to_ascii_lowercase().ends_with(".mock.http"))
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Route {
    /// The line of `GET /path` (from 0).
    pub line: usize,
    /// `ANY` for every method.
    pub method: String,
    /// The path and the query as written.
    pub path: String,
    delay: Duration,
    status: u16,
    reason: String,
    headers: Vec<(String, String)>,
    body: Vec<BodyPart>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MockFile {
    vars: Vec<FileVar>,
    pub routes: Vec<Route>,
    /// Lines (from 0) that could not be read, with why; their routes are left out.
    pub problems: Vec<(usize, String)>,
}

fn status_line(t: &str) -> Option<(u16, String)> {
    let t = if t.starts_with("HTTP/") { t.split_once(' ')?.1.trim() } else { t };
    let (code, reason) = t.split_once(' ').unwrap_or((t, ""));
    let code = code.parse().ok().filter(|c| code.len() == 3 && (200..=599).contains(c))?;
    let reason = reason.trim();
    Some((code, if reason.is_empty() { reason_of(code).into() } else { reason.into() }))
}

fn reason_of(code: u16) -> &'static str {
    match code {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        422 => "Unprocessable Content",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "",
    }
}

fn header_line(l: &str) -> Option<(String, String)> {
    let (k, v) = l.split_once(':')?;
    let name = |c: char| c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c);
    (!k.is_empty() && k.chars().all(name)).then(|| (k.to_string(), v.trim().to_string()))
}

fn delay_of(t: &str) -> Option<Duration> {
    let (n, unit) = t.split_at(t.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(t.len()));
    let n: f64 = n.parse().ok()?;
    let ms = match unit.trim() {
        "" | "ms" => n,
        "s" => n * 1000.0,
        _ => return None,
    };
    Some(Duration::from_millis(ms as u64).min(MAX_DELAY))
}

pub fn parse_file(text: &str) -> MockFile {
    let lines: Vec<&str> = text.lines().collect();
    let mut f = MockFile::default();
    let mut from = 0;
    while from < lines.len() {
        let start = if lines[from].starts_with("###") { from + 1 } else { from };
        let end = lines[start..].iter().position(|l| l.starts_with("###")).map_or(lines.len(), |i| i + start);
        section(&lines, start, end, &mut f);
        from = end;
    }
    f
}

fn section(lines: &[&str], start: usize, end: usize, f: &mut MockFile) {
    let mut delay = Duration::ZERO;
    let mut i = start;
    let line = loop {
        if i >= end {
            return;
        }
        let t = lines[i].trim();
        i += 1;
        if t.is_empty() {
            continue;
        }
        if let Some((name, value)) = parse::file_var(t) {
            f.vars.push(FileVar { name: name.into(), value: value.into(), line: i - 1 });
            continue;
        }
        let Some(comment) = t.strip_prefix('#').or_else(|| t.strip_prefix("//")) else { break t };
        if let Some(d) = comment.trim().strip_prefix("@delay") {
            match delay_of(d.trim()) {
                Some(d) => delay = d,
                None => f.problems.push((i - 1, format!("Not a delay: {} (200, 200ms and 1.5s are)", d.trim()))),
            }
        }
    };
    let at = i - 1;
    let (method, path) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    let path = path.trim();
    if !METHODS.contains(&method) && method != "ANY" {
        return f.problems.push((at, format!("{method} is not a method: a route is like GET /items/{{id}}")));
    }
    if !path.starts_with('/') || path.contains(char::is_whitespace) {
        return f.problems.push((at, "The path of a route starts with / and has no spaces".into()));
    }
    while i < end && lines[i].trim().is_empty() {
        i += 1;
    }
    let (mut status, mut reason) = (200, "OK".to_string());
    if i < end {
        let t = lines[i].trim();
        if let Some(s) = status_line(t) {
            (status, reason) = s;
            i += 1;
        } else if t.starts_with("HTTP/") {
            return f.problems.push((i, "Not a status: HTTP/1.1 200 OK is one (200 to 599)".into()));
        }
    }
    let mut headers = Vec::new();
    while let Some(h) = lines[i..end].first().and_then(|l| header_line(l)) {
        headers.push(h);
        i += 1;
    }
    if i < end && lines[i].trim().is_empty() {
        i += 1;
    }
    f.routes.push(Route { line: at, method: method.into(), path: path.into(), delay, status, reason, headers, body: parse::body(&lines[i..end]) });
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())).flatten();
        out.push(hex.unwrap_or(b[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn query(q: &str) -> Vec<(String, String)> {
    let part = |s: &str| decode(&s.replace('+', " "));
    q.split('&').filter(|p| !p.is_empty()).map(|p| p.split_once('=').map_or_else(|| (part(p), String::new()), |(k, v)| (part(k), part(v)))).collect()
}

/// How exactly a route fits: the more literal its segments, the better; then its query.
type Fit = (Vec<Reverse<u8>>, usize);

impl Route {
    /// The path parameters when `path` (still encoded) and `asked` fit this route.
    fn fits(&self, path: &str, asked: &[(String, String)]) -> Option<(Fit, Vec<(String, String)>)> {
        let (own, own_query) = self.path.split_once('?').unwrap_or((&self.path, ""));
        let own_query = query(own_query);
        if !own_query.iter().all(|p| asked.contains(p)) {
            return None;
        }
        let mut params = Vec::new();
        let mut fit = Vec::new();
        let mut rest = Some(path);
        for seg in own.split('/') {
            let left = rest?;
            if let Some(name) = seg.strip_prefix('{').and_then(|s| s.strip_suffix(":path}")) {
                params.push((name.to_string(), decode(left)));
                fit.push(Reverse(2));
                rest = None;
                continue;
            }
            let (got, more) = left.split_once('/').map_or((left, None), |(a, b)| (a, Some(b)));
            rest = more;
            if let Some(name) = seg.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
                if got.is_empty() {
                    return None;
                }
                params.push((name.to_string(), decode(got)));
                fit.push(Reverse(1));
            } else if decode(seg) == decode(got) {
                fit.push(Reverse(0));
            } else {
                return None;
            }
        }
        rest.is_none().then_some(((fit, own_query.len()), params))
    }
}

/// Names and values.
type Pairs = Vec<(String, String)>;

/// The route for a request and its path parameters; without one, the methods the path has.
fn find<'a>(f: &'a MockFile, method: &str, target: &str) -> Result<(&'a Route, Pairs), Vec<&'a str>> {
    let (path, q) = target.split_once('?').unwrap_or((target, ""));
    let q = query(q);
    // How well it fits, by its path and query, then by its method.
    let mut best: Option<((Fit, u8), &Route, Pairs)> = None;
    let mut others = Vec::new();
    for r in &f.routes {
        let Some((fit, params)) = r.fits(path, &q) else { continue };
        // The method itself, then ANY, then GET for a HEAD.
        let by = match r.method.as_str() {
            m if m == method => 2,
            "ANY" => 1,
            "GET" if method == "HEAD" => 0,
            m => {
                if !others.contains(&m) {
                    others.push(m);
                }
                continue;
            }
        };
        if best.as_ref().is_none_or(|(b, ..)| (&fit, by) > (&b.0, b.1)) {
            best = Some(((fit, by), r, params));
        }
    }
    best.map(|(_, r, p)| (r, p)).ok_or(others)
}

/// A request the server answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    /// Milliseconds since the epoch.
    pub at: u64,
    pub method: String,
    pub target: String,
    pub headers: Vec<(String, String)>,
    /// Its start when it is long.
    pub body: Vec<u8>,
    pub status: u16,
    /// The line of the route that answered.
    pub line: Option<usize>,
    /// What went wrong on the server's side.
    pub note: Option<String>,
    pub took: Duration,
}

/// A running server. Dropping it stops it.
pub struct Server {
    pub port: u16,
    stop: Arc<AtomicBool>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wakes the thread that waits for connections.
        let _ = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, self.port)), Duration::from_millis(500));
    }
}

/// The time and size of a file.
type Stamp = Option<(SystemTime, u64)>;

struct Shared {
    path: PathBuf,
    root: PathBuf,
    /// The routes, and the time and size of the file they were read from.
    file: Mutex<(Stamp, Arc<MockFile>)>,
    stop: Arc<AtomicBool>,
    open: AtomicUsize,
    on: Box<dyn Fn(Hit) + Send + Sync>,
}

impl Shared {
    fn current(&self) -> Arc<MockFile> {
        let stamp = std::fs::metadata(&self.path).ok().and_then(|m| Some((m.modified().ok()?, m.len())));
        let Ok(mut f) = self.file.lock() else { return Arc::default() };
        // A file that is gone or half-written keeps the routes read last.
        if stamp.is_some() && stamp != f.0 {
            if let Ok(t) = std::fs::read_to_string(&self.path) {
                *f = (stamp, Arc::new(parse_file(&t)));
            }
        }
        f.1.clone()
    }
}

/// Serve the routes of `path` until the server is dropped. Files of answers are read inside
/// `root` only. `on` hears of every request, from the server's threads.
pub fn start(path: &Path, root: &Path, on: impl Fn(Hit) + Send + Sync + 'static) -> Result<Server, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    let file = parse_file(&text);
    let port = match file.vars.iter().rev().find(|v| v.name == "port").map(|v| v.value.trim()) {
        Some(p) => p.parse::<u16>().map_err(|_| format!("@port = {p} is not a port"))?,
        None => 0,
    };
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).map_err(|e| format!("Cannot listen on 127.0.0.1:{port} (another program may use the port): {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let stop = Arc::new(AtomicBool::new(false));
    let shared = Arc::new(Shared {
        path: path.into(),
        root: root.into(),
        file: Mutex::new((None, Arc::new(file))),
        stop: stop.clone(),
        open: AtomicUsize::new(0),
        on: Box::new(on),
    });
    std::thread::spawn(move || {
        for s in listener.incoming() {
            if shared.stop.load(Ordering::SeqCst) {
                break;
            }
            let Ok(s) = s else {
                // Out of sockets, for one: do not spin.
                std::thread::sleep(Duration::from_millis(50));
                continue;
            };
            if shared.open.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
                shared.open.fetch_sub(1, Ordering::SeqCst);
                continue;
            }
            let shared = shared.clone();
            std::thread::spawn(move || {
                serve(s, &shared);
                shared.open.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
    Ok(Server { port, stop })
}

struct Asked {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

fn read_request(s: &TcpStream) -> std::io::Result<Option<Asked>> {
    let bad = |e: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string());
    let mut r = BufReader::new(s);
    let mut line = String::new();
    if read_line(&mut r, &mut line)? == 0 {
        return Ok(None);
    }
    let mut words = line.split_whitespace();
    let (Some(method), Some(target), Some(v)) = (words.next(), words.next(), words.next()) else { return Err(bad("not an HTTP request")) };
    if !v.starts_with("HTTP/1") {
        return Err(bad("not an HTTP/1 request"));
    }
    // `GET http://127.0.0.1:8090/x`, as sent to a proxy.
    let target = if target.starts_with('/') { target.to_string() } else { Url::parse(target).map(|u| u.target).map_err(|e| bad(&e))? };
    let mut asked = Asked { method: method.into(), target, headers: Vec::new(), body: Vec::new() };
    loop {
        let mut l = String::new();
        let n = read_line(&mut r, &mut l)?;
        let l = l.trim_end();
        if n == 0 || l.is_empty() {
            break;
        }
        if asked.headers.len() >= MAX_HEADER_LINES {
            return Err(bad("too many headers"));
        }
        if let Some((k, v)) = l.split_once(':') {
            asked.headers.push((k.trim().into(), v.trim().into()));
        }
    }
    if header(&asked.headers, "expect").is_some_and(|e| e.eq_ignore_ascii_case("100-continue")) {
        (&mut &*s).write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
    }
    if header(&asked.headers, "transfer-encoding").is_some_and(|t| t.to_ascii_lowercase().contains("chunked")) {
        asked.body = read_chunked(&mut r, &mut false, MAX_REQUEST)?;
    } else if let Some(n) = header(&asked.headers, "content-length") {
        let n: usize = n.parse().map_err(|_| bad("a bad Content-Length"))?;
        if n > MAX_REQUEST {
            return Err(bad("the request is too large"));
        }
        r.take(n as u64).read_to_end(&mut asked.body)?;
    }
    Ok(Some(asked))
}

struct Answer {
    status: u16,
    reason: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    line: Option<usize>,
    note: Option<String>,
}

fn plain(status: u16, headers: Vec<(String, String)>, text: String, note: Option<String>) -> Answer {
    let mut headers = headers;
    headers.push(("Content-Type".into(), "text/plain; charset=utf-8".into()));
    Answer { status, reason: reason_of(status).into(), headers, body: text.into_bytes(), line: None, note }
}

fn answer(f: &MockFile, asked: &Asked, dir: &Path, root: &Path) -> (Answer, Duration) {
    let path = asked.target.split('?').next().unwrap_or("");
    let (route, params) = match find(f, &asked.method, &asked.target) {
        Ok(r) => r,
        Err(methods) if !methods.is_empty() => {
            let allow = methods.join(", ");
            return (plain(405, vec![("Allow".into(), allow.clone())], format!("The mock of {path} answers {allow}\n"), None), Duration::ZERO);
        }
        Err(_) => return (plain(404, Vec::new(), format!("No mock for {} {path}\n", asked.method), None), Duration::ZERO),
    };
    let json = header(&route.headers, "content-type").is_some_and(|t| t.contains("json"));
    let query = query(asked.target.split_once('?').map_or("", |(_, q)| q));
    // What the request says wins over the file's variables, which are looked for from the end.
    let mut vars = f.vars.clone();
    let named = query.into_iter().map(|(k, v)| (format!("query.{k}"), v)).chain(params);
    vars.extend(named.map(|(name, v)| FileVar { name, value: v, line: 0 }));
    // Inside JSON a value must not end the string it stands in.
    let escaped: Vec<FileVar> = vars
        .iter()
        .map(|v| if json { FileVar { value: serde_json::Value::from(v.value.as_str()).to_string().trim_matches('"').to_string(), ..v.clone() } } else { v.clone() })
        .collect();
    let envs = Envs::default();
    let scope = |vars| Scope { file: vars, before_line: usize::MAX, envs: &envs, env: None };
    // A parameter must not add headers.
    let headers = route.headers.iter().map(|(k, v)| (k.clone(), scope(&vars).substitute_known(v).replace(['\r', '\n'], " "))).collect();
    let mut body = Vec::new();
    for p in &route.body {
        match p {
            BodyPart::Text(t) => body.extend_from_slice(scope(&escaped).substitute_known(t).as_bytes()),
            BodyPart::File(name) => match crate::read_inside(&dir.join(name), root, MAX_REQUEST as u64) {
                Ok((_, bytes)) => body.extend(bytes),
                Err(e) => return (Answer { line: Some(route.line), ..plain(500, Vec::new(), format!("{e}\n"), Some(e)) }, Duration::ZERO),
            },
        }
    }
    (Answer { status: route.status, reason: route.reason.clone(), headers, body, line: Some(route.line), note: None }, route.delay)
}

fn serve(mut s: TcpStream, shared: &Shared) {
    let begun = Instant::now();
    let at = now_ms();
    let _ = s.set_read_timeout(Some(READ_TIMEOUT));
    let _ = s.set_write_timeout(Some(READ_TIMEOUT));
    let asked = match read_request(&s) {
        Ok(Some(a)) => a,
        // A browser opens connections it may not use.
        Ok(None) => return,
        Err(e) => {
            let _ = write!(s, "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            let hit = Hit {
                at,
                method: String::new(),
                target: String::new(),
                headers: Vec::new(),
                body: Vec::new(),
                status: 400,
                line: None,
                note: Some(e.to_string()),
                took: begun.elapsed(),
            };
            return (shared.on)(hit);
        }
    };
    let dir = shared.path.parent().unwrap_or(&shared.root);
    let (mut a, delay) = answer(&shared.current(), &asked, dir, &shared.root);
    while begun.elapsed() < delay {
        if shared.stop.load(Ordering::SeqCst) {
            return;
        }
        std::thread::sleep((delay - begun.elapsed().min(delay)).min(Duration::from_millis(50)));
    }
    let mut head = format!("HTTP/1.1 {} {}\r\n", a.status, a.reason);
    // The server says these itself.
    for (k, v) in a.headers.iter().filter(|(k, _)| !["content-length", "transfer-encoding", "connection"].iter().any(|o| k.eq_ignore_ascii_case(o))) {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    let empty = matches!(a.status, 204 | 304);
    if !empty {
        head.push_str(&format!("Content-Length: {}\r\n", a.body.len()));
    }
    head.push_str("Connection: close\r\n\r\n");
    let body: &[u8] = if empty || asked.method == "HEAD" { &[] } else { &a.body };
    if let Err(e) = s.write_all(head.as_bytes()).and_then(|_| s.write_all(body)).and_then(|_| s.flush()) {
        a.note = Some(format!("The answer was not taken: {e}"));
    }
    let mut kept = asked.body;
    kept.truncate(MAX_KEPT);
    let Asked { method, target, headers, .. } = asked;
    (shared.on)(Hit { at, method, target, headers, body: kept, status: a.status, line: a.line, note: a.note, took: begun.elapsed() });
}

/// A route that gives a saved answer again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Made {
    /// The section to append.
    pub text: String,
    /// The answer's body when the format cannot hold it as it is: it goes to the file named in
    /// `text`.
    pub file: Option<Vec<u8>>,
}

/// The first lines of a new mock file.
pub const HEAD: &str = "# A mock server: Run in the gutter starts it on 127.0.0.1.\n@port = 8090\n\n";

/// `side_file`: the name of the file for a body that needs one. Headers about how the answer
/// was sent, and those that carry secrets, are left out.
pub fn from_answer(s: &Saved, side_file: &str) -> Result<Made, String> {
    let status = s.status.ok_or("There is no answer to make a mock from: the request failed")?;
    if s.size > MAX_SAVED_BODY {
        return Err(format!("The answer is over {} and was not saved whole", body::size(MAX_SAVED_BODY)));
    }
    if body::kind(&s.headers, &s.body) == Kind::Binary {
        return Err("The answer is binary, and its bytes are not saved".into());
    }
    let target = Url::parse(&s.url)?.target;
    let mut text = format!("### {}\n{} {target}\n\nHTTP/1.1 {status} {}\n", s.title.replace(['\r', '\n'], " "), s.method, s.reason);
    let dropped = ["content-length", "transfer-encoding", "content-encoding", "connection", "keep-alive", "date", "server"];
    for (k, v) in &s.headers {
        if !dropped.iter().any(|d| k.eq_ignore_ascii_case(d)) && !is_credential(k) && !v.contains("{{") && header_line(&format!("{k}: {v}")).is_some() {
            text.push_str(&format!("{k}: {v}\n"));
        }
    }
    let shown = String::from_utf8_lossy(&s.body);
    let own = |l: &str| ["###", "<", ">"].iter().any(|p| l.starts_with(p));
    let as_is = !shown.contains("{{") && !shown.contains('\r') && !shown.lines().any(own) && shown.trim_end() == shown;
    if s.body.is_empty() {
        return Ok(Made { text, file: None });
    }
    text.push_str(&if as_is { format!("\n{shown}\n") } else { format!("\n< ./{side_file}\n") });
    Ok(Made { text, file: (!as_is).then(|| s.body.clone()) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{send, Cancel, Prepared, Response};
    use std::sync::mpsc;

    const FILE: &str = "@who = мир\n\n### One\n# @delay 0.12s\nGET /items/{id}\n\nHTTP/1.1 200 OK\nContent-Type: application/json\nX-Id: {{id}}\n\n{\"id\": \"{{id}}\", \"q\": \"{{query.q}}\", \"hi\": \"{{who}}\", \"no\": \"{{nope}}\"}\n\n### Exact\nGET /items/new\n201\n\n### Query\nGET /items/new?draft=1\n\nHTTP/1.1 202\n\n### File\nANY /files/{rest:path}\n\n< ./a b.txt\n\n### Out\nGET /out\n\n< ../secret.txt\n### Gone\nDELETE /items/{id}\n204\n";

    fn project(name: &str, text: &str) -> (PathBuf, PathBuf) {
        let base = std::env::temp_dir().join(format!("litebrisk-mock-{name}-{}", std::process::id()));
        let root = base.join("проєкт");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(base.join("secret.txt"), "secret").unwrap();
        std::fs::write(root.join("a b.txt"), "{{who}} \u{1F600}\n").unwrap();
        let p = root.join("server.mock.http");
        std::fs::write(&p, text).unwrap();
        (root, p)
    }

    fn ask(port: u16, method: &str, target: &str, body: &str) -> Response {
        let r = Prepared {
            method: method.into(),
            url: format!("http://127.0.0.1:{port}{target}"),
            headers: Vec::new(),
            body: body.into(),
            follow_redirects: false,
            timeout: Duration::from_secs(10),
            connect_timeout: Duration::from_secs(5),
        };
        send(&r, &Cancel::default()).unwrap()
    }

    #[test]
    fn answers_as_described() {
        let (root, path) = project("serve", FILE);
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let s = start(&path, &root, move |h| tx.lock().unwrap().send(h).unwrap()).unwrap();
        let begun = Instant::now();
        let r = ask(s.port, "GET", "/items/%22x%0d%0aY:1?q=a+b", "");
        assert!(begun.elapsed() >= Duration::from_millis(110));
        assert_eq!((r.status, r.header("x-id"), r.header("y")), (200, Some("\"x  Y:1"), None));
        let v: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(v, serde_json::json!({"id": "\"x\r\nY:1", "q": "a b", "hi": "мир", "no": "{{nope}}"}));
        let hit = rx.recv().unwrap();
        assert_eq!((hit.method.as_str(), hit.line, hit.status), ("GET", Some(4), 200));
        assert_eq!((ask(s.port, "GET", "/items/new", "").status, ask(s.port, "GET", "/items/new?x=2&draft=1", "").status), (201, 202));
        let r = ask(s.port, "POST", "/files/a/b", "sent");
        assert_eq!(r.body, "{{who}} \u{1F600}\n".as_bytes(), "a file is served as it is");
        let r = ask(s.port, "GET", "/out", "");
        assert_eq!(r.status, 500);
        assert!(!r.body.windows(6).any(|w| w == b"secret\"") && String::from_utf8_lossy(&r.body).contains("outside the project"));
        assert_eq!(ask(s.port, "DELETE", "/items/1", "").status, 204);
        let r = ask(s.port, "PUT", "/items/1", "");
        assert_eq!((r.status, r.header("allow")), (405, Some("GET, DELETE")));
        assert_eq!((ask(s.port, "GET", "/items/", "").status, ask(s.port, "GET", "/items/1/2", "").status), (404, 404));
        assert_eq!(ask(s.port, "HEAD", "/items/new", "").status, 201);
        assert_eq!(rx.iter().nth(2).unwrap().body, b"sent");
        // A change of the file counts at once.
        std::fs::write(&path, "GET /now\n\nchanged!\n").unwrap();
        assert_eq!(ask(s.port, "GET", "/now", "").body, b"changed!");
        // The port of a running server is taken, and free after it.
        std::fs::write(root.join("b.mock.http"), format!("@port = {}\nGET /\n", s.port)).unwrap();
        assert!(start(&root.join("b.mock.http"), &root, |_| {}).is_err());
        let port = s.port;
        drop(s);
        let mut free = false;
        for _ in 0..40 {
            free = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok();
            if free {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(free);
    }

    #[test]
    fn bad_requests_do_not_stop_it() {
        let (root, path) = project("bad", "GET /\n");
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let s = start(&path, &root, move |h| tx.lock().unwrap().send(h).unwrap()).unwrap();
        for bad in ["nonsense\r\n\r\n", "POST / HTTP/1.1\r\nContent-Length: 99999999999\r\n\r\n", "PRI * HTTP/2.0\r\n\r\n"] {
            let mut c = TcpStream::connect(("127.0.0.1", s.port)).unwrap();
            c.write_all(bad.as_bytes()).unwrap();
            assert_eq!(rx.recv().unwrap().status, 400, "{bad}");
        }
        assert_eq!(ask(s.port, "GET", "/", "").status, 200);
    }

    #[test]
    fn problems_have_lines() {
        let f = parse_file("### a\nFETCH /x\n### b\r\n# @delay soon\r\nGET /b\r\n### c\nGET c\n### d\nGET /d\n\nHTTP/1.1 999 X\n###\n");
        assert_eq!(f.problems.iter().map(|p| p.0).collect::<Vec<_>>(), [1, 3, 6, 10]);
        assert_eq!(f.routes.iter().map(|r| (r.line, r.path.as_str())).collect::<Vec<_>>(), [(4, "/b")]);
        assert_eq!(parse_file(""), MockFile::default());
    }

    #[test]
    fn from_a_saved_answer() {
        let mut s = Saved {
            title: "List".into(),
            method: "GET".into(),
            url: "http://h:1/a/ї?x=1".into(),
            status: Some(200),
            reason: "OK".into(),
            headers: [("Content-Type", "application/json"), ("Content-Length", "9"), ("Set-Cookie", "s=1"), ("ETag", "\"1\"")].map(|(k, v)| (k.to_string(), v.to_string())).to_vec(),
            body: b"{\"a\": 1}".to_vec(),
            ..Default::default()
        };
        let m = from_answer(&s, "mock-1.txt").unwrap();
        assert_eq!(m.file, None);
        assert_eq!(m.text, "### List\nGET /a/%D1%97?x=1\n\nHTTP/1.1 200 OK\nContent-Type: application/json\nETag: \"1\"\n\n{\"a\": 1}\n");
        let f = parse_file(&m.text);
        assert!(find(&f, "GET", "/a/%d1%97?x=1").is_ok() && find(&f, "GET", "/a/%d1%97").is_err());
        s.body = b"a\n### b\n{{c}}".to_vec();
        let m = from_answer(&s, "mock-1.txt").unwrap();
        assert!(m.text.ends_with("\n\n< ./mock-1.txt\n") && m.file == Some(s.body.clone()));
        s.headers = vec![("Content-Type".into(), "image/png".into())];
        assert!(from_answer(&s, "x").is_err());
        s.status = None;
        assert!(from_answer(&s, "x").is_err());
    }
}
