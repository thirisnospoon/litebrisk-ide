//! Statement splitting for consoles: `;` outside strings, quoted identifiers, comments and
//! PostgreSQL dollar-quoted bodies.

use crate::Driver;
use std::ops::Range;

/// What the scanner met.
enum Piece {
    /// A string literal or quoted identifier, a comment, or a dollar-quoted body.
    Opaque,
    Semicolon,
    Code,
}

/// Walks `sql` piece by piece: `f(range, piece)` for each.
fn scan(sql: &str, driver: Driver, mut f: impl FnMut(Range<usize>, Piece)) {
    let b = sql.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let end = match b[i] {
            b'\'' | b'"' | b'`' => skip_quoted(b, i, backslash_escapes(b, i, driver)),
            b'-' if b.get(i + 1) == Some(&b'-') => skip_line(b, i),
            b'/' if b.get(i + 1) == Some(&b'*') => match sql[i + 2..].find("*/") {
                Some(p) => i + 2 + p + 2,
                None => b.len(),
            },
            b'[' if driver == Driver::SqlServer => skip_bracketed(b, i),
            b'$' if matches!(driver, Driver::Postgres | Driver::DuckDb) => skip_dollar(sql, i),
            b';' => {
                f(i..i + 1, Piece::Semicolon);
                i += 1;
                continue;
            }
            _ => {
                let n = sql[i..].chars().next().map_or(1, char::len_utf8);
                f(i..i + n, Piece::Code);
                i += n;
                continue;
            }
        };
        if end == i + 1 && b[i] == b'$' {
            f(i..end, Piece::Code);
        } else {
            f(i..end, Piece::Opaque);
        }
        i = end;
    }
}

/// Does a backslash escape the next character in the string starting at `i`? Always in
/// MySQL and ClickHouse strings; in PostgreSQL and DuckDB only in `E'…'` (standard strings
/// take `\` literally).
fn backslash_escapes(b: &[u8], i: usize, driver: Driver) -> bool {
    match driver {
        Driver::Mysql => b[i] != b'`',
        Driver::Clickhouse => true,
        Driver::Postgres | Driver::DuckDb => {
            let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
            b[i] == b'\'' && i >= 1 && matches!(b[i - 1], b'e' | b'E') && (i < 2 || !word(b[i - 2]))
        }
        _ => false,
    }
}

/// Byte ranges of the statements in `sql`, trimmed, without the trailing `;`.
/// Fragments with nothing but comments are dropped.
pub fn split_statements(sql: &str, driver: Driver) -> Vec<Range<usize>> {
    match driver {
        Driver::Redis => return command_lines(sql),
        Driver::MongoDb => return expressions(sql),
        Driver::SqlServer => {
            let batches = batches(sql).into_iter();
            return batches.flat_map(|b| if is_whole(&sql[b.clone()]) { trimmed(sql, b, driver).into_iter().collect() } else { at_semicolons(sql, b, driver) }).collect();
        }
        _ => {}
    }
    at_semicolons(sql, 0..sql.len(), driver)
}

fn at_semicolons(sql: &str, part: Range<usize>, driver: Driver) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = part.start;
    scan(&sql[part.clone()], driver, |r, p| {
        if let Piece::Semicolon = p {
            let r = r.start + part.start..r.end + part.start;
            if inside_trigger_body(&sql[start..r.start], driver) {
                return;
            }
            out.extend(trimmed(sql, start..r.start, driver));
            start = r.end;
        }
    });
    out.extend(trimmed(sql, start..part.end, driver));
    out
}

/// The parts of a T-SQL script between the lines with nothing but `GO`.
fn batches(sql: &str) -> Vec<Range<usize>> {
    let (mut out, mut start, mut at) = (Vec::new(), 0, 0);
    // A GO inside a comment or a string is not one.
    let code = code_only(sql, Driver::SqlServer);
    for line in code.split_inclusive('\n') {
        if line.trim().eq_ignore_ascii_case("go") {
            out.push(start..at);
            start = at + line.len();
        }
        at += line.len();
    }
    out.push(start..sql.len());
    out
}

/// Statements that only work together: variables live as long as their batch, and the body of
/// a procedure has semicolons of its own.
fn is_whole(batch: &str) -> bool {
    let code = code_only(batch, Driver::SqlServer).to_ascii_lowercase();
    let words: Vec<&str> = code.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| !w.is_empty()).collect();
    words.iter().enumerate().any(|(i, w)| match *w {
        "declare" | "while" | "if" | "procedure" | "proc" | "function" | "trigger" => true,
        "begin" => !words.get(i + 1).is_some_and(|n| matches!(*n, "tran" | "transaction")),
        _ => false,
    })
}

/// Redis: a command a line; `#` starts a comment.
fn command_lines(text: &str) -> Vec<Range<usize>> {
    let mut at = 0;
    let lines = text.split_inclusive('\n').map(|l| {
        at += l.len();
        at - l.len()..at
    });
    lines.filter(|r| !text[r.clone()].trim_start().starts_with('#')).filter_map(|r| trim(text, r)).collect()
}

/// MongoDB: an expression ends at a `;`, or at the end of a line where no bracket is open and
/// the next line does not go on with `.method()`.
fn expressions(text: &str) -> Vec<Range<usize>> {
    let b = text.as_bytes();
    let (mut out, mut start, mut depth, mut i) = (Vec::new(), 0, 0usize, 0);
    while i < b.len() {
        match b[i] {
            b'\'' | b'"' | b'`' => {
                i = skip_quoted(b, i, true);
                continue;
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                let end = i + text[i..].find('\n').unwrap_or(b.len() - i);
                if text[start..i].trim().is_empty() {
                    start = end;
                }
                i = end;
                continue;
            }
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            b';' | b'\n' if depth == 0 && (b[i] == b';' || !text[i..].trim_start().starts_with('.')) => {
                out.extend(trim(text, start..i));
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    out.extend(trim(text, start..b.len()));
    out
}

/// Is a `;` after `stmt` inside a trigger's `BEGIN … END` (SQLite, MySQL)? Then it does not
/// end the statement. PostgreSQL bodies are dollar-quoted instead.
fn inside_trigger_body(stmt: &str, driver: Driver) -> bool {
    if matches!(driver, Driver::Postgres | Driver::DuckDb) {
        return false;
    }
    let code = code_only(stmt, driver).to_ascii_lowercase();
    let words: Vec<&str> = code.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| !w.is_empty()).collect();
    // CREATE [TEMP] TRIGGER, MySQL's CREATE DEFINER = … TRIGGER.
    if words.first() != Some(&"create") || !words.iter().take(8).any(|w| *w == "trigger") {
        return false;
    }
    let Some(b) = words.iter().position(|w| *w == "begin") else { return false };
    // Nested CASE … END inside the body counts as well.
    let mut depth = 0i32;
    for w in &words[b..] {
        match *w {
            "begin" | "case" => depth += 1,
            "end" => depth -= 1,
            _ => {}
        }
    }
    depth > 0
}

/// `sql` with string literals, quoted identifiers and comments blanked out (same length),
/// for keyword checks that must not match inside them.
pub(crate) fn code_only(sql: &str, driver: Driver) -> String {
    let mut out = String::with_capacity(sql.len());
    scan(sql, driver, |r, p| match p {
        Piece::Opaque => out.extend(std::iter::repeat_n(' ', r.len())),
        _ => out.push_str(&sql[r]),
    });
    out
}

/// `r` without the white space around it; None when nothing is left.
fn trim(text: &str, r: Range<usize>) -> Option<Range<usize>> {
    let s = &text[r.clone()];
    let start = r.start + (s.len() - s.trim_start().len());
    let end = start + s.trim().len();
    (start < end).then_some(start..end)
}

fn trimmed(sql: &str, r: Range<usize>, driver: Driver) -> Option<Range<usize>> {
    trim(sql, r).filter(|r| has_code(&sql[r.clone()], driver))
}

/// Whether the text after `/*` is code for the server: `/*!40101 SET NAMES utf8 */`, which MySQL
/// and MariaDB run and their dumps are full of.
pub(crate) fn runs(comment: &str, driver: Driver) -> bool {
    driver == Driver::Mysql && (comment.starts_with('!') || comment.starts_with("M!"))
}

/// Anything besides comments and whitespace?
fn has_code(s: &str, driver: Driver) -> bool {
    let mut t = s.trim_start();
    loop {
        if t.is_empty() {
            return false;
        }
        if let Some(r) = t.strip_prefix("--") {
            t = r.split_once('\n').map(|x| x.1).unwrap_or("").trim_start();
        } else if let Some(r) = t.strip_prefix("/*").filter(|r| !runs(r, driver)) {
            t = r.split_once("*/").map(|x| x.1).unwrap_or("").trim_start();
        } else {
            return true;
        }
    }
}

fn skip_quoted(b: &[u8], i: usize, backslash: bool) -> usize {
    let q = b[i];
    let mut j = i + 1;
    while j < b.len() {
        if backslash && b[j] == b'\\' && j + 1 < b.len() {
            j += 2;
            continue;
        }
        if b[j] == q {
            if b.get(j + 1) == Some(&q) {
                j += 2;
                continue;
            }
            return j + 1;
        }
        j += 1;
    }
    b.len()
}

/// `[name]`; a doubled `]` is part of it.
fn skip_bracketed(b: &[u8], i: usize) -> usize {
    let mut j = i + 1;
    while j < b.len() {
        match b[j] {
            b']' if b.get(j + 1) == Some(&b']') => j += 2,
            b']' => return j + 1,
            _ => j += 1,
        }
    }
    b.len()
}

fn skip_line(b: &[u8], i: usize) -> usize {
    match b[i..].iter().position(|&c| c == b'\n') {
        Some(p) => i + p + 1,
        None => b.len(),
    }
}

/// `$$ ... $$` or `$tag$ ... $tag$`; a lone `$1` parameter is just skipped.
fn skip_dollar(sql: &str, i: usize) -> usize {
    let b = sql.as_bytes();
    let mut j = i + 1;
    while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
        j += 1;
    }
    if j < b.len() && b[j] == b'$' && !(j > i + 1 && b[i + 1].is_ascii_digit()) {
        let tag = &sql[i..=j];
        return match sql[j + 1..].find(tag) {
            Some(p) => j + 1 + p + tag.len(),
            None => b.len(),
        };
    }
    i + 1
}

/// The statement the caret is in: the caret may also sit right after the `;`
/// or on blank space after a statement on the same line.
pub fn statement_at(sql: &str, offset: usize, driver: Driver) -> Option<Range<usize>> {
    let stmts = split_statements(sql, driver);
    if let Some(r) = stmts.iter().find(|r| r.start <= offset && offset <= r.end) {
        return Some(r.clone());
    }
    // After a statement: up to the end of its line (past `;` and spaces).
    let mut best = None;
    for r in &stmts {
        if r.end <= offset {
            let between = &sql[r.end..offset.min(sql.len())];
            if !between.contains('\n') {
                best = Some(r.clone());
            }
        }
    }
    best.or_else(|| {
        // On an empty line: the next statement below, then the one above.
        stmts.iter().find(|r| r.start >= offset).cloned().or_else(|| stmts.last().cloned())
    })
}
