//! What the small servers of the client share: a listener on 127.0.0.1 only, a thread for each
//! connection, reading one request and writing one answer.

use crate::client::{header, read_chunked, read_line, Url, MAX_HEADER_LINES};
use std::io::{BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// A request is read within this.
pub(crate) const READ_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_CONNECTIONS: usize = 64;
const MAX_REQUEST: usize = 16 << 20;

/// A running server. Dropping it stops it.
pub struct Server {
    pub port: u16,
    stop: Arc<AtomicBool>,
    waits: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wakes the thread that waits for connections.
        let woken = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, self.port)), Duration::from_millis(500)).is_ok();
        // The port is free after this: the same one may be asked for at once.
        if let Some(w) = self.waits.take().filter(|_| woken) {
            let _ = w.join();
        }
    }
}

/// Hands every connection to `serve`, on a thread of its own, until the server is dropped;
/// `serve` can see that it was. Port 0 takes a free one.
pub(crate) fn listen(port: u16, serve: impl Fn(TcpStream, &AtomicBool) + Send + Sync + 'static) -> Result<Server, String> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).map_err(|e| format!("Cannot listen on 127.0.0.1:{port} (another program may use the port): {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let stop = Arc::new(AtomicBool::new(false));
    let shared = Arc::new((serve, stop.clone(), AtomicUsize::new(0)));
    let waits = std::thread::spawn(move || {
        for s in listener.incoming() {
            let (_, stop, open) = &*shared;
            if stop.load(Ordering::SeqCst) {
                break;
            }
            let Ok(s) = s else {
                // Out of sockets, for one: do not spin.
                std::thread::sleep(Duration::from_millis(50));
                continue;
            };
            if open.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
                open.fetch_sub(1, Ordering::SeqCst);
                continue;
            }
            let shared = shared.clone();
            std::thread::spawn(move || {
                let (serve, stop, open) = &*shared;
                serve(s, stop);
                open.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
    Ok(Server { port, stop, waits: Some(waits) })
}

pub(crate) struct Asked {
    pub method: String,
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// One request; None when the connection was closed without one.
pub(crate) fn read_request(s: &TcpStream) -> std::io::Result<Option<Asked>> {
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
        if asked.body.len() < n {
            return Err(bad("the request ended before its body did"));
        }
    }
    Ok(Some(asked))
}

/// Writes one answer; the connection closes after it. The headers about how it is sent are
/// this server's own.
pub(crate) fn write_answer(s: &mut TcpStream, method: &str, status: u16, reason: &str, headers: &[(String, String)], body: &[u8]) -> std::io::Result<()> {
    let mut head = format!("HTTP/1.1 {status} {reason}\r\n");
    for (k, v) in headers.iter().filter(|(k, _)| !["content-length", "transfer-encoding", "connection"].iter().any(|o| k.eq_ignore_ascii_case(o))) {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    let empty = matches!(status, 204 | 304);
    if !empty {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    head.push_str("Connection: close\r\n\r\n");
    s.write_all(head.as_bytes())?;
    if !empty && method != "HEAD" {
        s.write_all(body)?;
    }
    s.flush()
}

pub(crate) fn status_line(t: &str) -> Option<(u16, String)> {
    let t = if t.starts_with("HTTP/") { t.split_once(' ')?.1.trim() } else { t };
    let (code, reason) = t.split_once(' ').unwrap_or((t, ""));
    let code = code.parse().ok().filter(|c| code.len() == 3 && (200..=599).contains(c))?;
    let reason = reason.trim();
    Some((code, if reason.is_empty() { reason_of(code).into() } else { reason.into() }))
}

pub(crate) fn reason_of(code: u16) -> &'static str {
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

pub(crate) fn header_line(l: &str) -> Option<(String, String)> {
    let (k, v) = l.split_once(':')?;
    let name = |c: char| c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c);
    (!k.is_empty() && k.chars().all(name)).then(|| (k.to_string(), v.trim().to_string()))
}
