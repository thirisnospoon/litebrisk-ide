//! Reading a CSV or TSV file into a table: a line at a time, so its size does not matter, in
//! batches, in one transaction where the database has them.

use crate::kinds::{self, Kind};
use crate::{table_name, Connection, Driver, Tx};
use encoding_rs::Encoding;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// What is read to guess the form of a file.
const SAMPLE: usize = 256 * 1024;
/// How many rows types are guessed from.
const GUESS_ROWS: usize = 1000;
/// The longest record: a quote that is never closed does not read the whole file into memory.
const MAX_RECORD: usize = 16 * 1024 * 1024;
/// The most text of values in one INSERT.
const MAX_BATCH: usize = 512 * 1024;
/// How many skipped rows are named.
const MAX_NAMED: usize = 200;

/// The encodings offered; any other is met rarely enough to convert the file first.
pub const ENCODINGS: &[&Encoding] =
    &[encoding_rs::UTF_8, encoding_rs::WINDOWS_1252, encoding_rs::WINDOWS_1251, encoding_rs::WINDOWS_1250, encoding_rs::UTF_16LE, encoding_rs::UTF_16BE, encoding_rs::SHIFT_JIS, encoding_rs::GB18030];
pub const SEPARATORS: &[char] = &[',', ';', '\t', '|'];

#[derive(Clone, Debug, PartialEq)]
pub struct Format {
    pub encoding: &'static Encoding,
    pub separator: char,
    /// The first line has the names.
    pub header: bool,
}

/// A record of the file: its line (from 1) and fields. A field with nothing in it, not even
/// quotes, is NULL.
#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub line: u64,
    pub fields: Vec<Option<String>>,
}

pub struct Records<R> {
    input: R,
    decoder: encoding_rs::Decoder,
    separator: char,
    text: String,
    at: usize,
    line: u64,
    /// Bytes read so far.
    pub read: u64,
    ended: bool,
}

impl<R: Read> Records<R> {
    pub fn new(input: R, format: &Format) -> Self {
        // Also takes the byte order mark away.
        let decoder = format.encoding.new_decoder_with_bom_removal();
        Self { input, decoder, separator: format.separator, text: String::new(), at: 0, line: 1, read: 0, ended: false }
    }

    /// Reads on, dropping what was used.
    fn fill(&mut self) -> Result<(), String> {
        self.text.drain(..self.at);
        self.at = 0;
        if self.text.len() > MAX_RECORD {
            return Err(format!("Line {}: the record is longer than {} MB; a quote may not be closed", self.line, MAX_RECORD / (1024 * 1024)));
        }
        let mut buf = vec![0; 64 * 1024];
        let n = self.input.read(&mut buf).map_err(|e| e.to_string())?;
        self.read += n as u64;
        self.ended = n == 0;
        self.text.reserve(self.decoder.max_utf8_buffer_length(n).unwrap_or(n * 3 + 16));
        let _ = self.decoder.decode_to_string(&buf[..n], &mut self.text, self.ended);
        Ok(())
    }

    /// The record at the front of the text and where it ends. None: it goes on past what is read.
    fn parse(&self) -> Option<(Vec<Option<String>>, usize, u64)> {
        let s = &self.text[self.at..];
        let (mut fields, mut field, mut quoted, mut lines) = (Vec::new(), String::new(), false, 0);
        let mut chars = s.char_indices().peekable();
        let mut start = true;
        let mut close = |field: &mut String, quoted: &mut bool| {
            let f = std::mem::take(field);
            fields.push((*quoted || !f.is_empty()).then_some(f));
            *quoted = false;
        };
        loop {
            let Some((i, c)) = chars.next() else {
                if !self.ended {
                    return None;
                }
                close(&mut field, &mut quoted);
                return Some((fields, s.len(), lines));
            };
            match c {
                '"' if start => {
                    quoted = true;
                    loop {
                        match chars.next() {
                            None if !self.ended => return None,
                            // Not closed until the end of the file: the rest is the field.
                            None => break,
                            Some((_, '"')) => match chars.peek() {
                                Some((_, '"')) => {
                                    chars.next();
                                    field.push('"');
                                }
                                None if !self.ended => return None,
                                _ => break,
                            },
                            Some((_, c)) => {
                                lines += u64::from(c == '\n');
                                field.push(c);
                            }
                        }
                    }
                    start = false;
                }
                c if c == self.separator => {
                    close(&mut field, &mut quoted);
                    start = true;
                }
                '\n' | '\r' => {
                    let mut end = i + 1;
                    if c == '\r' {
                        match chars.peek() {
                            Some((_, '\n')) => end += 1,
                            None if !self.ended => return None,
                            _ => {}
                        }
                    }
                    close(&mut field, &mut quoted);
                    return Some((fields, end, lines + 1));
                }
                c => {
                    field.push(c);
                    start = false;
                }
            }
        }
    }
}

impl<R: Read> Iterator for Records<R> {
    type Item = Result<Record, String>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if self.at < self.text.len() {
                if let Some((fields, end, lines)) = self.parse() {
                    self.at += end;
                    let line = self.line;
                    self.line += lines;
                    // An empty line is no record.
                    if fields == [None] {
                        continue;
                    }
                    return Some(Ok(Record { line, fields }));
                }
            } else if self.ended {
                return None;
            }
            if let Err(e) = self.fill() {
                self.ended = true;
                self.text.clear();
                self.at = 0;
                return Some(Err(e));
            }
        }
    }
}

/// Guesses the encoding, the separator and whether the first line has names. `legacy`: what
/// this system uses for text that is not Unicode.
pub fn detect(path: &Path, legacy: &'static Encoding) -> Result<Format, String> {
    let mut sample = Vec::new();
    let f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    f.take(SAMPLE as u64).read_to_end(&mut sample).map_err(|e| e.to_string())?;
    let encoding = Encoding::for_bom(&sample).map(|(e, _)| e).unwrap_or_else(|| match std::str::from_utf8(&sample) {
        // A character may be cut by the end of the sample.
        Err(e) if e.error_len().is_some() || sample.len() < SAMPLE => legacy,
        _ => encoding_rs::UTF_8,
    });
    // The separator that gives the same number of fields, more than one, in most of the lines.
    let first = |separator: char| {
        let format = Format { encoding, separator, header: false };
        let records: Vec<Record> = Records::new(sample.as_slice(), &format).take(50).filter_map(Result::ok).collect();
        let width = records.first().map_or(0, |r| r.fields.len());
        let same = records.iter().filter(|r| r.fields.len() == width).count();
        (if width > 1 { same * 100 / records.len().max(1) } else { 0 }, width)
    };
    let tab = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("tsv") || e.eq_ignore_ascii_case("tab"));
    let separator = if tab { '\t' } else { SEPARATORS.iter().copied().rev().max_by_key(|&s| first(s)).filter(|&s| first(s).0 > 0).unwrap_or(',') };
    let mut format = Format { encoding, separator, header: false };
    let records: Vec<Record> = Records::new(sample.as_slice(), &format).take(GUESS_ROWS).filter_map(Result::ok).collect();
    format.header = looks_like_header(&records);
    Ok(format)
}

/// Names are texts, all given and all different, over a column that has something else, or at
/// least short words.
fn looks_like_header(records: &[Record]) -> bool {
    let Some((head, rest)) = records.split_first() else { return false };
    let names: Vec<&str> = head.fields.iter().flatten().map(|s| s.trim()).collect();
    let distinct: std::collections::HashSet<_> = names.iter().collect();
    if names.len() != head.fields.len() || distinct.len() != names.len() || names.iter().any(|n| guess([Some(*n)]) != Kind::Text) {
        return false;
    }
    let typed = (0..names.len()).any(|i| !matches!(guess(rest.iter().map(|r| r.fields.get(i)?.as_deref())), Kind::Text));
    typed || names.iter().all(|n| n.len() <= 40 && !n.contains(['.', '@', '/']))
}

/// The kind all the values read as; text when there are none.
fn guess<'a>(values: impl IntoIterator<Item = Option<&'a str>>) -> Kind {
    let mut kinds = vec![Kind::Integer, Kind::Decimal, Kind::Bool, Kind::Date, Kind::DateTime, Kind::Uuid];
    let mut any = false;
    for v in values.into_iter().flatten() {
        any = true;
        kinds.retain(|k| reads_as(*k, v));
        if kinds.is_empty() {
            return Kind::Text;
        }
    }
    if any { kinds[0] } else { Kind::Text }
}

fn reads_as(kind: Kind, v: &str) -> bool {
    let shape = |v: &str| v.chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect::<String>();
    match kind {
        // `007` is a code, not a number.
        Kind::Integer => kinds::fits(kind, v) && v.len() <= 18 && !(v.len() > 1 && v.trim_start_matches('-').starts_with('0')),
        Kind::Decimal => kinds::is_number(v) && !v.contains(['e', 'E']) && !(v.starts_with('0') && v.len() > 1 && !v.starts_with("0.")),
        Kind::Bool => matches!(v.to_ascii_lowercase().as_str(), "true" | "false" | "yes" | "no"),
        Kind::Date => shape(v) == "0000-00-00",
        Kind::DateTime => {
            let s = shape(v);
            (s.starts_with("0000-00-00 00:00") || s.starts_with("0000-00-00T00:00")) && v.len() <= 35
        }
        Kind::Uuid => v.len() == 36 && v.char_indices().all(|(i, c)| if matches!(i, 8 | 13 | 18 | 23) { c == '-' } else { c.is_ascii_hexdigit() }),
        _ => true,
    }
}

/// The beginning of a file as it reads with a format.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Preview {
    pub names: Vec<String>,
    pub kinds: Vec<Kind>,
    pub rows: Vec<Vec<Option<String>>>,
}

pub fn preview(path: &Path, format: &Format, rows: usize) -> Result<Preview, String> {
    let f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut records = Vec::new();
    for r in Records::new(f, format).take(GUESS_ROWS + 1) {
        records.push(r?.fields);
    }
    let head = if format.header && !records.is_empty() { Some(records.remove(0)) } else { None };
    let width = head.iter().chain(&records).map(Vec::len).max().unwrap_or(0);
    let mut names: Vec<String> = Vec::new();
    for i in 0..width {
        let name = head.as_ref().and_then(|h| h.get(i)?.as_deref()).map(str::trim).filter(|n| !n.is_empty()).map_or_else(|| format!("column{}", i + 1), str::to_string);
        let mut unique = name.clone();
        let mut n = 2;
        while names.iter().any(|x| x.eq_ignore_ascii_case(&unique)) {
            unique = format!("{name}_{n}");
            n += 1;
        }
        names.push(unique);
    }
    let kinds = (0..width).map(|i| guess(records.iter().map(|r| r.get(i)?.as_deref()))).collect();
    records.truncate(rows);
    Ok(Preview { names, kinds, rows: records })
}

/// A column of the table and the field of the file it takes.
#[derive(Clone, Debug, PartialEq)]
pub struct Mapped {
    pub field: usize,
    pub name: String,
    pub type_name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub schema: String,
    pub table: String,
    /// The table is made first.
    pub create: bool,
    pub columns: Vec<Mapped>,
    /// How many fields a record has; another number makes it a bad one.
    pub width: usize,
    /// Leave bad rows out; else the first one ends the import, and nothing of it stays where
    /// there are transactions.
    pub skip_bad: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub inserted: u64,
    pub skipped: u64,
    /// The first of the skipped rows: line and reason.
    pub reasons: Vec<(u64, String)>,
}

/// Where an import is: bytes of the file read, rows inserted.
pub type Progress<'a> = &'a mut dyn FnMut(u64, u64);

struct Job<'a> {
    conn: &'a mut dyn Connection,
    table: String,
    columns: Vec<(String, Kind)>,
    skip_bad: bool,
    cancel: &'a AtomicBool,
    report: Report,
}

/// Reads the file into the table. An error means that nothing stayed, unless the database has
/// no transactions (`spec().transactions`), which the caller says beforehand.
pub fn run(conn: &mut dyn Connection, path: &Path, format: &Format, target: &Target, cancel: &AtomicBool, progress: Progress) -> Result<Report, String> {
    if target.columns.is_empty() {
        return Err("No column is chosen".into());
    }
    let f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let driver = conn.driver();
    let spec = driver.spec();
    let table = table_name(driver, &target.schema, &target.table);
    let columns: Vec<(String, String, bool)> = target.columns.iter().map(|c| (c.name.clone(), c.type_name.clone(), true)).collect();
    let create = kinds::create_table(driver, &table, &columns, &[], &[]);
    let inside = kinds::ddl_in_transactions(driver);
    if target.create && !inside {
        conn.run(&create, 0)?;
    }
    if spec.transactions {
        conn.transaction(Tx::Begin)?;
    }
    let made = if target.create && inside { conn.run(&create, 0).map(drop) } else { Ok(()) };
    let columns = target.columns.iter().map(|c| (c.name.clone(), Kind::of(&c.type_name))).collect();
    let mut job = Job { conn, table, columns, skip_bad: target.skip_bad, cancel, report: Report::default() };
    let done = made.and_then(|()| job.read(Records::new(f, format), format.header, target, progress));
    let Job { conn, table, report, .. } = job;
    let done = match done {
        Ok(()) if spec.transactions => conn.transaction(Tx::Commit),
        r => r,
    };
    if let Err(e) = done {
        // The statement a cancel stops fails with the words of its database.
        let e = if cancel.load(Ordering::Relaxed) { "Cancelled".into() } else { e };
        if spec.transactions {
            // The error to show is the one that led here.
            let _ = conn.transaction(Tx::Rollback);
        }
        if target.create && !inside {
            let _ = conn.run(&format!("DROP TABLE {table}"), 0);
        }
        return Err(if spec.transactions || target.create || report.inserted == 0 { e } else { format!("{e}\n{} rows were inserted before that and stay: {} has no transactions", report.inserted, spec.title) });
    }
    Ok(report)
}

impl Job<'_> {
    fn read<R: Read>(&mut self, mut records: Records<R>, header: bool, target: &Target, progress: Progress) -> Result<(), String> {
        let most = self.conn.driver().spec().insert_rows;
        let (mut batch, mut size) = (Vec::new(), 0);
        let mut first = header;
        while let Some(r) = records.next() {
            let r = r?;
            if std::mem::take(&mut first) {
                continue;
            }
            if self.cancel.load(Ordering::Relaxed) {
                return Err("Cancelled".into());
            }
            match self.values(&r, target) {
                Ok(row) => {
                    size += crate::row_size(&row);
                    batch.push((r.line, row));
                }
                Err(e) => self.bad(r.line, e)?,
            }
            if batch.len() >= most || size > MAX_BATCH {
                self.insert(std::mem::take(&mut batch))?;
                size = 0;
                progress(records.read, self.report.inserted);
            }
        }
        self.insert(batch)?;
        progress(records.read, self.report.inserted);
        Ok(())
    }

    fn bad(&mut self, line: u64, reason: String) -> Result<(), String> {
        if !self.skip_bad {
            return Err(format!("Line {line}: {reason}"));
        }
        self.report.skipped += 1;
        if self.report.reasons.len() < MAX_NAMED {
            self.report.reasons.push((line, reason));
        }
        Ok(())
    }

    fn values(&self, r: &Record, target: &Target) -> Result<Vec<Option<String>>, String> {
        if r.fields.len() != target.width {
            return Err(format!("{} fields instead of {}", r.fields.len(), target.width));
        }
        let value = |(m, (_, kind)): (&Mapped, &(String, Kind))| {
            let v = r.fields.get(m.field).cloned().flatten();
            let v = if *kind == Kind::Text { v } else { v.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()) };
            match &v {
                Some(x) if !kinds::fits(*kind, x) => Err(format!("{}: '{}' is not of the type {}", m.name, x.chars().take(60).collect::<String>(), m.type_name)),
                _ => Ok(v),
            }
        };
        target.columns.iter().zip(&self.columns).map(value).collect()
    }

    fn insert(&mut self, batch: Vec<(u64, Vec<Option<String>>)>) -> Result<(), String> {
        if batch.is_empty() {
            return Ok(());
        }
        let spec = self.conn.driver().spec();
        // Only a part of the transaction is undone, so the good rows of the batch can go again
        // one by one. Without that a row the database refuses ends the import.
        let retry = self.skip_bad && spec.savepoints;
        let (lines, rows): (Vec<u64>, Vec<_>) = batch.into_iter().unzip();
        let e = match self.guarded(&rows, retry) {
            Ok(()) => return Ok(()),
            Err(e) => e,
        };
        if !retry {
            return Err(if lines.len() == 1 { format!("Line {}: {e}", lines[0]) } else { format!("Lines {} to {}: {e}", lines[0], lines[lines.len() - 1]) });
        }
        for (line, row) in lines.into_iter().zip(rows) {
            match self.guarded(&[row], true) {
                // Not a row to leave out: a cancel stopped it.
                Err(e) if self.cancel.load(Ordering::Relaxed) => return Err(e),
                Err(e) => self.bad(line, e.lines().next().unwrap_or_default().to_string())?,
                Ok(()) => {}
            }
        }
        Ok(())
    }

    fn guarded(&mut self, rows: &[Vec<Option<String>>], savepoint: bool) -> Result<(), String> {
        let sql = kinds::insert(self.conn.driver(), &self.table, &self.columns, rows);
        if savepoint {
            self.conn.run("SAVEPOINT litebrisk_import", 0)?;
        }
        let r = self.conn.run(&sql, 0);
        if savepoint {
            if r.is_err() {
                self.conn.run("ROLLBACK TO SAVEPOINT litebrisk_import", 0)?;
            }
            self.conn.run("RELEASE SAVEPOINT litebrisk_import", 0)?;
        }
        r?;
        self.report.inserted += rows.len() as u64;
        Ok(())
    }
}

/// The columns of a new table for a file.
pub fn new_columns(driver: Driver, p: &Preview) -> Vec<Mapped> {
    p.names.iter().zip(&p.kinds).enumerate().map(|(field, (name, kind))| Mapped { field, name: name.clone(), type_name: kind.type_name(driver).into() }).collect()
}

/// The columns of a table that is there, each with the field of the same name; without names,
/// in order.
pub fn match_columns(columns: &[crate::Column], p: &Preview, named: bool) -> Vec<Option<usize>> {
    let plain = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    let by_name = |c: &crate::Column| p.names.iter().position(|n| plain(n) == plain(&c.name) && !plain(n).is_empty());
    columns.iter().enumerate().map(|(i, c)| if named { by_name(c) } else { (i < p.names.len()).then_some(i) }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(text: &str, separator: char) -> Vec<(u64, Vec<Option<String>>)> {
        let f = Format { encoding: encoding_rs::UTF_8, separator, header: false };
        // Three bytes at a time, so every form is met at the end of what is read.
        struct Slow<'a>(&'a [u8]);
        impl Read for Slow<'_> {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let n = self.0.len().min(3);
                buf[..n].copy_from_slice(&self.0[..n]);
                self.0 = &self.0[n..];
                Ok(n)
            }
        }
        Records::new(Slow(text.as_bytes()), &f).map(|r| r.unwrap()).map(|r| (r.line, r.fields)).collect()
    }

    #[test]
    fn records() {
        let s = |v: &str| Some(v.to_string());
        assert_eq!(all("a,b\r\n\"x \"\"q\"\"\r\ny\",\n\n,\"\"\rЖ,😀", ','), [
            (1, vec![s("a"), s("b")]),
            (2, vec![s("x \"q\"\r\ny"), None]),
            (5, vec![None, s("")]),
            (6, vec![s("Ж"), s("😀")]),
        ]);
        assert_eq!(all("", ','), []);
        assert_eq!(all("a\"b\t\"open", '\t'), [(1, vec![s("a\"b"), s("open")])]);
    }

    fn file(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("litebrisk-csv-{}-{name}", crate::new_id()));
        std::fs::write(&p, bytes).unwrap();
        p
    }

    #[test]
    fn guesses_the_form() {
        let p = file("a.csv", b"\xef\xbb\xbfid;name;when;ok;code\n1;a,b;2024-01-02;true;007\n-2;;2024-01-03;no;010\n");
        let f = detect(&p, encoding_rs::WINDOWS_1251).unwrap();
        assert_eq!(f, Format { encoding: encoding_rs::UTF_8, separator: ';', header: true });
        let v = preview(&p, &f, 1).unwrap();
        assert_eq!((v.names.join(" "), v.rows.len()), ("id name when ok code".into(), 1));
        assert_eq!(v.kinds, [Kind::Integer, Kind::Text, Kind::Date, Kind::Bool, Kind::Text]);
        let p = file("b.csv", &encoding_rs::WINDOWS_1251.encode("имя,город\nИван,Киев\n").0);
        let f = detect(&p, encoding_rs::WINDOWS_1251).unwrap();
        assert_eq!((f.encoding, preview(&p, &f, 5).unwrap().names), (encoding_rs::WINDOWS_1251, vec!["имя".to_string(), "город".into()]));
        let p = file("c.csv", b"1,2\n3,4\n");
        let f = detect(&p, encoding_rs::UTF_8).unwrap();
        assert!(!f.header);
        assert_eq!(preview(&p, &f, 5).unwrap().names, ["column1", "column2"]);
        let p = file("d.csv", b"");
        assert_eq!(preview(&p, &detect(&p, encoding_rs::UTF_8).unwrap(), 5).unwrap(), Preview::default());
    }

    #[test]
    fn into_sqlite() {
        let mut c = crate::sqlite::connect(&file("x.db", b""), false).unwrap();
        let mut text = String::from("id,n,note\n");
        for i in 1..=3000 {
            text.push_str(&format!("{i},{},\"it's {i}\"\n", if i == 1500 { "abc".into() } else { i.to_string() }));
        }
        text.push_str("3001,1\n");
        // Taken already: only the database knows.
        text.push_str("7,1,again\n");
        let p = file("in.csv", text.as_bytes());
        let format = detect(&p, encoding_rs::UTF_8).unwrap();
        c.run("create table t(id integer primary key, n integer, note text)", 0).unwrap();
        let columns = ["id", "n", "note"].iter().enumerate().map(|(field, n)| Mapped { field, name: n.to_string(), type_name: if *n == "note" { "text".into() } else { "integer".into() } }).collect();
        let mut target = Target { schema: "main".into(), table: "t".into(), create: false, columns, width: 3, skip_bad: false };
        let go = AtomicBool::new(false);
        let count = |c: &mut dyn Connection| c.run("select count(*) from t", 1).unwrap().rows[0][0].clone().unwrap();
        let e = run(&mut c, &p, &format, &target, &go, &mut |_, _| {}).unwrap_err();
        assert_eq!((e.as_str(), count(&mut c)), ("Line 1501: n: 'abc' is not of the type integer", "0".into()));
        target.skip_bad = true;
        let mut calls = 0;
        let r = run(&mut c, &p, &format, &target, &go, &mut |_, _| calls += 1).unwrap();
        assert_eq!((r.inserted, r.skipped, count(&mut c)), (2999, 3, "2999".into()));
        assert_eq!(r.reasons.iter().map(|r| r.0).collect::<Vec<_>>(), [1501, 3002, 3003]);
        assert!(calls > 3 && r.reasons[2].1.contains("UNIQUE"));
        // A new table goes with a failed import; a cancel leaves nothing.
        let pv = preview(&p, &format, 1).unwrap();
        let new = Target { table: "made".into(), create: true, columns: new_columns(Driver::Sqlite, &pv), skip_bad: false, ..target.clone() };
        go.store(true, Ordering::Relaxed);
        assert_eq!(run(&mut c, &p, &format, &new, &go, &mut |_, _| {}).unwrap_err(), "Cancelled");
        assert!(c.run("select * from made", 1).unwrap_err().contains("no such table"));
        go.store(false, Ordering::Relaxed);
        let new = Target { skip_bad: true, ..new };
        assert_eq!(run(&mut c, &p, &format, &new, &go, &mut |_, _| {}).unwrap().inserted, 3000);
        // A refusal that only speaks of a cancel is one of its row.
        c.run("create trigger no before insert on t when new.id = 5 begin select raise(abort, 'Cancelled orders are closed'); end", 0).unwrap();
        c.run("delete from t", 0).unwrap();
        let r = run(&mut c, &p, &format, &target, &go, &mut |_, _| {}).unwrap();
        assert_eq!((r.inserted, r.skipped), (2998, 4));
    }

    #[test]
    fn matches_names() {
        let c = |n: &str| crate::Column { name: n.into(), type_name: String::new(), nullable: true, primary_key: false };
        let p = Preview { names: vec!["User Name".into(), "ID".into()], ..Default::default() };
        assert_eq!(match_columns(&[c("id"), c("user_name"), c("x")], &p, true), [Some(1), Some(0), None]);
        assert_eq!(match_columns(&[c("id"), c("user_name"), c("x")], &p, false), [Some(0), Some(1), None]);
    }
}
