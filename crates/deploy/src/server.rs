//! A connection to the server: `ssh` in the background with the SFTP subsystem at its end.

use crate::config::{Config, Stamp};
use crate::sftp::{Error, Kind, Sftp, Stat};
use compare::{Entry, Ignore, Progress, Scan, Status};
use i18n::{tr, trf};
use std::io::{BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(crate) type Wire = Sftp<Box<dyn Read + Send>, Box<dyn Write + Send>>;

/// How long a cancelled transfer gets to take its temporary file away before `ssh` is ended.
const CLEAN_UP: Duration = Duration::from_secs(3);
/// Nothing useful that ssh prints is longer.
const MAX_STDERR: usize = 16 * 1024;

pub struct Server {
    pub(crate) wire: Wire,
    /// The project's folder there, absolute.
    pub(crate) folder: String,
    /// It does not exist yet.
    pub(crate) missing: bool,
    /// Temporary files that the lost connection did not let remove.
    pub(crate) left: Vec<String>,
    ssh: Option<Ssh>,
}

/// The `ssh` process, ended with the connection.
struct Ssh {
    child: Arc<Mutex<Child>>,
    said: Arc<Mutex<String>>,
    closed: Arc<AtomicBool>,
    host: String,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Drop for Ssh {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Relaxed);
        let mut child = lock(&self.child);
        platform::process::kill_tree(&mut child);
        let _ = child.wait();
    }
}

impl Ssh {
    /// Starts `ssh` with the options of every other connection of the IDE, and those `sftp`
    /// itself adds. The subsystem's name is the command, after the host.
    fn start(host: &str, progress: &Arc<Progress>) -> Result<(Self, Pipes), String> {
        run::ssh::check_host(host)?;
        let program = run::ssh::ssh_exe();
        let mut c = std::process::Command::new(&program);
        c.args(["-T", "-x", "-s", "-o", "PermitLocalCommand=no", "-o", "ClearAllForwardings=yes"]).args(run::ssh::connect_args(host)).arg("sftp");
        platform::process::no_window(&mut c);
        let mut child = c
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| trf("Cannot start {program}: {error}", &[("program", &program.display().to_string()), ("error", &e.to_string())]))?;
        platform::process::adopt(&child);
        let pipes = (child.stdin.take(), child.stdout.take(), child.stderr.take());
        let (Some(stdin), Some(stdout), Some(stderr)) = pipes else { return Err(tr("Cannot talk to ssh").into()) };
        let ssh = Ssh { child: Arc::new(Mutex::new(child)), said: Arc::default(), closed: Arc::default(), host: host.to_string() };
        let said = ssh.said.clone();
        std::thread::spawn(move || {
            let mut stderr = stderr;
            let mut head = Vec::new();
            let mut buf = [0; 1024];
            // Read to its end, so that ssh never waits for a reader; only the start is kept.
            while let Ok(n @ 1..) = stderr.read(&mut buf) {
                if head.len() < MAX_STDERR {
                    head.extend(&buf[..n]);
                    *lock(&said) = String::from_utf8_lossy(&head).into_owned();
                }
            }
        });
        // A read that waits for the server sees no flag: ending ssh ends the read.
        let (child, closed, progress) = (ssh.child.clone(), ssh.closed.clone(), progress.clone());
        std::thread::spawn(move || {
            let mut cancelled: Option<Instant> = None;
            while !closed.load(Ordering::Relaxed) {
                if progress.is_cancelled() && cancelled.get_or_insert_with(Instant::now).elapsed() > CLEAN_UP {
                    platform::process::kill_tree(&mut lock(&child));
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        Ok((ssh, (stdin, stdout)))
    }
}

type Pipes = (std::process::ChildStdin, std::process::ChildStdout);

impl Server {
    /// Connects and finds the project's folder.
    pub fn connect(cfg: &Config, progress: &Arc<Progress>) -> Result<Self, String> {
        cfg.check()?;
        let (ssh, (stdin, stdout)) = Ssh::start(cfg.host.trim(), progress)?;
        let explain = |e: Error, ssh: &Ssh| explain(e, Some(ssh));
        let wire = Sftp::start(Box::new(BufReader::new(stdout)) as Box<dyn Read + Send>, Box::new(stdin) as Box<dyn Write + Send>);
        let mut wire = wire.map_err(|e| explain(e, &ssh))?;
        let (folder, missing) = find_folder(&mut wire, cfg.folder.trim()).map_err(|e| explain(e, &ssh))?;
        Ok(Self { wire, folder, missing, left: Vec::new(), ssh: Some(ssh) })
    }

    /// Over any pair of pipes, for the tests.
    #[cfg(test)]
    pub(crate) fn over(r: impl Read + Send + 'static, w: impl Write + Send + 'static, folder: &str) -> Result<Self, String> {
        let mut wire: Wire = Sftp::start(Box::new(r) as Box<dyn Read + Send>, Box::new(w) as Box<dyn Write + Send>).map_err(|e| e.to_string())?;
        let (folder, missing) = find_folder(&mut wire, folder).map_err(|e| e.to_string())?;
        Ok(Self { wire, folder, missing, left: Vec::new(), ssh: None })
    }

    /// Loses the connection after `wait`, for the tests: when it happened.
    #[cfg(test)]
    pub(crate) fn cut_after(&self, wait: Duration) -> std::thread::JoinHandle<Instant> {
        let child = self.ssh.as_ref().unwrap().child.clone();
        std::thread::spawn(move || {
            std::thread::sleep(wait);
            platform::process::kill_tree(&mut lock(&child));
            Instant::now()
        })
    }

    /// The project's folder there, with links resolved.
    pub fn folder(&self) -> &str {
        &self.folder
    }

    /// The folder does not exist: the first upload makes it.
    pub fn is_missing(&self) -> bool {
        self.missing
    }

    /// False once `ssh` has ended: the connection is of no more use.
    pub fn is_connected(&self) -> bool {
        self.ssh.as_ref().is_none_or(|s| matches!(lock(&s.child).try_wait(), Ok(None)))
    }

    pub(crate) fn path(&self, rel: &str) -> String {
        join(&self.folder, rel)
    }

    pub(crate) fn error(&self, e: Error) -> String {
        explain(e, self.ssh.as_ref())
    }

    /// Lists the folder `sub` of the project as it is on the server (`""` for all of it).
    pub fn list(&mut self, sub: &str, ignore: &Ignore, progress: &Progress) -> Result<Scan, String> {
        let mut out = Scan::default();
        if self.missing {
            return Ok(out);
        }
        let start = if sub.is_empty() { self.folder.clone() } else { self.path(sub) };
        let mut links: Vec<String> = Vec::new();
        let walked = self.wire.walk(start.clone(), |dir, entries| {
            if progress.is_cancelled() {
                return Err(Error::Refused(tr("Cancelled").into()));
            }
            let at = dir.strip_prefix(&start).unwrap_or(dir).trim_start_matches('/').to_string();
            let entries = match entries {
                Ok(e) => e,
                // The folder itself: nothing there, or no right to look.
                Err(Error::NotFound) if at.is_empty() => return Ok(Vec::new()),
                Err(e) if at.is_empty() => return Err(e),
                Err(_) => {
                    out.unreadable.push(at);
                    return Ok(Vec::new());
                }
            };
            if entries.is_empty() && !at.is_empty() {
                out.entries.insert(at.clone(), Entry { kind: compare::Kind::Dir, size: 0, mtime: 0 });
            }
            let mut below = Vec::new();
            for (name, stat) in entries {
                // A name that would lead out of the folder, or that this system cannot have.
                let Some(name) = name.filter(|n| !n.contains('/') && platform::fs::is_valid_name(n)) else {
                    out.unreadable.push(format!("{at}/…"));
                    continue;
                };
                let rel = if at.is_empty() { name } else { format!("{at}/{name}") };
                if ignore.skips(&rel, stat.kind == Kind::Dir) {
                    continue;
                }
                match stat.kind {
                    Kind::Dir => below.push(join(&start, &rel)),
                    Kind::Link => links.push(rel),
                    Kind::File => {
                        progress.step();
                        out.entries.insert(rel, file_entry(&stat));
                    }
                    Kind::Other => {}
                }
            }
            Ok(below)
        });
        walked.map_err(|e| self.error(e))?;
        self.add_links(&start, links, &mut out).map_err(|e| self.error(e))?;
        Ok(out)
    }

    /// Links to files are compared as the files; links to folders and broken ones by where
    /// they lead.
    fn add_links(&mut self, start: &str, links: Vec<String>, out: &mut Scan) -> Result<(), Error> {
        let paths: Vec<String> = links.iter().map(|l| join(start, l)).collect();
        let stats = self.wire.stat_many(&paths)?;
        let to = self.wire.read_links(&paths)?;
        for ((rel, stat), to) in links.into_iter().zip(stats).zip(to) {
            let entry = match stat {
                Ok(Some(s)) if s.kind == Kind::File => file_entry(&s),
                _ => Entry { kind: compare::Kind::Link(to.unwrap_or_default()), size: 0, mtime: 0 },
            };
            out.entries.insert(rel, entry);
        }
        Ok(())
    }

    /// Reads both sides of the rows whose size and time do not decide (the server is on the
    /// left). False when it was cancelled.
    pub fn decide(&mut self, rows: &mut [compare::Row], sub: &str, local: &Path, o: compare::Options, progress: &Progress) -> Result<bool, String> {
        for r in rows.iter_mut().filter(|r| r.status == Status::Undecided) {
            if progress.is_cancelled() {
                return Ok(false);
            }
            let size = r.left.as_ref().map_or(0, |e| e.size);
            let remote = self.path(&if sub.is_empty() { r.path.clone() } else { format!("{sub}/{}", r.path) });
            let same = self.same(&remote, size, &local.join(r.on_right()), o.ignore_line_ends, progress);
            if progress.is_cancelled() {
                return Ok(false);
            }
            if let Err(Error::Broken(e)) = same {
                return Err(self.error(Error::Broken(e)));
            }
            r.decide(same.map_err(|e| e.to_string()));
            progress.step();
        }
        Ok(true)
    }

    /// Compares the content of a file there with one here.
    pub(crate) fn same(&mut self, remote: &str, size: u64, local: &Path, ignore_line_ends: bool, progress: &Progress) -> Result<compare::Same, Error> {
        let here = std::fs::File::open(local).map_err(|e| Error::Refused(e.to_string()))?;
        let there = self.wire.reader(remote, size)?;
        compare::same_content(there, here, ignore_line_ends, &|| progress.is_cancelled()).map_err(|e| Error::Refused(e.to_string()))
    }

    /// The content of the project's file `rel` there, when it is at most `max` bytes.
    pub fn read(&mut self, rel: &str, max: u64) -> Result<Vec<u8>, String> {
        let path = self.path(rel);
        let stat = self.wire.stat(&path).map_err(|e| self.error(e))?;
        let Some(stat) = stat.filter(|s| s.kind == Kind::File) else {
            return Err(trf("{file} is not on the server", &[("file", rel)]));
        };
        if stat.size > max {
            return Err(trf("{file} is too large to compare", &[("file", rel)]));
        }
        let mut out = Vec::new();
        let read = match self.wire.reader(&path, stat.size) {
            Ok(r) => r.take(max).read_to_end(&mut out).map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        };
        read.map(|_| out).map_err(|e| trf("Cannot read {file}: {err}", &[("file", rel), ("err", &e)]))
    }
}

fn file_entry(s: &Stat) -> Entry {
    Entry { kind: compare::Kind::File, size: s.size, mtime: i64::from(s.mtime) * 1000 }
}

pub(crate) fn stamp(s: &Stat) -> Stamp {
    Stamp { size: s.size, mtime: i64::from(s.mtime) }
}

pub(crate) fn join(dir: &str, rel: &str) -> String {
    format!("{}/{rel}", dir.trim_end_matches('/'))
}

/// `folder` as an absolute path (`~` and relative ones from the home folder), and whether it
/// is missing.
fn find_folder(wire: &mut Wire, folder: &str) -> Result<(String, bool), Error> {
    let in_home = folder.strip_prefix("~/").or((folder == "~").then_some("")).or((!folder.starts_with('/')).then_some(folder));
    let folder = match in_home {
        Some(rel) => join(&wire.realpath(".")?, rel),
        None => folder.to_string(),
    };
    let folder = if folder == "/" { folder } else { folder.trim_end_matches('/').to_string() };
    match wire.stat(&folder)? {
        None => Ok((folder, true)),
        Some(s) if s.kind == Kind::Dir => Ok((wire.realpath(&folder)?, false)),
        Some(_) => Err(Error::Refused(trf("{folder} on the server is a file", &[("folder", &folder)]))),
    }
}

/// A broken connection in ssh's own words, which say why ("Permission denied (publickey)").
fn explain(e: Error, ssh: Option<&Ssh>) -> String {
    let (Error::Broken(message), Some(ssh)) = (&e, ssh) else { return e.to_string() };
    // ssh prints before it ends; its end is what broke the pipe.
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(1) && matches!(lock(&ssh.child).try_wait(), Ok(None)) {
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(30));
    let said = lock(&ssh.said).clone();
    let said: Vec<&str> = said.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("Warning: Permanently added")).collect();
    let mut text = match said.is_empty() {
        true => format!("{}: {message}", ssh.host),
        false => format!("{}: {}", ssh.host, said[said.len().saturating_sub(3)..].join(" ")),
    };
    if said.iter().any(|l| l.contains("Host key verification failed")) {
        text += ". ";
        text += tr("Connect once with ssh in the Terminal to check and accept the server's key");
    } else if said.iter().any(|l| l.contains("Permission denied (")) {
        text += ". ";
        text += tr("Litebrisk IDE never asks for a password: set up a key for this host, or add it to the SSH agent");
    }
    text
}
