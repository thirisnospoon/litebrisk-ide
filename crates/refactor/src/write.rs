//! Writing changed texts to files that are not open: all of them or none.

use crate::project::normal;
use crate::rename::{apply, Change};
use std::ops::Range;
use std::path::{Path, PathBuf};

/// A file that was written, byte for byte as it was and as it is, for one undo of all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Written {
    pub path: PathBuf,
    pub before: String,
    pub after: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WriteError {
    /// These changed since the edits were worked out. Nothing was written.
    Changed(Vec<PathBuf>),
    /// This one could not be written. Those written before it are as they were again, except
    /// `kept`, where that failed too.
    Failed { path: PathBuf, error: String, kept: Vec<PathBuf> },
}

/// The changes between two texts, each within a line as far as the lines still match: folds,
/// marks and breakpoints of an open file stay in their places.
fn line_edits(before: &str, after: &str) -> Vec<(Range<usize>, String)> {
    let (a, b): (Vec<&str>, Vec<&str>) = (before.split_inclusive('\n').collect(), after.split_inclusive('\n').collect());
    if a.len() != b.len() {
        return piece(before, after, 0).into_iter().collect();
    }
    let mut at = 0;
    let mut out = Vec::new();
    for (x, y) in a.into_iter().zip(b) {
        out.extend(piece(x, y, at));
        at += x.len();
    }
    out
}

/// The part between the common start and end of two texts.
fn piece(old: &str, new: &str, at: usize) -> Option<(Range<usize>, String)> {
    if old == new {
        return None;
    }
    let mut a = old.bytes().zip(new.bytes()).take_while(|(x, y)| x == y).count();
    while !old.is_char_boundary(a) || !new.is_char_boundary(a) {
        a -= 1;
    }
    let mut z = old.as_bytes()[a..].iter().rev().zip(new.as_bytes()[a..].iter().rev()).take_while(|(x, y)| x == y).count();
    while !old.is_char_boundary(old.len() - z) || !new.is_char_boundary(new.len() - z) {
        z -= 1;
    }
    Some((at + a..at + old.len() - z, new[a..new.len() - z].to_string()))
}

/// The change made to the file as it is on the disk: its byte order mark and line breaks stay,
/// mixed ones too; new lines get the kind the file has.
fn in_raw(raw: &str, before: &str, after: &str) -> Option<String> {
    let text = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let mark = raw.len() - text.len();
    // Where each `\r` that `before` does not have was, by its byte in `before`.
    let gone: Vec<usize> = text.match_indices("\r\n").enumerate().map(|(k, (i, _))| i - k).collect();
    let to_raw = |b: usize| mark + b + gone.partition_point(|&g| g < b);
    let crlf = !gone.is_empty();
    let edits: Vec<(Range<usize>, String)> = line_edits(before, after)
        .into_iter()
        .map(|(r, t)| (to_raw(r.start)..to_raw(r.end), if crlf { t.replace('\n', "\r\n") } else { t }))
        .collect();
    apply(raw, &edits)
}

/// Writes the changes. `keep` gets every file's old text before it is written.
pub fn write(changes: &[Change], keep: impl Fn(&Path, &str)) -> Result<Vec<Written>, WriteError> {
    let mut ready = Vec::with_capacity(changes.len());
    let mut changed = Vec::new();
    for c in changes {
        let raw = std::fs::read(&c.path).ok().and_then(|b| String::from_utf8(b).ok());
        let same = raw.filter(|r| normal(r.clone().into_bytes()).as_deref() == Some(c.before.as_str()));
        match same.and_then(|raw| Some((in_raw(&raw, &c.before, &c.after)?, raw))) {
            Some((after, before)) => ready.push(Written { path: c.path.clone(), before, after }),
            None => changed.push(c.path.clone()),
        }
    }
    if !changed.is_empty() {
        return Err(WriteError::Changed(changed));
    }
    for (i, w) in ready.iter().enumerate() {
        keep(&w.path, &w.before);
        if let Err(e) = platform::fs::write_atomic(&w.path, w.after.as_bytes()) {
            let kept = ready[..i].iter().filter(|w| platform::fs::write_atomic(&w.path, w.before.as_bytes()).is_err()).map(|w| w.path.clone()).collect();
            return Err(WriteError::Failed { path: w.path.clone(), error: e.to_string(), kept });
        }
    }
    Ok(ready)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_breaks_and_marks_stay() {
        let raw = "\u{feff}a = old\r\nb = 1\nold()\r\n";
        let before = normal(raw.as_bytes().to_vec()).unwrap();
        assert_eq!(in_raw(raw, &before, &before.replace("old", "\u{444}\u{1f600}")).unwrap(), raw.replace("old", "\u{444}\u{1f600}"));
        assert_eq!(in_raw(raw, &before, &before.replace("b = 1\n", "b = 1\nc = 2\n")).unwrap(), "\u{feff}a = old\r\nb = 1\nc = 2\r\nold()\r\n");
        assert_eq!(in_raw(raw, &before, &before.replace("b = 1\n", "")).unwrap(), "\u{feff}a = old\r\nold()\r\n");
        assert_eq!(line_edits("ab\ncd\n", "ab\ncxd\n"), [(4..4, "x".to_string())]);
    }

    #[test]
    fn all_files_or_none() {
        let dir = std::env::temp_dir().join(format!("litebrisk-refactor-write-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = |n: &str| dir.join(n);
        let change = |n: &str| Change { path: file(n), before: "old\n".into(), after: "new\n".into() };
        std::fs::write(file("a.py"), "old\r\n").unwrap();
        std::fs::write(file("b.py"), "old, saved meanwhile\n").unwrap();
        let all = [change("a.py"), change("b.py")];
        assert_eq!(write(&all, |_, _| {}), Err(WriteError::Changed(vec![file("b.py")])));
        assert_eq!(std::fs::read_to_string(file("a.py")).unwrap(), "old\r\n");
        std::fs::write(file("b.py"), "old\n").unwrap();
        let done = write(&all, |_, _| {}).unwrap();
        assert_eq!((done[0].before.as_str(), done[0].after.as_str()), ("old\r\n", "new\r\n"));
        assert_eq!(std::fs::read_to_string(file("a.py")).unwrap(), "new\r\n");
        // The second cannot be written: the first is as it was.
        for n in ["a.py", "b.py"] {
            std::fs::write(file(n), "old\n").unwrap();
        }
        let open = std::fs::metadata(file("b.py")).unwrap().permissions();
        let mut locked = open.clone();
        locked.set_readonly(true);
        std::fs::set_permissions(file("b.py"), locked).unwrap();
        assert!(matches!(write(&all, |_, _| {}), Err(WriteError::Failed { path, .. }) if path == file("b.py")));
        assert_eq!(std::fs::read_to_string(file("a.py")).unwrap(), "old\n");
        std::fs::set_permissions(file("b.py"), open).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
