//! A receiver of webhooks: an address on 127.0.0.1 that takes everything sent to it, answers
//! as it was told to, and hands on what came. A request can be written into a `.http` file and
//! sent again, byte for byte, to a server of this computer.

use crate::client::{is_credential, Prepared, Url, DEFAULT_CONNECT_TIMEOUT, DEFAULT_TIMEOUT};
use crate::local::{self, header_line, read_request, reason_of, status_line, write_answer, Server, READ_TIMEOUT};
use crate::vars::now_ms;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What is kept of a body; the rest is counted.
pub const MAX_KEPT: usize = 2 << 20;

/// The answer to every request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    pub status: u16,
    reason: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl Reply {
    pub const DEFAULT: &'static str = "HTTP/1.1 200 OK\nContent-Type: application/json\n\n{\"ok\": true}\n";

    /// An answer written as in a mock file: the status, headers, an empty line, the body. The
    /// error says what line is wrong.
    pub fn parse(text: &str) -> Result<Reply, String> {
        let mut lines = text.split('\n').map(|l| l.trim_end_matches('\r'));
        let first = lines.next().unwrap_or("").trim();
        let (status, reason) = status_line(first).ok_or("Line 1 is not a status: HTTP/1.1 200 OK is one (200 to 599)")?;
        let mut headers = Vec::new();
        for (i, l) in lines.by_ref().enumerate() {
            if l.trim().is_empty() {
                break;
            }
            headers.push(header_line(l).ok_or_else(|| format!("Line {} is not a header: Name: value is one", i + 2))?);
        }
        Ok(Reply { status, reason, headers, body: lines.collect::<Vec<_>>().join("\n") })
    }
}

/// A request that came.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Received {
    /// Milliseconds since the epoch.
    pub at: u64,
    /// Empty when it was not an HTTP request; `note` says why.
    pub method: String,
    pub target: String,
    pub headers: Vec<(String, String)>,
    /// Its first [`MAX_KEPT`] bytes.
    pub body: Vec<u8>,
    /// How long the body was.
    pub size: usize,
    /// What it was answered with.
    pub status: u16,
    pub note: Option<String>,
    pub took: Duration,
}

/// Dropping it stops it.
pub struct Receiver {
    server: Server,
    reply: Arc<Mutex<Reply>>,
}

impl Receiver {
    /// Port 0 takes a free one. `on` hears of every request, from the server's threads.
    pub fn start(port: u16, reply: Reply, on: impl Fn(Received) + Send + Sync + 'static) -> Result<Receiver, String> {
        let reply = Arc::new(Mutex::new(reply));
        let shared = reply.clone();
        let server = local::listen(port, move |mut s, _| {
            let begun = Instant::now();
            let _ = s.set_read_timeout(Some(READ_TIMEOUT));
            let _ = s.set_write_timeout(Some(READ_TIMEOUT));
            let mut got = Received {
                at: now_ms(),
                method: String::new(),
                target: String::new(),
                headers: Vec::new(),
                body: Vec::new(),
                size: 0,
                status: 400,
                note: None,
                took: Duration::ZERO,
            };
            match read_request(&s) {
                // A browser opens connections it may not use.
                Ok(None) => return,
                Ok(Some(a)) => {
                    let Ok(r) = shared.lock().map(|r| r.clone()) else { return };
                    got.status = r.status;
                    if let Err(e) = write_answer(&mut s, &a.method, r.status, &r.reason, &r.headers, r.body.as_bytes()) {
                        got.note = Some(format!("The answer was not taken: {e}"));
                    }
                    (got.method, got.target, got.headers, got.body) = (a.method, a.target, a.headers, a.body);
                    got.size = got.body.len();
                    got.body.truncate(MAX_KEPT);
                }
                Err(e) => {
                    let _ = write_answer(&mut s, "", 400, reason_of(400), &[], &[]);
                    got.note = Some(e.to_string());
                }
            }
            got.took = begun.elapsed();
            on(got);
        })?;
        Ok(Receiver { server, reply })
    }

    pub fn port(&self) -> u16 {
        self.server.port
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.server.port)
    }

    pub fn set_reply(&self, reply: Reply) {
        if let Ok(mut r) = self.reply.lock() {
            *r = reply;
        }
    }
}

/// A server of this computer: requests that came from outside are not sent on to others.
fn local_url(to: &str) -> Result<Url, String> {
    let u = Url::parse(to)?;
    let own = u.host.eq_ignore_ascii_case("localhost") || u.host.parse::<Ipv4Addr>().is_ok_and(|a| a.is_loopback()) || u.host.parse::<Ipv6Addr>().is_ok_and(|a| a.is_loopback());
    if own {
        Ok(u)
    } else {
        Err(format!("{} is not this computer: a request is repeated to a local server only", u.host))
    }
}

/// Headers about one connection, and those the client writes itself.
const HOP: &[&str] = &["host", "connection", "keep-alive", "content-length", "transfer-encoding", "te", "trailer", "upgrade", "expect", "proxy-connection", "accept-encoding"];

/// A body the `.http` format holds as it is.
fn as_text(body: &[u8]) -> Option<&str> {
    let t = std::str::from_utf8(body).ok()?;
    let own = |l: &str| ["###", "< ", "<@", "<>", "> ", ">>"].iter().any(|p| l.starts_with(p));
    let fine = !t.contains("{{") && !t.contains('\r') && !t.lines().any(own) && !t.starts_with('\n') && !t.ends_with('\n') && t.chars().all(|c| !c.is_control() || matches!(c, '\n' | '\t'));
    fine.then_some(t)
}

fn var_of(name: &str) -> String {
    name.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect()
}

/// A request of a `.http` file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Written {
    pub text: String,
    /// The body when the format cannot hold it as it is: it goes to the file named in `text`.
    pub file: Option<Vec<u8>>,
}

impl Received {
    fn sent_headers(&self) -> impl Iterator<Item = &(String, String)> {
        self.headers.iter().filter(|(k, _)| !HOP.iter().any(|h| k.eq_ignore_ascii_case(h)))
    }

    fn whole(&self) -> Result<(), String> {
        if self.method.is_empty() {
            return Err("It was not an HTTP request".into());
        }
        if self.size > self.body.len() {
            return Err(format!("Its body is over {} and was not kept whole", crate::body::size(MAX_KEPT)));
        }
        Ok(())
    }

    /// The same request to `to`: a server, or a full address that takes the place of the path.
    pub fn again(&self, to: &str) -> Result<Prepared, String> {
        self.whole()?;
        let u = local_url(to)?;
        let target = if u.target == "/" {
            self.target.clone()
        } else {
            match self.target.split_once('?') {
                Some((_, q)) if !u.target.contains('?') => format!("{}?{q}", u.target),
                _ => u.target.clone(),
            }
        };
        Ok(Prepared {
            method: self.method.clone(),
            url: format!("{}{target}", u.origin()),
            headers: self.sent_headers().cloned().collect(),
            body: self.body.clone(),
            follow_redirects: false,
            timeout: DEFAULT_TIMEOUT,
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
        })
    }

    /// The request for a `.http` file, to the server `base`. Values that may be secrets become
    /// variables; `side_file` is the name for a body the format cannot hold.
    pub fn written(&self, base: &str, side_file: &str) -> Result<Written, String> {
        self.whole()?;
        let mut secrets = Vec::new();
        let mut secret = |name: &str| {
            let v = var_of(name);
            if !secrets.contains(&v) {
                secrets.push(v.clone());
            }
            format!("{{{{{v}}}}}")
        };
        let target = match self.target.split_once('?') {
            Some((path, q)) => {
                let pair = |p: &str| match p.split_once('=') {
                    Some((k, _)) if is_credential(k) => format!("{k}={}", secret(k)),
                    _ => p.to_string(),
                };
                format!("{path}?{}", q.split('&').map(pair).collect::<Vec<_>>().join("&"))
            }
            None => self.target.clone(),
        };
        let mut text = format!("{} {}{target}\n", self.method, base.trim_end_matches('/'));
        for (k, v) in self.sent_headers() {
            text.push_str(&format!("{k}: {}\n", if is_credential(k) { secret(k) } else { v.clone() }));
        }
        let mut file = None;
        if !self.body.is_empty() {
            match as_text(&self.body) {
                Some(t) => text.push_str(&format!("\n{t}\n")),
                None => {
                    text.push_str(&format!("\n< ./{side_file}\n"));
                    file = Some(self.body.clone());
                }
            }
        }
        let path = self.target.split('?').next().unwrap_or("");
        let mut head = format!("### {} {path}\n", self.method);
        if !secrets.is_empty() {
            let list = secrets.iter().map(|s| format!("{{{{{s}}}}}")).collect::<Vec<_>>().join(", ");
            head.push_str(&format!("# {list}: set in an environment of {} (do not commit it)\n", crate::vars::PRIVATE_ENV_FILE));
        }
        Ok(Written { text: head + &text, file })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{send, Cancel};
    use std::sync::mpsc;

    fn receiver(reply: &str) -> (Receiver, mpsc::Receiver<Received>) {
        let (tx, rx) = mpsc::channel();
        let r = Receiver::start(0, Reply::parse(reply).unwrap(), move |h| tx.send(h).unwrap()).unwrap();
        (r, rx)
    }

    fn post(url: String, headers: &[(&str, &str)], body: &[u8]) -> Prepared {
        Prepared {
            method: "POST".into(),
            url,
            headers: headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            body: body.into(),
            follow_redirects: true,
            timeout: Duration::from_secs(5),
            connect_timeout: Duration::from_secs(5),
        }
    }

    const WAIT: Duration = Duration::from_secs(10);

    #[test]
    fn takes_answers_and_repeats() {
        let (r, rx) = receiver("201 Taken\r\nX-Own: так\r\n\r\nfine\r\n");
        let body = "{\"event\": \"оплата\"}".as_bytes();
        let sent = post(format!("{}/hook?token=abc&n=1", r.url()), &[("Content-Type", "application/json"), ("X-Hub-Signature", "s3cret")], body);
        let got = send(&sent, &Cancel::default()).unwrap();
        assert_eq!((got.status, got.reason.as_str(), got.header("x-own"), got.body.as_slice()), (201, "Taken", Some("так"), &b"fine\n"[..]));
        let hit = rx.recv_timeout(WAIT).unwrap();
        assert_eq!((hit.method.as_str(), hit.target.as_str(), hit.body.as_slice(), hit.size, hit.status), ("POST", "/hook?token=abc&n=1", body, body.len(), 201));

        // The answer can be changed while it runs.
        r.set_reply(Reply::parse("HTTP/1.1 503").unwrap());
        assert_eq!(send(&sent, &Cancel::default()).unwrap().status, 503);
        rx.recv_timeout(WAIT).unwrap();

        // The same bytes to another local server.
        let (other, hits) = receiver(Reply::DEFAULT);
        send(&hit.again(&other.url()).unwrap(), &Cancel::default()).unwrap();
        let second = hits.recv_timeout(WAIT).unwrap();
        assert_eq!((&second.target, &second.body), (&hit.target, &hit.body));
        assert!(second.headers.contains(&("X-Hub-Signature".into(), "s3cret".into())));
        assert_eq!(second.headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case("host") || k.eq_ignore_ascii_case("content-length")).count(), 2);
        assert_eq!(hit.again("localhost:9/other/").unwrap().url, "http://localhost:9/other/?token=abc&n=1");
        for far in ["https://example.com/hook", "http://192.168.0.5", "http://127.0.0.1.example.com", "http://user@example.com"] {
            assert!(hit.again(far).unwrap_err().contains("is not this computer"), "{far}");
        }
        let port = r.port();
        drop(r);
        assert!(std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok());
    }

    #[test]
    fn is_written_as_a_request() {
        let (r, rx) = receiver(Reply::DEFAULT);
        send(&post(format!("{}/hook?api_key=abc&n=1", r.url()), &[("Authorization", "Bearer abc"), ("X-Kind", "a")], b"{\"a\": 1}"), &Cancel::default()).unwrap();
        let w = rx.recv_timeout(WAIT).unwrap().written("http://127.0.0.1:8000/", "body.bin").unwrap();
        assert_eq!(w.file, None);
        assert!(w.text.starts_with("### POST /hook\n# {{api_key}}, {{authorization}}: set in an environment"), "{}", w.text);
        assert!(w.text.contains("\nPOST http://127.0.0.1:8000/hook?api_key={{api_key}}&n=1\nAuthorization: {{authorization}}\nX-Kind: a\n") && w.text.ends_with("\n\n{\"a\": 1}\n"), "{}", w.text);
        assert!(!w.text.contains("abc"));
        assert_eq!(crate::parse(&w.text).requests.len(), 1);

        for body in [&b"\xff\0\x01"[..], b"### mine\nGET http://x", b"{{token}}", b"a\r\nb"] {
            send(&post(r.url(), &[], body), &Cancel::default()).unwrap();
            let w = rx.recv_timeout(WAIT).unwrap().written("http://x", "body.bin").unwrap();
            assert!(w.text.ends_with("\n\n< ./body.bin\n"), "{}", w.text);
            assert_eq!(w.file.as_deref(), Some(body));
        }
    }

    #[test]
    fn what_is_wrong_is_said() {
        assert!(Reply::parse("").unwrap_err().contains("Line 1"));
        assert!(Reply::parse("HTTP/1.1 99 No").is_err());
        assert!(Reply::parse("200\nX-A: 1\nnot a header\n\nbody").unwrap_err().contains("Line 3"));
        let (r, rx) = receiver(Reply::DEFAULT);
        let mut s = std::net::TcpStream::connect((Ipv4Addr::LOCALHOST, r.port())).unwrap();
        std::io::Write::write_all(&mut s, b"\x16\x03\x01 hello\r\n\r\n").unwrap();
        let hit = rx.recv_timeout(WAIT).unwrap();
        assert!(hit.method.is_empty() && hit.note.is_some() && hit.written("x", "b").is_err());
        assert!(Receiver::start(r.port(), Reply::parse("200").unwrap(), |_| {}).err().unwrap().contains("Cannot listen"));
        // A long body is counted, not kept.
        let big = vec![b'a'; MAX_KEPT + 5];
        send(&post(r.url(), &[], &big), &Cancel::default()).unwrap();
        let hit = rx.recv_timeout(WAIT).unwrap();
        assert_eq!((hit.body.len(), hit.size), (MAX_KEPT, big.len()));
        assert!(hit.again("http://127.0.0.1:1").unwrap_err().contains("not kept whole"));
    }
}
