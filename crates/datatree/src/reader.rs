//! The bytes of a text one after another, read in blocks, and what the readers of the formats
//! give.

use crate::{Kind, Source};
use memchr::memchr;
use std::ops::Range;

const FIRST: usize = 4 << 10;
const BLOCK: usize = 1 << 20;

/// What a text consists of, in order. After `Open` come the children, then its `Close`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Event {
    Open { key: Option<Range<usize>>, start: usize, kind: Kind },
    Close { end: usize },
    Leaf { key: Option<Range<usize>>, span: Range<usize>, kind: Kind },
}

pub(crate) struct Reader<'a> {
    src: &'a Source,
    buf: Vec<u8>,
    base: usize,
    pos: usize,
    end: usize,
    size: usize,
}

impl<'a> Reader<'a> {
    pub fn new(src: &'a Source, range: Range<usize>) -> Self {
        Reader { src, buf: Vec::new(), base: range.start, pos: 0, end: range.end, size: FIRST }
    }

    pub fn at(&self) -> usize {
        self.base + self.pos
    }

    /// Nothing is read from here on.
    pub fn stop(&mut self) {
        self.end = self.at();
        self.buf.truncate(self.pos);
    }

    pub fn jump(&mut self, to: usize) {
        if to >= self.base && to <= self.base + self.buf.len() {
            self.pos = to - self.base;
        } else {
            (self.base, self.pos, self.size) = (to, 0, FIRST);
            self.buf.clear();
        }
    }

    #[inline]
    pub fn peek(&mut self) -> Option<u8> {
        if self.pos < self.buf.len() || self.fill() {
            return Some(self.buf[self.pos]);
        }
        None
    }

    /// After a successful [`Reader::peek`].
    #[inline]
    pub fn bump(&mut self) {
        self.pos += 1;
    }

    /// The bytes read ahead; empty at the end only.
    pub fn ahead(&mut self) -> &[u8] {
        if self.pos >= self.buf.len() {
            self.fill();
        }
        &self.buf[self.pos..]
    }

    pub fn advance(&mut self, n: usize) {
        self.pos += n;
    }

    fn fill(&mut self) -> bool {
        self.base += self.pos;
        self.pos = 0;
        self.buf = if self.base < self.end { self.src.bytes(self.base..self.end.min(self.base + self.size)) } else { Vec::new() };
        self.size = (self.size * 4).min(BLOCK);
        if self.buf.is_empty() {
            // The file may be shorter than it was.
            self.end = self.base;
        }
        !self.buf.is_empty()
    }

    pub fn is_next(&mut self, what: &[u8]) -> bool {
        let at = self.at();
        if self.buf.len().saturating_sub(self.pos) >= what.len() {
            return self.buf[self.pos..].starts_with(what);
        }
        at + what.len() <= self.end && self.src.bytes(at..at + what.len()) == what
    }

    /// Goes to the next `c`. False: there is none, and this is the end.
    pub fn find(&mut self, c: u8) -> bool {
        loop {
            let ahead = self.ahead();
            if ahead.is_empty() {
                return false;
            }
            match memchr(c, ahead) {
                Some(i) => {
                    self.advance(i);
                    return true;
                }
                None => {
                    let n = ahead.len();
                    self.advance(n);
                }
            }
        }
    }

    /// Goes past the next `mark`. False: there is none, and this is the end.
    pub fn find_past(&mut self, mark: &[u8]) -> bool {
        let Some((last, head)) = mark.split_last() else { return true };
        let from = self.at();
        while self.find(*last) {
            let at = self.at();
            self.bump();
            if at >= from + head.len() && self.slice(at - head.len()..at).as_ref() == head {
                return true;
            }
        }
        false
    }

    /// The bytes of a range already read, or read again.
    pub fn slice(&self, range: Range<usize>) -> std::borrow::Cow<'_, [u8]> {
        if range.start >= self.base && range.end <= self.base + self.buf.len() {
            return self.buf[range.start - self.base..range.end - self.base].into();
        }
        self.src.bytes(range).into()
    }
}
