//! A file that is never read whole: pages on demand with a small cache, and a sparse index of
//! line starts built once in the background. Plain reads rather than a memory map: a map would
//! crash the program when another one truncates the file, and on Windows it would stop log
//! rotation from doing so.

use crate::Job;
use memchr::{memchr_iter, memrchr};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use text::encoding::encoding_rs::{UTF_16BE, UTF_16LE};
use text::encoding::TextEncoding;

const PAGE: usize = 64 << 10;
const PAGES: usize = 256;
/// Lines longer than this are listed in the index; others are found by looking around.
const LONG: usize = 64 << 10;
/// A mark in the index at least every so many lines or bytes.
const MARK_LINES: usize = 256;
const MARK_BYTES: usize = 256 << 10;
const BLOCK: usize = 4 << 20;

#[derive(Default)]
struct Index {
    /// (offset of a line's start, its number).
    marks: Vec<(usize, usize)>,
    /// Lines longer than [`LONG`]: start, and the offset of the line break after.
    long: Vec<(usize, usize)>,
    /// Line breaks found so far, and how far the file has been read.
    breaks: usize,
    done: usize,
    /// Where the line being read began.
    line: usize,
}

struct Pages {
    file: File,
    len: usize,
    /// Page number and contents, the most recently used last.
    cache: Vec<(usize, Arc<[u8]>)>,
}

pub struct Paged {
    pages: Mutex<Pages>,
    /// The file opened once more, for the pieces that background jobs read: the rows on screen
    /// do not wait for them.
    pieces: Mutex<File>,
    index: Mutex<Index>,
    pub encoding: TextEncoding,
    /// The bytes of the byte order mark: the text starts after it.
    pub start: usize,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Paged {
    pub fn open(path: &Path, encoding: TextEncoding) -> std::io::Result<Paged> {
        let (file, pieces) = (File::open(path)?, File::open(path)?);
        let len = file.metadata()?.len() as usize;
        let start = match encoding {
            e if !e.bom => 0,
            e if e.encoding == UTF_16LE || e.encoding == UTF_16BE => 2,
            _ => 3,
        };
        Ok(Paged {
            pages: Mutex::new(Pages { file, len, cache: Vec::new() }),
            pieces: Mutex::new(pieces),
            index: Mutex::new(Index { marks: vec![(start, 0)], done: start, line: start, ..Index::default() }),
            encoding,
            start,
        })
    }

    pub fn len(&self) -> usize {
        lock(&self.pages).len
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Bytes of a line break: two in UTF-16.
    pub fn unit(&self) -> usize {
        if self.encoding.encoding == UTF_16LE || self.encoding.encoding == UTF_16BE {
            2
        } else {
            1
        }
    }

    /// The file has `len` bytes now; what was there before is unchanged. `files`: it, opened
    /// again, as the name may stand for a longer copy now.
    pub fn grow(&self, files: [File; 2], len: usize) {
        let [file, pieces] = files;
        *lock(&self.pieces) = pieces;
        let mut p = lock(&self.pages);
        p.file = file;
        let last = p.len / PAGE;
        p.len = p.len.max(len);
        // The page that was the last one may have been read half full.
        p.cache.retain(|c| c.0 != last);
    }

    /// The bytes of `range`; fewer when the file has shrunk under it.
    pub fn read(&self, range: std::ops::Range<usize>) -> Vec<u8> {
        let mut p = lock(&self.pages);
        let end = range.end.min(p.len);
        if range.start >= end {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(end - range.start);
        // A large piece goes past the cache, which it would only empty.
        if end - range.start > PAGE * 8 {
            drop(p);
            out.resize(end - range.start, 0);
            let mut f = lock(&self.pieces);
            let n = f.seek(SeekFrom::Start(range.start as u64)).and_then(|_| read_full(&mut *f, &mut out)).unwrap_or(0);
            out.truncate(n);
            return out;
        }
        let mut at = range.start;
        while at < end {
            let page = p.page(at / PAGE);
            let from = at % PAGE;
            let to = (end - at / PAGE * PAGE).min(page.len());
            if from >= to {
                break;
            }
            out.extend_from_slice(&page[from..to]);
            at += to - from;
        }
        out
    }

    /// Reads on from where the index ends to the end of the file.
    pub fn index(&self, job: &Job) {
        let unit = self.unit();
        loop {
            let from = lock(&self.index).done;
            let block = self.read(from..from + BLOCK);
            let whole = block.len() / unit * unit;
            if whole == 0 || job.cancelled() {
                return;
            }
            let mut x = lock(&self.index);
            for i in memchr_iter(b'\n', &block[..whole]) {
                if unit == 2 && !self.is_break(&block, i) {
                    continue;
                }
                let at = from + i / unit * unit;
                x.end_line(at, at + unit);
            }
            x.done = from + whole;
            job.set_done(x.done);
        }
    }

    /// Whether the `\n` byte at `i` of a UTF-16 text (which starts at a unit) is a line break.
    fn is_break(&self, block: &[u8], i: usize) -> bool {
        if self.encoding.encoding == UTF_16LE {
            i.is_multiple_of(2) && block.get(i + 1) == Some(&0)
        } else {
            i % 2 == 1 && block[i - 1] == 0
        }
    }

    pub fn indexed(&self) -> bool {
        let len = self.len();
        lock(&self.index).done + self.unit() > len
    }

    /// Lines known so far; all of them once [`Paged::indexed`].
    pub fn lines(&self) -> usize {
        lock(&self.index).breaks + 1
    }

    /// The start of the line that `pos` is on (its line break included).
    pub fn line_start(&self, pos: usize) -> usize {
        let pos = pos.max(self.start);
        {
            let x = lock(&self.index);
            if let Some(l) = x.long_at(pos) {
                return l.0;
            }
            if x.line <= pos && pos <= x.done {
                return x.line;
            }
        }
        let from = pos.saturating_sub(2 * LONG).max(self.start);
        let from = self.start + (from - self.start) / self.unit() * self.unit();
        let b = self.read(from..pos);
        let found = if self.unit() == 1 { memrchr(b'\n', &b) } else { memchr_iter(b'\n', &b).filter(|&i| self.is_break(&b, i)).last().map(|i| i | 1) };
        // Nothing near and not indexed yet: this place serves as a start until it is.
        found.map_or(from, |i| from + i + 1)
    }

    /// The offset of the line break that ends the line of `pos`, or the end of the file.
    pub fn line_end(&self, pos: usize) -> usize {
        let len = self.len();
        {
            let x = lock(&self.index);
            if let Some(l) = x.long_at(pos) {
                return l.1;
            }
            if x.line <= pos && x.done + self.unit() > len {
                return len;
            }
        }
        // Lines are short here: look a little ahead first.
        for n in [1024, 2 * LONG] {
            let b = self.read(pos..pos + n);
            let found = if self.unit() == 1 { memchr::memchr(b'\n', &b) } else { memchr_iter(b'\n', &b).find(|&i| self.is_break(&b, i)).map(|i| i / 2 * 2) };
            if let Some(i) = found {
                return pos + i;
            }
        }
        (pos + 2 * LONG).min(len)
    }

    /// The number of the line that starts at `start`, once the index has reached it.
    pub fn line_number(&self, start: usize) -> Option<usize> {
        let (from, number) = {
            let x = lock(&self.index);
            if start > x.done {
                return None;
            }
            x.marks[x.marks.partition_point(|m| m.0 <= start).checked_sub(1)?]
        };
        Some(number + self.breaks_in(&self.read(from..start)))
    }

    fn breaks_in(&self, b: &[u8]) -> usize {
        if self.unit() == 1 {
            memchr_iter(b'\n', b).count()
        } else {
            memchr_iter(b'\n', b).filter(|&i| self.is_break(b, i)).count()
        }
    }

    /// Where line `n` starts (the last known line when there are fewer).
    pub fn line_offset(&self, n: usize) -> usize {
        let (mut at, mut number, last) = {
            let x = lock(&self.index);
            if n >= x.breaks {
                return x.line;
            }
            let i = x.marks.partition_point(|m| m.1 <= n) - 1;
            (x.marks[i].0, x.marks[i].1, x.line)
        };
        while number < n && at < last {
            at = self.line_end(at) + self.unit();
            number += 1;
        }
        at
    }
}

impl Index {
    fn end_line(&mut self, at: usize, next: usize) {
        if at - self.line > LONG {
            self.long.push((self.line, at));
        }
        self.breaks += 1;
        self.line = next;
        let last = self.marks[self.marks.len() - 1];
        if self.breaks - last.1 >= MARK_LINES || next - last.0 >= MARK_BYTES {
            self.marks.push((next, self.breaks));
        }
    }

    fn long_at(&self, pos: usize) -> Option<(usize, usize)> {
        let i = self.long.partition_point(|l| l.0 <= pos).checked_sub(1)?;
        Some(self.long[i]).filter(|l| pos <= l.1)
    }
}

impl Pages {
    fn page(&mut self, n: usize) -> Arc<[u8]> {
        if let Some(i) = self.cache.iter().rposition(|c| c.0 == n) {
            let hit = self.cache.remove(i);
            self.cache.push(hit);
        } else {
            let size = PAGE.min(self.len.saturating_sub(n * PAGE));
            let mut b = vec![0; size];
            let read = self.file.seek(SeekFrom::Start((n * PAGE) as u64)).and_then(|_| read_full(&mut self.file, &mut b)).unwrap_or(0);
            b.truncate(read);
            if self.cache.len() >= PAGES {
                self.cache.remove(0);
            }
            self.cache.push((n, b.into()));
        }
        self.cache[self.cache.len() - 1].1.clone()
    }
}

/// Fills `b` as far as the file goes.
pub(crate) fn read_full(f: &mut impl Read, b: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < b.len() {
        match f.read(&mut b[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}
