//! Uploading and downloading: first a [`Plan`] of what would happen to each file, then the
//! transfer of what was agreed to, one file at a time, each checked again right before it is
//! replaced.

use crate::config::{Config, Memory, Pair, Stamp};
use crate::server::{join, stamp, Server};
use crate::sftp::{Error, Kind, Stat};
use compare::{Ignore, Progress, Same};
use i18n::{tr, trf};
use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Upload,
    Download,
}

/// What a transfer does to a file at its other end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Nothing is there.
    New,
    /// It is the same already: nothing to do.
    Same,
    /// Replaces the file as the last transfer left it.
    Update,
    /// Replaces a file that no transfer from here put there.
    Unknown,
    /// Replaces a file that changed there since the last transfer.
    Changed,
}

impl Status {
    /// Overwrites something that was not seen here.
    pub fn is_surprise(self) -> bool {
        matches!(self, Status::Unknown | Status::Changed)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// The file's path in the project.
    pub rel: String,
    pub status: Status,
    pub local: Option<Stamp>,
    pub remote: Option<Stamp>,
}

impl Item {
    /// Bytes to transfer.
    pub fn size(&self, d: Direction) -> u64 {
        match d {
            Direction::Upload => self.local,
            Direction::Download => self.remote,
        }
        .map_or(0, |s| s.size)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub items: Vec<Item>,
    /// Files that cannot be transferred, and why.
    pub blocked: Vec<(String, String)>,
    /// The project's folder on the server has to be made.
    pub new_folder: bool,
}

#[derive(Debug, Default)]
pub struct Outcome {
    pub done: usize,
    pub bytes: u64,
    /// Files that were not transferred, and why.
    pub failed: Vec<(String, String)>,
}

/// The files of the project's folder `sub` (`""` for the project) that a transfer takes, by
/// their paths in the project, and what could not be read. The folder itself was chosen, so it
/// is taken even where the IDE excludes it (`dist`).
pub fn local_files(root: &Path, sub: &str, cfg: &Config, progress: &Progress) -> Result<(Vec<String>, Vec<String>), String> {
    let dir = root.join(sub);
    let ignore = Ignore::excluded_in(&[&dir], root).with_patterns(&cfg.excluded, sub);
    let scan = compare::scan(&dir, &ignore, progress)?;
    let full = |p: String| if sub.is_empty() { p } else { format!("{sub}/{p}") };
    let files = scan.entries.into_iter().filter(|(_, e)| e.kind == compare::Kind::File).map(|(p, _)| full(p)).collect();
    Ok((files, scan.unreadable.into_iter().map(full).collect()))
}

impl Server {
    /// What transferring `files` would do. The contents of files with the same size are
    /// compared where nothing else tells whether they differ, so a project that is on the
    /// server already does not look overwritten.
    pub fn plan(&mut self, d: Direction, root: &Path, files: &[String], memory: &mut Memory, progress: &Progress) -> Result<Plan, String> {
        let mut plan = Plan { new_folder: self.missing, ..Plan::default() };
        let paths: Vec<String> = files.iter().map(|f| self.path(f)).collect();
        let stats = if self.missing { vec![Ok(None); files.len()] } else { self.wire.stat_many(&paths).map_err(|e| self.error(e))? };
        // Names that this system cannot tell apart would overwrite one another.
        let mut seen = HashSet::new();
        for ((rel, path), stat) in files.iter().zip(&paths).zip(stats) {
            if progress.is_cancelled() {
                return Err(tr("Cancelled").into());
            }
            let sides = self.sides(d, root, rel, stat, &mut seen);
            let (local, remote) = match sides {
                Ok(s) => s,
                Err(e) => {
                    plan.blocked.push((rel.clone(), e));
                    continue;
                }
            };
            let mut status = status(d, local, remote, memory.files.get(rel));
            if let (true, Some(l), Some(r)) = (matches!(status, Status::Unknown | Status::Changed), local, remote) {
                if l.size == r.size && self.same(path, r.size, &root.join(rel), false, progress).map_err(|e| self.error(e))? == Same::Exactly {
                    status = Status::Same;
                }
            }
            if let (Status::Same, Some(local), Some(remote)) = (status, local, remote) {
                memory.files.insert(rel.clone(), Pair { local, remote });
            }
            plan.items.push(Item { rel: rel.clone(), status, local, remote });
            progress.step();
        }
        Ok(plan)
    }

    fn sides(
        &self,
        d: Direction,
        root: &Path,
        rel: &str,
        stat: Result<Option<Stat>, Error>,
        seen: &mut HashSet<String>,
    ) -> Result<(Option<Stamp>, Option<Stamp>), String> {
        let remote = match stat.map_err(|e| self.error(e))? {
            None => None,
            Some(s) if s.kind == Kind::File => Some(stamp(&s)),
            Some(_) => return Err(tr("There is a folder of this name on the server").into()),
        };
        if d == Direction::Download {
            if !rel.split('/').all(platform::fs::is_valid_name) {
                return Err(tr("A file cannot have this name here").into());
            }
            if platform::fs::IGNORES_CASE && !seen.insert(rel.to_lowercase()) {
                return Err(tr("Another file on the server differs from it only in upper and lower case").into());
            }
        }
        let local = Stamp::local(&root.join(rel)).map_err(|e| e.to_string())?;
        match d {
            Direction::Upload if local.is_none() => Err(tr("The file is gone").into()),
            Direction::Download if remote.is_none() => Err(tr("The file is not on the server").into()),
            _ => Ok((local, remote)),
        }
    }

    /// Uploads the agreed files. Stops at a broken connection or a cancel; what was
    /// transferred by then is remembered.
    pub fn upload(&mut self, root: &Path, items: &[Item], memory: &mut Memory, progress: &Progress) -> Outcome {
        for rel in std::mem::take(&mut memory.left) {
            // The memory is a file of the project: nothing else is removed on its word.
            if is_unfinished(&rel) && matches!(self.wire.remove(&self.path(&rel)), Err(Error::Broken(_))) {
                memory.left.push(rel);
            }
        }
        let mut folders = HashSet::new();
        let out = self.each(items, progress, |s, item, out| {
            let pair = s.send_file(&root.join(&item.rel), s.path(&item.rel), item.remote, &mut folders, progress)?;
            out.bytes += pair.local.size;
            memory.files.insert(item.rel.clone(), pair);
            Ok(())
        });
        let folder = format!("{}/", self.folder.trim_end_matches('/'));
        memory.left.extend(self.left.drain(..).filter_map(|p| p.strip_prefix(&folder).map(String::from)));
        out
    }

    pub fn download(&mut self, root: &Path, items: &[Item], memory: &mut Memory, progress: &Progress) -> Outcome {
        self.each(items, progress, |s, item, out| {
            let pair = s.fetch_file(&s.path(&item.rel), &root.join(&item.rel), item.local, progress)?;
            out.bytes += pair.remote.size;
            memory.files.insert(item.rel.clone(), pair);
            Ok(())
        })
    }

    /// Deletes files on the server that are still as they were when the user was shown their
    /// names. Folders stay.
    pub fn delete(&mut self, files: &[(String, Stamp)], memory: &mut Memory, progress: &Progress) -> Outcome {
        let items: Vec<Item> = files.iter().map(|(rel, s)| Item { rel: rel.clone(), status: Status::Same, local: None, remote: Some(*s) }).collect();
        self.each(&items, progress, |s, item, _| {
            let path = s.path(&item.rel);
            if s.wire.stat(&path)?.map(|s| stamp(&s)) != item.remote {
                return Err(changed_meanwhile());
            }
            s.wire.remove(&path)?;
            memory.files.remove(&item.rel);
            Ok(())
        })
    }

    fn each(&mut self, items: &[Item], progress: &Progress, mut one: impl FnMut(&mut Self, &Item, &mut Outcome) -> Result<(), Error>) -> Outcome {
        let mut out = Outcome::default();
        for item in items {
            if progress.is_cancelled() {
                break;
            }
            match one(self, item, &mut out) {
                Ok(()) => out.done += 1,
                Err(_) if progress.is_cancelled() => break,
                Err(e) => {
                    let broken = matches!(e, Error::Broken(_));
                    out.failed.push((item.rel.clone(), self.error(e)));
                    if broken {
                        break;
                    }
                }
            }
            progress.step();
        }
        out
    }

    /// Writes `file` to `path`, where `expected` is now (None: nothing). `folders`: those known to exist.
    pub(crate) fn send_file(&mut self, file: &Path, mut path: String, expected: Option<Stamp>, folders: &mut HashSet<String>, progress: &Progress) -> Result<Pair, Error> {
        let here = |e: std::io::Error| Error::Refused(e.to_string());
        let mut from = std::fs::File::open(file).map_err(here)?;
        let local = Stamp::local(file).map_err(here)?.ok_or_else(|| Error::Refused(tr("The file is gone").into()))?;
        if let Some((dir, _)) = path.rsplit_once('/') {
            self.make_folder(dir, folders)?;
        }
        // Through a link: its target is replaced, not the link.
        let there = self.wire.lstat(&path)?;
        if there.is_some_and(|s| s.kind == Kind::Link) {
            path = self.wire.realpath(&path)?;
        }
        let mode = self.wire.stat(&path)?.and_then(|s| s.mode);
        let tmp = beside(&path, "upload");
        let mtime = u32::try_from(local.mtime.div_euclid(1000)).unwrap_or(0);
        let mut step = || if progress.is_cancelled() { Err(Error::Refused(tr("Cancelled").into())) } else { Ok(()) };
        let written = self.wire.write_new(&tmp, &mut from, mtime, mode, &mut step);
        let done = written.and_then(|n| {
            let whole = n == local.size && Stamp::local(file).ok().flatten() == Some(local);
            if !whole {
                return Err(Error::Refused(tr("The file changed while it was uploaded: upload it again").into()));
            }
            if self.wire.stat(&tmp)?.map(|s| s.size) != Some(n) {
                return Err(Error::Refused(tr("The server did not keep the whole file (is its disk full?)").into()));
            }
            // The last look before replacing: someone else may be working there too.
            let there = self.wire.stat(&path)?;
            if there.map(|s| stamp(&s)) != expected {
                return Err(changed_meanwhile());
            }
            self.replace(&tmp, &path, there.is_some())
        });
        if let Err(e) = done {
            if matches!(self.wire.remove(&tmp), Err(Error::Broken(_))) {
                self.left.push(tmp);
            }
            return Err(e);
        }
        let remote = self.wire.stat(&path)?.map(|s| stamp(&s)).ok_or(Error::NotFound)?;
        Ok(Pair { local, remote })
    }

    /// Puts the finished `tmp` in the place of `path`.
    fn replace(&mut self, tmp: &str, path: &str, exists: bool) -> Result<(), Error> {
        if !exists || self.wire.replaces() {
            return self.wire.rename(tmp, path);
        }
        // Without a rename that replaces, the old file steps aside and comes back on a failure.
        let old = beside(path, "old");
        self.wire.rename(path, &old)?;
        if let Err(e) = self.wire.rename(tmp, path) {
            return match self.wire.rename(&old, path) {
                Ok(()) => Err(e),
                Err(_) => Err(Error::Refused(trf("{error}. The previous file is on the server as {path}", &[("error", &e.to_string()), ("path", &old)]))),
            };
        }
        self.wire.remove(&old)
    }

    /// Makes the folder `dir` and those above it, where they are missing.
    fn make_folder(&mut self, dir: &str, known: &mut HashSet<String>) -> Result<(), Error> {
        if dir.is_empty() || known.contains(dir) {
            return Ok(());
        }
        match self.wire.stat(dir)? {
            Some(s) if s.kind == Kind::Dir => {}
            Some(_) => return Err(Error::Refused(trf("{folder} on the server is a file", &[("folder", dir)]))),
            None => {
                if let Some((above, _)) = dir.rsplit_once('/') {
                    self.make_folder(above, known)?;
                }
                self.wire.mkdir(dir)?;
            }
        }
        if dir == self.folder {
            self.missing = false;
        }
        known.insert(dir.to_string());
        Ok(())
    }

    /// Writes the server's `path` to `file`, where `expected` is now (None: nothing).
    pub(crate) fn fetch_file(&mut self, path: &str, file: &Path, expected: Option<Stamp>, progress: &Progress) -> Result<Pair, Error> {
        let here = |e: std::io::Error| Error::Refused(e.to_string());
        let there = self.wire.stat(path)?.ok_or(Error::NotFound)?;
        let remote = stamp(&there);
        if Stamp::local(file).map_err(here)? != expected {
            return Err(Error::Refused(tr("The file here changed meanwhile: look at the list again").into()));
        }
        if expected.is_some() {
            compare::transfer::keep(file);
        }
        if let Some(d) = file.parent() {
            std::fs::create_dir_all(d).map_err(here)?;
        }
        let mut reader = self.wire.reader(path, there.size)?;
        let written = platform::fs::replace_with(file, |out| {
            let mut buf = vec![0; 64 * 1024];
            let mut got = 0;
            loop {
                if progress.is_cancelled() {
                    return Err(std::io::Error::other(tr("Cancelled")));
                }
                let n = std::io::Read::read(&mut reader, &mut buf)?;
                if n == 0 {
                    break;
                }
                std::io::Write::write_all(out, &buf[..n])?;
                got += n as u64;
            }
            if got != there.size {
                return Err(std::io::Error::other(tr("The file changed while it was downloaded: download it again")));
            }
            Ok(())
        });
        drop(reader);
        written.map_err(here)?;
        let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(there.mtime.into());
        std::fs::File::options().write(true).open(file).and_then(|f| f.set_modified(time)).map_err(here)?;
        let local = Stamp::local(file).map_err(here)?.ok_or(Error::NotFound)?;
        Ok(Pair { local, remote })
    }
}

pub(crate) fn refused(why: &str) -> Error {
    Error::Refused(why.into())
}

pub(crate) fn changed_meanwhile() -> Error {
    Error::Refused(tr("The file on the server changed meanwhile: look at the list again").into())
}

/// A file in the project's folder that [`beside`] named for an upload.
fn is_unfinished(rel: &str) -> bool {
    let mut parts = rel.rsplit('/');
    parts.next().is_some_and(|name| name.starts_with(".litebrisk-upload-")) && parts.all(|p| !p.is_empty() && p != "..")
}

/// A temporary name in the folder of `path`.
fn beside(path: &str, what: &str) -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = path.rsplit_once('/').map_or("", |p| p.0);
    let name = format!(".litebrisk-{what}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
    join(dir, &name)
}

fn status(d: Direction, local: Option<Stamp>, remote: Option<Stamp>, last: Option<&Pair>) -> Status {
    let (Some(l), Some(r)) = (local, remote) else { return Status::New };
    // A transfer gives both sides the same time.
    if last.is_some_and(|p| p.local == l && p.remote == r) || (l.size == r.size && l.mtime.div_euclid(1000) == r.mtime) {
        return Status::Same;
    }
    let untouched = |p: &Pair| match d {
        Direction::Upload => p.remote == r,
        Direction::Download => p.local == l,
    };
    match last {
        None => Status::Unknown,
        Some(p) if untouched(p) => Status::Update,
        Some(_) => Status::Changed,
    }
}
