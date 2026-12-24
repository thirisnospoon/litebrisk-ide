//! JSON as events, with comments, single quotes, bare words and several values one after
//! another. What is wrong is noted and read on from.

use crate::reader::{Event, Reader};
use crate::tree::Problems;
use crate::{Kind, Source, MAX_DEPTH};
use memchr::memchr3;
use std::ops::Range;

/// A bracket is closed by one of its kind at most so many levels up.
const LOOK_BACK: usize = 64;

pub(crate) struct Scan<'a> {
    pub r: Reader<'a>,
    /// The open containers: `{`, `[`, or 0 for the text itself.
    stack: Vec<u8>,
    /// A value has ended and no comma came yet.
    after_value: bool,
    /// Containers left open, to be closed here.
    closing: usize,
    closing_at: usize,
    pub problems: Problems,
    pub comments: usize,
}

impl<'a> Scan<'a> {
    /// The values from `range.start` on, inside a container of this kind.
    pub fn new(src: &'a Source, range: Range<usize>, inside: Kind) -> Self {
        let base = match inside {
            Kind::Object => b'{',
            Kind::Array => b'[',
            _ => 0,
        };
        Scan { r: Reader::new(src, range), stack: vec![base], after_value: false, closing: 0, closing_at: 0, problems: Problems::default(), comments: 0 }
    }

    /// Goes on after the end of the container just opened.
    pub fn skip(&mut self, end: usize) {
        self.stack.pop();
        self.after_value = true;
        self.r.jump(end);
    }

    /// Spaces and comments.
    fn space(&mut self) {
        while let Some(c) = self.r.peek() {
            match c {
                b' ' | b'\t' | b'\r' | b'\n' => self.r.bump(),
                b'/' if self.r.is_next(b"//") => {
                    self.comments += 1;
                    self.r.find(b'\n');
                }
                b'/' if self.r.is_next(b"/*") => {
                    let at = self.r.at();
                    self.comments += 1;
                    self.r.jump(at + 2);
                    if !self.r.find_past(b"*/") {
                        self.problems.add(at, "A comment is not closed");
                    }
                }
                0xEF if self.r.at() == 0 && self.r.is_next(&[0xEF, 0xBB, 0xBF]) => self.r.advance(3),
                _ => return,
            }
        }
    }

    pub fn next(&mut self) -> Option<Event> {
        if self.closing > 0 {
            return self.close();
        }
        loop {
            self.space();
            let at = self.r.at();
            let Some(c) = self.r.peek() else {
                if self.stack.len() > 1 {
                    self.problems.add(at, "The text ends inside a value: a bracket is not closed");
                }
                (self.closing, self.closing_at) = (self.stack.len(), at);
                return self.close();
            };
            match c {
                b',' => {
                    if !self.after_value || self.top() == 0 {
                        self.problems.add(at, "A comma is not expected here");
                    }
                    self.after_value = false;
                    self.r.bump();
                }
                b':' => {
                    self.problems.add(at, "A colon is not expected here");
                    self.r.bump();
                }
                b'}' | b']' => {
                    self.r.bump();
                    let open = if c == b'}' { b'{' } else { b'[' };
                    let Some(up) = self.stack.iter().rev().take(LOOK_BACK).position(|&s| s == open) else {
                        self.problems.add(at, "A bracket is closed that was not opened");
                        continue;
                    };
                    if up > 0 {
                        self.problems.add(at, "A bracket is closed by one of another kind");
                        (self.closing, self.closing_at) = (up, at);
                        // Read again when those inside are closed.
                        self.r.jump(at);
                        return self.close();
                    }
                    self.stack.pop();
                    self.after_value = true;
                    return Some(Event::Close { end: at + 1 });
                }
                _ => return Some(self.item(c, at)),
            }
        }
    }

    fn close(&mut self) -> Option<Event> {
        self.closing = self.closing.checked_sub(1)?;
        self.stack.pop()?;
        self.after_value = true;
        Some(Event::Close { end: self.closing_at })
    }

    fn top(&self) -> u8 {
        self.stack.last().copied().unwrap_or(0)
    }

    /// A member or an item that starts with `c`.
    fn item(&mut self, c: u8, at: usize) -> Event {
        if self.after_value && self.top() != 0 {
            self.problems.add(at, "A comma is missing before this value");
        }
        self.after_value = true;
        if self.top() != b'{' {
            return self.value(c, at, None);
        }
        if matches!(c, b'{' | b'[') {
            self.problems.add(at, "A key is missing before this value");
            return self.value(c, at, None);
        }
        let (key, _) = self.scalar(c, at, true);
        self.space();
        let after = self.r.at();
        match self.r.peek() {
            Some(b':') => {
                self.r.bump();
                self.space();
                let at = self.r.at();
                match self.r.peek() {
                    None | Some(b',' | b'}' | b']' | b':') => {
                        self.problems.add(at, "A value is missing after the key");
                        Event::Leaf { key: Some(key), span: at..at, kind: Kind::Missing }
                    }
                    Some(c) => self.value(c, at, Some(key)),
                }
            }
            None | Some(b',' | b'}' | b']') => {
                self.problems.add(after, "A value is missing after the key");
                let end = key.end;
                Event::Leaf { key: Some(key), span: end..end, kind: Kind::Missing }
            }
            Some(c) => {
                self.problems.add(after, "A colon is missing after the key");
                if !matches!(c, b'"' | b'\'') {
                    return self.value(c, after, Some(key));
                }
                let (span, kind) = self.scalar(c, after, false);
                self.space();
                if self.r.peek() != Some(b':') {
                    return Event::Leaf { key: Some(key), span, kind };
                }
                // That is the next key: this one has no value.
                self.r.jump(after);
                let end = key.end;
                Event::Leaf { key: Some(key), span: end..end, kind: Kind::Missing }
            }
        }
    }

    fn value(&mut self, c: u8, at: usize, key: Option<Range<usize>>) -> Event {
        if !matches!(c, b'{' | b'[') {
            let (span, kind) = self.scalar(c, at, false);
            return Event::Leaf { key, span, kind };
        }
        self.r.bump();
        self.stack.push(c);
        self.after_value = false;
        if self.stack.len() > MAX_DEPTH {
            self.problems.add(at, "Nested too deep: the text is read up to here");
            self.r.stop();
        }
        Event::Open { key, start: at, kind: if c == b'{' { Kind::Object } else { Kind::Array } }
    }

    fn scalar(&mut self, c: u8, at: usize, key: bool) -> (Range<usize>, Kind) {
        if matches!(c, b'"' | b'\'') {
            self.r.bump();
            self.string(c, at);
            return (at..self.r.at(), Kind::String);
        }
        // Enough to tell a number from a word.
        let (mut head, mut n) = ([0u8; 12], 0);
        let mut number = c.is_ascii_digit() || matches!(c, b'-' | b'+' | b'.');
        while let Some(c) = self.r.peek() {
            if matches!(c, b' ' | b'\t' | b'\r' | b'\n' | b',' | b':' | b'{' | b'}' | b'[' | b']' | b'"') || (c == b'/' && (self.r.is_next(b"//") || self.r.is_next(b"/*"))) {
                break;
            }
            if n < head.len() {
                head[n] = c;
            }
            number &= c.is_ascii_hexdigit() || matches!(c, b'-' | b'+' | b'.' | b'x' | b'X' | b'_');
            n += 1;
            self.r.bump();
        }
        let kind = match &head[..n.min(head.len())] {
            b"true" | b"false" => Kind::Bool,
            b"null" => Kind::Null,
            b"NaN" | b"Infinity" | b"-Infinity" | b"+Infinity" => Kind::Number,
            _ if number => Kind::Number,
            // A key without quotes, as JSON5 has.
            _ if key => Kind::Other,
            _ => {
                self.problems.add(at, "This is neither a string nor a number");
                Kind::Other
            }
        };
        (at..self.r.at(), kind)
    }

    /// To the closing quote; a string that is not closed ends with its line.
    fn string(&mut self, quote: u8, from: usize) {
        loop {
            let ahead = self.r.ahead();
            if ahead.is_empty() {
                self.problems.add(from, "A string is not closed");
                return;
            }
            let Some(i) = memchr3(quote, b'\\', b'\n', ahead) else {
                let n = ahead.len();
                self.r.advance(n);
                continue;
            };
            let c = ahead[i];
            self.r.advance(i);
            if c == b'\n' {
                self.problems.add(from, "A string is not closed");
                return;
            }
            self.r.bump();
            if c == quote {
                return;
            }
            // What the backslash escapes; a line break too.
            if self.r.peek() == Some(b'\r') {
                self.r.bump();
            }
            if self.r.peek().is_some() {
                self.r.bump();
            }
        }
    }
}

/// The text of a string with its quotes and escapes as written. What is no escape stays.
pub(crate) fn decode(raw: &str) -> String {
    let quote = raw.chars().next().filter(|c| matches!(c, '"' | '\''));
    let inner = quote.map_or(raw, |q| {
        let r = &raw[1..];
        r.strip_suffix(q).unwrap_or(r)
    });
    if !inner.contains('\\') {
        return inner.to_string();
    }
    let mut out = String::with_capacity(inner.len());
    let mut rest = inner;
    while let Some(i) = rest.find('\\') {
        out.push_str(&rest[..i]);
        rest = &rest[i + 1..];
        let Some(c) = rest.chars().next() else {
            out.push('\\');
            break;
        };
        rest = &rest[c.len_utf8()..];
        let hex = |s: &str, n: usize| s.get(..n).and_then(|h| u32::from_str_radix(h, 16).ok());
        match c {
            'n' => out.push('\n'),
            't' => out.push('\t'),
            'r' => out.push('\r'),
            'b' => out.push('\u{8}'),
            'f' => out.push('\u{c}'),
            '"' | '\'' | '\\' | '/' => out.push(c),
            '\n' => {}
            'u' => match hex(rest, 4) {
                Some(hi @ 0xD800..=0xDBFF) if rest[4..].starts_with("\\u") && matches!(hex(&rest[6..], 4), Some(0xDC00..=0xDFFF)) => {
                    let lo = hex(&rest[6..], 4).unwrap_or(0xDC00);
                    out.extend(char::from_u32(0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00)));
                    rest = &rest[10..];
                }
                Some(u) => {
                    out.push(char::from_u32(u).unwrap_or('\u{fffd}'));
                    rest = &rest[4..];
                }
                None => out.push_str("\\u"),
            },
            c => {
                out.push('\\');
                out.push(c);
            }
        }
    }
    out.push_str(rest);
    out
}
