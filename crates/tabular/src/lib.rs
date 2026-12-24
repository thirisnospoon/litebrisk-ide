//! CSV, TSV and other delimiter-separated text. The text itself is never copied: a [`Table`]
//! keeps where each row starts and splits a row into fields when it is asked for, so a file
//! of a million rows costs four bytes per row on top of its text.
//!
//! The rules are those of RFC 4180, read leniently: a field that starts with `"` runs to its
//! closing quote, over line breaks too, and `""` in it is one quote. A quote with no proper
//! closing one (`6" pipe`, a file cut in half) is an ordinary character, so one stray quote
//! does not swallow the rest of the file. Rows may have different numbers of fields.

mod arrange;
mod columns;
pub mod compare;

pub use arrange::{Arrange, Sort};
pub use columns::{scan, ColumnSync, Point};

use std::borrow::Cow;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

/// A quoted field is looked at this far for its closing quote.
const MAX_QUOTED: usize = 256 * 1024;
/// How much of a text the delimiter is detected from.
const SNIFF_BYTES: usize = 32 * 1024;
const SNIFF_ROWS: usize = 50;
/// Fields of a row past this many stay together in the last one.
pub const MAX_COLUMNS: usize = 4096;

const DELIMITERS: &[u8] = b",;\t|";

/// Whether the file is delimiter-separated text by its extension.
pub fn is_table_path(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| ["csv", "tsv", "tab", "psv"].iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// The delimiter of `text`: the one that splits its first rows into the same number of fields
/// most often, a comma when none does. Rows of one field say nothing.
pub fn detect_delimiter(text: &str) -> u8 {
    let mut end = text.len().min(SNIFF_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let b = &text.as_bytes()[..end];
    let score = |delim: u8| {
        let mut counts: Vec<usize> = Vec::new();
        let mut at = bom(text);
        while at < b.len() && counts.len() < SNIFF_ROWS {
            let (next, fields) = skip_row(b, at, delim);
            // The last row may be cut by the limit.
            if next == b.len() && end < text.len() && !counts.is_empty() {
                break;
            }
            if !blank(&b[at..next]) {
                counts.push(fields);
            }
            at = next;
        }
        let same = |n: usize| counts.iter().filter(|&&c| c == n).count();
        let (fields, rows) = counts.iter().map(|&n| (n, same(n))).filter(|(n, _)| *n > 1).max_by_key(|&(n, rows)| (rows, n)).unwrap_or((1, 0));
        (rows, fields)
    };
    let mut best = (b',', (0, 1));
    for &d in DELIMITERS {
        let s = score(d);
        if s > best.1 {
            best = (d, s);
        }
    }
    best.0
}

/// Bytes of a byte order mark at the start of `text`.
fn bom(text: &str) -> usize {
    if text.starts_with('\u{feff}') {
        '\u{feff}'.len_utf8()
    } else {
        0
    }
}

fn blank(row: &[u8]) -> bool {
    row.iter().all(|c| matches!(c, b'\n' | b'\r'))
}

/// The closing quote of the field that opens at `open`, when it has a proper one: followed by
/// a delimiter, a line end or the end of the text, not too far away.
fn closing_quote(b: &[u8], open: usize, delim: u8) -> Option<usize> {
    let limit = b.len().min(open + MAX_QUOTED);
    let mut i = open + 1;
    while i < limit {
        if b[i] == b'"' {
            match b.get(i + 1) {
                Some(b'"') => i += 1,
                None | Some(b'\n' | b'\r') => return Some(i),
                Some(&c) if c == delim => return Some(i),
                Some(_) => return None,
            }
        }
        i += 1;
    }
    None
}

/// Where the field that starts at `at` ends (its delimiter, its line's `\n`, or the end of
/// the text), and whether it is quoted.
fn field_end(b: &[u8], at: usize, delim: u8) -> (usize, bool) {
    let close = if b.get(at) == Some(&b'"') { closing_quote(b, at, delim) } else { None };
    let from = close.map_or(at, |c| c + 1);
    let end = b[from..].iter().position(|&c| c == delim || c == b'\n').map_or(b.len(), |n| from + n);
    (end, close.is_some())
}

/// The start of the row after the one at `at`, and how many fields this one has.
fn skip_row(b: &[u8], mut at: usize, delim: u8) -> (usize, usize) {
    let mut fields = 1;
    loop {
        let (end, _) = field_end(b, at, delim);
        match b.get(end) {
            Some(&c) if c == delim => {
                fields += 1;
                at = end + 1;
            }
            Some(_) => return (end + 1, fields),
            None => return (b.len(), fields),
        }
    }
}

/// One field of a row: its text without the surrounding quotes, as a range of the table's text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Field {
    start: u32,
    end: u32,
    /// `""` in it stands for one quote.
    quoted: bool,
}

impl Field {
    pub fn range(&self) -> Range<usize> {
        self.start as usize..self.end as usize
    }
}

/// The text is over 4 GB: positions in it do not fit the index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TooLarge;

/// An index of the rows of a delimiter-separated text. Blank lines are not rows.
#[derive(Debug)]
pub struct Table {
    text: Arc<str>,
    delimiter: u8,
    rows: Vec<u32>,
    columns: usize,
}

impl Table {
    /// Indexes `text` (a linear scan: run it off the UI thread).
    pub fn parse(text: Arc<str>, delimiter: u8) -> Result<Table, TooLarge> {
        if u32::try_from(text.len()).is_err() {
            return Err(TooLarge);
        }
        let b = text.as_bytes();
        let mut rows = Vec::new();
        let mut columns = 0;
        let mut at = bom(&text);
        while at < b.len() {
            let (next, fields) = skip_row(b, at, delimiter);
            if !blank(&b[at..next]) {
                rows.push(at as u32);
                columns = columns.max(fields);
            }
            at = next;
        }
        rows.shrink_to_fit();
        Ok(Table { text, delimiter, rows, columns: columns.min(MAX_COLUMNS) })
    }

    pub fn delimiter(&self) -> u8 {
        self.delimiter
    }

    /// Rows of the text, a header row included.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// The most fields a row has.
    pub fn columns(&self) -> usize {
        self.columns
    }

    /// The fields of a row, in order; an uneven row has fewer than [`Table::columns`].
    pub fn fields(&self, row: usize) -> impl Iterator<Item = Field> + '_ {
        let b = self.text.as_bytes();
        let mut at = self.rows.get(row).map(|&r| r as usize);
        let mut n = 0;
        std::iter::from_fn(move || {
            let start = at?;
            n += 1;
            if n == MAX_COLUMNS {
                at = None;
                let (next, _) = skip_row(b, start, self.delimiter);
                return Some(self.field(start, trim_line_end(b, start, next), false));
            }
            let (end, quoted) = field_end(b, start, self.delimiter);
            at = (b.get(end) == Some(&self.delimiter)).then_some(end + 1);
            let end = if at.is_some() { end } else { trim_line_end(b, start, end) };
            Some(self.field(start, end, quoted))
        })
    }

    fn field(&self, start: usize, end: usize, quoted: bool) -> Field {
        // Text after the closing quote (none in a proper file) keeps the quotes in view.
        let inner = quoted && end >= start + 2 && self.text.as_bytes()[end - 1] == b'"';
        let (s, e) = if inner { (start + 1, end - 1) } else { (start, end) };
        Field { start: s as u32, end: e as u32, quoted: inner }
    }

    fn raw(&self, f: Field) -> &str {
        self.text.get(f.range()).unwrap_or_default()
    }

    /// The field's value.
    pub fn value(&self, f: Field) -> Cow<'_, str> {
        let raw = self.raw(f);
        if f.quoted && raw.contains("\"\"") {
            Cow::Owned(raw.replace("\"\"", "\""))
        } else {
            Cow::Borrowed(raw)
        }
    }

    /// Whether the first row looks like the names of the columns: texts, no numbers.
    pub fn has_header(&self) -> bool {
        let mut named = false;
        for f in self.fields(0) {
            let name = self.raw(f).trim();
            if number(name).is_some() {
                return false;
            }
            named |= !name.is_empty();
        }
        named && self.len() > 1
    }

    /// `columns` of `rows` separated by tabs, for a spreadsheet; a single value as it is.
    pub fn tsv(&self, rows: &[usize], columns: Range<usize>) -> String {
        let alone = rows.len() == 1 && columns.len() == 1;
        let mut out = String::new();
        for (i, &r) in rows.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            let mut fields = self.fields(r).skip(columns.start);
            for c in columns.clone() {
                if c > columns.start {
                    out.push('\t');
                }
                let Some(f) = fields.next() else { continue };
                let v = self.value(f);
                if !alone && v.contains(['\t', '\n', '\r', '"']) {
                    out.push('"');
                    out.push_str(&v.replace('"', "\"\""));
                    out.push('"');
                } else {
                    out.push_str(&v);
                }
            }
        }
        out
    }

    /// The first `max` characters of the field's value: enough to draw a cell, whatever the
    /// field's size.
    pub fn preview(&self, f: Field, max: usize) -> String {
        let raw = self.raw(f);
        // Twice as many, for doubled quotes.
        let cut = raw.char_indices().nth(max.saturating_mul(2)).map_or(raw.len(), |(i, _)| i);
        self.value(Field { end: f.start + cut as u32, ..f }).chars().take(max).collect()
    }
}

/// The first `max` characters of the name of `column`: its field in the first row that has
/// something in it. None for an empty one, and when that row is numbers, not names.
pub fn column_name(text: &str, delimiter: u8, column: usize, max: usize) -> Option<String> {
    let b = text.as_bytes();
    let mut at = bom(text);
    // Blank lines are not rows; a file of nothing but them is not read to its end.
    for _ in 0..100 {
        let end = b[at..].iter().position(|&c| c == b'\n').map_or(b.len(), |n| at + n + 1);
        if !blank(&b[at..end]) {
            break;
        }
        at = end;
    }
    let mut name = None;
    for c in 0..MAX_COLUMNS {
        let (end, quoted) = field_end(b, at, delimiter);
        let last = b.get(end) != Some(&delimiter);
        let stop = if last { trim_line_end(b, at, end) } else { end };
        let inner = quoted && stop >= at + 2;
        let raw = if inner { text.get(at + 1..stop - 1) } else { text.get(at..stop) }.unwrap_or_default().trim();
        if number(raw).is_some() {
            return None;
        }
        if c == column && !raw.is_empty() {
            let short: String = raw.chars().take(max * 2).collect();
            name = Some(short.replace("\"\"", "\"").chars().take(max).collect());
        }
        if last {
            break;
        }
        at = end + 1;
    }
    name
}

/// `end` without the `\n`, `\r\n` or `\r` before it.
fn trim_line_end(b: &[u8], start: usize, mut end: usize) -> usize {
    if end > start && b[end - 1] == b'\n' {
        end -= 1;
    }
    if end > start && b[end - 1] == b'\r' {
        end -= 1;
    }
    end
}

/// A number as spreadsheets write it: `12`, `-3.5e4`, `1,234.5` and, with a decimal comma,
/// `3,14`.
pub fn number(s: &str) -> Option<f64> {
    let s = s.trim();
    let first = s.bytes().find(|c| !matches!(c, b'+' | b'-'))?;
    // Not `inf`, `nan` and the like.
    if !(first.is_ascii_digit() || matches!(first, b'.' | b',')) {
        return None;
    }
    if !s.contains(',') {
        return s.parse().ok();
    }
    let digits = s.trim_start_matches(['+', '-']);
    let whole = digits.split('.').next().unwrap_or(digits);
    let mut groups = whole.split(',');
    let head = groups.next().unwrap_or_default();
    let thousands = (1..=3).contains(&head.len()) && head != "0" && groups.all(|g| g.len() == 3 && g.bytes().all(|c| c.is_ascii_digit()));
    if thousands {
        s.replace(',', "").parse().ok()
    } else if s.matches(',').count() == 1 && !s.contains('.') {
        s.replace(',', ".").parse().ok()
    } else {
        None
    }
}

#[cfg(test)]
mod tests;
