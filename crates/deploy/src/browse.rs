//! The server's files as they are there, for the window that shows them: listing, finding,
//! creating, renaming, deleting, permissions, and copying files both ways. Paths are the
//! server's own, absolute. Nothing here replaces a file that the caller has not been told of.

use crate::config::{Pair, Stamp};
use crate::server::{join, stamp, Server};
use crate::sftp::{DirEntry, Error, Kind, Stat};
use crate::transfer::{changed_meanwhile, refused, Direction, Outcome};
use compare::Progress;
use i18n::{tr, trf};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub name: String,
    pub kind: Kind,
    /// A folder, or a link to one.
    pub is_dir: bool,
    pub size: u64,
    /// Seconds since the Unix epoch.
    pub mtime: u32,
    pub mode: Option<u32>,
    /// Where a link leads.
    pub to: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// The path and what is there, in the order of the paths.
    pub files: Vec<(String, Listed)>,
    /// There are more than were asked for.
    pub more: bool,
    /// Folders that could not be read.
    pub unreadable: usize,
}

/// A file that is copied to or from the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Moved {
    pub local: PathBuf,
    pub remote: String,
    pub size: u64,
    /// What it replaces, as it is now.
    pub over: Option<Stamp>,
}

/// Files, and what cannot be copied with the reason.
pub type Moves = (Vec<Moved>, Vec<(String, String)>);

/// The files and the folders below a folder.
type Below = (Vec<String>, Vec<String>);

/// `/a/b` → (`/a`, `b`).
pub fn split(path: &str) -> (&str, &str) {
    match path.rsplit_once('/') {
        Some(("", name)) => ("/", name),
        Some(p) => p,
        None => ("", path),
    }
}

pub fn child(dir: &str, name: &str) -> String {
    join(dir, name)
}

/// A name for one file or folder on the server.
pub fn check_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\0']) {
        return Err(tr("This is not a name for a file or folder").into());
    }
    Ok(())
}

/// `644` or `0644` as the permission bits.
pub fn parse_mode(text: &str) -> Option<u32> {
    let t = text.trim();
    let octal = (3..=4).contains(&t.len()) && t.bytes().all(|b| (b'0'..=b'7').contains(&b));
    octal.then(|| u32::from_str_radix(t, 8).ok()).flatten()
}

/// `rwxr-xr-x`, with the special bits as `ls` shows them.
pub fn mode_text(mode: u32) -> String {
    let bit = |shift: u32, c: char| if mode >> shift & 1 == 1 { c } else { '-' };
    let mut out: Vec<char> = (0..9).rev().map(|s| bit(s, ['x', 'w', 'r'][(s % 3) as usize])).collect();
    for (special, at, c) in [(11, 2, 's'), (10, 5, 's'), (9, 8, 't')] {
        if mode >> special & 1 == 1 {
            out[at] = if out[at] == 'x' { c } else { c.to_ascii_uppercase() };
        }
    }
    out.into_iter().collect()
}

fn listed(name: String, s: &Stat) -> Listed {
    Listed { name, kind: s.kind, is_dir: s.kind == Kind::Dir, size: s.size, mtime: s.mtime, mode: s.mode, to: None }
}

fn cancelled(p: &Progress) -> Result<(), Error> {
    if p.is_cancelled() {
        return Err(refused(tr("Cancelled")));
    }
    Ok(())
}

/// The names that can be shown and asked for again.
fn named(entries: Vec<DirEntry>) -> impl Iterator<Item = (String, Stat)> {
    entries.into_iter().filter_map(|(name, stat)| Some((name.filter(|n| check_name(n).is_ok())?, stat)))
}

impl Server {
    /// What is in the folder: folders first, by name.
    pub fn entries(&mut self, dir: &str) -> Result<Vec<Listed>, String> {
        self.entries_of(dir).map_err(|e| self.error(e))
    }

    fn entries_of(&mut self, dir: &str) -> Result<Vec<Listed>, Error> {
        let mut out = Vec::new();
        self.wire.walk(dir.to_string(), |_, entries| {
            out = named(entries?).map(|(name, stat)| listed(name, &stat)).collect::<Vec<_>>();
            Ok(Vec::new())
        })?;
        let links: Vec<usize> = (0..out.len()).filter(|i| out[*i].kind == Kind::Link).collect();
        let paths: Vec<String> = links.iter().map(|i| join(dir, &out[*i].name)).collect();
        let stats = self.wire.stat_many(&paths)?;
        let to = self.wire.read_links(&paths)?;
        for ((i, stat), to) in links.into_iter().zip(stats).zip(to) {
            if let Ok(Some(s)) = stat {
                (out[i].is_dir, out[i].size, out[i].mtime) = (s.kind == Kind::Dir, s.size, s.mtime);
            }
            out[i].to = to;
        }
        out.sort_by_cached_key(|e| (!e.is_dir, e.name.to_lowercase(), e.name.clone()));
        Ok(out)
    }

    /// Files and folders below `dir` with `text` in their names, upper and lower case alike.
    /// Links are not followed.
    pub fn find(&mut self, dir: &str, text: &str, max: usize, progress: &Progress) -> Result<Found, String> {
        let text = text.to_lowercase();
        let mut out = Found::default();
        let walked = self.wire.walk(dir.to_string(), |at, entries| {
            cancelled(progress)?;
            let entries = match entries {
                Ok(e) => e,
                Err(e) if at == dir => return Err(e),
                Err(_) => {
                    out.unreadable += 1;
                    return Ok(Vec::new());
                }
            };
            let mut below = Vec::new();
            for (name, stat) in named(entries) {
                progress.step();
                let path = join(at, &name);
                if stat.kind == Kind::Dir {
                    below.push(path.clone());
                }
                if name.to_lowercase().contains(&text) {
                    if out.files.len() == max {
                        out.more = true;
                        return Ok(Vec::new());
                    }
                    out.files.push((path, listed(name, &stat)));
                }
            }
            // Enough was found: the folders that wait are left.
            Ok(if out.more { Vec::new() } else { below })
        });
        walked.map_err(|e| self.error(e))?;
        out.files.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(out)
    }

    /// Creates an empty file, or a folder.
    pub fn create(&mut self, path: &str, dir: bool) -> Result<(), String> {
        self.create_at(path, dir).map_err(|e| self.error(e))
    }

    fn create_at(&mut self, path: &str, dir: bool) -> Result<(), Error> {
        self.free(path)?;
        if dir {
            return self.wire.mkdir(path);
        }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        self.wire.write_new(path, &mut std::io::empty(), u32::try_from(now).unwrap_or(0), None, &mut || Ok(())).map(drop)
    }

    fn free(&mut self, path: &str) -> Result<(), Error> {
        match self.wire.lstat(path)? {
            None => Ok(()),
            Some(_) => Err(refused(&trf("{name} is there already", &[("name", split(path).1)]))),
        }
    }

    /// Renames without replacing: a server may do that silently.
    pub fn rename(&mut self, from: &str, to: &str) -> Result<(), String> {
        self.free(to).and_then(|_| self.wire.rename(from, to)).map_err(|e| self.error(e))
    }

    pub fn set_mode(&mut self, path: &str, mode: u32) -> Result<(), String> {
        self.wire.set_mode(path, mode).map_err(|e| self.error(e))
    }

    /// How many files and folders are below each of `paths`; None when a folder in it cannot be read.
    pub fn count(&mut self, paths: &[String], progress: &Progress) -> Result<Vec<Option<usize>>, String> {
        paths.iter().map(|p| self.below(p, progress).map(|b| b.map(|(files, dirs)| files.len() + dirs.len())).map_err(|e| self.error(e))).collect()
    }

    /// Everything below a folder: files and links, and folders with the outer ones first.
    fn below(&mut self, path: &str, progress: &Progress) -> Result<Option<Below>, Error> {
        let (mut files, mut dirs, mut whole) = (Vec::new(), Vec::new(), true);
        if !self.wire.lstat(path)?.is_some_and(|s| s.kind == Kind::Dir) {
            return Ok(Some((files, dirs)));
        }
        self.wire.walk(path.to_string(), |at, entries| {
            cancelled(progress)?;
            let Ok(entries) = entries else {
                whole = false;
                return Ok(Vec::new());
            };
            let count = entries.len();
            let mut next = Vec::new();
            for (name, stat) in named(entries) {
                progress.step();
                let p = join(at, &name);
                if stat.kind == Kind::Dir { &mut next } else { &mut files }.push(p);
            }
            // A name that cannot be asked for again cannot be deleted either.
            whole &= count == files.iter().chain(&next).filter(|p| split(p).0 == at).count();
            dirs.extend(next.iter().cloned());
            Ok(next)
        })?;
        // A folder's path is longer than those of the folders around it.
        dirs.sort_by_key(String::len);
        Ok(whole.then_some((files, dirs)))
    }

    /// Deletes files, links (not what they lead to) and folders with all that is in them.
    pub fn delete_all(&mut self, paths: &[String], progress: &Progress) -> Outcome {
        let mut out = Outcome::default();
        for p in paths {
            if progress.is_cancelled() {
                break;
            }
            match self.delete_tree(p, progress) {
                Ok(()) => out.done += 1,
                Err(_) if progress.is_cancelled() => break,
                Err(e) => {
                    let broken = matches!(e, Error::Broken(_));
                    out.failed.push((p.clone(), self.error(e)));
                    if broken {
                        break;
                    }
                }
            }
        }
        out
    }

    fn delete_tree(&mut self, path: &str, progress: &Progress) -> Result<(), Error> {
        let stat = self.wire.lstat(path)?.ok_or(Error::NotFound)?;
        if stat.kind != Kind::Dir {
            progress.step();
            return self.wire.remove(path);
        }
        let Some((files, dirs)) = self.below(path, progress)? else {
            return Err(refused(tr("A folder in it cannot be read: nothing was deleted")));
        };
        for f in &files {
            cancelled(progress)?;
            self.wire.remove(f)?;
            progress.step();
        }
        for d in dirs.iter().rev() {
            cancelled(progress)?;
            self.wire.rmdir(d)?;
            progress.step();
        }
        self.wire.rmdir(path)
    }

    /// What copying local files and folders into the server's folder `dir` does.
    pub fn plan_send(&mut self, from: &[PathBuf], dir: &str, progress: &Progress) -> Result<Moves, String> {
        let (mut moves, mut blocked) = (Vec::new(), Vec::new());
        for p in from {
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                blocked.push((p.display().to_string(), tr("Its name is not UTF-8").into()));
                continue;
            };
            if p.is_dir() {
                let scan = compare::scan(p, &compare::Ignore::default(), progress)?;
                blocked.extend(scan.unreadable.into_iter().map(|u| (format!("{name}/{u}"), tr("Cannot be read").into())));
                let files = scan.entries.into_iter().filter(|(_, e)| e.kind == compare::Kind::File);
                moves.extend(files.map(|(rel, e)| Moved { local: p.join(&rel), remote: join(dir, &format!("{name}/{rel}")), size: e.size, over: None }));
            } else {
                let size = p.metadata().map_or(0, |m| m.len());
                moves.push(Moved { local: p.clone(), remote: join(dir, name), size, over: None });
            }
        }
        let paths: Vec<String> = moves.iter().map(|m| m.remote.clone()).collect();
        let stats = self.wire.stat_many(&paths).map_err(|e| self.error(e))?;
        let mut out = Vec::with_capacity(moves.len());
        for (mut m, stat) in moves.into_iter().zip(stats) {
            match stat {
                Ok(None) => out.push(m),
                Ok(Some(s)) if s.kind == Kind::File => {
                    m.over = Some(stamp(&s));
                    out.push(m);
                }
                Ok(Some(_)) => blocked.push((m.remote, tr("There is a folder of this name on the server").into())),
                Err(e) => blocked.push((m.remote, e.to_string())),
            }
        }
        Ok((out, blocked))
    }

    /// What copying files and folders of the server into the local folder `into` does.
    pub fn plan_fetch(&mut self, paths: &[String], into: &Path, progress: &Progress) -> Result<Moves, String> {
        let (mut files, mut blocked) = (Vec::new(), Vec::new());
        for p in paths {
            let name = split(p).1.to_string();
            let stat = self.wire.stat(p).map_err(|e| self.error(e))?;
            match stat {
                None => blocked.push((p.clone(), tr("The file is not on the server").into())),
                Some(s) if s.kind == Kind::Dir => self.fetch_below(p, &name, &mut files, &mut blocked, progress).map_err(|e| self.error(e))?,
                Some(s) if s.kind == Kind::File => files.push((name, p.clone(), s.size)),
                Some(_) => blocked.push((p.clone(), tr("Only files can be downloaded").into())),
            }
        }
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for (rel, remote, size) in files {
            if !rel.split('/').all(platform::fs::is_valid_name) {
                blocked.push((remote, tr("A file cannot have this name here").into()));
            } else if platform::fs::IGNORES_CASE && !seen.insert(rel.to_lowercase()) {
                blocked.push((remote, tr("Another file on the server differs from it only in upper and lower case").into()));
            } else {
                let local = into.join(&rel);
                match Stamp::local(&local) {
                    Ok(over) => out.push(Moved { local, remote, size, over }),
                    Err(e) => blocked.push((remote, e.to_string())),
                }
            }
        }
        Ok((out, blocked))
    }

    fn fetch_below(&mut self, dir: &str, name: &str, files: &mut Vec<(String, String, u64)>, blocked: &mut Vec<(String, String)>, progress: &Progress) -> Result<(), Error> {
        self.wire.walk(dir.to_string(), |at, entries| {
            cancelled(progress)?;
            let Ok(entries) = entries else {
                blocked.push((at.to_string(), tr("Cannot be read").into()));
                return Ok(Vec::new());
            };
            let mut below = Vec::new();
            for (n, stat) in named(entries) {
                let path = join(at, &n);
                match stat.kind {
                    Kind::Dir => below.push(path),
                    Kind::File => {
                        progress.step();
                        let rel = format!("{name}{}", path.strip_prefix(dir.trim_end_matches('/')).unwrap_or(&path));
                        files.push((rel, path, stat.size));
                    }
                    Kind::Link => blocked.push((path, tr("A link in a folder is not followed").into())),
                    Kind::Other => {}
                }
            }
            Ok(below)
        })
    }

    /// Copies the files of a plan. One that is not as the plan saw it is left alone.
    pub fn copy(&mut self, d: Direction, moves: &[Moved], progress: &Progress) -> Outcome {
        let mut out = Outcome::default();
        let mut folders = HashSet::new();
        for m in moves {
            if progress.is_cancelled() {
                break;
            }
            let done = match d {
                Direction::Upload => self.send_file(&m.local, m.remote.clone(), m.over, &mut folders, progress),
                Direction::Download => self.fetch_file(&m.remote, &m.local, m.over, progress),
            };
            match done {
                Ok(pair) => {
                    out.done += 1;
                    out.bytes += pair.local.size;
                }
                Err(_) if progress.is_cancelled() => break,
                Err(e) => {
                    let broken = matches!(e, Error::Broken(_));
                    out.failed.push((m.remote.clone(), self.error(e)));
                    if broken {
                        break;
                    }
                }
            }
            progress.step();
        }
        out
    }

    /// The file at `path` and how it is there; None when nothing is.
    pub(crate) fn file_stat(&mut self, path: &str) -> Result<Option<Stamp>, Error> {
        match self.wire.stat(path)? {
            None => Ok(None),
            Some(s) if s.kind == Kind::File => Ok(Some(stamp(&s))),
            Some(_) => Err(refused(tr("Only files can be opened"))),
        }
    }

    /// Sends `local` over the file that was there as `known`. `Ok(None)`: another one is there
    /// now, and nothing was written.
    pub(crate) fn send_over(&mut self, local: &Path, path: &str, known: Option<Stamp>, progress: &Progress) -> Result<Option<Pair>, Error> {
        if self.file_stat(path)? != known {
            return Ok(None);
        }
        match self.send_file(local, path.to_string(), known, &mut HashSet::new(), progress) {
            Err(e) if e == changed_meanwhile() => Ok(None),
            r => r.map(Some),
        }
    }
}
