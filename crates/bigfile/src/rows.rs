//! Rows on screen, found from any position by looking at its own line. A line is one row,
//! except a long one (or any, when wrapping is on), which is cut into rows of equal length.

use crate::Source;

/// Longer lines are always cut into rows: shaping one takes too long, and nobody scrolls
/// a megabyte to the right.
pub const LONG_LINE: usize = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    pub start: usize,
    pub end: usize,
    /// The line it belongs to: its start and the end of its text (without the line break).
    pub line: usize,
    pub line_text_end: usize,
    /// Where the line break after the line is, or the end of the text.
    pub line_end: usize,
}

impl Row {
    /// The first row of its line (the one with the line number).
    pub fn first(&self) -> bool {
        self.start == self.line
    }
    pub fn last(&self) -> bool {
        self.end == self.line_text_end
    }
}

/// How a source is cut into rows.
#[derive(Clone, Copy)]
pub struct Rows<'a> {
    pub source: &'a Source,
    /// Characters in a row of a line that is cut.
    pub columns: usize,
    /// Cut every line that is longer than a row.
    pub wrap: bool,
    /// Only these lines (their starts, in order).
    pub only: Option<&'a [usize]>,
}

impl Rows<'_> {
    /// The row that `pos` is on; with a filter, of the nearest line that is shown. None: the
    /// filter shows nothing.
    pub fn at(&self, pos: usize) -> Option<Row> {
        let s = self.source;
        let pos = pos.clamp(s.start(), s.len());
        let mut line = s.line_start(pos);
        let mut pos = pos;
        if let Some(only) = self.only {
            let i = only.partition_point(|l| *l <= line);
            let shown = if i > 0 && only[i - 1] == line { line } else { *only.get(i).or(only.last())? };
            if shown != line {
                (line, pos) = (shown, shown);
            }
        }
        let line_end = s.line_end(line);
        let text_end = s.text_end(line, line_end);
        Some(self.cut(line, text_end, line_end, pos.min(text_end)))
    }

    fn cut(&self, line: usize, text_end: usize, line_end: usize, pos: usize) -> Row {
        let s = self.source;
        let whole = Row { start: line, end: text_end, line, line_text_end: text_end, line_end };
        let limit = if self.wrap { self.columns } else { LONG_LINE.max(self.columns) };
        // Bytes are at least as many as characters: no need to count those of a short line.
        if text_end - line <= limit || s.distance(line, text_end) <= limit {
            return whole;
        }
        let mut k = s.distance(line, pos) / self.columns;
        loop {
            let start = s.advance(line, k * self.columns, text_end);
            let end = s.advance(line, (k + 1) * self.columns, text_end);
            // The end of a full row is the start of the next one, but for the last row.
            if pos >= end && end < text_end {
                k += 1;
            } else if start == text_end && k > 0 {
                k -= 1;
            } else {
                return Row { start, end, ..whole };
            }
        }
    }

    pub fn next(&self, row: &Row) -> Option<Row> {
        if !row.last() {
            return Some(self.cut(row.line, row.line_text_end, row.line_end, row.end));
        }
        if let Some(only) = self.only {
            return self.at(*only.get(only.partition_point(|l| *l <= row.line))?);
        }
        (row.line_end < self.source.len()).then(|| self.at(row.line_end + self.source.unit())).flatten()
    }

    pub fn prev(&self, row: &Row) -> Option<Row> {
        let unit = self.source.unit();
        if !row.first() {
            let before = self.source.floor(row.start - unit);
            return Some(self.cut(row.line, row.line_text_end, row.line_end, before));
        }
        let end = match self.only {
            Some(only) => self.source.line_end(*only.get(only.partition_point(|l| *l < row.line).checked_sub(1)?)?),
            None if row.line <= self.source.start() => return None,
            None => row.line - unit,
        };
        self.at(end)
    }

    /// Up to `n` rows from the one at `pos` on.
    pub fn from(&self, pos: usize, n: usize) -> Vec<Row> {
        std::iter::successors(self.at(pos), |r| self.next(r)).take(n).collect()
    }

    /// The row `n` rows after (or before) the one at `pos`, as far as there are any.
    pub fn moved(&self, pos: usize, n: isize) -> Option<Row> {
        let mut row = self.at(pos)?;
        for _ in 0..n.unsigned_abs() {
            match if n > 0 { self.next(&row) } else { self.prev(&row) } {
                Some(r) => row = r,
                None => break,
            }
        }
        Some(row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Job, Paged};
    use std::sync::Arc;
    use text::encoding::{encoding_rs, TextEncoding};
    use text::TextRope;

    fn file(name: &str, bytes: &[u8], e: TextEncoding) -> Source {
        let dir = std::env::temp_dir().join(format!("bigfile-rows-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        let f = Paged::open(&p, e).unwrap();
        f.index(&Job::default());
        Source::File(Arc::new(f))
    }

    /// Walking down gives every byte once, walking up the same rows, and any position its row.
    fn check(s: &Source, columns: usize, wrap: bool) -> Vec<Row> {
        let r = Rows { source: s, columns, wrap, only: None };
        let down = r.from(0, usize::MAX);
        let mut up: Vec<Row> = std::iter::successors(r.at(s.len()), |x| r.prev(x)).collect();
        up.reverse();
        assert_eq!(down, up);
        let mut at = s.start();
        for x in &down {
            assert_eq!(x.start, at);
            at = if x.last() { x.line_end + s.unit() } else { x.end };
            assert_eq!(r.at(x.start), Some(*x));
            assert_eq!(x.first(), x.start == s.line_start(x.start));
        }
        assert_eq!(at, s.len() + s.unit());
        assert_eq!(down.iter().filter(|x| x.first()).count(), s.lines().0);
        for (n, x) in down.iter().filter(|x| x.first()).enumerate() {
            assert_eq!((s.line_number(x.start), s.line_offset(n)), (Some(n), x.start));
        }
        down
    }

    #[test]
    fn rope_and_file_agree() {
        let long = "йц漢🎉".repeat(700);
        for (i, t) in ["", "\n", "a", "a\r\nb\r\n", "one\n\ntwo", &format!("x\n{long}\r\nend\n"), &long, &"0123456789".repeat(300)].iter().enumerate() {
            for (columns, wrap) in [(80, false), (80, true), (20, true)] {
                let rope = check(&Source::Text(TextRope::from_str(t)), columns, wrap);
                let on_disk = check(&file(&format!("a{i}"), t.as_bytes(), TextEncoding::default()), columns, wrap);
                if t.is_ascii() {
                    assert_eq!(rope, on_disk);
                }
            }
        }
    }

    #[test]
    fn utf16_and_boms() {
        let t = format!("перший\r\nдругий ਊ ੀ\n{}\n", "🎉й".repeat(900));
        for (e, bom) in [(encoding_rs::UTF_16LE, vec![0xFF, 0xFE]), (encoding_rs::UTF_16BE, vec![0xFE, 0xFF])] {
            let mut b = bom;
            for u in t.encode_utf16() {
                b.extend(if e == encoding_rs::UTF_16LE { u.to_le_bytes() } else { u.to_be_bytes() });
            }
            let s = file(e.name(), &b, TextEncoding { encoding: e, bom: true });
            let rows = check(&s, 50, false);
            assert_eq!(s.text(rows[0].start..rows[0].end), "перший");
            assert_eq!(s.text(rows[1].start..rows[1].end), "другий ਊ ੀ");
            assert!(rows.iter().all(|r| !s.text(r.start..r.end).contains('\u{fffd}')));
        }
        let s = file("bom", b"\xEF\xBB\xBFab\nc", TextEncoding { encoding: encoding_rs::UTF_8, bom: true });
        assert_eq!(check(&s, 80, false)[0].start, 3);
    }

    #[test]
    fn many_lines_and_giants_in_the_index() {
        let mut t = String::new();
        for i in 0..5000 {
            t.push_str(&format!("line {i}\n"));
            if i % 1777 == 5 {
                t.push_str(&"g".repeat(200_000));
                t.push('\n');
            }
        }
        let s = file("many", t.as_bytes(), TextEncoding::default());
        let rope = Source::Text(TextRope::from_str(&t));
        for pos in (0..t.len()).step_by(37_001).chain([t.len()]) {
            assert_eq!(s.line_start(pos), rope.line_start(pos), "{pos}");
            assert_eq!(s.line_end(pos), rope.line_end(pos), "{pos}");
            assert_eq!(s.line_number(s.line_start(pos)), rope.line_number(rope.line_start(pos)));
        }
        for n in [0, 1, 6, 7, 255, 256, 257, 4000, 5002, 9999] {
            assert_eq!(s.line_offset(n), rope.line_offset(n), "{n}");
        }
    }

    #[test]
    fn a_filter_shows_only_its_lines() {
        let s = Source::Text(TextRope::from_str("a\nbb\nc\ndd\n"));
        let only = [2, 7];
        let r = Rows { source: &s, columns: 80, wrap: false, only: Some(&only) };
        let starts = |v: Vec<Row>| v.iter().map(|r| r.start).collect::<Vec<_>>();
        assert_eq!(starts(r.from(0, 9)), [2, 7]);
        assert_eq!(r.at(5).unwrap().start, 7);
        assert_eq!(r.at(99).unwrap().start, 7);
        assert_eq!(r.moved(7, -5).unwrap().start, 2);
        assert_eq!(r.at(8).unwrap().start, 7);
        assert!(Rows { only: Some(&[]), ..r }.at(0).is_none());
    }
}
