//! Hex view: rows of 16 bytes, and search for bytes or text.

use crate::{Job, Source};
use std::ops::Range;

pub const ROW: usize = 16;

/// `de ad be ef  00 …` and the text column: printable ASCII, a dot for the rest.
pub fn row(b: &[u8]) -> (String, String) {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut hex = String::with_capacity(ROW * 3 + 1);
    let mut text = String::with_capacity(ROW);
    for (i, &x) in b.iter().enumerate() {
        if i > 0 {
            hex.push(' ');
        }
        if i == ROW / 2 {
            hex.push(' ');
        }
        hex.push(DIGITS[(x >> 4) as usize] as char);
        hex.push(DIGITS[(x & 15) as usize] as char);
        text.push(if (0x20..0x7f).contains(&x) { x as char } else { '.' });
    }
    (hex, text)
}

/// Where byte `i` of a row is in its hex text.
pub fn hex_column(i: usize) -> usize {
    i * 3 + (i >= ROW / 2) as usize
}

/// What to look for: pairs of hex digits (`de ad be ef`, `0xdead`) are bytes; anything else,
/// or a text in quotes, is text in UTF-8.
pub fn needle(q: &str) -> Vec<u8> {
    let t = q.trim();
    if t.len() >= 2 && t.starts_with('"') && t.ends_with('"') {
        return t.as_bytes()[1..t.len() - 1].to_vec();
    }
    let digits: String = t.trim_start_matches("0x").chars().filter(|c| !c.is_whitespace()).collect();
    if !digits.is_empty() && digits.len().is_multiple_of(2) && digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return (0..digits.len()).step_by(2).filter_map(|i| u8::from_str_radix(&digits[i..i + 2], 16).ok()).collect();
    }
    q.as_bytes().to_vec()
}

/// An offset as typed: `0x1f0`, `1f0h`, or decimal.
pub fn offset(q: &str) -> Option<usize> {
    let q = q.trim().replace(['_', ' '], "").to_ascii_lowercase();
    match q.strip_prefix("0x").or_else(|| q.strip_suffix('h')) {
        Some(h) => usize::from_str_radix(h, 16).ok(),
        // Digits a to f can only be hex.
        None => q.parse().ok().or_else(|| usize::from_str_radix(&q, 16).ok()),
    }
}

/// The next (or previous) place of `needle` from `at`, around the end of the file.
pub fn find(s: &Source, needle: &[u8], at: usize, forward: bool, job: &Job) -> Option<Range<usize>> {
    const PIECE: usize = 4 << 20;
    if needle.is_empty() {
        return None;
    }
    let len = s.len();
    let extra = needle.len() - 1;
    let hit = |i: usize| i..i + needle.len();
    let within = |from: usize, to: usize| {
        // Places from `from` up to `to`; a match may run past it.
        let mut at = if forward { from } else { to };
        while !job.cancelled() && if forward { at < to } else { at > from } {
            let (a, b) = if forward { (at, (at + PIECE).min(to)) } else { (at.saturating_sub(PIECE).max(from), at) };
            let bytes = s.bytes(a..(b + extra).min(len));
            let i = if forward { memchr::memmem::find(&bytes, needle) } else { memchr::memmem::rfind(&bytes, needle) };
            if let Some(i) = i {
                return Some(hit(a + i));
            }
            at = if forward { b } else { a };
            job.set_done(at);
        }
        None
    };
    let at = at.min(len);
    if forward {
        within(at, len).or_else(|| within(0, at))
    } else {
        within(0, at).or_else(|| within(at, len))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use text::TextRope;

    #[test]
    fn rows_and_columns() {
        let b: Vec<u8> = (0x3a..0x4a).collect();
        let (hex, text) = row(&b);
        assert_eq!(text, ":;<=>?@ABCDEFGHI");
        for (i, x) in b.iter().enumerate() {
            assert_eq!(&hex[hex_column(i)..hex_column(i) + 2], format!("{x:02x}"));
        }
        assert_eq!(row(&[0, 255]), ("00 ff".into(), "..".into()));
        assert_eq!(row(&[]).0, "");
    }

    #[test]
    fn what_is_typed() {
        assert_eq!(needle("DE ad"), [0xde, 0xad]);
        assert_eq!(needle("0x00ff"), [0, 0xff]);
        assert_eq!(needle("abc"), b"abc");
        assert_eq!(needle("\"beef\""), b"beef");
        assert_eq!(needle("її"), "її".as_bytes());
        assert_eq!((offset("0x1F"), offset("31"), offset("1fh"), offset("ff"), offset("x")), (Some(31), Some(31), Some(31), Some(255), None));
    }

    #[test]
    fn search_both_ways() {
        let mut t = "a".repeat(9 << 20);
        for at in [5, (4 << 20) - 1, 9 << 20] {
            t.insert_str(at, "XY");
        }
        let s = Source::Text(TextRope::from_str(&t));
        let want: Vec<usize> = t.match_indices("XY").map(|m| m.0).collect();
        let job = Job::default();
        let mut at = 0;
        for w in want.iter().chain([&want[0]]) {
            let r = find(&s, b"XY", at, true, &job).unwrap();
            assert_eq!(r.start, *w);
            at = r.start + 1;
        }
        let mut at = 0;
        for w in want.iter().rev().chain([want.last().unwrap()]) {
            let r = find(&s, b"XY", at, false, &job).unwrap();
            assert_eq!(r.start, *w);
            at = r.start;
        }
        assert!(find(&s, b"none", 3, true, &job).is_none() && find(&s, b"", 0, true, &job).is_none());
    }
}
