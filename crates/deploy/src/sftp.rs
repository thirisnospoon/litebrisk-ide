//! The SFTP protocol, version 3 (draft-ietf-secsh-filexfer-02, what OpenSSH speaks), over a
//! pair of pipes. Paths go as length-prefixed bytes, so no name needs quoting, and the server
//! needs no shell: an account limited to SFTP is enough. Requests are sent ahead of their
//! answers where there are many, so a distant server costs a few round trips and not one per
//! file or piece.

use i18n::tr;
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};

const INIT: u8 = 1;
const VERSION: u8 = 2;
const OPEN: u8 = 3;
const CLOSE: u8 = 4;
const READ: u8 = 5;
const WRITE: u8 = 6;
const LSTAT: u8 = 7;
const SETSTAT: u8 = 9;
const FSETSTAT: u8 = 10;
const OPENDIR: u8 = 11;
const READDIR: u8 = 12;
const REMOVE: u8 = 13;
const MKDIR: u8 = 14;
const RMDIR: u8 = 15;
const REALPATH: u8 = 16;
const STAT: u8 = 17;
const RENAME: u8 = 18;
const READLINK: u8 = 19;
const STATUS: u8 = 101;
const HANDLE: u8 = 102;
const DATA: u8 = 103;
const NAME: u8 = 104;
const ATTRS: u8 = 105;
const EXTENDED: u8 = 200;

const POSIX_RENAME: &[u8] = b"posix-rename@openssh.com";
/// Every server takes reads and writes of this size.
const PIECE: usize = 32 * 1024;
/// Requests on their way at once. Their answers fit in the pipes, so neither side blocks.
const AHEAD: usize = 32;
/// No packet is longer: more means that the stream is not SFTP.
const MAX_PACKET: usize = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    NotFound,
    /// The server refused, in its words.
    Refused(String),
    /// The connection is of no more use.
    Broken(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NotFound => f.write_str(tr("No such file or folder on the server")),
            Error::Refused(m) | Error::Broken(m) => f.write_str(m),
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Broken(match e.kind() {
            std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::BrokenPipe => tr("The connection was closed").into(),
            _ => e.to_string(),
        })
    }
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    File,
    Dir,
    Link,
    /// A device, a pipe, a socket.
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stat {
    pub kind: Kind,
    pub size: u64,
    /// Seconds since the Unix epoch.
    pub mtime: u32,
    /// The permission bits (`0o644`), where the server tells them.
    pub mode: Option<u32>,
}

/// A name in a folder; None when it is not UTF-8.
pub type DirEntry = (Option<String>, Stat);

pub struct Sftp<R, W> {
    r: R,
    w: W,
    id: u32,
    posix_rename: bool,
}

/// The fields of a packet, in order.
struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.0.len() < n {
            return Err(Error::Broken(tr("The server sent a damaged answer").into()));
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }

    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_be_bytes(self.bytes(4)?.try_into().unwrap_or_default()))
    }

    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_be_bytes(self.bytes(8)?.try_into().unwrap_or_default()))
    }

    fn string(&mut self) -> Result<&'a [u8]> {
        let n = self.u32()? as usize;
        self.bytes(n)
    }

    fn attrs(&mut self) -> Result<Stat> {
        let flags = self.u32()?;
        let size = if flags & 1 != 0 { self.u64()? } else { 0 };
        if flags & 2 != 0 {
            self.bytes(8)?; // owner and group
        }
        let mode = if flags & 4 != 0 { Some(self.u32()?) } else { None };
        let mtime = if flags & 8 != 0 {
            self.u32()?; // access time
            self.u32()?
        } else {
            0
        };
        if flags & 0x8000_0000 != 0 {
            for _ in 0..self.u32()? {
                self.string()?;
                self.string()?;
            }
        }
        let kind = match mode.map(|m| m & 0o170000) {
            Some(0o040000) => Kind::Dir,
            Some(0o120000) => Kind::Link,
            Some(0o100000 | 0) | None => Kind::File,
            Some(_) => Kind::Other,
        };
        Ok(Stat { kind, size, mtime, mode: mode.map(|m| m & 0o7777) })
    }
}

fn put(out: &mut Vec<u8>, s: &[u8]) {
    out.extend((s.len() as u32).to_be_bytes());
    out.extend(s);
}

/// One string field: what most requests have.
fn string(s: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(s.len() + 4);
    put(&mut v, s);
    v
}

struct Answer {
    id: u32,
    kind: u8,
    body: Vec<u8>,
}

impl Answer {
    fn is_end(&self) -> bool {
        self.kind == STATUS && Fields(&self.body).u32() == Ok(1)
    }

    /// The fields of the answer that was asked for; the server's error otherwise.
    fn expect(&self, kind: u8) -> Result<Fields<'_>> {
        let mut f = Fields(&self.body);
        if self.kind == kind && kind != STATUS {
            return Ok(f);
        }
        if self.kind != STATUS {
            return Err(Error::Broken(tr("The server sent an answer to another question").into()));
        }
        let code = f.u32()?;
        let message = f.string().map(|m| String::from_utf8_lossy(m).trim().to_string()).unwrap_or_default();
        match code {
            0 if kind == STATUS => Ok(f),
            2 => Err(Error::NotFound),
            3 => Err(Error::Refused(tr("Permission denied on the server").into())),
            _ if message.is_empty() || message == "Failure" => Err(Error::Refused(tr("The server refused (it gives no reason: a full disk, a folder in the way, or no rights)").into())),
            _ => Err(Error::Refused(message)),
        }
    }
}

impl<R: Read, W: Write> Sftp<R, W> {
    /// Agrees on the version. The first answer also shows whether SFTP is spoken at all.
    pub fn start(mut r: R, mut w: W) -> Result<Self> {
        w.write_all(&[0, 0, 0, 5, INIT, 0, 0, 0, 3])?;
        w.flush()?;
        let mut head = [0u8; 5];
        r.read_exact(&mut head)?;
        let len = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        if !(5..=MAX_PACKET).contains(&len) || head[4] != VERSION {
            return Err(Error::Broken(tr("The server printed text where SFTP should start: check that its login scripts print nothing for non-interactive logins").into()));
        }
        let mut body = vec![0; len - 1];
        r.read_exact(&mut body)?;
        let mut f = Fields(&body);
        if f.u32()? < 3 {
            return Err(Error::Broken(tr("The server speaks an SFTP version that is too old").into()));
        }
        let mut posix_rename = false;
        while !f.0.is_empty() {
            let name = f.string()?;
            f.string()?;
            posix_rename |= name == POSIX_RENAME;
        }
        Ok(Self { r, w, id: 0, posix_rename })
    }

    fn send(&mut self, kind: u8, payload: &[u8]) -> Result<u32> {
        self.id = self.id.wrapping_add(1);
        let mut head = Vec::with_capacity(9 + payload.len());
        head.extend((payload.len() as u32 + 5).to_be_bytes());
        head.push(kind);
        head.extend(self.id.to_be_bytes());
        head.extend(payload);
        self.w.write_all(&head)?;
        self.w.flush()?;
        Ok(self.id)
    }

    fn receive(&mut self) -> Result<Answer> {
        let mut head = [0u8; 9];
        self.r.read_exact(&mut head)?;
        let len = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        if !(5..=MAX_PACKET).contains(&len) {
            return Err(Error::Broken(tr("The server sent a damaged answer").into()));
        }
        let mut body = vec![0; len - 5];
        self.r.read_exact(&mut body)?;
        Ok(Answer { id: u32::from_be_bytes([head[5], head[6], head[7], head[8]]), kind: head[4], body })
    }

    fn call(&mut self, kind: u8, payload: &[u8]) -> Result<Answer> {
        let id = self.send(kind, payload)?;
        let a = self.receive()?;
        if a.id != id {
            return Err(Error::Broken(tr("The server sent an answer to another question").into()));
        }
        Ok(a)
    }

    /// The same request for many paths, answers in the order of the paths.
    fn call_many(&mut self, kind: u8, paths: &[String], mut each: impl FnMut(usize, Answer) -> Result<()>) -> Result<()> {
        let mut sent: HashMap<u32, usize> = HashMap::new();
        let mut next = 0;
        while next < paths.len() || !sent.is_empty() {
            while next < paths.len() && sent.len() < AHEAD {
                let id = self.send(kind, &string(paths[next].as_bytes()))?;
                sent.insert(id, next);
                next += 1;
            }
            let a = self.receive()?;
            let i = sent.remove(&a.id).ok_or_else(|| Error::Broken(tr("The server sent an answer to another question").into()))?;
            each(i, a)?;
        }
        Ok(())
    }

    /// The absolute path of `path` (`.` is the home folder), links resolved.
    pub fn realpath(&mut self, path: &str) -> Result<String> {
        let a = self.call(REALPATH, &string(path.as_bytes()))?;
        let mut f = a.expect(NAME)?;
        f.u32()?;
        utf8(f.string()?)
    }

    fn stat_of(&mut self, kind: u8, path: &str) -> Result<Option<Stat>> {
        match self.call(kind, &string(path.as_bytes()))?.expect(ATTRS).and_then(|mut f| f.attrs()) {
            Ok(s) => Ok(Some(s)),
            Err(Error::NotFound) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// What is at `path`, links followed; None for nothing.
    pub fn stat(&mut self, path: &str) -> Result<Option<Stat>> {
        self.stat_of(STAT, path)
    }

    pub fn lstat(&mut self, path: &str) -> Result<Option<Stat>> {
        self.stat_of(LSTAT, path)
    }

    /// [`Self::stat`] of many paths. One that cannot be looked at is an error of its own.
    pub fn stat_many(&mut self, paths: &[String]) -> Result<Vec<Result<Option<Stat>>>> {
        let mut out = vec![Ok(None); paths.len()];
        self.call_many(STAT, paths, |i, a| {
            out[i] = match a.expect(ATTRS).and_then(|mut f| f.attrs()) {
                Ok(s) => Ok(Some(s)),
                Err(Error::NotFound) => Ok(None),
                Err(Error::Broken(e)) => return Err(Error::Broken(e)),
                Err(e) => Err(e),
            };
            Ok(())
        })?;
        Ok(out)
    }

    /// Where links lead; None where the server does not say.
    pub fn read_links(&mut self, paths: &[String]) -> Result<Vec<Option<String>>> {
        let mut out = vec![None; paths.len()];
        self.call_many(READLINK, paths, |i, a| {
            out[i] = a.expect(NAME).ok().and_then(|mut f| {
                f.u32().ok()?;
                utf8(f.string().ok()?).ok()
            });
            Ok(())
        })?;
        Ok(out)
    }

    /// Lists folders, several at a time: `each` gets a folder's path and what is in it (or why
    /// it cannot be read), and returns the folders to list next.
    pub fn walk(&mut self, start: String, mut each: impl FnMut(&str, Result<Vec<DirEntry>>) -> Result<Vec<String>>) -> Result<()> {
        struct Open {
            path: String,
            handle: Vec<u8>,
            entries: Vec<DirEntry>,
        }
        let mut waiting = vec![start];
        let mut asked: HashMap<u32, Open> = HashMap::new();
        let mut closing: Vec<u32> = Vec::new();
        while !waiting.is_empty() || !asked.is_empty() || !closing.is_empty() {
            while asked.len() + closing.len() < AHEAD {
                let Some(path) = waiting.pop() else { break };
                let id = self.send(OPENDIR, &string(path.as_bytes()))?;
                asked.insert(id, Open { path, handle: Vec::new(), entries: Vec::new() });
            }
            let a = self.receive()?;
            if let Some(i) = closing.iter().position(|id| *id == a.id) {
                closing.swap_remove(i);
                continue;
            }
            let mut d = asked.remove(&a.id).ok_or_else(|| Error::Broken(tr("The server sent an answer to another question").into()))?;
            if d.handle.is_empty() {
                match a.expect(HANDLE).and_then(|mut f| Ok(f.string()?.to_vec())) {
                    Ok(h) => d.handle = h,
                    Err(Error::Broken(e)) => return Err(Error::Broken(e)),
                    Err(e) => {
                        waiting.extend(each(&d.path, Err(e))?);
                        continue;
                    }
                }
            } else if a.kind == NAME {
                names(&a, &mut d.entries)?;
            } else {
                closing.push(self.send(CLOSE, &string(&d.handle))?);
                let listed = if a.is_end() { Ok(d.entries) } else { a.expect(NAME).map(|_| Vec::new()) };
                waiting.extend(each(&d.path, listed)?);
                continue;
            }
            let id = self.send(READDIR, &string(&d.handle))?;
            asked.insert(id, d);
        }
        Ok(())
    }

    pub fn mkdir(&mut self, path: &str) -> Result<()> {
        let mut p = string(path.as_bytes());
        p.extend(0u32.to_be_bytes());
        self.call(MKDIR, &p)?.expect(STATUS).map(drop)
    }

    pub fn remove(&mut self, path: &str) -> Result<()> {
        self.call(REMOVE, &string(path.as_bytes()))?.expect(STATUS).map(drop)
    }

    /// An empty folder.
    pub fn rmdir(&mut self, path: &str) -> Result<()> {
        self.call(RMDIR, &string(path.as_bytes()))?.expect(STATUS).map(drop)
    }

    /// The permission bits of a file or folder, links followed.
    pub fn set_mode(&mut self, path: &str, mode: u32) -> Result<()> {
        let mut p = string(path.as_bytes());
        p.extend(4u32.to_be_bytes());
        p.extend(mode.to_be_bytes());
        self.call(SETSTAT, &p)?.expect(STATUS).map(drop)
    }

    /// Renames; what is at `to` is replaced in one step where the server can do that
    /// ([`Self::replaces`]), else the server refuses when something is there.
    pub fn rename(&mut self, from: &str, to: &str) -> Result<()> {
        let mut p = Vec::new();
        if self.posix_rename {
            put(&mut p, POSIX_RENAME);
        }
        put(&mut p, from.as_bytes());
        put(&mut p, to.as_bytes());
        self.call(if self.posix_rename { EXTENDED } else { RENAME }, &p)?.expect(STATUS).map(drop)
    }

    pub fn replaces(&self) -> bool {
        self.posix_rename
    }

    fn open(&mut self, path: &str, flags: u32) -> Result<Vec<u8>> {
        let mut p = string(path.as_bytes());
        p.extend(flags.to_be_bytes());
        p.extend(0u32.to_be_bytes());
        Ok(self.call(OPEN, &p)?.expect(HANDLE)?.string()?.to_vec())
    }

    fn close(&mut self, handle: &[u8]) -> Result<()> {
        self.call(CLOSE, &string(handle))?.expect(STATUS).map(drop)
    }

    /// Writes `path`, which must not exist, from `from`, then sets its time and (when given)
    /// its permissions. Returns how many bytes were written. `step` is asked between pieces:
    /// an error of it ends the write.
    pub fn write_new(&mut self, path: &str, from: &mut dyn Read, mtime: u32, mode: Option<u32>, step: &mut dyn FnMut() -> Result<()>) -> Result<u64> {
        const WRITE_CREATE_NEW: u32 = 2 | 8 | 0x20;
        let handle = self.open(path, WRITE_CREATE_NEW)?;
        let mut waiting = 0;
        let sent = self.write_pieces(&handle, from, &mut waiting, step);
        // The answers still on their way have to be taken before the next question.
        let mut failed = None;
        for _ in 0..waiting {
            if let Err(e) = self.receive()?.expect(STATUS) {
                failed = Some(e);
            }
        }
        let sent = match (sent, failed) {
            (Err(e), _) | (Ok(_), Some(e)) => {
                self.close(&handle)?;
                return Err(e);
            }
            (Ok(n), None) => n,
        };
        let mut p = string(&handle);
        p.extend((8 | if mode.is_some() { 4u32 } else { 0 }).to_be_bytes());
        if let Some(m) = mode {
            p.extend(m.to_be_bytes());
        }
        p.extend(mtime.to_be_bytes());
        p.extend(mtime.to_be_bytes());
        let set = self.call(FSETSTAT, &p)?.expect(STATUS).map(drop);
        // A full disk may show only here.
        self.close(&handle)?;
        set?;
        Ok(sent)
    }

    fn write_pieces(&mut self, handle: &[u8], from: &mut dyn Read, waiting: &mut usize, step: &mut dyn FnMut() -> Result<()>) -> Result<u64> {
        let mut buf = vec![0; PIECE];
        let mut at = 0u64;
        loop {
            step()?;
            let n = match from.read(&mut buf) {
                Ok(0) => return Ok(at),
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                // The local file: the connection is fine.
                Err(e) => return Err(Error::Refused(e.to_string())),
            };
            let mut p = Vec::with_capacity(n + handle.len() + 16);
            put(&mut p, handle);
            p.extend(at.to_be_bytes());
            put(&mut p, &buf[..n]);
            self.send(WRITE, &p)?;
            *waiting += 1;
            at += n as u64;
            if *waiting == AHEAD {
                *waiting -= 1;
                self.receive()?.expect(STATUS)?;
            }
        }
    }

    /// Reads a file of about `size` bytes from its start.
    pub fn reader(&mut self, path: &str, size: u64) -> Result<Reader<'_, R, W>> {
        let handle = self.open(path, 1)?;
        Ok(Reader { sftp: self, handle, size, asked: 0, sent: VecDeque::new(), early: HashMap::new(), piece: Vec::new(), at: 0, end: false })
    }
}

fn utf8(b: &[u8]) -> Result<String> {
    String::from_utf8(b.to_vec()).map_err(|_| Error::Refused(tr("The server's path is not UTF-8").into()))
}

fn names(a: &Answer, out: &mut Vec<DirEntry>) -> Result<()> {
    let mut f = Fields(&a.body);
    for _ in 0..f.u32()? {
        let name = f.string()?;
        f.string()?; // as `ls -l` shows it
        let stat = f.attrs()?;
        if name != b"." && name != b".." {
            out.push((std::str::from_utf8(name).ok().map(str::to_string), stat));
        }
    }
    Ok(())
}

/// A file on the server, read ahead. Dropping it takes what is still on its way.
pub struct Reader<'a, R: Read, W: Write> {
    sftp: &'a mut Sftp<R, W>,
    handle: Vec<u8>,
    size: u64,
    asked: u64,
    /// The questions on their way: id, where, how many bytes.
    sent: VecDeque<(u32, u64, u32)>,
    /// Answers that came before the ones asked for earlier.
    early: HashMap<u32, Answer>,
    piece: Vec<u8>,
    at: usize,
    end: bool,
}

impl<R: Read, W: Write> Reader<'_, R, W> {
    fn ask(&mut self, at: u64, n: u32, first: bool) -> Result<()> {
        let mut p = string(&self.handle);
        p.extend(at.to_be_bytes());
        p.extend(n.to_be_bytes());
        let id = self.sftp.send(READ, &p)?;
        if first {
            self.sent.push_front((id, at, n));
        } else {
            self.sent.push_back((id, at, n));
        }
        Ok(())
    }

    fn fill(&mut self) -> Result<()> {
        self.at = 0;
        self.piece.clear();
        if self.end {
            return Ok(());
        }
        // Past the known size one piece at a time, to see that it ends there.
        while self.sent.is_empty() || (self.sent.len() < AHEAD && self.asked < self.size) {
            self.ask(self.asked, PIECE as u32, false)?;
            self.asked += PIECE as u64;
        }
        let Some((id, at, n)) = self.sent.pop_front() else { return Ok(()) };
        let a = loop {
            if let Some(a) = self.early.remove(&id) {
                break a;
            }
            let a = self.sftp.receive()?;
            self.early.insert(a.id, a);
        };
        if a.is_end() {
            self.end = true;
            return Ok(());
        }
        self.piece = a.expect(DATA)?.string()?.to_vec();
        if self.piece.is_empty() || self.piece.len() > n as usize {
            return Err(Error::Broken(tr("The server sent a damaged answer").into()));
        }
        // A server may give less than was asked for: the rest comes before what follows.
        let got = self.piece.len() as u32;
        if got < n && at + u64::from(got) < self.size {
            self.ask(at + u64::from(got), n - got, true)?;
        }
        Ok(())
    }
}

impl<R: Read, W: Write> Read for Reader<'_, R, W> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.at == self.piece.len() {
            self.fill().map_err(|e| std::io::Error::other(e.to_string()))?;
        }
        let n = buf.len().min(self.piece.len() - self.at);
        buf[..n].copy_from_slice(&self.piece[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

impl<R: Read, W: Write> Drop for Reader<'_, R, W> {
    fn drop(&mut self) {
        // A failure here means a broken connection, which the next call reports.
        let on_their_way = self.sent.iter().filter(|s| !self.early.contains_key(&s.0)).count();
        for _ in 0..on_their_way {
            if self.sftp.receive().is_err() {
                return;
            }
        }
        let _ = self.sftp.close(&self.handle);
    }
}
