//! The blanks of a query taken out of a program: `%s`, `%(name)s`, `:name`, `?`, `$1` and the
//! values an f-string puts in. Running the query needs something in each.

use crate::tokens::{name_of, tokens, Kind, Token, HOLE};
use crate::{sql_literal, Driver};
use std::ops::Range;

/// One value the query needs; a named one may stand in several places.
#[derive(Clone, Debug, PartialEq)]
pub struct Blank {
    pub label: String,
    pub places: Vec<Range<usize>>,
    /// Goes into the text as it is (a table's name, a piece of SQL); others are values, which
    /// are quoted when they need it.
    pub raw: bool,
}

/// What the program fills in. `holes` are the places of [`HOLE`] and their expressions.
pub fn blanks(sql: &str, driver: Driver, holes: &[(usize, String)]) -> Vec<Blank> {
    let mut out: Vec<Blank> = Vec::new();
    let mut add = |label: String, place: Range<usize>, raw: bool, named: bool| match out.iter_mut().find(|b| named && b.raw == raw && b.label == label) {
        Some(b) => b.places.push(place),
        None => out.push(Blank { label, places: vec![place], raw }),
    };
    for (at, name) in holes {
        add(name.clone(), *at..at + HOLE.len_utf8(), true, !name.is_empty());
    }
    let toks: Vec<Token> = tokens(sql, Some(driver)).into_iter().filter(|t| t.kind != Kind::Comment).collect();
    let mut n = 0;
    for (i, t) in toks.iter().enumerate().filter(|(_, t)| t.kind == Kind::Param) {
        let text = &sql[t.start..t.end];
        let place = t.start..t.end;
        let first = text.as_bytes()[0];
        match first {
            // `a ? 'key'` is an operator of PostgreSQL's jsonb.
            b'?' if driver == Driver::Postgres && toks.get(i + 1).is_some_and(|t| t.kind == Kind::String) => {}
            // `@name` is a variable of the server, except in SQLite.
            b'@' if driver != Driver::Sqlite => {}
            b'?' | b'%' if !text.contains('(') => {
                n += 1;
                let label = column_before(sql, &toks[..i]).map_or_else(|| n.to_string(), |c| format!("{n}: {c}"));
                add(label, place, false, false);
            }
            b'%' => add(text[2..text.len() - 2].to_string(), place, false, true),
            b':' | b'@' => add(text[1..].to_string(), place, false, true),
            b'$' => add(text.to_string(), place, false, true),
            _ => {}
        }
    }
    out.sort_by_key(|b| b.places[0].start);
    out
}

/// `name` of `name = %s`, `t.name >= %s`, `name LIKE %s`: what the value is for.
fn column_before(sql: &str, before: &[Token]) -> Option<String> {
    let mut i = before.len();
    while i > 0 && matches!(before[i - 1].kind, Kind::Punct(b'=' | b'<' | b'>' | b'!' | b'(')) {
        i -= 1;
    }
    let is_op = |t: &Token| t.kind == Kind::Word && ["like", "ilike", "in", "not", "limit", "offset"].iter().any(|w| sql[t.start..t.end].eq_ignore_ascii_case(w));
    while i > 0 && is_op(&before[i - 1]) {
        i -= 1;
        if matches!(sql[before[i].start..before[i].end].to_ascii_lowercase().as_str(), "limit" | "offset") {
            return Some(sql[before[i].start..before[i].end].to_ascii_lowercase());
        }
    }
    let t = before[..i].last().filter(|t| i < before.len() && matches!(t.kind, Kind::Word | Kind::Quoted))?;
    Some(name_of(sql, t))
}

/// The query with `values` (one per blank) in their places.
pub fn fill(sql: &str, driver: Driver, blanks: &[Blank], values: &[String]) -> String {
    let mut puts: Vec<(Range<usize>, String)> = Vec::new();
    for (b, v) in blanks.iter().zip(values) {
        let text = if b.raw { v.clone() } else { value(driver, v) };
        puts.extend(b.places.iter().map(|p| (p.clone(), text.clone())));
    }
    puts.sort_by_key(|p| p.0.start);
    // A driver that fills in `%s` also turns `%%` into `%`.
    let percent = blanks.iter().filter(|b| !b.raw).any(|b| sql[b.places[0].clone()].starts_with('%'));
    let mut out = String::with_capacity(sql.len());
    let copy = |out: &mut String, r: Range<usize>| match percent {
        true => out.push_str(&sql[r].replace("%%", "%")),
        false => out.push_str(&sql[r]),
    };
    let mut at = 0;
    for (r, text) in puts {
        copy(&mut out, at..r.start);
        out.push_str(&text);
        at = r.end;
    }
    copy(&mut out, at..sql.len());
    out
}

/// A typed value as SQL: `NULL`, `true` and numbers as they are, also what is in quotes
/// already; the rest is text. `007` and `+380…` are text: as numbers they would change.
fn value(driver: Driver, v: &str) -> String {
    let t = v.trim();
    let digits = t.strip_prefix('-').unwrap_or(t);
    let number = digits.starts_with(|c: char| c.is_ascii_digit())
        && digits.chars().all(|c| c.is_ascii_digit() || c == '.')
        && digits.matches('.').count() < 2
        && !digits.ends_with('.')
        && !(digits.len() > 1 && digits.starts_with('0') && !digits.starts_with("0."));
    let word = ["null", "true", "false"].iter().any(|w| t.eq_ignore_ascii_case(w));
    let toks = if t.starts_with('\'') { tokens(t, Some(driver)) } else { Vec::new() };
    let quoted = matches!(&toks[..], [one] if one.kind == Kind::String && !one.open);
    if number || word || quoted {
        t.to_string()
    } else {
        sql_literal(driver, Some(v))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(sql: &str, driver: Driver, values: &[&str]) -> (Vec<String>, String) {
        let holes: Vec<(usize, String)> = sql.match_indices(HOLE).enumerate().map(|(i, (at, _))| (at, format!("h{i}"))).collect();
        let b = blanks(sql, driver, &holes);
        let values: Vec<String> = values.iter().map(|v| v.to_string()).collect();
        (b.iter().map(|b| b.label.clone()).collect(), fill(sql, driver, &b, &values))
    }

    #[test]
    fn every_style() {
        let pg = Driver::Postgres;
        let (l, s) = run("select * from t where a = %s and lower(b) like %s and c in (%s) limit %s", pg, &["1", "x%", "null", "10"]);
        assert_eq!(l, ["1: a", "2", "3: c", "4: limit"]);
        assert_eq!(s, "select * from t where a = 1 and lower(b) like 'x%' and c in (null) limit 10");
        let (l, s) = run("select %(a)s, %(b)s, %(a)s, '%%' || '%(a)s'", pg, &["it's", "007"]);
        assert_eq!(l, ["a", "b"]);
        assert_eq!(s, "select 'it''s', '007', 'it''s', '%' || '%(a)s'");
        let (l, s) = run("select :id::int, '12:30:00', :id, a::text", pg, &["5"]);
        assert_eq!((l.len(), s.as_str()), (1, "select 5::int, '12:30:00', 5, a::text"));
        assert_eq!(run("select $1, $2, $1", pg, &["a", "-1.5"]).1, "select 'a', -1.5, 'a'");
        assert_eq!(run("select ?, '?' -- ?", Driver::Sqlite, &["'x'"]).1, "select 'x', '?' -- ?");
        // Without `%s` a doubled percent sign is the program's own.
        assert_eq!(run("select '%%', :a", pg, &["1"]).1, "select '%%', 1");
        assert!(run("select data ? 'key', @x", pg, &[]).0.is_empty());
        assert!(run("select 5 % size from t", pg, &[]).0.is_empty());
    }

    #[test]
    fn values_of_an_f_string_go_in_as_they_are() {
        let sql = format!("select * from {HOLE} where name = '{HOLE}' and id = %s");
        let (l, s) = run(&sql, Driver::Mysql, &["users", "Ann", "a\\b"]);
        assert_eq!(l, ["h0", "h1", "1: id"]);
        assert_eq!(s, "select * from users where name = 'Ann' and id = 'a\\\\b'");
    }

    #[test]
    fn what_is_text() {
        for (v, want) in [("", "''"), ("1.2.3", "'1.2.3'"), ("0", "0"), ("0.5", "0.5"), ("00", "'00'"), ("+1", "'+1'"), ("TRUE", "TRUE"), ("'a' or 1", "'''a'' or 1'"), ("Привіт", "'Привіт'")] {
            assert_eq!(value(Driver::Postgres, v), want, "{v}");
        }
    }
}
