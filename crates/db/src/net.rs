//! The connection under Redis and MongoDB: TCP or TLS, reads that a cancel ends.

use crate::{DataSource, Ssl};
use std::io::{BufReader, Error, ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const CONNECT: Duration = Duration::from_secs(10);
/// How often a waiting read looks at the cancel flag.
const TICK: Duration = Duration::from_millis(100);
/// How long a server may say nothing.
const SILENCE: Duration = Duration::from_secs(600);

/// The TLS checks of a mode, as in libpq: `require` encrypts without checking the certificate,
/// `verify-ca` checks it against the trusted roots, `verify-full` also the host name. With a CA
/// file only its certificates are trusted, not the system's.
pub fn tls(ssl: Ssl, root_cert: Option<&Path>) -> Result<native_tls::TlsConnector, String> {
    let mut b = native_tls::TlsConnector::builder();
    b.danger_accept_invalid_certs(!ssl.verify_cert()).danger_accept_invalid_hostnames(!ssl.verify_host());
    if let Some(path) = root_cert.filter(|_| ssl.verify_cert()) {
        for c in crate::root_certs(path)? {
            b.add_root_certificate(c);
        }
        b.disable_built_in_roots(true);
    }
    b.build().map_err(|e| e.to_string())
}

enum Io {
    Plain(TcpStream),
    Tls(Box<native_tls::TlsStream<TcpStream>>),
}

pub struct Wire {
    io: Io,
    cancel: Arc<AtomicBool>,
}

/// Connects to the server of `ds`. `cancel` ends a read; the connection is of no use then, for
/// the answer to what was asked may still come.
pub fn connect(ds: &DataSource, root_cert: Option<&Path>, cancel: Arc<AtomicBool>) -> Result<BufReader<Wire>, String> {
    let host = if ds.host.trim().is_empty() { "localhost" } else { ds.host.trim() };
    let port = if ds.port == 0 { ds.driver.default_port() } else { ds.port };
    let mut last = format!("Cannot resolve {host}");
    for a in (host, port).to_socket_addrs().map_err(|e| format!("Cannot resolve {host}: {e}"))? {
        let tcp = match TcpStream::connect_timeout(&a, CONNECT) {
            Ok(tcp) => tcp,
            Err(e) => {
                last = format!("Cannot connect to {host}:{port}: {e}");
                continue;
            }
        };
        let timeouts = |s: &TcpStream, read| s.set_read_timeout(Some(read)).and_then(|()| s.set_write_timeout(Some(CONNECT))).map_err(|e| e.to_string());
        let _ = tcp.set_nodelay(true);
        timeouts(&tcp, CONNECT)?;
        let io = if ds.ssl == Ssl::Disable {
            Io::Plain(tcp)
        } else {
            let s = tls(ds.ssl, root_cert)?.connect(host, tcp).map_err(|e| format!("TLS handshake with {host} failed: {e}"))?;
            Io::Tls(Box::new(s))
        };
        let wire = Wire { io, cancel };
        timeouts(wire.tcp(), TICK)?;
        return Ok(BufReader::with_capacity(64 * 1024, wire));
    }
    Err(last)
}

impl Wire {
    fn tcp(&self) -> &TcpStream {
        match &self.io {
            Io::Plain(s) => s,
            Io::Tls(s) => s.get_ref(),
        }
    }
}

impl Read for Wire {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let start = Instant::now();
        loop {
            let r = match &mut self.io {
                Io::Plain(s) => s.read(buf),
                Io::Tls(s) => s.read(buf),
            };
            match r {
                Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                    if self.cancel.load(Ordering::Relaxed) {
                        return Err(Error::new(ErrorKind::ConnectionAborted, "Cancelled"));
                    }
                    if start.elapsed() >= SILENCE {
                        return Err(Error::new(ErrorKind::TimedOut, "The server does not answer"));
                    }
                }
                r => return r,
            }
        }
    }
}

impl Write for Wire {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match &mut self.io {
            Io::Plain(s) => s.write(buf),
            Io::Tls(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match &mut self.io {
            Io::Plain(s) => s.flush(),
            Io::Tls(s) => s.flush(),
        }
    }
}
