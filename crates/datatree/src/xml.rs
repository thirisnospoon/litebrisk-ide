//! XML as events: an element with its attributes, then what is in it. White space between tags
//! is left out. What is wrong is noted and read on from.

use crate::reader::{Event, Reader};
use crate::tree::Problems;
use crate::{Kind, Source, MAX_DEPTH};
use std::ops::Range;

const LOOK_BACK: usize = 64;

pub(crate) struct Scan<'a> {
    pub r: Reader<'a>,
    /// Hashes of the names of the open elements.
    stack: Vec<u64>,
    in_tag: bool,
    closing: usize,
    closing_at: usize,
    pub problems: Problems,
}

fn hash(name: &[u8]) -> u64 {
    name.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ *b as u64).wrapping_mul(0x100_0000_01b3))
}

fn space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\r' | b'\n')
}

impl<'a> Scan<'a> {
    /// From `range.start` on, in the content of the element of this name.
    pub fn new(src: &'a Source, range: Range<usize>, inside: Option<Range<usize>>) -> Self {
        let base = inside.map_or(0, |n| hash(&src.bytes(n)));
        Scan { r: Reader::new(src, range), stack: vec![base], in_tag: false, closing: 0, closing_at: 0, problems: Problems::default() }
    }

    pub fn skip(&mut self, end: usize) {
        self.stack.pop();
        self.in_tag = false;
        self.r.jump(end);
    }

    fn spaces(&mut self) {
        while self.r.peek().is_some_and(space) {
            self.r.bump();
        }
    }

    /// A name, or whatever stands there instead of one.
    fn name(&mut self) -> Range<usize> {
        let from = self.r.at();
        while self.r.peek().is_some_and(|c| !space(c) && !matches!(c, b'>' | b'/' | b'=' | b'<' | b'"' | b'\'')) {
            self.r.bump();
        }
        from..self.r.at()
    }

    pub fn next(&mut self) -> Option<Event> {
        if self.closing > 0 {
            return self.close();
        }
        loop {
            if self.in_tag {
                match self.attribute() {
                    Some(e) => return Some(e),
                    None => continue,
                }
            }
            let at = self.r.at();
            if at == 0 && self.r.is_next(&[0xEF, 0xBB, 0xBF]) {
                self.r.advance(3);
            }
            let Some(c) = self.r.peek() else {
                if self.stack.len() > 1 {
                    self.problems.add(at, "The text ends inside an element");
                }
                (self.closing, self.closing_at) = (self.stack.len(), at);
                return self.close();
            };
            if c != b'<' {
                match self.text() {
                    Some(e) => return Some(e),
                    None => continue,
                }
            }
            let special = |s: &mut Self, open: &[u8], close: &[u8], kind| {
                s.r.is_next(open).then(|| {
                    s.r.jump(at + open.len());
                    if !s.r.find_past(close) {
                        s.problems.add(at, "This is not closed");
                    }
                    Event::Leaf { key: None, span: at..s.r.at(), kind }
                })
            };
            if let Some(e) = special(self, b"<!--", b"-->", Kind::Comment).or_else(|| special(self, b"<![CDATA[", b"]]>", Kind::CData)) {
                return Some(e);
            }
            if self.r.is_next(b"<?") {
                let declaration = self.r.is_next(b"<?xml ");
                let e = special(self, b"<?", b"?>", Kind::Instruction);
                if declaration {
                    continue;
                }
                return e;
            }
            if self.r.is_next(b"<!") {
                self.doctype(at);
                return Some(Event::Leaf { key: None, span: at..self.r.at(), kind: Kind::Instruction });
            }
            if self.r.is_next(b"</") {
                self.r.jump(at + 2);
                let name = self.name();
                let h = hash(&self.r.slice(name));
                if self.r.find(b'>') {
                    self.r.bump();
                }
                // The first one stands for the text itself, or for what is read from inside.
                match self.stack.iter().rev().take(LOOK_BACK).position(|s| *s == h) {
                    None => self.problems.add(at, "An element is closed that was not opened"),
                    Some(0) => {
                        self.stack.pop();
                        return Some(Event::Close { end: self.r.at() });
                    }
                    Some(up) => {
                        self.problems.add(at, "An element is closed before the ones inside it");
                        (self.closing, self.closing_at) = (up, at);
                        self.r.jump(at);
                        return self.close();
                    }
                }
                continue;
            }
            self.r.jump(at + 1);
            let name = self.name();
            if name.is_empty() {
                self.problems.add(at, "'<' is not written as &lt;");
                return Some(self.text_from(at));
            }
            let h = hash(&self.r.slice(name.clone()));
            self.stack.push(h);
            self.in_tag = true;
            if self.stack.len() > MAX_DEPTH {
                self.problems.add(at, "Nested too deep: the text is read up to here");
                self.r.stop();
            }
            return Some(Event::Open { key: Some(name), start: at, kind: Kind::Element });
        }
    }

    fn close(&mut self) -> Option<Event> {
        self.closing = self.closing.checked_sub(1)?;
        self.stack.pop()?;
        self.in_tag = false;
        Some(Event::Close { end: self.closing_at })
    }

    /// The next attribute, or the end of an empty element; None when the tag has ended.
    fn attribute(&mut self) -> Option<Event> {
        self.spaces();
        let at = self.r.at();
        match self.r.peek() {
            None => {
                self.in_tag = false;
                None
            }
            Some(b'>') => {
                self.r.bump();
                self.in_tag = false;
                None
            }
            Some(b'<') => {
                self.problems.add(at, "A tag is not closed");
                self.in_tag = false;
                None
            }
            Some(b'/') => {
                self.r.bump();
                if self.r.peek() != Some(b'>') {
                    return None;
                }
                self.r.bump();
                self.in_tag = false;
                self.stack.pop();
                Some(Event::Close { end: self.r.at() })
            }
            Some(_) => {
                let name = self.name();
                if name.is_empty() {
                    self.problems.add(at, "An attribute has no name");
                    self.r.bump();
                    return None;
                }
                self.spaces();
                if self.r.peek() != Some(b'=') {
                    self.problems.add(at, "An attribute has no value");
                    let end = name.end;
                    return Some(Event::Leaf { key: Some(name), span: end..end, kind: Kind::Attribute });
                }
                self.r.bump();
                self.spaces();
                let from = self.r.at();
                match self.r.peek() {
                    Some(q @ (b'"' | b'\'')) => {
                        self.r.bump();
                        if self.r.find(q) {
                            self.r.bump();
                        } else {
                            self.problems.add(from, "The value of an attribute is not closed");
                        }
                    }
                    _ => {
                        self.problems.add(from, "The value of an attribute is not in quotes");
                        while self.r.peek().is_some_and(|c| !space(c) && c != b'>') {
                            self.r.bump();
                        }
                    }
                }
                Some(Event::Leaf { key: Some(name), span: from..self.r.at(), kind: Kind::Attribute })
            }
        }
    }

    /// Text up to the next tag; None when it is white space only.
    fn text(&mut self) -> Option<Event> {
        self.spaces();
        match self.r.peek() {
            None | Some(b'<') => None,
            Some(_) => {
                let from = self.r.at();
                Some(self.text_from(from))
            }
        }
    }

    fn text_from(&mut self, from: usize) -> Event {
        self.r.find(b'<');
        let mut end = self.r.at();
        // The white space after it is not shown either.
        loop {
            let piece = self.r.slice(end.saturating_sub(256).max(from)..end);
            let n = piece.iter().rev().take_while(|c| space(**c)).count();
            let whole = n == piece.len();
            end -= n;
            if n == 0 || !whole {
                break;
            }
        }
        Event::Leaf { key: None, span: from..end, kind: Kind::Text }
    }

    /// `<!DOCTYPE …>` with what it declares in brackets.
    fn doctype(&mut self, at: usize) {
        let (mut quote, mut inside) = (None, false);
        while let Some(c) = self.r.peek() {
            self.r.bump();
            match (quote, c) {
                (Some(q), c) if q == c => quote = None,
                (Some(_), _) => {}
                (None, b'"' | b'\'') => quote = Some(c),
                (None, b'[') => inside = true,
                (None, b']') => inside = false,
                (None, b'>') if !inside => return,
                _ => {}
            }
        }
        self.problems.add(at, "This is not closed");
    }
}

/// Text with its entities resolved; an unknown one stays as written.
pub fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        // `floor_char_boundary`: the longest entity is short.
        let near = &rest[..rest.floor_char_boundary(12)];
        let c = near.find(';').and_then(|e| Some((entity(&near[1..e])?, e + 1)));
        match c {
            Some((c, n)) => {
                out.push(c);
                rest = &rest[n..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn entity(name: &str) -> Option<char> {
    match name {
        "lt" => Some('<'),
        "gt" => Some('>'),
        "amp" => Some('&'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => {
            let n = name.strip_prefix('#')?;
            let code = match n.strip_prefix(['x', 'X']) {
                Some(h) => u32::from_str_radix(h, 16),
                None => n.parse(),
            };
            char::from_u32(code.ok()?)
        }
    }
}

/// Text as it is written between tags, or in an attribute in this quote.
pub fn escape(s: &str, quote: Option<char>) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' if quote.is_none() => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '"' if quote == Some('"') => out.push_str("&quot;"),
            '\'' if quote == Some('\'') => out.push_str("&apos;"),
            // A reader makes a space of these in an attribute.
            '\n' | '\t' if quote.is_some() => out.push_str(if c == '\n' { "&#10;" } else { "&#9;" }),
            // And a line feed of this one everywhere.
            '\r' => out.push_str("&#13;"),
            c => out.push(c),
        }
    }
    out
}
