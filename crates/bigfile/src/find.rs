//! Search and replace over a text of any size, a piece at a time, for background jobs. A
//! piece ends at a line break, so a match is never cut, except in a line longer than a piece,
//! where pieces overlap.

use crate::{shown, Job, Source};
use search::Query;
use std::ops::Range;
use text::encoding::encoding_rs::UTF_8;
use text::TextRope;

const PIECE: usize = 1 << 20;
/// Longest match that is sure to be found inside an enormous line.
const OVERLAP: usize = 64 << 10;

/// The text from `from` (a place where a character starts): about [`PIECE`] bytes of it, how
/// far matches may begin in it, and where the next piece starts.
struct Piece {
    bytes: Vec<u8>,
    text: String,
    from: usize,
    /// In `text`: matches from here on belong to the next piece.
    limit: usize,
    next: usize,
}

impl Piece {
    fn read(s: &Source, from: usize, end: usize) -> Piece {
        let mut bytes = s.bytes(from..(from + PIECE).min(end));
        let (mut next, mut overlap) = (from + bytes.len(), 0);
        if next < end && !bytes.is_empty() {
            match memchr::memrchr(b'\n', &bytes).filter(|_| s.unit() == 1) {
                Some(i) => {
                    bytes.truncate(i + 1);
                    next = from + i + 1;
                }
                None => {
                    // Cut where a character starts; look at the end again with what follows.
                    let cut = s.floor(next);
                    bytes.truncate(cut - from);
                    next = s.floor(cut.saturating_sub(OVERLAP).max(from + 1));
                    overlap = cut - next;
                }
            }
        }
        let text = decode(s, &bytes);
        let mut p = Piece { limit: text.len(), bytes, text, from, next };
        if overlap > 0 {
            p.limit = p.text_offset(s, p.next - from);
        }
        p
    }

    fn plain(&self) -> bool {
        self.bytes.len() == self.text.len()
    }

    /// The place in `text` of a byte of the piece.
    fn text_offset(&self, s: &Source, byte: usize) -> usize {
        if s.encoding() == UTF_8 && self.plain() {
            return byte;
        }
        let (mut at, mut out) = (0, 0);
        shown::chars(&self.bytes, s.encoding(), |c, n| {
            if at < byte {
                out += c.len_utf8();
            }
            at += n;
        });
        out
    }

    /// Places in the source for matches in `text` (in order).
    fn ranges(&self, s: &Source, found: Vec<Range<usize>>) -> Vec<Range<usize>> {
        if found.is_empty() || (s.encoding() == UTF_8 && self.plain()) {
            return found.into_iter().map(|r| self.from + r.start..self.from + r.end).collect();
        }
        let mut want: Vec<usize> = found.iter().flat_map(|r| [r.start, r.end]).collect();
        let (mut i, mut at, mut t) = (0, self.from, 0);
        shown::chars(&self.bytes, s.encoding(), |c, n| {
            while i < want.len() && want[i] <= t {
                want[i] = at;
                i += 1;
            }
            t += c.len_utf8();
            at += n;
        });
        want[i..].fill(at);
        want.chunks(2).map(|p| p[0]..p[1]).collect()
    }
}

fn decode(s: &Source, b: &[u8]) -> String {
    if s.encoding() == UTF_8 {
        return match std::str::from_utf8(b) {
            Ok(t) => t.to_string(),
            Err(_) => String::from_utf8_lossy(b).into_owned(),
        };
    }
    let mut t = String::with_capacity(b.len());
    shown::chars(b, s.encoding(), |c, _| t.push(c));
    t
}

/// Every match in `range`, in order, until `found` returns false.
pub fn each(s: &Source, q: &Query, range: Range<usize>, job: &Job, mut found: impl FnMut(Range<usize>) -> bool) {
    let mut from = range.start;
    // A match that reached into the overlap is not found twice.
    let mut after = range.start;
    while from < range.end && !job.cancelled() {
        let p = Piece::read(s, from, range.end);
        if p.bytes.is_empty() {
            return;
        }
        let matches = q.ranges_in(&p.text, 0..p.text.len(), usize::MAX).into_iter().filter(|r| r.start < p.limit).collect();
        for r in p.ranges(s, matches) {
            if r.start >= after {
                after = r.end;
                if !found(r) {
                    return;
                }
            }
        }
        from = p.next;
        job.set_done(from);
    }
}

/// The next match from `at` on, around the end of the text if need be; or the last one
/// before `at`, around its start.
pub fn next(s: &Source, q: &Query, at: usize, forward: bool, job: &Job) -> Option<Range<usize>> {
    let first = |range: Range<usize>| {
        let mut hit = None;
        each(s, q, range, job, |r| {
            hit = Some(r);
            false
        });
        hit
    };
    if forward {
        return first(at..s.len()).or_else(|| first(s.start()..at));
    }
    let last = |range: Range<usize>, before: usize| {
        let mut end = range.end;
        loop {
            let from = end.saturating_sub(PIECE).max(range.start);
            let start = s.line_start(from).max(range.start);
            // In an enormous line the piece starts in the middle of it.
            let start = if from - start > PIECE { s.floor(from) } else { start };
            let mut hit = None;
            each(s, q, start..(end + OVERLAP).min(range.end), job, |r| {
                let fits = r.start < end.min(before);
                if fits {
                    hit = Some(r);
                }
                fits
            });
            if hit.is_some() || start <= range.start || job.cancelled() {
                return hit;
            }
            end = start;
        }
    };
    last(s.start()..s.len(), at).or_else(|| last(s.start()..s.len(), usize::MAX))
}

/// Joins pieces of text into a rope.
#[derive(Default)]
pub struct Builder {
    rope: TextRope,
    buf: String,
}

impl Builder {
    pub fn push(&mut self, t: &str) {
        self.buf.push_str(t);
        if self.buf.len() >= PIECE {
            self.flush();
        }
    }

    fn flush(&mut self) {
        self.rope.append(TextRope::from_str(&self.buf));
        self.buf.clear();
    }

    pub fn finish(mut self) -> TextRope {
        self.flush();
        self.rope
    }
}

/// The text with every match replaced, and how many there were. None: cancelled.
pub fn replace_all(rope: &TextRope, q: &Query, with: &str, regex: bool, job: &Job) -> Option<(TextRope, usize)> {
    let s = Source::Text(rope.clone());
    let mut out = Builder::default();
    let (mut from, mut n) = (0, 0);
    let copy = |out: &mut Builder, r: Range<usize>| {
        if !r.is_empty() {
            rope.byte_slice(r).chunks().for_each(|c| out.push(c));
        }
    };
    each(&s, q, 0..s.len(), job, |r| {
        copy(&mut out, from..r.start);
        if regex {
            // Groups are read from the match's own line.
            let (a, b) = (s.line_start(r.start).max(r.start.saturating_sub(OVERLAP)), s.line_end(r.end).min(r.end + OVERLAP));
            let (a, b) = (s.floor(a), s.floor(b));
            out.push(&q.expand(&s.text(a..b), r.start - a..r.end - a, with));
        } else {
            out.push(with);
        }
        from = r.end;
        n += 1;
        true
    });
    copy(&mut out, from..s.len());
    (!job.cancelled()).then(|| (out.finish(), n))
}

#[cfg(test)]
mod tests {
    use super::*;
    use search::Options;

    fn query(q: &str, regex: bool) -> Query {
        Query::new(&Options { query: q.into(), regex, case_sensitive: true, ..Options::default() }).unwrap()
    }
    fn all(s: &Source, q: &Query) -> Vec<Range<usize>> {
        let mut v = Vec::new();
        each(s, q, s.start()..s.len(), &Job::default(), |r| {
            v.push(r);
            true
        });
        v
    }

    #[test]
    fn finds_across_pieces() {
        // Lines, and one enormous line, both of several pieces.
        for gap in ["ab ї\n", "ab ї "] {
            let mut t = gap.repeat(200_000);
            for at in [0, PIECE - 3, PIECE, 1_100_002] {
                let at = (0..=at).rev().find(|&i| t.is_char_boundary(i)).unwrap();
                t.insert_str(at, "needle");
            }
            t.push_str("needle");
            let want: Vec<usize> = t.match_indices("needle").map(|m| m.0).collect();
            let s = Source::Text(TextRope::from_str(&t));
            let q = query("needle", false);
            assert_eq!(all(&s, &q).iter().map(|r| r.start).collect::<Vec<_>>(), want);
            // Forward and back, around the ends.
            let job = Job::default();
            let mut at = 0;
            for w in want.iter().chain([&want[0]]) {
                let r = next(&s, &q, at, true, &job).unwrap();
                assert_eq!(r.start, *w);
                at = r.end;
            }
            let mut at = 0;
            for w in want.iter().rev().chain([want.last().unwrap()]) {
                let r = next(&s, &q, at, false, &job).unwrap();
                assert_eq!(r.start, *w);
                at = r.start;
            }
            assert_eq!(next(&s, &query("absent", false), 5, false, &job), None);
            let (r, n) = replace_all(&TextRope::from_str(&t), &q, "x", false, &job).unwrap();
            assert!(n == want.len() && r == t.replace("needle", "x").as_str());
        }
    }

    #[test]
    fn regex_groups_and_no_end() {
        let r = TextRope::from_str("a1 b22\nc3\n");
        let (out, n) = replace_all(&r, &query(r"([a-z])(\d+)", true), "$2$1", true, &Job::default()).unwrap();
        assert_eq!((out.to_string().as_str(), n), ("1a 22b\n3c\n", 3));
        let job = Job::default();
        job.cancel();
        assert!(replace_all(&r, &query("a", false), "", false, &job).is_none());
    }

    #[test]
    fn places_in_files_of_other_encodings() {
        use text::encoding::{encoding_rs, TextEncoding};
        let p = std::env::temp_dir().join(format!("bigfile-find-{}", std::process::id()));
        std::fs::write(&p, encoding_rs::WINDOWS_1251.encode("один два\nтри два").0).unwrap();
        let f = crate::Paged::open(&p, TextEncoding { encoding: encoding_rs::WINDOWS_1251, bom: false }).unwrap();
        let s = Source::File(std::sync::Arc::new(f));
        assert_eq!(all(&s, &query("два", false)), [5..8, 13..16]);
        std::fs::write(&p, b"a\xff\xffneedle").unwrap();
        let s = Source::File(std::sync::Arc::new(crate::Paged::open(&p, TextEncoding::default()).unwrap()));
        assert_eq!(all(&s, &query("needle", false)), vec![3..9]);
        let _ = std::fs::remove_file(&p);
    }
}
