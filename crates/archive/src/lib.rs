//! What is in an archive (zip, whl, jar, tar and the packed tars), one entry of it, and a
//! search in it, read without unpacking anything to disk. A zip has a list of its entries; a
//! tar is read through once for the list and again up to the entry asked for.
//!
//! An archive may come from anywhere, so nothing in it is believed. The names are shown, never
//! used as paths. What is read is counted as it unpacks, not as its header says, and stops at
//! a limit: a small file that unpacks to terabytes ends as an error. What the list holds is
//! limited too.

mod list;
mod tar;
mod unpack;

pub use list::{Node, Tree};
pub use unpack::unpack;

use std::fs::File;
use std::io::{BufReader, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// Entries listed; the rest of a larger archive is only counted.
pub const MAX_ENTRIES: usize = 100_000;
/// The most a packed tar may unpack to while it is read through.
const MAX_TAR: u64 = 8 << 30;
/// The largest entry a search looks into.
const MAX_SEARCHED: u64 = 8 << 20;
/// A longer name is cut: it is shown, nothing more.
const MAX_NAME: usize = 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Password,
    /// What is asked for unpacks to more than the limit, or than its header says.
    TooLarge,
    /// No archive of a kind read here, or a broken one.
    Broken(String),
    /// Written by a method that is not read here.
    Unsupported(String),
    Cancelled,
    Io(String),
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        // `limited` and `cancellable` speak through the reader between them and the caller.
        match e.get_ref().and_then(|e| e.downcast_ref::<Stop>()) {
            Some(Stop::Limit) => Error::TooLarge,
            Some(Stop::Cancel) => Error::Cancelled,
            None if e.kind() == std::io::ErrorKind::NotFound || e.kind() == std::io::ErrorKind::PermissionDenied => Error::Io(e.to_string()),
            None => Error::Broken(e.to_string()),
        }
    }
}

impl From<zip::result::ZipError> for Error {
    fn from(e: zip::result::ZipError) -> Self {
        use zip::result::ZipError as Z;
        match e {
            Z::Io(e) => e.into(),
            Z::UnsupportedArchive(Z::PASSWORD_REQUIRED) => Error::Password,
            Z::UnsupportedArchive(m) => Error::Unsupported(m.into()),
            e => Error::Broken(e.to_string()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Dir,
    File,
    /// A link, to what it names.
    Link,
}

/// An entry as the archive lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Its place in the archive: names may repeat.
    pub at: usize,
    /// The name with `/` between folders and without control characters, only to be shown.
    pub name: String,
    pub kind: Kind,
    /// As the archive says.
    pub size: u64,
    pub locked: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Listing {
    pub entries: Vec<Entry>,
    /// Entries past [`MAX_ENTRIES`], or after the place where the archive breaks off.
    pub more: usize,
    /// Why the list ends early.
    pub broken: Option<String>,
}

/// A line with the text looked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub at: usize,
    pub name: String,
    /// 0-based.
    pub line: usize,
    pub text: String,
}

#[derive(Debug)]
enum Stop {
    Limit,
    Cancel,
}
impl std::fmt::Display for Stop {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self {
            Stop::Limit => "unpacks to more than the limit",
            Stop::Cancel => "cancelled",
        })
    }
}
impl std::error::Error for Stop {}

/// A reader that ends with an error past `left` bytes, or once `cancel` is set.
struct Limited<'a, R> {
    inner: R,
    left: u64,
    cancel: &'a AtomicBool,
}

impl<R: Read> Read for Limited<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(std::io::Error::other(Stop::Cancel));
        }
        let n = self.inner.read(buf)?;
        self.left = self.left.checked_sub(n as u64).ok_or_else(|| std::io::Error::other(Stop::Limit))?;
        Ok(n)
    }
}

/// The name as it is shown: one kind of slash, no control characters, not too long.
fn shown(name: &str) -> String {
    let clean = name.chars().take(MAX_NAME).map(|c| match c {
        '\\' => '/',
        // Also those that turn the writing direction: `exe.txt` may be `txt.exe`.
        c if c.is_control() || matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') => '\u{fffd}',
        c => c,
    });
    let clean: String = clean.collect();
    clean.trim_end_matches('/').to_string()
}

fn lower_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// How an archive is read, by its first bytes, not by its name.
enum Form {
    Zip,
    Tar,
    Gzip,
    /// Unpacked by this program of the system, which writes a tar.
    By(Box<std::process::Command>),
}

/// Whether [`list`] reads files of this name.
pub fn is_readable(path: &Path) -> bool {
    let name = lower_name(path);
    let ours = [".zip", ".whl", ".jar", ".tar", ".tar.gz", ".tgz"].iter().any(|e| name.ends_with(e));
    let packed = [".tar.bz2", ".tbz2", ".tar.xz", ".txz"].iter().any(|e| name.ends_with(e));
    ours || packed || (cfg!(windows) && (name.ends_with(".7z") || name.ends_with(".rar")))
}

fn form(path: &Path) -> Result<Form, Error> {
    let mut head = Vec::new();
    File::open(path)?.take(8).read_to_end(&mut head)?;
    Ok(match head.as_slice() {
        h if h.starts_with(b"PK") => Form::Zip,
        [0x1f, 0x8b, ..] => Form::Gzip,
        h if h.starts_with(b"BZh") => Form::By(unpacker("bzip2")),
        h if h.starts_with(b"\xfd7zXZ\0") => Form::By(unpacker("xz")),
        h if cfg!(windows) && (h.starts_with(b"7z\xbc\xaf\x27\x1c") || h.starts_with(b"Rar!")) => Form::By(unpacker("tar")),
        // An empty zip with something before it, a zip with a program in front.
        _ if [".zip", ".whl", ".jar"].iter().any(|e| lower_name(path).ends_with(e)) => Form::Zip,
        _ => Form::Tar,
    })
}

/// The system's program that writes the archive on its input out as a tar.
fn unpacker(program: &str) -> Box<std::process::Command> {
    Box::new(if cfg!(windows) {
        // bsdtar, a part of Windows, reads all of them; "@-" stands for what is in its input.
        // It is not given the path: it cannot open one with letters of another alphabet.
        let tar = std::env::var_os("SystemRoot").map(|r| Path::new(&r).join("System32").join("tar.exe")).unwrap_or_else(|| "tar.exe".into());
        let mut c = platform::process::command(tar);
        c.args(["--format", "pax", "-cf", "-", "@-"]);
        c
    } else {
        let mut c = platform::process::command(program);
        c.arg("-dc");
        c
    })
}

/// What a program writes. Its end is an error when the program failed: what came until then
/// is not the whole archive.
struct Output {
    child: std::process::Child,
    out: std::process::ChildStdout,
}

impl Read for Output {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.out.read(buf)?;
        if n == 0 && !buf.is_empty() && !self.child.wait()?.success() {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "the program that unpacks it failed"));
        }
        Ok(n)
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        // Enough was read, or too much. Both fail only for a program that ended already.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Runs `work` on the tar stream of `path`.
fn with_tar<T>(path: &Path, form: Form, cancel: &AtomicBool, work: impl FnOnce(&mut dyn Read) -> Result<T, Error>) -> Result<T, Error> {
    let file = File::open(path)?;
    let limited = |inner| Limited { inner, left: MAX_TAR, cancel };
    match form {
        Form::Gzip => work(&mut limited(Box::new(flate2::bufread::MultiGzDecoder::new(BufReader::new(file))) as Box<dyn Read>)),
        Form::By(mut c) => {
            use std::process::Stdio;
            let mut child = c.stdin(file).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
            let (out, err) = (child.stdout.take(), child.stderr.take());
            let out = Output { child, out: out.ok_or_else(|| Error::Io("no output".into()))? };
            // Drained beside, so a program with much to say does not wait for a reader.
            let said = std::thread::spawn(move || {
                let mut s = Vec::new();
                if let Some(mut e) = err {
                    let _ = (&mut e).take(4096).read_to_end(&mut s);
                    let _ = std::io::copy(&mut e, &mut std::io::sink());
                }
                // The last thing it says of the archive itself.
                let about = |l: &&str| !l.trim().is_empty() && !["Can't translate", "Error exit delayed"].iter().any(|n| l.contains(n));
                String::from_utf8_lossy(&s).lines().rfind(about).unwrap_or_default().trim().to_string()
            });
            let done = work(&mut limited(Box::new(BufReader::new(out)) as Box<dyn Read>));
            let said = said.join().unwrap_or_default();
            match done {
                Err(Error::Broken(e)) => Err(if said.to_lowercase().contains("passphrase") || said.to_lowercase().contains("encrypt") {
                    Error::Password
                } else {
                    Error::Broken(if said.is_empty() { e } else { said })
                }),
                r => r,
            }
        }
        Form::Tar | Form::Zip => work(&mut limited(Box::new(BufReader::new(file)) as Box<dyn Read>)),
    }
}

fn open_zip(path: &Path) -> Result<zip::ZipArchive<BufReader<File>>, Error> {
    Ok(zip::ZipArchive::new(BufReader::new(File::open(path)?))?)
}

/// What is in the archive `path`.
pub fn list(path: &Path, cancel: &AtomicBool) -> Result<Listing, Error> {
    match form(path)? {
        Form::Zip => {
            let mut z = open_zip(path)?;
            let mut out = Listing { more: z.len().saturating_sub(MAX_ENTRIES), ..Default::default() };
            for at in 0..z.len().min(MAX_ENTRIES) {
                if cancel.load(Ordering::Relaxed) {
                    return Err(Error::Cancelled);
                }
                // The entry's own header may be broken: it is listed by its name, and says so
                // when it is opened.
                let name = shown(z.name_for_index(at).unwrap_or_default());
                let entry = match z.by_index_raw(at) {
                    Ok(f) => {
                        let kind = if f.is_dir() { Kind::Dir } else if f.is_symlink() { Kind::Link } else { Kind::File };
                        Entry { at, name, kind, size: f.size(), locked: f.encrypted() }
                    }
                    Err(_) => Entry { at, name, kind: Kind::File, size: 0, locked: false },
                };
                out.entries.push(entry);
            }
            Ok(out)
        }
        form => {
            // The `tar` of Windows ends its output well even when the archive broke off.
            let ask = matches!(form, Form::By(_));
            with_tar(path, form, cancel, |r| {
                let mut out = Listing::default();
                let mut tar = tar::Reader::new(r);
                loop {
                    let next = tar.next();
                    let next = if ask && matches!(next, Ok(None)) { tar.finish().map(|()| None) } else { next };
                    match next {
                        Ok(Some(h)) if out.entries.len() < MAX_ENTRIES => {
                            out.entries.push(Entry { at: h.at, name: shown(&h.name), kind: h.kind, size: h.size, locked: false });
                        }
                        Ok(Some(_)) => out.more += 1,
                        Ok(None) => return Ok(out),
                        Err(e) => match Error::from(e) {
                            // What was read so far is worth showing.
                            Error::Broken(e) if !out.entries.is_empty() => {
                                out.broken = Some(e);
                                return Ok(out);
                            }
                            Error::TooLarge if !out.entries.is_empty() => {
                                out.broken = Some(Stop::Limit.to_string());
                                return Ok(out);
                            }
                            e => return Err(e),
                        },
                    }
                }
            })
        }
    }
}

/// Writes the contents of the entry `at` to `to`; past `limit` bytes it is an error.
pub fn copy(path: &Path, at: usize, limit: u64, to: &mut dyn Write, cancel: &AtomicBool) -> Result<u64, Error> {
    match form(path)? {
        Form::Zip => {
            let mut z = open_zip(path)?;
            let entry = z.by_index(at)?;
            let limit = limit.min(entry.size());
            let mut from = Limited { inner: entry, left: limit, cancel };
            Ok(std::io::copy(&mut from, to)?)
        }
        form => with_tar(path, form, cancel, |r| {
            let mut tar = tar::Reader::new(r);
            while let Some(h) = tar.next()? {
                if h.at == at {
                    if h.size > limit {
                        return Err(Error::TooLarge);
                    }
                    return Ok(std::io::copy(&mut tar.contents(), to)?);
                }
            }
            Err(Error::Broken("the entry is not there any more".into()))
        }),
    }
}

/// The contents of the entry `at`, up to `limit` bytes.
pub fn read(path: &Path, at: usize, limit: u64, cancel: &AtomicBool) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    copy(path, at, limit, &mut out, cancel)?;
    Ok(out)
}

/// The lines of UTF-8 text entries that contain `text`, in any case, at most `limit`; and
/// whether something was left out (too large, locked, or past the limit).
pub fn search(path: &Path, text: &str, limit: usize, cancel: &AtomicBool) -> Result<(Vec<Hit>, bool), Error> {
    let wanted = text.to_lowercase();
    let (mut hits, mut left_out) = (Vec::new(), false);
    if wanted.is_empty() {
        return Ok((hits, false));
    }
    let look = |at: usize, name: &str, bytes: Vec<u8>, hits: &mut Vec<Hit>| {
        if bytes.iter().take(8192).any(|b| *b == 0) {
            return;
        }
        let Ok(text) = String::from_utf8(bytes) else { return };
        for (line, l) in text.lines().enumerate().filter(|(_, l)| l.to_lowercase().contains(&wanted)) {
            if hits.len() == limit {
                return;
            }
            hits.push(Hit { at, name: shown(name), line, text: l.trim().chars().take(300).collect() });
        }
    };
    match form(path)? {
        Form::Zip => {
            let mut z = open_zip(path)?;
            for at in 0..z.len() {
                if cancel.load(Ordering::Relaxed) {
                    return Err(Error::Cancelled);
                }
                // One that cannot be read does not end the search in the others.
                let Ok(entry) = z.by_index(at) else {
                    left_out = true;
                    continue;
                };
                let (name, size) = (entry.name().to_string(), entry.size());
                if size > MAX_SEARCHED {
                    left_out = true;
                    continue;
                }
                let mut bytes = Vec::new();
                match (Limited { inner: entry, left: size, cancel }).read_to_end(&mut bytes).map_err(Error::from) {
                    Ok(_) => look(at, &name, bytes, &mut hits),
                    Err(Error::Cancelled) => return Err(Error::Cancelled),
                    Err(_) => left_out = true,
                }
                if hits.len() == limit {
                    return Ok((hits, true));
                }
            }
            Ok((hits, left_out))
        }
        form => with_tar(path, form, cancel, |r| {
            let mut tar = tar::Reader::new(r);
            loop {
                let h = match tar.next().map_err(Error::from) {
                    Ok(Some(h)) => h,
                    Ok(None) => return Ok((hits, left_out)),
                    Err(Error::Cancelled) => return Err(Error::Cancelled),
                    Err(_) => return Ok((hits, true)),
                };
                if h.kind != Kind::File {
                    continue;
                }
                if h.size > MAX_SEARCHED {
                    left_out = true;
                    continue;
                }
                let mut bytes = Vec::new();
                tar.contents().read_to_end(&mut bytes)?;
                look(h.at, &h.name, bytes, &mut hits);
                if hits.len() == limit {
                    return Ok((hits, true));
                }
            }
        }),
    }
}

/// A name for the entry on this PC: the last part of its own when that can be one, else
/// `file`.
pub fn file_name(name: &str) -> String {
    let last = name.rsplit('/').next().unwrap_or_default();
    if platform::fs::is_valid_name(last) {
        last.to_string()
    } else {
        "file".to_string()
    }
}

#[cfg(test)]
mod tests;
