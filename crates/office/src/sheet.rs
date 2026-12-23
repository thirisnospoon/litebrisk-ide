//! The sheets of a spreadsheet as tab-separated text, read as a stream: a sheet of a million
//! rows is read as far as was asked for.
//!
//! Values are the ones saved in the file: formulas are not computed. Dates, times and percents
//! are written as such, other number formats are not applied.

use crate::package::{attr, child, main_part, relations, tree, Package};
use crate::xml::{Event, Reader};
use crate::Error;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// Text of a sheet, and of all its shared strings, is read up to this much.
const MAX_TEXT: usize = 256 << 20;
/// What Excel allows in a cell.
const MAX_CELL: usize = 32_767;
/// Cells farther right are not read (Excel has 16,384, the table draws this many).
const MAX_COLUMNS: usize = 4096;
/// Sheets listed.
const MAX_SHEETS: usize = 1000;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SheetRows {
    /// Tab-separated, with quotes where a cell needs them; an empty row is `""`.
    pub text: String,
    pub rows: usize,
    /// The sheet has more rows than these.
    pub more: bool,
}

/// The names of the sheets, in order.
pub fn sheets(path: &Path, cancel: &AtomicBool) -> Result<Vec<String>, Error> {
    let mut p = Package::open(path)?;
    if is_ods(path) {
        return ods_sheets(&mut p, cancel);
    }
    Ok(xlsx_sheets(&mut p)?.0.into_iter().map(|(name, _)| name).collect())
}

/// The first `limit` rows of a sheet. The file is opened anew: it is not held open between
/// the calls, so the program that edits it can save.
pub fn rows(path: &Path, sheet: usize, limit: usize, cancel: &AtomicBool) -> Result<SheetRows, Error> {
    let mut p = Package::open(path)?;
    if is_ods(path) {
        return ods_rows(&mut p, sheet, limit, cancel);
    }
    let (list, date1904) = xlsx_sheets(&mut p)?;
    let Some((_, part)) = list.into_iter().nth(sheet) else { return Ok(SheetRows::default()) };
    xlsx_rows(&mut p, &part, date1904, limit, cancel)
}

fn is_ods(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("ods"))
}

/// The rows written so far.
struct Out {
    text: String,
    rows: usize,
    limit: usize,
    /// Empty rows not written yet: those after the last filled one never are.
    empty: usize,
    row: Vec<String>,
    more: bool,
}

impl Out {
    fn new(limit: usize) -> Out {
        Out { text: String::new(), rows: 0, limit, empty: 0, row: Vec::new(), more: false }
    }

    fn cell(&mut self, column: usize, value: String) {
        if value.is_empty() || column >= MAX_COLUMNS {
            return;
        }
        if self.row.len() <= column {
            self.row.resize(column + 1, String::new());
        }
        self.row[column] = value;
    }

    /// Ends the row, written `times` times; false when no more fit.
    fn end_row(&mut self, times: usize) -> bool {
        if self.row.is_empty() {
            self.empty = self.empty.saturating_add(times);
            return true;
        }
        let full = |o: &Out| o.rows >= o.limit || o.text.len() >= MAX_TEXT;
        for _ in 0..std::mem::take(&mut self.empty) {
            if full(self) {
                self.more = true;
                return false;
            }
            self.text.push_str("\"\"\n");
            self.rows += 1;
        }
        let mut line = String::new();
        for (i, c) in self.row.drain(..).enumerate() {
            if i > 0 {
                line.push('\t');
            }
            field(&c, &mut line);
        }
        line.push('\n');
        for _ in 0..times {
            if full(self) {
                self.more = true;
                return false;
            }
            self.text.push_str(&line);
            self.rows += 1;
        }
        true
    }

    fn finish(self) -> SheetRows {
        SheetRows { text: self.text, rows: self.rows, more: self.more }
    }
}

fn field(cell: &str, out: &mut String) {
    let cut = cell.char_indices().nth(MAX_CELL).map_or(cell, |(i, _)| &cell[..i]);
    if !cut.contains(['\t', '\n', '\r', '"']) {
        out.push_str(cut);
        return;
    }
    out.push('"');
    let mut chars = cut.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => out.push_str("\"\""),
            '\r' if chars.peek() == Some(&'\n') => {}
            '\r' => out.push('\n'),
            c => out.push(c),
        }
    }
    out.push('"');
}

fn check(cancel: &AtomicBool) -> Result<(), Error> {
    if cancel.load(Ordering::Relaxed) {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}

/// Adds the text of the element just opened (elements inside it included, those named in
/// `skip` not) and reads to its end.
fn text_of<R: Read>(r: &mut Reader<R>, skip: &[&[u8]], out: &mut String) -> Result<(), Error> {
    let mut depth = 1;
    let mut skipped = 0;
    while depth > 0 {
        match r.read()? {
            Event::Open => {
                depth += 1;
                if skipped > 0 || skip.contains(&r.name()) {
                    skipped += 1;
                }
            }
            Event::Close => {
                depth -= 1;
                skipped = i32::max(skipped - 1, 0);
            }
            Event::Text if skipped == 0 && out.len() < MAX_CELL * 4 => out.push_str(&r.text()),
            Event::Text => {}
            Event::End => break,
        }
    }
    Ok(())
}

// --- Excel ---------------------------------------------------------------------------------

/// The sheets' names and parts, and whether dates count from 1904.
fn xlsx_sheets(p: &mut Package) -> Result<(Vec<(String, String)>, bool), Error> {
    let main = main_part(p, "xl/workbook.xml")?;
    let rels = relations(p, &main)?;
    let text = p.text(&main)?;
    let doc = tree(&text)?;
    let root = doc.root_element();
    let date1904 = child(root, "workbookPr").and_then(|n| attr(n, "date1904")).is_some_and(|v| matches!(v, "1" | "true"));
    let mut out = Vec::new();
    for s in child(root, "sheets").into_iter().flat_map(|s| s.children()).filter(|s| s.is_element()).take(MAX_SHEETS) {
        let id = s.attributes().find(|a| a.name() == "id" && a.namespace().is_some()).map(|a| a.value());
        let part = id.and_then(|id| rels.get(id)).filter(|(part, outside)| !outside && p.has(part));
        // A chart on a sheet of its own has no rows.
        if let Some((part, _)) = part.filter(|(p, _)| !p.contains("chartsheets/")) {
            out.push((attr(s, "name").unwrap_or_default().to_string(), part.clone()));
        }
    }
    Ok((out, date1904))
}

/// How a number is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Format {
    Plain,
    Date,
    Time,
    DateTime,
    /// With so many decimals.
    Percent(usize),
}

fn format_of(code: &str) -> Format {
    // Only the part for positive numbers, without literals, colors and conditions.
    let mut plain = String::new();
    let mut chars = code.chars();
    while let Some(c) = chars.next() {
        match c {
            ';' => break,
            '"' => while chars.next().is_some_and(|c| c != '"') {},
            '\\' | '_' | '*' => {
                chars.next();
            }
            '[' => {
                let inside: String = chars.by_ref().take_while(|c| *c != ']').collect();
                // `[h]:mm` is hours over a day.
                if matches!(inside.to_lowercase().as_str(), "h" | "hh" | "m" | "mm" | "s" | "ss") {
                    plain.push_str(&inside.to_lowercase());
                }
            }
            c => plain.extend(c.to_lowercase()),
        }
    }
    if plain.contains('%') {
        let decimals = plain.split_once('.').map_or(0, |(_, d)| d.chars().take_while(|c| matches!(c, '0' | '#' | '?')).count());
        return Format::Percent(decimals.min(10));
    }
    if plain.contains("general") {
        return Format::Plain;
    }
    let time = plain.contains('h') || plain.contains('s');
    let date = plain.contains('y') || plain.contains('d') || plain.contains('m') && !time;
    match (date, time) {
        (true, true) => Format::DateTime,
        (true, false) => Format::Date,
        (false, true) => Format::Time,
        (false, false) => Format::Plain,
    }
}

fn builtin_format(id: u32) -> Format {
    match id {
        9 => Format::Percent(0),
        10 => Format::Percent(2),
        14..=17 | 27..=31 | 34..=36 | 50..=54 | 57 | 58 => Format::Date,
        18..=21 | 32 | 33 | 45..=47 | 55 | 56 => Format::Time,
        22 => Format::DateTime,
        _ => Format::Plain,
    }
}

/// The number format of every cell style.
fn xlsx_formats(p: &mut Package, main: &str) -> Result<Vec<Format>, Error> {
    let dir = main.rsplit_once('/').map_or("", |(d, _)| d);
    let text = p.text_or_empty(&if dir.is_empty() { "styles.xml".to_string() } else { format!("{dir}/styles.xml") })?;
    let doc = tree(&text)?;
    let root = doc.root_element();
    let own: std::collections::HashMap<u32, Format> = child(root, "numFmts")
        .into_iter()
        .flat_map(|n| n.children())
        .filter_map(|n| Some((attr(n, "numFmtId")?.parse().ok()?, format_of(attr(n, "formatCode")?))))
        .collect();
    Ok(child(root, "cellXfs")
        .into_iter()
        .flat_map(|n| n.children())
        .filter(|n| n.is_element())
        .map(|n| {
            let id = attr(n, "numFmtId").and_then(|v| v.parse().ok()).unwrap_or(0);
            own.get(&id).copied().unwrap_or_else(|| builtin_format(id))
        })
        .collect())
}

/// The strings the cells point to, as ranges of one text.
#[derive(Default)]
struct Strings {
    text: String,
    ends: Vec<usize>,
}

impl Strings {
    fn read(p: &mut Package, main: &str, cancel: &AtomicBool) -> Result<Strings, Error> {
        let rels = relations(p, main)?;
        let part = rels.values().map(|(t, _)| t).find(|t| t.to_lowercase().ends_with("sharedstrings.xml")).cloned();
        let mut out = Strings::default();
        let Some(part) = part.filter(|t| p.has(t)) else { return Ok(out) };
        let mut r = Reader::new(p.stream(&part)?);
        loop {
            match r.read()? {
                Event::Open if r.name() == b"si" => {
                    let mut s = String::new();
                    // `rPh` is how to read the text above it aloud.
                    text_of(&mut r, &[b"rPh"], &mut s)?;
                    out.text.push_str(&s);
                    out.ends.push(out.text.len());
                    if out.text.len() > MAX_TEXT || out.ends.len() > MAX_TEXT / 8 {
                        return Err(Error::TooLarge);
                    }
                    if out.ends.len() % 1024 == 0 {
                        check(cancel)?;
                    }
                }
                Event::End => return Ok(out),
                _ => {}
            }
        }
    }

    fn get(&self, i: usize) -> &str {
        let start = if i == 0 { 0 } else { self.ends.get(i - 1).copied().unwrap_or(0) };
        self.ends.get(i).map_or("", |&end| &self.text[start..end])
    }
}

/// `BC12` → column 54 (from 0) and row 12.
fn cell_ref(s: &str) -> Option<(usize, usize)> {
    let letters = s.bytes().take_while(u8::is_ascii_alphabetic).count();
    if letters == 0 || letters > 3 {
        return None;
    }
    let column = s[..letters].bytes().fold(0, |n, b| n * 26 + (b.to_ascii_uppercase() - b'A') as usize + 1);
    Some((column - 1, s[letters..].parse().ok()?))
}

fn xlsx_rows(p: &mut Package, part: &str, date1904: bool, limit: usize, cancel: &AtomicBool) -> Result<SheetRows, Error> {
    let main = main_part(p, "xl/workbook.xml")?;
    let formats = xlsx_formats(p, &main)?;
    let strings = Strings::read(p, &main, cancel)?;
    let mut r = Reader::new(p.stream(part)?);
    let mut out = Out::new(limit);
    // Rows and cells may leave out where they are: next to the one before.
    let (mut last_row, mut column) = (0usize, 0usize);
    loop {
        match r.read()? {
            Event::Open if r.name() == b"row" => {
                check(cancel)?;
                let n = r.attr("r").and_then(|v| v.parse().ok()).filter(|n| *n > last_row).unwrap_or(last_row + 1);
                out.empty = out.empty.saturating_add(n - last_row - 1);
                (last_row, column) = (n, 0);
            }
            Event::Close if r.name() == b"row" => {
                if !out.end_row(1) {
                    break;
                }
            }
            Event::Open if r.name() == b"c" => {
                if let Some((c, _)) = r.attr("r").as_deref().and_then(cell_ref) {
                    column = c;
                }
                let kind = r.attr("t").unwrap_or_default();
                let format = r.attr("s").and_then(|s| s.parse::<usize>().ok()).and_then(|s| formats.get(s)).copied().unwrap_or(Format::Plain);
                let (value, formula) = xlsx_value(&mut r)?;
                out.cell(
                    column,
                    match kind.as_str() {
                        // Written by a program that does not count: better than an empty cell.
                        _ if value.is_empty() && !formula.is_empty() => format!("={formula}"),
                        "s" => value.trim().parse().map(|i| strings.get(i).to_string()).unwrap_or_default(),
                        "b" => (if value.trim() == "1" { "TRUE" } else { "FALSE" }).to_string(),
                        "" | "n" => number(value.trim(), format, date1904),
                        _ => value,
                    },
                );
                column += 1;
            }
            Event::Close if r.name() == b"sheetData" => break,
            Event::End => break,
            _ => {}
        }
    }
    Ok(out.finish())
}

/// The saved value of the cell just opened, and its formula.
fn xlsx_value<R: Read>(r: &mut Reader<R>) -> Result<(String, String), Error> {
    let (mut out, mut formula) = (String::new(), String::new());
    loop {
        match r.read()? {
            Event::Open if matches!(r.name(), b"v" | b"is") => text_of(r, &[b"rPh"], &mut out)?,
            Event::Open if r.name() == b"f" => text_of(r, &[], &mut formula)?,
            Event::Open => text_of(r, &[], &mut String::new())?,
            Event::Close | Event::End => return Ok((out, formula)),
            Event::Text => {}
        }
    }
}

fn number(raw: &str, format: Format, date1904: bool) -> String {
    let Ok(n) = raw.parse::<f64>() else { return raw.to_string() };
    match format {
        Format::Percent(d) => format!("{:.d$}%", n * 100.0),
        Format::Plain => plain_number(raw, n),
        f => date(n, f, date1904).unwrap_or_else(|| plain_number(raw, n)),
    }
}

/// A number as it was typed: files have `0.30000000000000004` for 0.3.
fn plain_number(raw: &str, n: f64) -> String {
    if raw.len() <= 15 && !raw.contains(['e', 'E']) {
        return raw.to_string();
    }
    let short: f64 = format!("{n:.14e}").parse().unwrap_or(n);
    if short != 0.0 && !(1e-9..1e21).contains(&short.abs()) {
        format!("{short:e}")
    } else {
        short.to_string()
    }
}

/// A serial date (days since 1899-12-30, or 1904-01-01) as `2026-02-28 13:45`.
fn date(serial: f64, format: Format, date1904: bool) -> Option<String> {
    if !(0.0..2_958_466.0).contains(&serial) {
        return None;
    }
    let seconds = (serial * 86_400.0).round() as i64;
    let (mut days, rest) = (seconds / 86_400, seconds % 86_400);
    let time = |h: i64| {
        let (m, s) = (rest / 60 % 60, rest % 60);
        if s == 0 {
            format!("{h:02}:{m:02}")
        } else {
            format!("{h:02}:{m:02}:{s:02}")
        }
    };
    if format == Format::Time {
        return Some(time(seconds / 3600));
    }
    if date1904 {
        days += 1462;
    } else if days < 60 {
        // Excel counts a February 29 in 1900.
        days += 1;
    }
    // Days since 0000-03-01, by the calendar's 400-year cycle.
    let z = days - 25_569 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + i64::from(m <= 2);
    let day = format!("{y:04}-{m:02}-{d:02}");
    Some(if format == Format::DateTime || rest != 0 { format!("{day} {}", time(rest / 3600)) } else { day })
}

// --- OpenDocument --------------------------------------------------------------------------

fn ods_sheets(p: &mut Package, cancel: &AtomicBool) -> Result<Vec<String>, Error> {
    let mut r = Reader::new(p.stream("content.xml")?);
    let mut out = Vec::new();
    let mut depth = 0;
    loop {
        match r.read()? {
            Event::Open if r.name() == b"table" => {
                if depth == 0 && out.len() < MAX_SHEETS {
                    out.push(r.attr("name").unwrap_or_default());
                }
                depth += 1;
            }
            Event::Close if r.name() == b"table" => depth -= 1,
            Event::Open if r.name() == b"table-row" => check(cancel)?,
            Event::End => return Ok(out),
            _ => {}
        }
    }
}

fn ods_rows(p: &mut Package, sheet: usize, limit: usize, cancel: &AtomicBool) -> Result<SheetRows, Error> {
    let mut r = Reader::new(p.stream("content.xml")?);
    let mut out = Out::new(limit);
    let (mut depth, mut seen) = (0, 0);
    let (mut column, mut times) = (0usize, 1usize);
    let repeated = |r: &Reader<_>, name: &str| r.attr(name).and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).max(1);
    loop {
        let event = r.read()?;
        if event == Event::End {
            break;
        }
        if event == Event::Open && r.name() == b"table" {
            seen += usize::from(depth == 0);
            depth += 1;
            continue;
        }
        if event == Event::Close && r.name() == b"table" {
            depth -= 1;
            if depth == 0 && seen == sheet + 1 {
                break;
            }
            continue;
        }
        if depth != 1 || seen != sheet + 1 {
            continue;
        }
        match event {
            Event::Open if r.name() == b"table-row" => {
                check(cancel)?;
                (column, times) = (0, repeated(&r, "number-rows-repeated"));
            }
            Event::Close if r.name() == b"table-row" => {
                if !out.end_row(times) {
                    break;
                }
            }
            Event::Open if matches!(r.name(), b"table-cell" | b"covered-table-cell") => {
                let n = repeated(&r, "number-columns-repeated");
                let text = ods_cell(&mut r)?;
                if !text.is_empty() {
                    for c in column..column.saturating_add(n).min(MAX_COLUMNS) {
                        out.cell(c, text.clone());
                    }
                }
                column = column.saturating_add(n);
            }
            _ => {}
        }
    }
    Ok(out.finish())
}

/// The text a cell shows, as saved by the program that wrote it.
fn ods_cell<R: Read>(r: &mut Reader<R>) -> Result<String, Error> {
    let mut out = String::new();
    let (mut depth, mut paragraphs) = (1, 0);
    while depth > 0 {
        match r.read()? {
            Event::Open => match r.name() {
                // Comments and pictures lie over the cell.
                b"annotation" | b"frame" | b"custom-shape" => text_of(r, &[], &mut String::new())?,
                name => {
                    match name {
                        b"p" => {
                            if paragraphs > 0 {
                                out.push('\n');
                            }
                            paragraphs += 1;
                        }
                        b"s" => {
                            let n = r.attr("c").and_then(|c| c.parse().ok()).unwrap_or(1).min(MAX_CELL);
                            out.extend(std::iter::repeat_n(' ', n));
                        }
                        b"tab" => out.push('\t'),
                        b"line-break" => out.push('\n'),
                        _ => {}
                    }
                    depth += 1;
                }
            },
            Event::Close => depth -= 1,
            // Between the paragraphs there are only line breaks of the file.
            Event::Text if paragraphs > 0 && depth > 1 && out.len() < MAX_CELL * 4 => out.push_str(&r.text()),
            Event::Text => {}
            Event::End => break,
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        for (code, f) in [
            ("General", Format::Plain),
            ("0.00", Format::Plain),
            ("yyyy\\-mm\\-dd", Format::Date),
            ("[$-409]d-mmm-yy;@", Format::Date),
            ("mmm", Format::Date),
            ("h:mm AM/PM", Format::Time),
            ("[h]:mm:ss", Format::Time),
            ("dd/mm/yyyy hh:mm", Format::DateTime),
            ("0.0%", Format::Percent(1)),
            ("#,##0.00 \"USD\"", Format::Plain),
            ("[Red]0;[Blue]d", Format::Plain),
        ] {
            assert_eq!(format_of(code), f, "{code}");
        }
    }

    #[test]
    fn numbers_and_dates() {
        let n = |raw: &str, f| number(raw, f, false);
        assert_eq!(n("0.30000000000000004", Format::Plain), "0.3");
        assert_eq!(n("1234567890123456", Format::Plain), "1234567890123460");
        assert_eq!(n("1E-20", Format::Plain), "1e-20");
        assert_eq!(n("007", Format::Plain), "007");
        assert_eq!(n("0.125", Format::Percent(1)), "12.5%");
        assert_eq!(n("1", Format::Date), "1900-01-01");
        assert_eq!(n("61", Format::Date), "1900-03-01");
        assert_eq!(n("46081.5", Format::Date), "2026-02-28 12:00");
        assert_eq!(n("46081", Format::DateTime), "2026-02-28 00:00");
        assert_eq!(n("1.5", Format::Time), "36:00");
        assert_eq!(n("-5", Format::Date), "-5");
        assert_eq!(number("0", Format::Date, true), "1904-01-01");
        assert_eq!(n("x", Format::Date), "x");
    }

    #[test]
    fn references() {
        assert_eq!(cell_ref("A1"), Some((0, 1)));
        assert_eq!(cell_ref("BC12"), Some((54, 12)));
        assert_eq!(cell_ref("1"), None);
        assert_eq!(cell_ref("ABCDE1"), None);
    }
}
