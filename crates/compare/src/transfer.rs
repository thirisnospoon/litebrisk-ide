//! Copying files of a comparison to the other local side. Each file is written through a temp
//! file beside it. What it replaces is kept in Local History first, which is what undo brings
//! back; [`undoable`] says beforehand which files that covers.

use crate::{mtime_ms, Progress};
use history::Label;
use i18n::tr;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Copy {
    pub from: PathBuf,
    pub to: PathBuf,
}

/// Whether what is at `to` can come back after it is overwritten: a new file can (it is taken
/// away again), a replaced one when Local History keeps it byte for byte.
pub fn undoable(to: &Path) -> bool {
    match std::fs::metadata(to) {
        Err(_) => true,
        Ok(m) => m.len() <= history::MAX_BYTES as u64 && std::fs::read(to).ok().and_then(Text::read).is_some(),
    }
}

/// A text as Local History keeps it (LF ends), and what its bytes had instead.
struct Text {
    text: String,
    crlf: bool,
}

impl Text {
    /// None when the bytes do not come back from it: not UTF-8, or mixed line ends.
    fn read(bytes: Vec<u8>) -> Option<Text> {
        let s = String::from_utf8(bytes).ok()?;
        let text = s.replace("\r\n", "\n");
        let crlf = text.len() != s.len();
        (Self::bytes(&text, crlf) == s.as_bytes()).then_some(Text { text, crlf })
    }

    fn bytes(text: &str, crlf: bool) -> Vec<u8> {
        if crlf { text.replace('\n', "\r\n") } else { text.to_string() }.into_bytes()
    }
}

/// Keeps what is at `path` in Local History before it is overwritten; what undo needs of it,
/// None when it cannot be undone. Bytes that Local History cannot give back exactly are kept
/// as text all the same, where they are text at all.
pub fn keep(path: &Path) -> Option<Kept> {
    let m = std::fs::metadata(path).ok().filter(|m| m.is_file() && m.len() <= history::MAX_BYTES as u64)?;
    let Some(t) = std::fs::read(path).ok().and_then(Text::read) else {
        history::record_path(path, Label::BeforeOverwrite);
        return None;
    };
    history::record(path, &t.text, Label::BeforeOverwrite);
    // The revision that holds it: this one, or the newest when that was the same already.
    let rev = history::revisions(path).into_iter().next().filter(|r| r.text().is_ok_and(|s| s == t.text))?;
    Some(Kept { at: rev.at, crlf: t.crlf, mtime: m.modified().ok() })
}

/// Where Local History has the bytes a file had.
#[derive(Clone, Debug)]
pub struct Kept {
    at: u64,
    crlf: bool,
    mtime: Option<std::time::SystemTime>,
}

#[derive(Debug)]
enum Before {
    /// Nothing: the file is new, in these new folders (outermost first).
    Nothing(Vec<PathBuf>),
    Kept(Kept),
    Lost,
}

/// A file that was copied.
#[derive(Debug)]
pub struct Done {
    pub path: PathBuf,
    before: Before,
    /// Its size and time as copied: undo leaves a file alone that changed since.
    stamp: (u64, i64),
}

#[derive(Debug, Default)]
pub struct Outcome {
    pub done: Vec<Done>,
    /// Files that could not be copied, and why.
    pub failed: Vec<(PathBuf, String)>,
}

fn stamp(p: &Path) -> std::io::Result<(u64, i64)> {
    std::fs::metadata(p).map(|m| (m.len(), mtime_ms(&m)))
}

/// Copies the files one by one, until cancelled: what was copied by then stays (and can be
/// undone).
pub fn copy(files: &[Copy], progress: &Progress) -> Outcome {
    let mut out = Outcome::default();
    for f in files {
        if progress.is_cancelled() {
            break;
        }
        match copy_one(f) {
            Ok(d) => out.done.push(d),
            Err(e) => out.failed.push((f.to.clone(), e.to_string())),
        }
        progress.step();
    }
    out
}

fn copy_one(f: &Copy) -> std::io::Result<Done> {
    let mut from = std::fs::File::open(&f.from)?;
    let time = from.metadata()?.modified()?;
    let before = if f.to.exists() {
        if f.to.is_dir() {
            return Err(std::io::Error::other(tr("There is a folder of this name")));
        }
        keep(&f.to).map_or(Before::Lost, Before::Kept)
    } else {
        let missing: Vec<PathBuf> = f.to.ancestors().skip(1).take_while(|d| !d.exists()).map(Path::to_path_buf).collect();
        if let Some(d) = f.to.parent() {
            std::fs::create_dir_all(d)?;
        }
        Before::Nothing(missing.into_iter().rev().collect())
    };
    platform::fs::replace_with(&f.to, |out| std::io::copy(&mut from, out).map(drop))?;
    // The same time as the original: the next comparison sees at once that they are equal.
    std::fs::File::options().write(true).open(&f.to)?.set_modified(time)?;
    Ok(Done { stamp: stamp(&f.to)?, path: f.to.clone(), before })
}

/// Takes a copy back, the last file first. Returns how many files are as they were, and those
/// that are not, with the reason.
pub fn undo(done: Vec<Done>) -> (usize, Vec<(PathBuf, String)>) {
    let mut failed = Vec::new();
    let mut n = 0;
    for d in done.into_iter().rev() {
        match undo_one(&d) {
            Ok(()) => n += 1,
            Err(e) => failed.push((d.path, e)),
        }
    }
    (n, failed)
}

fn undo_one(d: &Done) -> Result<(), String> {
    let io = |e: std::io::Error| e.to_string();
    if stamp(&d.path).map_err(io)? != d.stamp {
        return Err(tr("It changed since it was copied").into());
    }
    match &d.before {
        Before::Lost => Err(tr("It was not text that Local History keeps").into()),
        Before::Nothing(folders) => {
            platform::fs::to_trash(&d.path).map_err(io)?;
            for f in folders.iter().rev() {
                // Stays when something else is in it by now.
                let _ = std::fs::remove_dir(f);
            }
            Ok(())
        }
        Before::Kept(k) => {
            let rev = history::revisions(&d.path).into_iter().find(|r| r.at == k.at).ok_or_else(|| tr("Its revision is gone from Local History"))?;
            platform::fs::write_atomic(&d.path, &Text::bytes(&rev.text()?, k.crlf)).map_err(io)?;
            if let Some(t) = k.mtime {
                let _ = std::fs::File::options().write(true).open(&d.path).and_then(|f| f.set_modified(t));
            }
            Ok(())
        }
    }
}
