//! A page of the user's own server that reloads itself in the browser: a small server on
//! 127.0.0.1 in front of a local one. Pages go through it with one script added, which reloads
//! the tab when [`LivePage::reload`] is called; everything else goes through as it is.

use crate::client::{header, read_chunked, read_line, MAX_HEADER_LINES};
use crate::local::{self, read_request, reason_of, write_answer, Asked, Server, READ_TIMEOUT};
use std::io::{BufReader, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SCRIPT_PATH: &str = "/__litebrisk/reload.js";
const EVENTS_PATH: &str = "/__litebrisk/events";
const SCRIPT: &str = "(() => {\n  const events = new EventSource(\"/__litebrisk/events\");\n  events.onmessage = () => location.reload();\n  events.onerror = () => events.close();\n})();\n";
const TAG: &str = "<script src=\"/__litebrisk/reload.js\" async></script>";
/// A server that restarts after a change is waited for this long.
const RESTART: Duration = Duration::from_secs(10);
/// A page the user's code takes long to make.
const ANSWER: Duration = Duration::from_secs(300);
/// A larger page goes through without the script.
const MAX_PAGE: usize = 16 << 20;

/// The open tabs, by the connection each waits on.
#[derive(Default)]
struct Tabs {
    open: Mutex<Vec<(u64, TcpStream)>>,
    next: AtomicU64,
}

/// Dropping it stops the server; the pages stay as they are.
pub struct LivePage {
    /// Some until it is dropped.
    server: Option<Server>,
    pub port: u16,
    tabs: Arc<Tabs>,
}

impl Drop for LivePage {
    fn drop(&mut self) {
        // First no new ones, then the threads that wait on the open ones end.
        self.server = None;
        for (_, s) in self.tabs.open.lock().map(|mut t| std::mem::take(&mut *t)).unwrap_or_default() {
            let _ = s.shutdown(Shutdown::Both);
        }
    }
}

impl LivePage {
    /// In front of the server at `host:port` (plain HTTP, a loopback address).
    pub fn start(host: &str, port: u16) -> Result<LivePage, String> {
        let tabs = Arc::new(Tabs::default());
        let (to, shared) = (Upstream { host: host.into(), port }, tabs.clone());
        // The port is known only once it listens, and the first connection comes after that.
        let own = Arc::new(std::sync::OnceLock::new());
        let known = own.clone();
        let server = local::listen(0, move |s, stop| {
            let _ = pass(s, &to, *known.wait(), &shared, stop);
        })?;
        let port = server.port;
        let _ = own.set(port);
        Ok(LivePage { server: Some(server), port, tabs })
    }

    /// Reloads the tabs that show a page of the server, and says how many there are.
    pub fn reload(&self) -> usize {
        let Ok(mut tabs) = self.tabs.open.lock() else { return 0 };
        tabs.retain_mut(|(_, s)| s.write_all(b"data: reload\n\n").and_then(|_| s.flush()).is_ok());
        tabs.len()
    }

    pub fn tabs(&self) -> usize {
        self.tabs.open.lock().map_or(0, |t| t.len())
    }
}

struct Upstream {
    host: String,
    port: u16,
}

impl Upstream {
    fn place(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }

    fn connect(&self) -> std::io::Result<TcpStream> {
        let mut last = std::io::Error::new(std::io::ErrorKind::NotFound, "the address has no host");
        for a in (self.host.trim_matches(['[', ']']), self.port).to_socket_addrs()? {
            match TcpStream::connect_timeout(&a, Duration::from_secs(5)) {
                Ok(s) => return Ok(s),
                Err(e) => last = e,
            }
        }
        Err(last)
    }
}

/// `value` with its origin `from` changed to `to`; None when it has another one.
fn move_origin(value: &str, from: &[String], to: &str) -> Option<String> {
    let rest = from.iter().find_map(|f| value.strip_prefix(f.as_str()))?;
    (rest.is_empty() || rest.starts_with('/')).then(|| format!("{to}{rest}"))
}

fn pass(mut s: TcpStream, to: &Upstream, own_port: u16, tabs: &Tabs, stop: &AtomicBool) -> std::io::Result<()> {
    s.set_read_timeout(Some(READ_TIMEOUT))?;
    s.set_write_timeout(Some(READ_TIMEOUT))?;
    let Some(asked) = read_request(&s)? else { return Ok(()) };
    let text = |s: &mut TcpStream, status: u16, kind: &str, body: &str| {
        let headers = [("Content-Type".to_string(), format!("{kind}; charset=utf-8")), ("Cache-Control".into(), "no-store".into())];
        write_answer(s, &asked.method, status, reason_of(status), &headers, body.as_bytes())
    };
    // The host is rewritten below, so the user's server cannot tell a site that points its name
    // at this address; it is turned away here.
    let names = [format!("127.0.0.1:{own_port}"), format!("localhost:{own_port}"), format!("[::1]:{own_port}")];
    let host = header(&asked.headers, "host").unwrap_or("").to_ascii_lowercase();
    if !names.contains(&host) {
        return text(&mut s, 403, "text/plain", "This address is for this computer only.\n");
    }
    match asked.target.split('?').next().unwrap_or("") {
        SCRIPT_PATH => return text(&mut s, 200, "text/javascript", SCRIPT),
        EVENTS_PATH => return wait(s, tabs, stop),
        _ => {}
    }
    let origins = names.map(|n| format!("http://{n}"));
    let there = format!("http://{}", to.place());
    let socket = header(&asked.headers, "upgrade").is_some();
    let mut head = format!("{} {} HTTP/1.1\r\nHost: {}\r\n", asked.method, asked.target, to.place());
    for (k, v) in &asked.headers {
        let k_low = k.to_ascii_lowercase();
        match k_low.as_str() {
            "host" | "content-length" | "transfer-encoding" | "expect" | "keep-alive" | "proxy-connection" => continue,
            // A page has to come as text for the script to be put in.
            "accept-encoding" => continue,
            "connection" if !socket => continue,
            "origin" | "referer" => head.push_str(&format!("{k}: {}\r\n", move_origin(v, &origins, &there).unwrap_or_else(|| v.clone()))),
            _ => head.push_str(&format!("{k}: {v}\r\n")),
        }
    }
    if !asked.body.is_empty() || matches!(asked.method.as_str(), "POST" | "PUT" | "PATCH") {
        head.push_str(&format!("Content-Length: {}\r\n", asked.body.len()));
    }
    if !socket {
        head.push_str("Connection: close\r\n");
    }
    head.push_str("\r\n");
    let (mut from, line, headers) = match ask(to, &asked, head.as_bytes(), stop) {
        Ok(a) => a,
        Err(e) => {
            let page = format!(
                "<!DOCTYPE html><title>No answer</title><body style=\"font-family: sans-serif; margin: 3em\"><h1>The server does not answer</h1><p>{}: {}</p><p>This page reloads after the next change.</p>{TAG}</body>\n",
                to.place(),
                e.to_string().replace('&', "&amp;").replace('<', "&lt;")
            );
            return text(&mut s, 502, "text/html", &page);
        }
    };
    let status: u16 = line.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(502);
    let own_origin = format!("http://{host}");
    let headers: Vec<(String, String)> = headers
        .into_iter()
        .map(|(k, v)| {
            let moved = (k.eq_ignore_ascii_case("location") || k.eq_ignore_ascii_case("access-control-allow-origin")).then(|| move_origin(&v, std::slice::from_ref(&there), &own_origin)).flatten();
            (k, moved.unwrap_or(v))
        })
        .collect();
    let length = header(&headers, "content-length").and_then(|n| n.parse::<usize>().ok());
    let is_page = header(&headers, "content-type").is_some_and(|t| t.trim_start().to_ascii_lowercase().starts_with("text/html"))
        && header(&headers, "content-encoding").is_none()
        && length.is_none_or(|n| n <= MAX_PAGE)
        && asked.method != "HEAD"
        && status != 101;
    if is_page {
        let mut body = Vec::new();
        if header(&headers, "transfer-encoding").is_some_and(|t| t.to_ascii_lowercase().contains("chunked")) {
            body = read_chunked(&mut from, &mut false, MAX_PAGE)?;
        } else {
            from.take(length.unwrap_or(MAX_PAGE) as u64).read_to_end(&mut body)?;
        }
        let reason = line.splitn(3, ' ').nth(2).unwrap_or("").to_string();
        return write_answer(&mut s, &asked.method, status, &reason, &headers, &with_script(body));
    }
    let mut head = format!("{line}\r\n");
    for (k, v) in &headers {
        // Each answer has its connection, so its end is the end of the body too.
        if status == 101 || !k.eq_ignore_ascii_case("connection") && !k.eq_ignore_ascii_case("keep-alive") {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
    }
    if status != 101 {
        head.push_str("Connection: close\r\n");
    }
    head.push_str("\r\n");
    s.write_all(head.as_bytes())?;
    if status == 101 {
        return relay(s, from);
    }
    std::io::copy(&mut from, &mut s)?;
    s.flush()
}

/// The script before the end of the page's body, or at the end of what has none.
fn with_script(body: Vec<u8>) -> Vec<u8> {
    let end = b"</body";
    let at = body.windows(end.len()).rposition(|w| w.eq_ignore_ascii_case(end)).unwrap_or(body.len());
    let mut out = body[..at].to_vec();
    out.extend_from_slice(TAG.as_bytes());
    out.extend_from_slice(&body[at..]);
    out
}

/// Holds the connection of a tab until the browser closes it.
fn wait(mut s: TcpStream, tabs: &Tabs, stop: &AtomicBool) -> std::io::Result<()> {
    s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n: open\n\n")?;
    s.flush()?;
    s.set_read_timeout(None)?;
    let id = tabs.next.fetch_add(1, Ordering::SeqCst);
    let kept = s.try_clone()?;
    tabs.open.lock().map_err(|_| std::io::Error::other("the server has failed"))?.push((id, kept));
    let mut byte = [0; 64];
    while !stop.load(Ordering::SeqCst) && matches!(s.read(&mut byte), Ok(n) if n > 0) {}
    if let Ok(mut t) = tabs.open.lock() {
        t.retain(|(i, _)| *i != id);
    }
    Ok(())
}

type Head = (BufReader<TcpStream>, String, Vec<(String, String)>);

/// Sends the request on and reads the head of the answer. What only reads is sent again while
/// the server restarts after a change.
fn ask(to: &Upstream, asked: &Asked, head: &[u8], stop: &AtomicBool) -> std::io::Result<Head> {
    let begun = Instant::now();
    loop {
        let got = to.connect().and_then(|mut up| {
            up.set_read_timeout(Some(ANSWER))?;
            up.set_write_timeout(Some(READ_TIMEOUT))?;
            up.write_all(head)?;
            up.write_all(&asked.body)?;
            up.flush()?;
            let mut r = BufReader::new(up);
            loop {
                let (line, headers) = answer_head(&mut r)?;
                // `100 Continue` and early hints come before the answer.
                if !line.split(' ').nth(1).is_some_and(|c| c.starts_with('1') && c != "101") {
                    return Ok((r, line, headers));
                }
            }
        });
        match got {
            Ok(a) => return Ok(a),
            Err(e) => {
                let waits = matches!(e.kind(), std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted | std::io::ErrorKind::UnexpectedEof);
                if !waits || !matches!(asked.method.as_str(), "GET" | "HEAD") || begun.elapsed() > RESTART || stop.load(Ordering::SeqCst) {
                    return Err(e);
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }
}

fn answer_head(r: &mut BufReader<TcpStream>) -> std::io::Result<(String, Vec<(String, String)>)> {
    let bad = |e: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string());
    let mut line = String::new();
    if read_line(r, &mut line)? == 0 {
        return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "the server closed the connection without an answer"));
    }
    let line = line.trim_end().to_string();
    if !line.starts_with("HTTP/1") {
        return Err(bad("the server does not speak HTTP/1"));
    }
    let mut headers = Vec::new();
    loop {
        let mut l = String::new();
        let n = read_line(r, &mut l)?;
        let l = l.trim_end();
        if n == 0 || l.is_empty() {
            return Ok((line, headers));
        }
        if headers.len() >= MAX_HEADER_LINES {
            return Err(bad("too many headers"));
        }
        if let Some((k, v)) = l.split_once(':') {
            headers.push((k.trim().into(), v.trim().into()));
        }
    }
}

/// Both ways of a WebSocket until one side ends.
fn relay(browser: TcpStream, mut from: BufReader<TcpStream>) -> std::io::Result<()> {
    let up = from.get_ref().try_clone()?;
    let (mut a, mut b) = (browser.try_clone()?, up.try_clone()?);
    for s in [&browser, &up] {
        s.set_read_timeout(None)?;
    }
    let there = std::thread::spawn(move || {
        let _ = std::io::copy(&mut a, &mut b);
        let _ = b.shutdown(Shutdown::Both);
    });
    let mut out = &browser;
    let r = std::io::copy(&mut from, &mut out);
    let _ = browser.shutdown(Shutdown::Both);
    let _ = there.join();
    r.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{send, Cancel, Prepared, Response};
    use std::net::{Ipv4Addr, TcpListener};

    /// A site: `/` is a page, `/data` is not, `/go` leads to `/`, `/ws` echoes.
    fn site(l: TcpListener) {
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                std::thread::spawn(move || {
                    let Ok(Some(a)) = read_request(&s) else { return };
                    let place = s.local_addr().unwrap();
                    let host = header(&a.headers, "host").unwrap_or("").to_string();
                    let html = [("Content-Type".to_string(), "text/html; charset=utf-8".to_string())];
                    let r = match a.target.as_str() {
                        "/" => write_answer(&mut s, &a.method, 200, "OK", &html, format!("<html><BODY>Привіт {host} {}</BODY></html>", header(&a.headers, "origin").unwrap_or("-")).as_bytes()),
                        "/chunks" => s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nTransfer-Encoding: chunked\r\n\r\n3\r\n<p>\r\n2\r\nhi\r\n0\r\n\r\n"),
                        "/go" => write_answer(&mut s, &a.method, 302, "Found", &[("Location".into(), format!("http://{place}/"))], &[]),
                        "/ws" => {
                            s.write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n").unwrap();
                            let mut b = [0; 4];
                            s.read_exact(&mut b).unwrap();
                            s.write_all(&b)
                        }
                        _ => write_answer(&mut s, &a.method, 200, "OK", &[("Content-Type".into(), "application/json".into())], &a.body),
                    };
                    r.unwrap();
                });
            }
        });
    }

    fn started() -> (LivePage, u16) {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        site(l);
        (LivePage::start("127.0.0.1", port).unwrap(), port)
    }

    fn get(p: &LivePage, path: &str, headers: &[(&str, &str)]) -> Response {
        let req = Prepared {
            method: "GET".into(),
            url: format!("http://127.0.0.1:{}{path}", p.port),
            headers: headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            body: Vec::new(),
            follow_redirects: false,
            timeout: Duration::from_secs(20),
            connect_timeout: Duration::from_secs(5),
        };
        send(&req, &Cancel::default()).unwrap()
    }

    fn until(mut ok: impl FnMut() -> bool) {
        let begun = Instant::now();
        while !ok() {
            assert!(begun.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn pages_get_the_script_and_the_rest_does_not() {
        let (p, port) = started();
        let own = format!("http://127.0.0.1:{}", p.port);
        let r = get(&p, "/", &[("Origin", &own)]);
        assert_eq!(String::from_utf8(r.body).unwrap(), format!("<html><BODY>Привіт 127.0.0.1:{port} http://127.0.0.1:{port}{TAG}</BODY></html>"));
        // Another site's request stays another site's.
        let r = get(&p, "/", &[("Origin", "http://evil.example")]);
        assert!(String::from_utf8(r.body).unwrap().contains("http://evil.example"));
        assert_eq!(get(&p, "/chunks", &[]).body, format!("<p>hi{TAG}").as_bytes());
        assert_eq!(get(&p, "/go", &[]).header("location"), Some(format!("{own}/").as_str()));
        assert_eq!(get(&p, "/data", &[]).body, b"");
        assert_eq!(get(&p, SCRIPT_PATH, &[]).body, SCRIPT.as_bytes());
        assert_eq!(get(&p, "/", &[("Host", "evil.example")]).status, 403);
    }

    #[test]
    fn a_tab_is_reloaded_and_forgotten() {
        let (p, _) = started();
        assert_eq!(p.reload(), 0);
        let mut tab = TcpStream::connect((Ipv4Addr::LOCALHOST, p.port)).unwrap();
        tab.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        write!(tab, "GET {EVENTS_PATH} HTTP/1.1\r\nHost: localhost:{}\r\n\r\n", p.port).unwrap();
        until(|| p.tabs() == 1);
        assert_eq!(p.reload(), 1);
        let mut got = String::new();
        let mut b = [0; 256];
        while !got.contains("data: reload\n\n") {
            let n = tab.read(&mut b).unwrap();
            assert!(n > 0);
            got.push_str(std::str::from_utf8(&b[..n]).unwrap());
        }
        drop(tab);
        until(|| p.tabs() == 0);
        // Stopping ends the tabs' connections.
        let mut tab = TcpStream::connect((Ipv4Addr::LOCALHOST, p.port)).unwrap();
        tab.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        write!(tab, "GET {EVENTS_PATH} HTTP/1.1\r\nHost: localhost:{}\r\n\r\n", p.port).unwrap();
        until(|| p.tabs() == 1);
        drop(p);
        while matches!(tab.read(&mut b), Ok(n) if n > 0) {}
    }

    #[test]
    fn a_socket_goes_through() {
        let (p, _) = started();
        let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, p.port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        write!(s, "GET /ws HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n", p.port).unwrap();
        let mut got = String::new();
        let mut b = [0; 256];
        while !got.ends_with("\r\n\r\n") {
            let n = s.read(&mut b).unwrap();
            assert!(n > 0, "{got}");
            got.push_str(std::str::from_utf8(&b[..n]).unwrap());
        }
        assert!(got.starts_with("HTTP/1.1 101"), "{got}");
        s.write_all(b"ping").unwrap();
        let mut echo = Vec::new();
        s.read_to_end(&mut echo).unwrap();
        assert_eq!(echo, b"ping");
    }

    #[test]
    fn a_restart_is_waited_for() {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l);
        let p = LivePage::start("127.0.0.1", port).unwrap();
        let begun = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            site(TcpListener::bind((Ipv4Addr::LOCALHOST, port)).unwrap());
        });
        assert_eq!(get(&p, "/", &[]).status, 200);
        begun.join().unwrap();
    }
}
