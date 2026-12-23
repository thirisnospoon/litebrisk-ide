//! XML read as a stream, for the sheets of a spreadsheet: they can be far larger than a tree
//! of them would be reasonable. Declarations are skipped, so an entity a file declares stays
//! as it is written.

use crate::Error;
use std::io::Read;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// `<name …>`; for `<name …/>` a [`Event::Close`] comes next.
    Open,
    Close,
    Text,
    End,
}

/// A tag longer than this is no part of a spreadsheet.
const MAX_TAG: usize = 1 << 20;
/// Text of one element is kept up to this much (Excel allows 32,767 characters).
const MAX_TEXT: usize = 256 << 10;

pub struct Reader<R> {
    src: R,
    buf: Box<[u8]>,
    at: usize,
    len: usize,
    /// The local name of the tag, and what is after it.
    name: Vec<u8>,
    attrs: Vec<u8>,
    text: Vec<u8>,
    /// `<name/>` was read: its end is still to be told.
    closing: bool,
}

impl<R: Read> Reader<R> {
    pub fn new(src: R) -> Self {
        Reader { src, buf: vec![0; 64 << 10].into(), at: 0, len: 0, name: Vec::new(), attrs: Vec::new(), text: Vec::new(), closing: false }
    }

    fn byte(&mut self) -> Result<Option<u8>, Error> {
        if self.at == self.len {
            self.len = self.src.read(&mut self.buf)?;
            self.at = 0;
            if self.len == 0 {
                return Ok(None);
            }
        }
        self.at += 1;
        Ok(Some(self.buf[self.at - 1]))
    }

    /// Reads up to and including `end`; what is before it goes to `keep`.
    fn until(&mut self, end: &[u8], keep: bool) -> Result<(), Error> {
        let mut last = Vec::with_capacity(end.len());
        while let Some(b) = self.byte()? {
            if last.len() == end.len() {
                let first = last.remove(0);
                if keep && self.text.len() < MAX_TEXT {
                    self.text.push(first);
                }
            }
            last.push(b);
            if last == end {
                return Ok(());
            }
        }
        Ok(())
    }

    /// The next event; what it is about is in [`Reader::name`], [`Reader::attr`] and
    /// [`Reader::text`].
    pub fn read(&mut self) -> Result<Event, Error> {
        if std::mem::take(&mut self.closing) {
            return Ok(Event::Close);
        }
        self.text.clear();
        loop {
            let Some(b) = self.byte()? else { return Ok(if self.text.is_empty() { Event::End } else { Event::Text }) };
            if b != b'<' {
                if self.text.len() < MAX_TEXT {
                    self.text.push(b);
                }
                // The bytes up to the next tag, at once.
                let more = &self.buf[self.at..self.len];
                let n = more.iter().position(|&c| c == b'<').unwrap_or(more.len());
                let room = MAX_TEXT.saturating_sub(self.text.len());
                self.text.extend_from_slice(&more[..n.min(room)]);
                self.at += n;
                continue;
            }
            if !self.text.is_empty() {
                self.at -= 1;
                return Ok(Event::Text);
            }
            let Some(first) = self.byte()? else { return Ok(Event::End) };
            match first {
                b'?' => self.until(b"?>", false)?,
                b'!' => self.declaration()?,
                b'/' => {
                    self.tag(None)?;
                    return Ok(Event::Close);
                }
                c => {
                    self.tag(Some(c))?;
                    return Ok(Event::Open);
                }
            }
        }
    }

    fn declaration(&mut self) -> Result<(), Error> {
        let mut head = Vec::new();
        while let Some(b) = self.byte()? {
            head.push(b);
            if head == b"--" {
                return self.until(b"-->", false);
            }
            if head == b"[CDATA[" {
                self.until(b"]]>", true)?;
                // Kept as it is: its `&` are not references.
                let text = std::mem::take(&mut self.text);
                self.text = text.into_iter().flat_map(|b| if b == b'&' { b"&amp;".to_vec() } else { vec![b] }).collect();
                return Ok(());
            }
            if !b"--".starts_with(&head) && !b"[CDATA[".starts_with(&head) {
                break;
            }
        }
        // A DOCTYPE, with its own declarations between brackets.
        let mut depth = 0;
        let mut quote = None;
        for b in head {
            depth += i32::from(b == b'[');
        }
        while let Some(b) = self.byte()? {
            match (quote, b) {
                (Some(q), b) if q == b => quote = None,
                (Some(_), _) => {}
                (None, b'"' | b'\'') => quote = Some(b),
                (None, b'[') => depth += 1,
                (None, b']') => depth -= 1,
                (None, b'>') if depth <= 0 => break,
                _ => {}
            }
        }
        Ok(())
    }

    fn tag(&mut self, first: Option<u8>) -> Result<(), Error> {
        self.name.clear();
        self.attrs.clear();
        self.name.extend(first);
        let mut quote = None;
        let mut in_name = true;
        loop {
            let Some(b) = self.byte()? else { return Err(Error::Broken("the XML ends in a tag".into())) };
            match (quote, b) {
                (Some(q), b) if q == b => quote = None,
                (None, b'"' | b'\'') => quote = Some(b),
                (None, b'>') => break,
                _ => {}
            }
            in_name &= !b.is_ascii_whitespace() && b != b'/';
            let to = if in_name { &mut self.name } else { &mut self.attrs };
            if to.len() >= MAX_TAG {
                return Err(Error::TooLarge);
            }
            to.push(b);
        }
        if let Some(i) = self.name.iter().position(|&b| b == b':') {
            self.name.drain(..=i);
        }
        self.closing = first.is_some() && self.attrs.ends_with(b"/");
        Ok(())
    }

    /// The local name of the tag of the last [`Event::Open`] or [`Event::Close`].
    pub fn name(&self) -> &[u8] {
        &self.name
    }

    /// An attribute of the last opened tag, by its local name.
    pub fn attr(&self, name: &str) -> Option<String> {
        let mut rest = self.attrs.as_slice();
        loop {
            let eq = rest.iter().position(|&b| b == b'=')?;
            let key = rest[..eq].trim_ascii();
            let key = key.iter().rposition(|&b| b == b':').map_or(key, |i| &key[i + 1..]);
            let value = rest[eq + 1..].trim_ascii_start();
            let q = *value.first()?;
            if !matches!(q, b'"' | b'\'') {
                return None;
            }
            let end = value[1..].iter().position(|&b| b == q)? + 1;
            if key == name.as_bytes() {
                return Some(decode(&value[1..end]));
            }
            rest = &value[end + 1..];
        }
    }

    /// The last [`Event::Text`].
    pub fn text(&self) -> String {
        decode(&self.text)
    }
}

/// Character references resolved: XML's five names and numbers, no others.
fn decode(raw: &[u8]) -> String {
    let s = String::from_utf8_lossy(raw);
    if !s.contains('&') {
        return s.into_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s.as_ref();
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.bytes().take(12).position(|b| b == b';');
        let c = end.and_then(|e| match &rest[1..e] {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            n => {
                let n = n.strip_prefix('#')?;
                let code = n.strip_prefix('x').map_or_else(|| n.parse().ok(), |h| u32::from_str_radix(h, 16).ok())?;
                char::from_u32(code)
            }
        });
        match (c, end) {
            (Some(c), Some(e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events(s: &str) -> Vec<String> {
        let mut r = Reader::new(s.as_bytes());
        let mut out = Vec::new();
        loop {
            let name = |r: &Reader<&[u8]>| String::from_utf8_lossy(r.name()).into_owned();
            match r.read() {
                Ok(Event::Open) => out.push(format!("<{} {}", name(&r), r.attr("r").unwrap_or_default())),
                Ok(Event::Close) => out.push(format!("/{}", name(&r))),
                Ok(Event::Text) => out.push(r.text()),
                Ok(Event::End) => return out,
                Err(e) => {
                    out.push(format!("{e:?}"));
                    return out;
                }
            }
        }
    }

    #[test]
    fn reads_what_a_sheet_has() {
        assert_eq!(
            events("<?xml version='1.0'?><!-- < --><x:row a=\"1>2\" x:r = 'B&amp;1'><c/>t &lt;&#x41;&#66; &foo;<![CDATA[<&]]></x:row>"),
            ["<row B&1", "<c ", "/c", "t <AB &foo;", "<&", "/row"]
        );
    }

    #[test]
    fn declared_entities_are_not_expanded() {
        let bomb = "<!DOCTYPE x [<!ENTITY a \"]>aaaa\"><!ENTITY b '&a;&a;'>]><x>&b;</x>";
        assert_eq!(events(bomb), ["<x ", "&b;", "/x"]);
    }

    #[test]
    fn broken_xml_ends() {
        for s in ["<", "<a", "<a b='", "<!--", "<!DOCTYPE [", "<![CDATA[x", "&", "</", "<a b=c>", "<a b"] {
            assert!(events(s).len() < 4, "{s}");
        }
    }
}
