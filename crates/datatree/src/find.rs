//! Searching the keys and the values of a whole text, for a background thread.

use crate::reader::Event;
use crate::{Job, Kind, Tree};
use memchr::memmem;
use std::ops::Range;

/// Places kept; the others are counted.
pub const MAX_HITS: usize = 100_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    pub text: String,
    pub keys: bool,
    pub values: bool,
    pub case: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hits {
    /// Where the found keys and values begin, in order.
    pub at: Vec<usize>,
    pub count: usize,
}

/// Compares with a word, regardless of case unless asked to.
pub struct Matcher {
    plain: memmem::Finder<'static>,
    lower: String,
    case: bool,
}

impl Matcher {
    pub fn new(text: &str, case: bool) -> Matcher {
        let lower = if case { text.to_string() } else { text.to_lowercase() };
        Matcher { plain: memmem::Finder::new(lower.as_bytes()).into_owned(), lower, case }
    }

    pub fn is_in(&self, text: &str) -> bool {
        if self.case {
            return self.plain.find(text.as_bytes()).is_some();
        }
        if text.is_ascii() && self.lower.is_ascii() {
            return ascii_find(text.as_bytes(), self.lower.as_bytes()).is_some();
        }
        text.to_lowercase().contains(&self.lower)
    }

    /// Where it is in a text that is shown.
    pub fn ranges(&self, text: &str) -> Vec<Range<usize>> {
        let mut out = Vec::new();
        if self.lower.is_empty() {
            return out;
        }
        let ascii = self.lower.is_ascii();
        let mut from = 0;
        while from < text.len() {
            let found = match (self.case, ascii) {
                (true, _) => self.plain.find(&text.as_bytes()[from..]),
                (_, true) => ascii_find(&text.as_bytes()[from..], self.lower.as_bytes()),
                // The same text in another case may have another length: letters of one length only.
                _ => text[from..].char_indices().map(|(i, _)| i).find(|i| text[from + i..].get(..self.lower.len()).is_some_and(|t| t.to_lowercase() == self.lower)),
            };
            let Some(i) = found else { break };
            let r = from + i..from + i + self.lower.len();
            from = r.end;
            out.push(r);
        }
        out
    }
}

fn ascii_find(text: &[u8], lower: &[u8]) -> Option<usize> {
    let (&first, rest) = lower.split_first()?;
    let upper = first.to_ascii_uppercase();
    let mut from = 0;
    while let Some(i) = memchr::memchr2(first, upper, &text[from..]) {
        let at = from + i;
        let tail = text.get(at + 1..at + lower.len())?;
        if tail.eq_ignore_ascii_case(rest) {
            return Some(at);
        }
        from = at + 1;
    }
    None
}

/// Every key and value with the text in it. `None`: cancelled.
pub fn find(tree: &Tree, q: &Query, job: &Job) -> Option<Hits> {
    let mut hits = Hits::default();
    if q.text.is_empty() {
        return Some(hits);
    }
    let matcher = Matcher::new(&q.text, q.case);
    let mut hit = |at: usize| {
        if hits.at.len() < MAX_HITS {
            hits.at.push(at);
        }
        hits.count += 1;
    };
    let has = |kind: Option<Kind>, raw: &[u8]| {
        let raw = String::from_utf8_lossy(raw);
        let plain = !raw.contains(['\\', '&', '\'']);
        match kind {
            // Quotes are not part of the value.
            _ if plain => matcher.is_in(raw.trim_matches('"')),
            None => matcher.is_in(&tree.key_text(&raw)),
            Some(k) => matcher.is_in(&tree.value_text(k, &raw)),
        }
    };
    if let Some(all) = tree.parsed() {
        let mut nodes: Vec<_> = all.collect();
        nodes.sort_by_key(|n| n.extent().start);
        for n in nodes {
            let bytes = |r: &Range<usize>| tree.src.bytes(r.clone());
            if q.keys && n.key.as_ref().is_some_and(|k| has(None, &bytes(k))) {
                hit(n.extent().start);
            } else if q.values && !n.kind.is_container() && has(Some(n.kind), &bytes(&(n.start..n.end))) {
                hit(n.start);
            }
        }
        return Some(hits);
    }
    let mut scan = tree.scan_all();
    let mut n = 0usize;
    while let Some(e) = scan.next() {
        n += 1;
        let (key, value) = match e {
            Event::Close { .. } => continue,
            Event::Open { key, .. } => (key, None),
            Event::Leaf { key, span, kind } => (key, Some((span, kind))),
        };
        if n.is_multiple_of(4096) {
            if job.cancelled() {
                return None;
            }
            job.set_done(key.as_ref().map(|k| k.start).or(value.as_ref().map(|v| v.0.start)).unwrap_or(0));
        }
        // A member counts once, wherever the text is.
        if q.keys && key.as_ref().is_some_and(|k| has(None, &scan.slice(k.clone()))) {
            hit(key.map_or(0, |k| k.start));
        } else if let Some((span, kind)) = value.filter(|_| q.values) {
            if has(Some(kind), &scan.slice(span.clone())) {
                hit(span.start);
            }
        }
    }
    Some(hits)
}
