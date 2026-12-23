//! A link to the site that runs on this computer, made by a tunnel program the user has
//! installed: cloudflared, ngrok, or ssh to a server of their own. Nothing is downloaded.
//! While a [`Tunnel`] lives the site can be reached from the internet; dropping it ends the
//! program, and so does the end of the IDE.

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::mpsc::{channel, Sender};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Program {
    Cloudflared,
    Ngrok,
    Ssh,
}

impl Program {
    pub fn name(self) -> &'static str {
        match self {
            Program::Cloudflared => "cloudflared",
            Program::Ngrok => "ngrok",
            Program::Ssh => "ssh",
        }
    }
}

/// The tunnel programs there are on this computer.
pub fn installed() -> Vec<(Program, PathBuf)> {
    let ssh = platform::process::ssh_program();
    let on_path = [Program::Cloudflared, Program::Ngrok].into_iter().filter_map(|p| Some((p, platform::process::on_path(p.name())?)));
    on_path.chain(ssh.is_file().then_some((Program::Ssh, ssh))).collect()
}

/// A site of this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Site {
    pub tls: bool,
    pub host: String,
    pub port: u16,
}

impl Site {
    /// The site of an address a server printed; None when it is not on this computer.
    pub fn of(url: &str) -> Option<Site> {
        let (scheme, rest) = url.trim().split_once("://")?;
        let tls = match scheme.to_ascii_lowercase().as_str() {
            "http" => false,
            "https" => true,
            _ => return None,
        };
        let place = rest.split(['/', '?', '#']).next()?;
        let (host, port) = match place.rfind(']') {
            Some(i) => (&place[..=i], place[i + 1..].strip_prefix(':')),
            None => place.split_once(':').map_or((place, None), |(h, p)| (h, Some(p))),
        };
        let port = match port {
            Some(p) => p.parse().ok().filter(|p| *p != 0)?,
            None if tls => 443,
            None => 80,
        };
        let host = match host.to_ascii_lowercase().as_str() {
            // Listening everywhere is listening here.
            "0.0.0.0" => "127.0.0.1".to_string(),
            "[::]" => "[::1]".into(),
            h if h == "localhost" || h == "[::1]" || h.parse::<std::net::Ipv4Addr>().is_ok_and(|a| a.is_loopback()) => h.into(),
            _ => return None,
        };
        Some(Site { tls, host, port })
    }

    pub fn place(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }

    pub fn url(&self) -> String {
        format!("{}://{}", if self.tls { "https" } else { "http" }, self.place())
    }
}

/// The server of an ssh tunnel and the port to open on it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SshTo {
    /// `user@host`, `user@host:22` or a name of `~/.ssh/config`.
    pub host: String,
    pub port: u16,
}

impl SshTo {
    fn check(&self) -> Result<(), String> {
        let ok = |c: char| c.is_alphanumeric() || "@.:-_[]%+".contains(c);
        if self.host.is_empty() || self.host.starts_with('-') || !self.host.chars().all(ok) {
            return Err(format!("Not a server: {:?}", self.host));
        }
        if self.port == 0 {
            return Err("The port on the server must be 1 to 65535".into());
        }
        Ok(())
    }

    /// The server's name without the user and ssh's port.
    fn server(&self) -> &str {
        let h = self.host.rsplit_once('@').map_or(self.host.as_str(), |(_, h)| h);
        h.rsplit_once(':').filter(|(_, p)| p.bytes().all(|b| b.is_ascii_digit())).map_or(h, |(h, _)| h)
    }
}

fn args(program: Program, site: &Site, ssh: &SshTo) -> Vec<String> {
    let s = |a: &[&str]| a.iter().map(|a| a.to_string()).collect::<Vec<_>>();
    // Development servers answer only to the names they know, so they are asked by their own.
    match program {
        Program::Cloudflared => {
            let mut a = s(&["tunnel", "--no-autoupdate", "--url", &site.url(), "--http-host-header", &site.place()]);
            if site.tls {
                // Its certificate is made on this computer.
                a.push("--no-tls-verify".into());
            }
            a
        }
        Program::Ngrok => s(&["http", &site.url(), "--host-header", "rewrite", "--log", "stdout", "--log-format", "logfmt"]),
        Program::Ssh => {
            // `-v` says when the port is open.
            let mut a = s(&["-v", "-N", "-T", "-o", "ExitOnForwardFailure=yes", "-R", &format!("*:{}:{}", ssh.port, site.place())]);
            a.extend(crate::ssh::connect_args(&ssh.host));
            a
        }
    }
}

/// The site's address when a line of the program's output says it is open.
fn address(program: Program, line: &str, site: &Site, ssh: &SshTo) -> Option<String> {
    match program {
        Program::Cloudflared => {
            let at = line.find("https://")?;
            let url: &str = line[at..].split(|c: char| c.is_whitespace() || c == '|' || c == '"').next()?;
            let host = url.strip_prefix("https://")?;
            (host.ends_with(".trycloudflare.com") && host != "api.trycloudflare.com").then(|| url.to_string())
        }
        Program::Ngrok => {
            let url = line.split_whitespace().find_map(|w| w.strip_prefix("url="))?.trim_matches('"');
            (line.contains("started tunnel") && url.starts_with("http")).then(|| url.to_string())
        }
        Program::Ssh => line.contains("remote forward success").then(|| format!("{}://{}:{}", if site.tls { "https" } else { "http" }, ssh.server(), ssh.port)),
    }
}

/// The text up to the closing quote, in one line; a quote inside it follows a `\`.
fn quoted(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next().filter(|c| *c != '"') {
        match c {
            '\\' => match chars.next() {
                Some('n') => out.push(' '),
                Some('r') | None => {}
                Some(c) => out.push(c),
            },
            c => out.push(c),
        }
    }
    out
}

/// What a line says for a person: ngrok's message of a log record, nothing of ssh's debug lines.
fn said(program: Program, line: &str) -> Option<String> {
    let line = line.trim();
    match program {
        Program::Ssh if line.starts_with("debug") || line.starts_with("OpenSSH_") => None,
        Program::Ngrok if line.contains("lvl=") => {
            let err = quoted(line.split_once(" err=\"")?.1);
            (err != "nil").then_some(err)
        }
        _ => Some(line.to_string()).filter(|l| !l.is_empty()),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// The site can be reached at this address.
    Open(String),
    /// The program ended: what it said last.
    Ended(String),
}

/// A running tunnel program.
pub struct Tunnel {
    child: Child,
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        platform::process::kill_tree(&mut self.child);
        // Killed: this does not wait for anything but the system.
        let _ = self.child.wait();
    }
}

/// Start `program` (at `exe`) for `site`; `on` hears of its events from a thread. `ssh` is for
/// [`Program::Ssh`] only.
pub fn start(program: Program, exe: &Path, site: &Site, ssh: &SshTo, on: impl Fn(Event) + Send + 'static) -> Result<Tunnel, String> {
    if program == Program::Ssh {
        ssh.check()?;
    }
    let mut c = platform::process::command(exe);
    // Not in the project: a program must not take settings from its files.
    c.args(args(program, site, ssh)).current_dir(std::env::temp_dir()).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().map_err(|e| format!("Cannot start {}: {e}", program.name()))?;
    platform::process::adopt(&child);
    let (tx, rx) = channel();
    let read = |r: Option<Box<dyn Read + Send>>, tx: Sender<String>| {
        if let Some(r) = r {
            std::thread::spawn(move || lines(r, &tx));
        }
    };
    read(child.stdout.take().map(|r| Box::new(r) as _), tx.clone());
    read(child.stderr.take().map(|r| Box::new(r) as _), tx);
    let (site, ssh) = (site.clone(), ssh.clone());
    std::thread::spawn(move || {
        let mut open = false;
        let mut last: Vec<String> = Vec::new();
        // Ends when the program has closed both of its outputs.
        for line in rx {
            if let Some(a) = address(program, &line, &site, &ssh).filter(|_| !open) {
                open = true;
                on(Event::Open(a));
            } else if let Some(s) = said(program, &line) {
                last.push(s);
                if last.len() > 5 {
                    last.remove(0);
                }
            }
        }
        on(Event::Ended(last.join("\n")));
    });
    Ok(Tunnel { child })
}

fn lines(r: Box<dyn Read + Send>, tx: &Sender<String>) {
    let mut r = BufReader::new(r);
    let mut buf = Vec::new();
    // A line without an end is cut instead of kept.
    while matches!(r.by_ref().take(64 << 10).read_until(b'\n', &mut buf), Ok(n) if n > 0) {
        if tx.send(String::from_utf8_lossy(&buf).trim_end().to_string()).is_err() {
            break;
        }
        buf.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site(u: &str) -> Site {
        Site::of(u).unwrap()
    }

    #[test]
    fn sites_of_this_computer_only() {
        assert_eq!(site("http://0.0.0.0:8000/docs?x").url(), "http://127.0.0.1:8000");
        assert_eq!(site("https://LOCALHOST/").url(), "https://localhost:443");
        assert_eq!(site("http://[::1]:5173/").place(), "[::1]:5173");
        for bad in ["http://192.168.1.2:80/", "http://example.com", "http://localhost.evil.com/", "ws://localhost:1/", "http://localhost:x/", "http://localhost:0/", "http://user@localhost/", "localhost:8000", ""] {
            assert_eq!(Site::of(bad), None, "{bad}");
        }
    }

    #[test]
    fn command_lines() {
        let to = SshTo { host: "me@h:2222".into(), port: 8080 };
        let a = args(Program::Ssh, &site("http://localhost:5000"), &to);
        assert!(a.windows(2).any(|w| w == ["-R", "*:8080:localhost:5000"]) && a.ends_with(&["-p".into(), "2222".into(), "--".into(), "me@h".into()]), "{a:?}");
        assert!(a.contains(&"BatchMode=yes".to_string()));
        assert!(args(Program::Cloudflared, &site("https://localhost:1"), &to).contains(&"--no-tls-verify".to_string()));
        assert!(to.check().is_ok());
        for bad in ["", "-oProxyCommand=x", "h x", "h;x", "h\n"] {
            assert!(SshTo { host: bad.into(), port: 1 }.check().is_err(), "{bad}");
        }
        assert!(SshTo { host: "h".into(), port: 0 }.check().is_err());
    }

    #[test]
    fn addresses_in_the_output() {
        let s = site("http://localhost:5000");
        let to = SshTo { host: "me@example.com:22".into(), port: 8080 };
        let a = |p, l: &str| address(p, l, &s, &to);
        assert_eq!(a(Program::Cloudflared, "2026-01-01T00:00:00Z INF |  https://a-b-c.trycloudflare.com       |").as_deref(), Some("https://a-b-c.trycloudflare.com"));
        assert_eq!(a(Program::Cloudflared, "INF Thank you: https://developers.cloudflare.com/x"), None);
        assert_eq!(a(Program::Cloudflared, "ERR Post \"https://api.trycloudflare.com/tunnel\""), None);
        assert_eq!(a(Program::Ngrok, "t=1 lvl=info msg=\"started tunnel\" obj=tunnels name=command_line addr=http://localhost:5000 url=https://x.ngrok-free.app").as_deref(), Some("https://x.ngrok-free.app"));
        assert_eq!(a(Program::Ngrok, "t=1 lvl=info msg=\"update available\" url=https://ngrok.com"), None);
        assert_eq!(a(Program::Ssh, "debug1: remote forward success for: listen *:8080, connect localhost:5000").as_deref(), Some("http://example.com:8080"));
    }

    #[test]
    fn what_a_person_reads() {
        assert_eq!(said(Program::Ssh, "debug1: Connecting"), None);
        assert_eq!(said(Program::Ssh, "me@h: Permission denied (publickey).").as_deref(), Some("me@h: Permission denied (publickey)."));
        assert_eq!(said(Program::Ngrok, "t=1 lvl=eror msg=x err=\"failed: ERR_NGROK_4018\\r\\nsee \\\"docs\\\"\"").as_deref(), Some("failed: ERR_NGROK_4018 see \"docs\""));
        assert_eq!(said(Program::Ngrok, "t=1 lvl=info msg=x"), None);
    }
}
