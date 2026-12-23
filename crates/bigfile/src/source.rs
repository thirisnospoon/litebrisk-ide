//! The text behind a view: loaded into a rope (can be edited), or left in its file.

use crate::paged::Paged;
use crate::shown::{self, Shown};
use std::ops::Range;
use std::sync::Arc;
use text::encoding::encoding_rs::{Encoding, UTF_8};
use text::TextRope;

/// Cheap to clone: both kinds share their contents.
#[derive(Clone)]
pub enum Source {
    Text(TextRope),
    File(Arc<Paged>),
}

impl Source {
    /// The end of the text.
    pub fn len(&self) -> usize {
        match self {
            Source::Text(r) => r.len_bytes(),
            Source::File(f) => f.len().max(f.start),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == self.start()
    }

    /// The first position: after a byte order mark.
    pub fn start(&self) -> usize {
        match self {
            Source::Text(_) => 0,
            Source::File(f) => f.start,
        }
    }

    pub fn encoding(&self) -> &'static Encoding {
        match self {
            Source::Text(_) => UTF_8,
            Source::File(f) => f.encoding.encoding,
        }
    }

    /// Bytes of a line break.
    pub fn unit(&self) -> usize {
        match self {
            Source::Text(_) => 1,
            Source::File(f) => f.unit(),
        }
    }

    pub fn bytes(&self, range: Range<usize>) -> Vec<u8> {
        match self {
            Source::Text(r) => {
                let end = range.end.min(r.len_bytes());
                let mut out = Vec::with_capacity(end.saturating_sub(range.start));
                let mut at = range.start;
                while at < end {
                    let (chunk, start, _, _) = r.chunk_at_byte(at);
                    let to = (start + chunk.len()).min(end);
                    out.extend_from_slice(&chunk.as_bytes()[at - start..to - start]);
                    at = to;
                }
                out
            }
            Source::File(f) => f.read(range),
        }
    }

    pub fn show(&self, range: Range<usize>, ansi: bool) -> Shown {
        shown::show(&self.bytes(range), self.encoding(), ansi)
    }

    /// The text of `range` (what cannot be decoded becomes U+FFFD).
    pub fn text(&self, range: Range<usize>) -> String {
        let b = self.bytes(range);
        if self.encoding() == UTF_8 {
            return String::from_utf8(b).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
        }
        self.encoding().decode_without_bom_handling(&b).0.into_owned()
    }

    pub fn line_start(&self, pos: usize) -> usize {
        match self {
            Source::Text(r) => r.line_to_byte(r.byte_to_line(pos)),
            Source::File(f) => f.line_start(pos),
        }
    }

    /// The offset of the `\n` that ends the line of `pos`, or the end of the text.
    pub fn line_end(&self, pos: usize) -> usize {
        match self {
            Source::Text(r) => {
                let l = r.byte_to_line(pos);
                if l + 1 < r.len_lines() {
                    r.line_to_byte(l + 1) - 1
                } else {
                    r.len_bytes()
                }
            }
            Source::File(f) => f.line_end(pos),
        }
    }

    /// `end` (from [`Source::line_end`]) without the `\r` of a `\r\n` before it.
    pub fn text_end(&self, start: usize, end: usize) -> usize {
        let unit = self.unit();
        if end >= start + unit && end < self.len() {
            let b = self.bytes(end - unit..end);
            if b == b"\r" || b == b"\r\0" || b == b"\0\r" {
                return end - unit;
            }
        }
        end
    }

    /// The number of the line that starts at `start`; none while it is not known yet.
    pub fn line_number(&self, start: usize) -> Option<usize> {
        match self {
            Source::Text(r) => Some(r.byte_to_line(start)),
            Source::File(f) => f.line_number(start),
        }
    }

    pub fn line_offset(&self, n: usize) -> usize {
        match self {
            Source::Text(r) => r.line_to_byte(n.min(r.len_lines() - 1)),
            Source::File(f) => f.line_offset(n),
        }
    }

    /// The number of lines, and whether that is all of them.
    pub fn lines(&self) -> (usize, bool) {
        match self {
            Source::Text(r) => (r.len_lines(), true),
            Source::File(f) => (f.lines(), f.indexed()),
        }
    }

    /// `pos` or the nearest place before it where a character starts.
    pub fn floor(&self, pos: usize) -> usize {
        let pos = pos.clamp(self.start(), self.len());
        match self {
            Source::Text(r) => r.char_to_byte(r.byte_to_char(pos)),
            Source::File(f) if f.unit() == 2 => {
                let at = f.start + (pos - f.start) / 2 * 2;
                // Not between the halves of a surrogate pair.
                let mut n = 0;
                shown::chars(&f.read(at.saturating_sub(2).max(f.start)..at + 2), f.encoding.encoding, |c, k| {
                    if c != '\u{fffd}' && k == 4 {
                        n = 2;
                    }
                });
                at - n
            }
            Source::File(f) if f.encoding.encoding == UTF_8 => {
                let from = pos.saturating_sub(3).max(f.start);
                let b = f.read(from..pos + 1);
                let mut i = pos - from;
                while i > 0 && b.get(i).is_some_and(|b| b & 0xC0 == 0x80) {
                    i -= 1;
                }
                from + i
            }
            Source::File(_) => pos,
        }
    }

    /// The place `chars` characters after `from`, at most `end`. Characters of a file on disk
    /// are counted as bytes: the ones before a far place would all have to be read.
    pub fn advance(&self, from: usize, chars: usize, end: usize) -> usize {
        match self {
            Source::Text(r) => {
                let c = r.byte_to_char(from).saturating_add(chars).min(r.len_chars());
                r.char_to_byte(c).min(end)
            }
            Source::File(f) => self.floor(from.saturating_add(chars.saturating_mul(f.unit())).min(end)),
        }
    }

    /// How many [`Source::advance`] steps are between two places of one line.
    pub fn distance(&self, from: usize, to: usize) -> usize {
        match self {
            Source::Text(r) => r.byte_to_char(to) - r.byte_to_char(from),
            Source::File(f) => (to - from) / f.unit(),
        }
    }
}
