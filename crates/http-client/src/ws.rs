//! A WebSocket client (RFC 6455) for the `WEBSOCKET` requests of `.http` files, over the
//! connection of [`crate::client`] (so `wss://` too). One thread owns a session: it sends what
//! it is told to, answers pings, and reports messages, pongs and the end as [`Event`]s.
//!
//! No extensions are offered, so messages are never compressed.

use crate::client::{connect, header, read_line, Cancel, Conn, Prepared, Url, DEFAULTS, MAX_HEADER_LINES};
use crate::encode::base64;
use crate::vars::random_u64;
use sha1::{Digest, Sha1};
use std::collections::VecDeque;
use std::io::{BufReader, Write};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};

const CONTINUATION: u8 = 0;
const TEXT: u8 = 1;
const BINARY: u8 = 2;
const CLOSE: u8 = 8;
const PING: u8 = 9;
const PONG: u8 = 10;

/// The largest message accepted, all its frames together.
pub const MAX_MESSAGE: usize = 64 << 20;
/// How long the server has to answer a close.
const CLOSE_WAIT: Duration = Duration::from_secs(3);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Data {
    Text(String),
    Binary(Vec<u8>),
}

impl Data {
    /// Text when the bytes are UTF-8.
    pub fn new(bytes: Vec<u8>) -> Data {
        String::from_utf8(bytes).map_or_else(|e| Data::Binary(e.into_bytes()), Data::Text)
    }

    pub fn bytes(&self) -> &[u8] {
        match self {
            Data::Text(t) => t.as_bytes(),
            Data::Binary(b) => b,
        }
    }
}

/// A message of the `.http` file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outgoing {
    /// Messages from the server to wait for before it is sent.
    pub wait: usize,
    pub data: Data,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// Connected, with the headers of the server's answer.
    Open(Vec<(String, String)>),
    Sent(Data),
    Received(Data),
    /// The server pinged; the pong is sent.
    Ping,
    /// The answer to [`Session::ping`], and how long it took.
    Pong(Duration),
    /// The session ended with a close frame: its code and reason.
    Closed(Option<u16>, String),
    /// It could not be opened, or broke off.
    Failed(String),
}

enum Command {
    Send(Data),
    Ping,
    Close,
}

/// A running session. Dropping it breaks the connection off.
pub struct Session {
    tx: Sender<Command>,
    cancel: Cancel,
}

impl Session {
    pub fn send(&self, data: Data) {
        let _ = self.tx.send(Command::Send(data));
    }

    pub fn ping(&self) {
        let _ = self.tx.send(Command::Ping);
    }

    /// Say goodbye and wait shortly for the server's; [`Event::Closed`] follows.
    pub fn close(&self) {
        let _ = self.tx.send(Command::Close);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// Open the session of `req` on a thread of its own and send `script` in it. The last event is
/// `Closed` or `Failed`.
pub fn open(req: Prepared, script: Vec<Outgoing>, on: impl Fn(Event) + Send + 'static) -> Session {
    let (tx, rx) = channel();
    let cancel = Cancel::default();
    let session = Session { tx, cancel: cancel.clone() };
    std::thread::spawn(move || {
        let end = run(&req, script.into(), &rx, &cancel, &on).unwrap_or_else(|e| Event::Failed(if cancel.is_cancelled() { "Cancelled".into() } else { e }));
        on(end);
    });
    session
}

/// `ws://` and `wss://` as the client knows them; without a scheme `ws://`.
fn http_url(url: &str) -> Result<Url, String> {
    let url = url.trim();
    let (tls, rest) = match url.split_once("://") {
        Some((s, r)) if ["ws", "http"].iter().any(|x| s.eq_ignore_ascii_case(x)) => (false, r),
        Some((s, r)) if ["wss", "https"].iter().any(|x| s.eq_ignore_ascii_case(x)) => (true, r),
        Some((s, _)) => return Err(format!("Unsupported scheme '{s}' (ws and wss are)")),
        None => (false, url),
    };
    Url::parse(&format!("{}://{rest}", if tls { "https" } else { "http" }))
}

/// What the server must answer to `key`.
pub fn accept_key(key: &str) -> String {
    base64(&Sha1::digest(format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11")))
}

type Headers = Vec<(String, String)>;

/// The opening handshake; what the server sent right after it stays in the reader.
fn handshake(req: &Prepared, cancel: &Cancel) -> Result<(BufReader<Conn>, Headers), String> {
    let url = http_url(&req.url)?;
    let mut conn = connect(&url, req, cancel, &DEFAULTS)?;
    let key = base64(&[random_u64().to_le_bytes(), random_u64().to_le_bytes()].concat());
    let own = ["connection", "upgrade", "sec-websocket-key", "sec-websocket-version", "sec-websocket-extensions", "content-type", "content-length"];
    let mut head = format!("GET {} HTTP/1.1\r\n", url.target);
    if header(&req.headers, "host").is_none() {
        head.push_str(&format!("Host: {}\r\n", url.host_header()));
    }
    for (k, v) in req.headers.iter().filter(|(k, _)| !own.iter().any(|o| k.eq_ignore_ascii_case(o))) {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str(&format!("Connection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {key}\r\n\r\n"));
    conn.write_all(head.as_bytes()).and_then(|_| conn.flush()).map_err(|e| format!("Sending the request: {e}"))?;
    let mut r = BufReader::with_capacity(64 << 10, conn);
    let mut line = String::new();
    read_line(&mut r, &mut line).map_err(|e| format!("Waiting for the server: {e}"))?;
    let status = line.trim_end().to_string();
    if status.is_empty() {
        return Err("The server closed the connection without a response".into());
    }
    let mut headers = Vec::new();
    for _ in 0..MAX_HEADER_LINES {
        let mut l = String::new();
        let n = read_line(&mut r, &mut l).map_err(|e| format!("Reading the headers: {e}"))?;
        let l = l.trim_end();
        if n == 0 || l.is_empty() {
            break;
        }
        if let Some((k, v)) = l.split_once(':') {
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    let answer = status.split_once(' ').map_or("", |(_, s)| s).chars().take(80).collect::<String>();
    if !status.starts_with("HTTP/") || !answer.starts_with("101") {
        return Err(format!("The server did not open a WebSocket: it answered {}", if answer.is_empty() { &status } else { &answer }));
    }
    if header(&headers, "sec-websocket-accept") != Some(accept_key(&key).as_str()) {
        return Err("The server did not open a WebSocket: its Sec-WebSocket-Accept is wrong".into());
    }
    Ok((r, headers))
}

/// One client frame: final, masked.
fn frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mask = (random_u64() as u32).to_le_bytes();
    let mut f = Vec::with_capacity(payload.len() + 14);
    f.push(0x80 | opcode);
    match payload.len() {
        n if n < 126 => f.push(0x80 | n as u8),
        n if n <= 0xffff => {
            f.push(0x80 | 126);
            f.extend_from_slice(&(n as u16).to_be_bytes());
        }
        n => {
            f.push(0x80 | 127);
            f.extend_from_slice(&(n as u64).to_be_bytes());
        }
    }
    f.extend_from_slice(&mask);
    f.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    f
}

struct Frame {
    fin: bool,
    opcode: u8,
    payload: Vec<u8>,
}

/// The first frame of `buf`, taken out of it; None when it is not all there yet. An error is a
/// server that breaks the protocol.
fn take_frame(buf: &mut Vec<u8>) -> Result<Option<Frame>, String> {
    let &[b0, b1, ..] = buf.as_slice() else { return Ok(None) };
    if b0 & 0x70 != 0 {
        return Err("The server sent a compressed message, which was not agreed on".into());
    }
    if b1 & 0x80 != 0 {
        return Err("The server sent a masked message, which only clients do".into());
    }
    let (head, len) = match b1 {
        126 => match buf.get(2..4) {
            Some(b) => (4, u64::from(u16::from_be_bytes([b[0], b[1]]))),
            None => return Ok(None),
        },
        127 => match buf.get(2..10).and_then(|b| b.try_into().ok()) {
            Some(b) => (10, u64::from_be_bytes(b)),
            None => return Ok(None),
        },
        n => (2, u64::from(n)),
    };
    if len > MAX_MESSAGE as u64 {
        return Err(format!("The server sent a message over {} MB", MAX_MESSAGE >> 20));
    }
    let end = head + len as usize;
    if buf.len() < end {
        return Ok(None);
    }
    let payload = buf[head..end].to_vec();
    buf.drain(..end);
    Ok(Some(Frame { fin: b0 & 0x80 != 0, opcode: b0 & 0x0f, payload }))
}

fn close_parts(p: &[u8]) -> (Option<u16>, String) {
    match p {
        [a, b, reason @ ..] => (Some(u16::from_be_bytes([*a, *b])), String::from_utf8_lossy(reason).into_owned()),
        _ => (None, String::new()),
    }
}

fn run(req: &Prepared, mut script: VecDeque<Outgoing>, rx: &Receiver<Command>, cancel: &Cancel, on: &dyn Fn(Event)) -> Result<Event, String> {
    let (r, headers) = handshake(req, cancel)?;
    on(Event::Open(headers));
    let mut buf = r.buffer().to_vec();
    let mut conn = r.into_inner();
    let broke = |e: std::io::Error| format!("The connection broke off: {e}");
    let write = move |conn: &mut Conn, opcode: u8, payload: &[u8]| conn.write_all(&frame(opcode, payload)).and_then(|_| conn.flush()).map_err(broke);
    let mut chunk = vec![0; 64 << 10];
    // The message its frames are being collected for: is it text, and its bytes.
    let mut message: Option<(bool, Vec<u8>)> = None;
    let mut waiting = 0;
    let mut pinged: Option<Instant> = None;
    let mut closing: Option<Instant> = None;
    loop {
        if cancel.is_cancelled() {
            return Err("Cancelled".into());
        }
        while closing.is_none() && script.front().is_some_and(|m| m.wait <= waiting) {
            let Some(m) = script.pop_front() else { break };
            waiting -= m.wait;
            send(&mut conn, m.data, &write, on)?;
        }
        loop {
            match rx.try_recv() {
                Ok(_) if closing.is_some() => {}
                Ok(Command::Send(d)) => send(&mut conn, d, &write, on)?,
                Ok(Command::Ping) => {
                    write(&mut conn, PING, b"litebrisk")?;
                    pinged = Some(Instant::now());
                }
                Ok(Command::Close) => {
                    write(&mut conn, CLOSE, &1000u16.to_be_bytes())?;
                    closing = Some(Instant::now());
                }
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
            }
        }
        while let Some(f) = take_frame(&mut buf).inspect_err(|_| {
            // 1002: a protocol error. The connection ends either way.
            let _ = write(&mut conn, CLOSE, &1002u16.to_be_bytes());
        })? {
            match f.opcode {
                PING => {
                    write(&mut conn, PONG, &f.payload)?;
                    on(Event::Ping);
                }
                PONG => {
                    if let Some(t) = pinged.take() {
                        on(Event::Pong(t.elapsed()));
                    }
                }
                CLOSE => {
                    if closing.is_none() {
                        // The server may be gone before it has read the answer.
                        let _ = write(&mut conn, CLOSE, f.payload.get(..2).unwrap_or(&[]));
                    }
                    let (code, reason) = close_parts(&f.payload);
                    return Ok(Event::Closed(code, reason));
                }
                CONTINUATION | TEXT | BINARY => {
                    let (_, bytes) = match (f.opcode, &mut message) {
                        (CONTINUATION, Some(m)) => m,
                        (CONTINUATION, None) => return Err("The server continued a message it had not begun".into()),
                        (op, m) => m.insert((op == TEXT, Vec::new())),
                    };
                    if bytes.len() + f.payload.len() > MAX_MESSAGE {
                        return Err(format!("The server sent a message over {} MB", MAX_MESSAGE >> 20));
                    }
                    bytes.extend_from_slice(&f.payload);
                    if let Some((text, bytes)) = f.fin.then(|| message.take()).flatten() {
                        waiting += 1;
                        on(Event::Received(if text { Data::new(bytes) } else { Data::Binary(bytes) }));
                    }
                }
                op => return Err(format!("The server sent an unknown frame ({op})")),
            }
        }
        // Messages waited for by the script may have come.
        if closing.is_none() && script.front().is_some_and(|m| m.wait <= waiting) {
            continue;
        }
        if closing.is_some_and(|t| t.elapsed() > CLOSE_WAIT) {
            return Ok(Event::Closed(Some(1000), String::new()));
        }
        match conn.poll(&mut chunk).map_err(broke)? {
            Some(0) if closing.is_some() => return Ok(Event::Closed(Some(1000), String::new())),
            Some(0) => return Err("The server closed the connection".into()),
            Some(n) => buf.extend_from_slice(&chunk[..n]),
            None => {}
        }
    }
}

/// Sends a frame of an opcode with its content.
type WriteFrame = dyn Fn(&mut Conn, u8, &[u8]) -> Result<(), String>;

fn send(conn: &mut Conn, d: Data, write: &WriteFrame, on: &dyn Fn(Event)) -> Result<(), String> {
    write(conn, if matches!(d, Data::Text(_)) { TEXT } else { BINARY }, d.bytes())?;
    on(Event::Sent(d));
    Ok(())
}

/// The first bytes as a hex dump line: `89 50 4e 47 …`.
pub fn hex(bytes: &[u8], max: usize) -> String {
    let mut s = bytes.iter().take(max).map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ");
    if bytes.len() > max {
        s.push_str(" …");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::net::{TcpListener, TcpStream};
    use std::sync::mpsc;

    fn req(url: String) -> Prepared {
        Prepared {
            method: crate::parse::WEBSOCKET.into(),
            url,
            headers: vec![("X-Token".into(), "t".into()), ("Content-Type".into(), "application/json".into())],
            body: Vec::new(),
            follow_redirects: false,
            timeout: Duration::from_secs(5),
            connect_timeout: Duration::from_secs(5),
        }
    }

    /// A server frame: unmasked.
    fn server_frame(b0: u8, payload: &[u8]) -> Vec<u8> {
        let mut f = vec![b0];
        match payload.len() {
            n if n < 126 => f.push(n as u8),
            n if n <= 0xffff => {
                f.push(126);
                f.extend_from_slice(&(n as u16).to_be_bytes());
            }
            n => {
                f.push(127);
                f.extend_from_slice(&(n as u64).to_be_bytes());
            }
        }
        f.extend_from_slice(payload);
        f
    }

    /// A client frame as the server reads it: (opcode, payload).
    fn client_frame(s: &mut impl Read) -> Option<(u8, Vec<u8>)> {
        let mut h = [0; 2];
        s.read_exact(&mut h).ok()?;
        assert_eq!(h[1] & 0x80, 0x80, "clients mask");
        let len = match h[1] & 0x7f {
            126 => {
                let mut b = [0; 2];
                s.read_exact(&mut b).ok()?;
                u16::from_be_bytes(b) as usize
            }
            127 => {
                let mut b = [0; 8];
                s.read_exact(&mut b).ok()?;
                u64::from_be_bytes(b) as usize
            }
            n => n as usize,
        };
        let mut mask = [0; 4];
        s.read_exact(&mut mask).ok()?;
        let mut p = vec![0; len];
        s.read_exact(&mut p).ok()?;
        p.iter_mut().enumerate().for_each(|(i, b)| *b ^= mask[i % 4]);
        Some((h[0] & 0x0f, p))
    }

    fn serve(talk: impl FnOnce(&mut TcpStream, String) + Send + 'static) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}/chat?x=1", l.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut head = Vec::new();
            let mut b = [0; 1];
            while !head.ends_with(b"\r\n\r\n") {
                s.read_exact(&mut b).unwrap();
                head.push(b[0]);
            }
            let head = String::from_utf8(head).unwrap();
            talk(&mut s, head);
        });
        url
    }

    fn accept(s: &mut TcpStream, head: &str) {
        let key = head.lines().find_map(|l| l.strip_prefix("Sec-WebSocket-Key: ")).unwrap();
        write!(s, "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n", accept_key(key)).unwrap();
    }

    fn start(url: String, script: Vec<Outgoing>) -> (Session, mpsc::Receiver<Event>) {
        let (tx, rx) = mpsc::channel();
        (open(req(url), script, move |e| drop(tx.send(e))), rx)
    }

    fn next(rx: &mpsc::Receiver<Event>) -> Event {
        rx.recv_timeout(Duration::from_secs(10)).expect("an event")
    }

    fn text(s: &str) -> Data {
        Data::Text(s.into())
    }

    #[test]
    fn the_example_of_the_rfc() {
        assert_eq!(accept_key("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    }

    #[test]
    fn script_pings_and_close() {
        let url = serve(|s, head| {
            assert!(head.starts_with("GET /chat?x=1 HTTP/1.1\r\n") && head.contains("X-Token: t\r\n") && !head.contains("Content-Type"), "{head}");
            accept(s, &head);
            assert_eq!(client_frame(s), Some((TEXT, b"one".to_vec())));
            // The next message waits for one from here.
            s.set_read_timeout(Some(Duration::from_millis(400))).unwrap();
            assert_eq!(client_frame(s), None);
            s.set_read_timeout(None).unwrap();
            // In two frames, with a ping between them.
            s.write_all(&server_frame(TEXT, "При".as_bytes())).unwrap();
            s.write_all(&server_frame(0x80 | PING, b"p")).unwrap();
            s.write_all(&server_frame(0x80, "віт 😀".as_bytes())).unwrap();
            assert_eq!(client_frame(s), Some((PONG, b"p".to_vec())));
            assert_eq!(client_frame(s), Some((BINARY, vec![0xff, 0, 1])));
            let (op, p) = client_frame(s).unwrap();
            assert_eq!(op, PING);
            s.write_all(&server_frame(0x80 | PONG, &p)).unwrap();
            assert_eq!(client_frame(s), Some((CLOSE, vec![3, 232])));
            s.write_all(&server_frame(0x80 | CLOSE, &[3, 232, b'o', b'k'])).unwrap();
        });
        let (session, rx) = start(url, vec![Outgoing { wait: 0, data: text("one") }, Outgoing { wait: 1, data: Data::new(vec![0xff, 0, 1]) }]);
        assert!(matches!(next(&rx), Event::Open(h) if header(&h, "upgrade") == Some("websocket")));
        assert_eq!(next(&rx), Event::Sent(text("one")));
        assert_eq!(next(&rx), Event::Ping);
        assert_eq!(next(&rx), Event::Received(text("Привіт 😀")));
        assert_eq!(next(&rx), Event::Sent(Data::Binary(vec![0xff, 0, 1])));
        session.ping();
        assert!(matches!(next(&rx), Event::Pong(_)));
        session.close();
        assert_eq!(next(&rx), Event::Closed(Some(1000), "ok".into()));
    }

    #[test]
    fn large_messages_both_ways() {
        let big = "x".repeat(5 << 20);
        let url = serve(|s, head| {
            accept(s, &head);
            let (_, p) = client_frame(s).unwrap();
            s.write_all(&server_frame(0x80 | TEXT, &p)).unwrap();
            s.write_all(&server_frame(0x80 | BINARY, &[7; 70_000])).unwrap();
            let _ = client_frame(s);
        });
        let (session, rx) = start(url, Vec::new());
        assert!(matches!(next(&rx), Event::Open(_)));
        session.send(text(&big));
        assert_eq!(next(&rx), Event::Sent(text(&big)));
        assert!(next(&rx) == Event::Received(text(&big)));
        assert!(next(&rx) == Event::Received(Data::Binary(vec![7; 70_000])));
        drop(session);
        assert_eq!(next(&rx), Event::Failed("Cancelled".into()));
    }

    #[test]
    fn refusals_and_broken_servers() {
        let url = serve(|s, _| s.write_all(b"HTTP/1.1 403 Forbidden\r\n\r\n").unwrap());
        let (_s, rx) = start(url, Vec::new());
        assert_eq!(next(&rx), Event::Failed("The server did not open a WebSocket: it answered 403 Forbidden".into()));
        let url = serve(|s, _| s.write_all(b"HTTP/1.1 101 Switching Protocols\r\nSec-WebSocket-Accept: no\r\n\r\n").unwrap());
        let (_s, rx) = start(url, Vec::new());
        assert!(matches!(next(&rx), Event::Failed(e) if e.contains("Accept")));
        for bad in [vec![0xc1, 1, b'x'], vec![0x81, 0x81, 0, 0, 0, 0, b'x'], [vec![0x82, 127], u64::MAX.to_be_bytes().to_vec()].concat(), vec![0x80, 1, b'x']] {
            let url = serve(move |s, head| {
                accept(s, &head);
                s.write_all(&bad).unwrap();
                let _ = client_frame(s);
            });
            let (_s, rx) = start(url, Vec::new());
            assert!(matches!(next(&rx), Event::Open(_)));
            assert!(matches!(next(&rx), Event::Failed(_)));
        }
        let url = serve(|s, head| accept(s, &head));
        let (_s, rx) = start(url, Vec::new());
        assert!(matches!(next(&rx), Event::Open(_)));
        assert!(matches!(next(&rx), Event::Failed(_)), "the server went away");
        let (_s, rx) = start("ftp://x/".into(), Vec::new());
        assert!(matches!(next(&rx), Event::Failed(e) if e.contains("ftp")));
    }

    #[test]
    fn hex_dump() {
        assert_eq!(hex(&[0x89, 0x50, 0], 2), "89 50 …");
        assert_eq!(hex(&[], 2), "");
    }
}
