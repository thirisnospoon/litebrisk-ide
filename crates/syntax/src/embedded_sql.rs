//! SQL in Python strings: `cursor.execute("select …")`, `text("""…""")`, `sql = f"… {x}"`.
//! A string counts when it is passed to something that runs SQL or is named like a query and
//! starts like a statement, or when it has the shape of a whole statement anywhere else.
//! Ordinary text ("Select a file", "Update the settings") has neither.

use crate::sql::highlight_sql;
use crate::{Highlight, Span};
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// What stands in the SQL for a value the program puts there (`{x}` of an f-string).
pub const SQL_HOLE: char = '\u{FFFC}';

/// Longer strings are data, not queries.
const MAX_LEN: usize = 64 * 1024;
/// Parts of one `"…" + x + "…"` that are looked at.
const MAX_PARTS: usize = 400;

/// A part of the SQL and where the file has it.
#[derive(Clone, Debug, PartialEq)]
struct Piece {
    sql: Range<usize>,
    file: Range<usize>,
    /// The file has the same characters; an escape or a value of the program does not.
    copy: bool,
}

/// A value of the program inside the SQL.
#[derive(Clone, Debug, PartialEq)]
pub struct Hole {
    /// Where [`SQL_HOLE`] stands in the SQL.
    pub at: usize,
    /// The expression, or the name of a `.format()` or `%` field.
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SqlString {
    /// The SQL as the program builds it, with [`SQL_HOLE`] for its values.
    pub sql: String,
    pub holes: Vec<Hole>,
    /// The expression in the file.
    pub range: Range<usize>,
    /// It is clearly a query. Otherwise it only starts like one, and what is typed next
    /// decides: completion there waits for Ctrl+Space.
    pub sure: bool,
    pieces: Vec<Piece>,
    /// The quote of the string, when the text put into it needs one escaped.
    quote: Option<char>,
    raw: bool,
    braces: bool,
}

impl SqlString {
    /// The byte of the file as a byte of the SQL; None between the strings and in a value.
    pub fn to_sql(&self, file: usize) -> Option<usize> {
        let p = self.pieces.iter().find(|p| p.copy && p.file.start <= file && file <= p.file.end);
        // After an escape (`\n|`) or before a value: the edge of that piece.
        p.map(|p| p.sql.start + file - p.file.start).or_else(|| self.pieces.iter().find(|p| p.file.end == file).map(|p| p.sql.end))
    }

    /// The byte of the SQL as a byte of the file.
    pub fn to_file(&self, sql: usize) -> Option<usize> {
        let p = self.pieces.iter().find(|p| p.sql.start <= sql && sql < p.sql.end).or_else(|| self.pieces.iter().rfind(|p| p.sql.end == sql))?;
        Some(if p.copy { p.file.start + sql - p.sql.start } else { p.file.start })
    }

    /// `text` as it is written inside this string. None when it cannot be (a raw string has
    /// no way to hold its own quote).
    pub fn written(&self, text: &str) -> Option<String> {
        let mut out = String::with_capacity(text.len());
        for c in text.chars() {
            match c {
                '\\' if !self.raw => out.push_str("\\\\"),
                c if Some(c) == self.quote => {
                    if self.raw {
                        return None;
                    }
                    out.push('\\');
                    out.push(c);
                }
                '{' | '}' if self.braces => {
                    out.push(c);
                    out.push(c);
                }
                c => out.push(c),
            }
        }
        Some(out)
    }
}

fn src<'a>(n: Node, text: &'a str) -> &'a str {
    text.get(n.byte_range()).unwrap_or("")
}

/// The queries among the strings that intersect `range`.
pub fn sql_strings(tree: &Tree, text: &str, range: Range<usize>) -> Vec<SqlString> {
    let mut out = Vec::new();
    let mut todo = vec![tree.root_node()];
    while let Some(n) = todo.pop() {
        if is_text(n) {
            let e = Expr::of(n, text);
            if let Some(s) = read(&e, text).filter(|s| s.sure) {
                out.push(s);
            }
            // The other operands of a `+` may hold strings of their own.
            todo.extend(e.parts.iter().filter(|p| !is_text(**p)));
            continue;
        }
        let mut c = n.walk();
        let mut more = c.goto_first_child_for_byte(range.start).is_some();
        while more && c.node().start_byte() < range.end {
            if c.node().is_named() {
                todo.push(c.node());
            }
            more = c.goto_next_sibling();
        }
    }
    out.sort_by_key(|s| s.range.start);
    out
}

/// The query (or what may become one) whose text holds the byte `at`.
pub fn sql_at(tree: &Tree, text: &str, at: usize) -> Option<SqlString> {
    let mut n = tree.root_node().descendant_for_byte_range(at.saturating_sub(1), at)?;
    let mut found = None;
    loop {
        if n.kind() == "interpolation" {
            return None;
        }
        if is_text(n) {
            found = Some(n);
        } else if found.is_some() && n.kind() != "parenthesized_expression" {
            break;
        }
        let Some(p) = n.parent() else { break };
        n = p;
    }
    read(&Expr::of(found?, text), text).filter(|s| s.to_sql(at).is_some())
}

/// A string, strings side by side, or a `+` of strings and other things.
fn is_text(n: Node) -> bool {
    match n.kind() {
        "string" | "concatenated_string" => true,
        "binary_operator" => {
            let mut n = n;
            for _ in 0..MAX_PARTS {
                if n.kind() != "binary_operator" || n.child_by_field_name("operator").is_none_or(|o| o.kind() != "+") {
                    return matches!(n.kind(), "string" | "concatenated_string");
                }
                if n.child_by_field_name("right").is_some_and(|r| matches!(r.kind(), "string" | "concatenated_string")) {
                    return true;
                }
                match n.child_by_field_name("left") {
                    Some(l) => n = l,
                    None => return false,
                }
            }
            false
        }
        _ => false,
    }
}

/// The parts of a text expression in order, and the node that stands for its value.
struct Expr<'t> {
    parts: Vec<Node<'t>>,
    whole: Node<'t>,
    /// `"…".format(…)`: `{}` in it are fields.
    format: bool,
    /// `"…" % x`: `%s` in it are fields.
    percent: bool,
}

impl<'t> Expr<'t> {
    fn of(n: Node<'t>, text: &str) -> Self {
        let mut parts = Vec::new();
        let mut left = Some(n);
        while let Some(x) = left {
            left = None;
            let mut right = x;
            if x.kind() == "binary_operator" && parts.len() < MAX_PARTS {
                left = x.child_by_field_name("left");
                right = x.child_by_field_name("right").unwrap_or(x);
            }
            if right.kind() == "concatenated_string" {
                let mut c = right.walk();
                let strings: Vec<Node> = right.named_children(&mut c).filter(|s| s.kind() == "string").collect();
                parts.extend(strings.into_iter().rev());
            } else {
                parts.push(right);
            }
        }
        parts.reverse();
        let mut e = Expr { parts, whole: n, format: false, percent: false };
        while let Some(p) = e.whole.parent() {
            match p.kind() {
                "parenthesized_expression" => e.whole = p,
                "binary_operator" if p.child_by_field_name("operator").is_some_and(|o| o.kind() == "%") && p.child_by_field_name("left") == Some(e.whole) => {
                    e.whole = p;
                    e.percent = true;
                }
                // `"…".format(x)`, `"…".strip()`.
                "attribute" => match p.parent() {
                    Some(call) if call.kind() == "call" && call.child_by_field_name("function") == Some(p) => {
                        e.format |= p.child_by_field_name("attribute").is_some_and(|a| src(a, text) == "format");
                        e.whole = call;
                    }
                    _ => break,
                },
                _ => break,
            }
        }
        e
    }
}

/// Calls whose first argument (or `sql=`, `query=`) is SQL.
const RUNS_SQL: &[&str] = &[
    "execute", "executemany", "executescript", "exec_driver_sql", "execute_sql", "execute_query", "execute_async", "read_sql", "read_sql_query", "read_database", "mogrify", "RawSQL",
    "fetch", "fetchrow", "fetchval", "fetch_all", "fetch_one", "fetch_val", "copy_expert", "run_sql", "raw_sql",
];
/// Names of a function or method that has other meanings too: `st.text("Select a file")`.
const MAY_RUN_SQL: &[&str] = &["text", "raw", "query", "sql"];

/// How much the place says about the string.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    /// Only SQL goes there.
    Sql,
    /// Nothing: the string itself has to be a statement.
    Any,
    /// A docstring or a bytes literal: never.
    Never,
}

fn place(n: Node, text: &str) -> Place {
    let Some(mut p) = n.parent() else { return Place::Any };
    let mut n = n;
    // `text(dedent("""…"""))`.
    if p.kind() == "argument_list" {
        if let Some(call) = p.parent().filter(|c| called(*c, text).0 == "dedent") {
            let Some(up) = call.parent() else { return Place::Any };
            (n, p) = (call, up);
        }
    }
    let query_name = |s: &str| {
        let s = s.rsplit('.').next().unwrap_or(s).to_ascii_lowercase();
        s.split('_').any(|w| matches!(w, "sql" | "query" | "stmt" | "statement" | "ddl"))
    };
    match p.kind() {
        "expression_statement" => Place::Never,
        "assignment" if p.child_by_field_name("right") == Some(n) => match p.child_by_field_name("left") {
            Some(l) if query_name(src(l, text)) => Place::Sql,
            _ => Place::Any,
        },
        "keyword_argument" => {
            let key = p.child_by_field_name("name").map_or("", |k| src(k, text));
            let (name, _) = p.parent().and_then(|a| a.parent()).map_or(("", ""), |c| called(c, text));
            let runs = RUNS_SQL.contains(&name) || MAY_RUN_SQL.contains(&name);
            if (runs && matches!(key, "statement" | "operation")) || query_name(key) && key != "search_query" {
                Place::Sql
            } else {
                Place::Any
            }
        }
        "argument_list" => {
            let Some(call) = p.parent().filter(|c| c.kind() == "call") else { return Place::Any };
            let (name, owner) = called(call, text);
            let runs = RUNS_SQL.contains(&name) || (name == "text" && matches!(owner, "" | "sa" | "sqlalchemy" | "sql" | "db"));
            // `requests.fetch(url, "…")`: only the first argument is the query; psycopg's
            // execute_values(cur, sql, …) has it second.
            let first = p.named_child(0) == Some(n);
            let second = matches!(name, "execute_values" | "execute_batch") && p.named_child(1) == Some(n);
            if (runs && first) || second {
                Place::Sql
            } else {
                Place::Any
            }
        }
        _ => Place::Any,
    }
}

/// The last name of what a call calls, and the one before it.
fn called<'a>(call: Node, text: &'a str) -> (&'a str, &'a str) {
    let Some(f) = call.child_by_field_name("function") else { return ("", "") };
    match f.kind() {
        "identifier" => (src(f, text), ""),
        "attribute" => {
            let owner = f.child_by_field_name("object").map_or("", |o| src(o, text));
            (f.child_by_field_name("attribute").map_or("", |a| src(a, text)), owner.rsplit('.').next().unwrap_or(owner))
        }
        _ => ("", ""),
    }
}

/// The SQL of an expression, when it is or may become some.
fn read(e: &Expr, text: &str) -> Option<SqlString> {
    let first = e.parts.first().filter(|p| p.kind() == "string")?;
    let range = e.parts[0].start_byte()..e.parts.last()?.end_byte();
    if range.len() > MAX_LEN {
        return None;
    }
    let place = place(e.whole, text);
    if place == Place::Never {
        return None;
    }
    let mut s = SqlString { sql: String::new(), holes: Vec::new(), range, sure: false, pieces: Vec::new(), quote: None, raw: false, braces: false };
    for p in &e.parts {
        if p.kind() == "string" {
            s.string(*p, text, e)?;
        } else {
            s.hole(p.byte_range(), src(*p, text).to_string());
        }
    }
    s.sure = match place {
        Place::Sql => starts_like_sql(&s.sql),
        _ => is_statement(&s.sql),
    };
    // Something being typed: completion asks for it with Ctrl+Space.
    let may_be = s.sure || (place == Place::Sql && s.sql.trim().chars().all(char::is_alphanumeric)) || starts_in_capitals(&s.sql);
    (may_be && first.start_byte() < s.range.end).then_some(s)
}

impl SqlString {
    fn copy(&mut self, file: Range<usize>, text: &str) {
        // A tree shifted by an edit can be off by a little until it is parsed again.
        let Some(copied) = text.get(file.clone()).filter(|t| !t.is_empty()) else { return };
        let from = self.sql.len();
        self.sql.push_str(copied);
        self.pieces.push(Piece { sql: from..self.sql.len(), file, copy: true });
    }

    fn other(&mut self, file: Range<usize>, sql: &str) {
        let from = self.sql.len();
        self.sql.push_str(sql);
        self.pieces.push(Piece { sql: from..self.sql.len(), file, copy: false });
    }

    fn hole(&mut self, file: Range<usize>, name: String) {
        self.holes.push(Hole { at: self.sql.len(), name });
        let mut b = [0; 4];
        self.other(file, SQL_HOLE.encode_utf8(&mut b));
    }

    /// Adds one string literal. None for bytes and for a string the parser could not finish.
    fn string(&mut self, n: Node, text: &str, e: &Expr) -> Option<()> {
        let start = n.child(0).filter(|c| c.kind() == "string_start")?;
        let end = n.child(n.child_count().checked_sub(1)?).filter(|c| c.kind() == "string_end")?;
        let prefix = src(start, text).to_ascii_lowercase();
        if prefix.contains('b') {
            return None;
        }
        self.raw = prefix.contains('r');
        let f = prefix.contains('f');
        self.braces = f || e.format;
        let quote = src(end, text);
        self.quote = quote.chars().next().filter(|_| quote.len() == 1);
        let mut at = start.end_byte();
        let mut c = n.walk();
        for i in n.named_children(&mut c).filter(|c| c.kind() == "interpolation") {
            self.run(at..i.start_byte(), text, e, f);
            let name = i.child_by_field_name("expression").map_or("", |x| src(x, text));
            self.hole(i.byte_range(), name.to_string());
            at = i.end_byte();
        }
        // An empty string still has a place for the caret.
        if at == end.start_byte() && self.pieces.last().is_none_or(|p| p.file.end != at) {
            let sql = self.sql.len();
            self.pieces.push(Piece { sql: sql..sql, file: at..at, copy: true });
        }
        self.run(at..end.start_byte(), text, e, f);
        Some(())
    }

    /// The characters of a string between two values: escapes become what they stand for.
    fn run(&mut self, r: Range<usize>, text: &str, e: &Expr, f: bool) {
        let Some(s) = text.get(r.clone()) else { return };
        let b = s.as_bytes();
        let (mut from, mut i) = (0, 0);
        while i < b.len() {
            if !b[i].is_ascii() {
                i += 1;
                continue;
            }
            let rest = &s[i..];
            let (len, sql, name): (usize, String, Option<String>) = match b[i] {
                b'\\' if !self.raw => {
                    let (len, c) = escape(rest);
                    (len, c.map(String::from).unwrap_or_default(), None)
                }
                c @ (b'{' | b'}') if self.braces && b.get(i + 1) == Some(&c) => (2, char::from(c).to_string(), None),
                b'{' if e.format && !f => match rest.find('}') {
                    Some(n) => (n + 1, String::new(), Some(rest[1..n].split([':', '!']).next().unwrap_or("").to_string())),
                    None => (0, String::new(), None),
                },
                b'%' if e.percent => match percent_field(rest) {
                    Some((2, None)) => (2, "%".into(), None),
                    Some((n, name)) => (n, String::new(), Some(name.unwrap_or_default())),
                    None => (0, String::new(), None),
                },
                _ => (0, String::new(), None),
            };
            if len == 0 {
                i += 1;
                continue;
            }
            self.copy(r.start + from..r.start + i, text);
            let file = r.start + i..r.start + i + len;
            match name {
                Some(n) => self.hole(file, n),
                None => self.other(file, &sql),
            }
            i += len;
            from = i;
        }
        self.copy(r.start + from..r.end, text);
    }
}

/// `%s`, `%d`, `%(name)s` at the start of `s`: its length and name; `%%` has neither.
fn percent_field(s: &str) -> Option<(usize, Option<String>)> {
    let b = s.as_bytes();
    match b.get(1)? {
        b'%' => Some((2, None)),
        b'(' => {
            let n = s.find(')')?;
            b.get(n + 1).filter(|c| c.is_ascii_alphabetic())?;
            Some((n + 2, Some(s[2..n].to_string())))
        }
        c if c.is_ascii_alphabetic() => Some((2, Some(String::new()))),
        _ => None,
    }
}

/// The escape at the start of `s`: its length and what it stands for (nothing for a line
/// continued with a backslash). An unknown one stands for itself, as in Python.
pub(crate) fn escape(s: &str) -> (usize, Option<char>) {
    let mut it = s.chars();
    it.next();
    let hex = |n: usize| s.get(2..2 + n).and_then(|h| u32::from_str_radix(h, 16).ok()).and_then(char::from_u32);
    match it.next() {
        Some('\n') => (2, None),
        Some('\r') => (if s[2..].starts_with('\n') { 3 } else { 2 }, None),
        Some('n') => (2, Some('\n')),
        Some('t') => (2, Some('\t')),
        Some('r') => (2, Some('\r')),
        Some(c @ ('\'' | '"' | '\\')) => (2, Some(c)),
        Some('x') if hex(2).is_some() => (4, hex(2)),
        Some('u') if hex(4).is_some() => (6, hex(4)),
        Some('U') if hex(8).is_some() => (10, hex(8)),
        _ => (0, None),
    }
}

// --- Is it SQL ---

const STARTERS: &[&str] = &[
    "select", "insert", "update", "delete", "with", "create", "alter", "drop", "truncate", "merge", "replace", "pragma", "explain", "show", "set", "begin", "commit", "rollback", "savepoint",
    "values", "call", "copy", "vacuum", "analyze", "grant", "revoke", "describe", "attach", "detach", "reindex", "refresh", "listen", "notify", "comment", "declare", "lock", "use",
];
/// Words of plain English that follow "select" or "update" in a sentence, not in SQL.
const ENGLISH: &[&str] = &["the", "an", "your", "my", "our", "their", "this", "that", "these", "those", "one", "any", "some", "each", "every", "which", "what", "how", "it", "its", "at", "to", "for", "of"];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Tok<'a> {
    Word(&'a str),
    /// A quoted name or a value of the program: may be any name.
    Name,
    Text,
    Number,
    Punct(u8),
}

/// The first tokens of `sql`, without comments. Enough of them to tell its shape.
fn shape(sql: &str) -> Vec<Tok<'_>> {
    const MAX: usize = 400;
    let b = sql.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() && out.len() < MAX {
        let start = i;
        let rest = &sql[i..];
        let c = rest.chars().next().unwrap_or(' ');
        if c.is_whitespace() {
            i += c.len_utf8();
        } else if rest.starts_with("--") {
            i += rest.find('\n').unwrap_or(rest.len());
        } else if rest.starts_with("/*") {
            i += rest.find("*/").map_or(rest.len(), |n| n + 2);
        } else if c == SQL_HOLE {
            i += c.len_utf8();
            // `{schema}_users` is one name.
            i += sql[i..].find(|c: char| !(c.is_alphanumeric() || c == '_' || c == SQL_HOLE)).unwrap_or(sql.len() - i);
            out.push(Tok::Name);
        } else if matches!(c, '\'' | '"' | '`') {
            i += 1 + sql[i + 1..].find(c).map_or(rest.len() - 1, |n| n + 1);
            out.push(if c == '\'' { Tok::Text } else { Tok::Name });
        } else if c.is_ascii_digit() {
            i += rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '.')).unwrap_or(rest.len());
            out.push(Tok::Number);
        } else if c.is_alphanumeric() || c == '_' {
            i += rest.find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$' || c == SQL_HOLE)).unwrap_or(rest.len());
            out.push(Tok::Word(&sql[start..i]));
        } else {
            i += c.len_utf8();
            if c.is_ascii() {
                out.push(Tok::Punct(c as u8));
            }
        }
    }
    out
}

fn first_word(sql: &str) -> &str {
    match shape(sql.get(..sql.len().min(4096)).unwrap_or(sql)).iter().find(|t| **t != Tok::Punct(b'(')) {
        Some(Tok::Word(w)) => w,
        _ => "",
    }
}

/// In a place where SQL is expected: the first word is enough, unless it is written like the
/// start of a sentence.
fn starts_like_sql(sql: &str) -> bool {
    let w = first_word(sql);
    let known = STARTERS.contains(&w.to_ascii_lowercase().as_str());
    known && (one_case(w) || is_statement(sql))
}

/// `SELECT a, ` typed so far.
fn starts_in_capitals(sql: &str) -> bool {
    let w = first_word(sql);
    w.len() > 3 && w.chars().all(|c| c.is_ascii_uppercase()) && STARTERS.contains(&w.to_ascii_lowercase().as_str())
}

fn one_case(w: &str) -> bool {
    w.chars().all(|c| !c.is_lowercase()) || w.chars().all(|c| !c.is_uppercase())
}

/// The text has the shape of a statement, wherever it stands.
fn is_statement(sql: &str) -> bool {
    let toks = shape(sql);
    let Some(from) = toks.iter().position(|t| *t != Tok::Punct(b'(')) else { return false };
    let t = &toks[from..];
    let Tok::Word(first) = t[0] else { return false };
    let capitals = first.chars().all(|c| c.is_ascii_uppercase());
    let word = |i: usize| match t.get(i) {
        Some(Tok::Word(w)) => w.to_ascii_lowercase(),
        _ => String::new(),
    };
    let is = |i: usize, w: &str| matches!(t.get(i), Some(Tok::Word(x)) if x.eq_ignore_ascii_case(w));
    let punct = |i: usize, c: u8| t.get(i) == Some(&Tok::Punct(c));
    let ends = |i: usize| t.get(i).is_none() || punct(i, b';');
    let english = |i: usize| ENGLISH.contains(&word(i).as_str());
    // `schema.table` at `i`: the token after it.
    let name = |i: usize| {
        let mut i = i;
        loop {
            if !matches!(t.get(i), Some(Tok::Word(_) | Tok::Name)) || english(i) {
                return None;
            }
            i += 1;
            if !punct(i, b'.') {
                return Some(i);
            }
            i += 1;
        }
    };
    match first.to_ascii_lowercase().as_str() {
        "select" => {
            if english(1) || (is(1, "a") && matches!(t.get(2), Some(Tok::Word(_))) && !is(2, "from") && !is(2, "as")) {
                return false;
            }
            let Some(f) = (1..t.len()).find(|&i| is(i, "from")) else {
                // `SELECT 1`, `select now()`.
                return match t.get(1) {
                    Some(Tok::Number) => {
                        // `(select 1) union …`; "(select 1)" alone may be a hint.
                        let united = punct(2, b')') && ["union", "intersect", "except"].iter().any(|w| is(3, w));
                        ends(2) || punct(2, b',') || is(2, "as") || united
                    }
                    Some(Tok::Punct(b'*')) => true,
                    Some(Tok::Word(_)) if punct(2, b'(') => {
                        let close = (3..t.len()).find(|&i| punct(i, b')'));
                        close.is_some_and(|c| (ends(c + 1) || punct(c + 1, b',') || is(c + 1, "as")) && !(c == 4 && is(3, "s")))
                    }
                    _ => false,
                };
            };
            let table = punct(f + 1, b'(') || name(f + 1).is_some_and(|_| !(is(f + 1, "a") && matches!(t.get(f + 2), Some(Tok::Word(_))) && !is(f + 2, "where")));
            // "select rows from list" can be a sentence; a list, a call, a star, an operator, a
            // clause or capitals make it a query.
            let evidence = capitals
                || t[1..f].iter().any(|t| matches!(t, Tok::Punct(b'*' | b',' | b'(' | b'.' | b'=') | Tok::Name | Tok::Number))
                || (f + 2..t.len()).any(|i| {
                    let next = |w: &str| is(i + 1, w);
                    is(i, "where") && matches!(t.get(i + 2), Some(Tok::Punct(_)) | Some(Tok::Word("in" | "is" | "like" | "between" | "not" | "IN" | "IS" | "LIKE" | "BETWEEN" | "NOT")))
                        || ((is(i, "order") || is(i, "group")) && next("by"))
                        || (is(i, "limit") && matches!(t.get(i + 1), Some(Tok::Number | Tok::Name)))
                        || (is(i, "join") && (i + 2..t.len()).any(|j| is(j, "on") || is(j, "using")))
                });
            f > 1 && table && evidence
        }
        "insert" | "replace" => {
            let into = if is(1, "or") { 3 } else { 1 + usize::from(is(1, "ignore")) };
            is(into, "into")
                && name(into + 1).is_some_and(|n| punct(n, b'(') || ["values", "select", "default", "set", "with", "as"].iter().any(|w| is(n, w)) || (capitals && ends(n)))
        }
        "update" => name(1).is_some_and(|n| {
            // `UPDATE t a SET x = …`.
            let set = (n..(n + 3).min(t.len())).find(|&i| is(i, "set"));
            set.and_then(|s| if punct(s + 1, b'(') { Some(s + 1) } else { name(s + 1).filter(|e| punct(*e, b'=')) }).is_some()
        }),
        "delete" => {
            is(1, "from")
                && name(2).is_some_and(|n| {
                    let more = (n..(n + 3).min(t.len())).any(|i| is(i, "where") || is(i, "using") || is(i, "returning"));
                    more || punct(n, b';') || (capitals && ends(n))
                })
        }
        "with" => {
            let n = 1 + usize::from(is(1, "recursive"));
            name(n).is_some_and(|mut i| {
                if punct(i, b'(') {
                    i = (i..t.len()).find(|&j| punct(j, b')')).map_or(t.len(), |j| j + 1);
                }
                is(i, "as") && (punct(i + 1, b'(') || is(i + 1, "materialized") || is(i + 1, "not"))
            })
        }
        verb @ ("create" | "drop" | "alter") => {
            let mut i = 1;
            while ["or", "replace", "temp", "temporary", "unique", "materialized", "virtual", "unlogged"].iter().any(|w| is(i, w)) {
                i += 1;
            }
            let kind = word(i);
            if !matches!(kind.as_str(), "table" | "view" | "index" | "trigger" | "function" | "procedure" | "schema" | "database" | "type" | "extension" | "sequence") {
                return false;
            }
            i += 1;
            let exists = is(i, "if");
            while ["concurrently", "if", "not", "exists"].iter().any(|w| is(i, w)) {
                i += 1;
            }
            name(i).is_some_and(|n| match verb {
                "create" => punct(n, b'(') || ["as", "on", "using", "before", "after", "with"].iter().any(|w| is(n, w)) || ((capitals || exists) && ends(n)),
                "drop" => (capitals || exists) && (ends(n) || is(n, "cascade") || punct(n, b',') || is(n, "on")),
                _ => ["add", "drop", "rename", "alter", "modify", "set", "owner", "change", "enable", "disable"].iter().any(|w| is(n, w)) && (capitals || is(n + 1, "column") || is(n + 1, "to") || is(n + 1, "constraint")),
            })
        }
        "truncate" => name(1 + usize::from(is(1, "table"))).is_some() && (capitals || is(1, "table")) && t.len() < 12,
        "merge" => is(1, "into") && (2..t.len()).any(|i| is(i, "using")),
        "pragma" => name(1).is_some_and(|n| punct(n, b'=') || punct(n, b'(') || (capitals && ends(n))),
        "explain" => (1..t.len().min(8)).any(|i| is(i, "select") || is(i, "insert") || is(i, "update") || is(i, "delete")) && capitals,
        _ => false,
    }
}

// --- Colors ---

/// The colors of a Python file with its queries as SQL: `base` are Python's for `range`.
/// The quotes, escapes and values keep theirs.
pub(crate) fn overlay(tree: &Tree, text: &str, range: Range<usize>, base: Vec<Span>) -> Vec<Span> {
    let strings = sql_strings(tree, text, range.clone());
    if strings.is_empty() {
        return base;
    }
    // What the SQL colors take over, in order.
    let mut over: Vec<Range<usize>> = Vec::new();
    let mut spans: Vec<Span> = Vec::new();
    for s in &strings {
        let seen: Vec<&Piece> = s.pieces.iter().filter(|p| p.copy && p.file.end > range.start && p.file.start < range.end).collect();
        let (Some(first), Some(last)) = (seen.first(), seen.last()) else { continue };
        let sql = highlight_sql(&s.sql, first.sql.start..last.sql.end);
        let mut from = 0;
        for p in &seen {
            over.push(p.file.clone());
            from += sql[from..].partition_point(|x| x.range.end <= p.sql.start);
            for x in sql[from..].iter().take_while(|x| x.range.start < p.sql.end) {
                let (a, b) = (x.range.start.max(p.sql.start), x.range.end.min(p.sql.end));
                spans.push(Span { range: p.file.start + a - p.sql.start..p.file.start + b - p.sql.start, kind: x.kind });
            }
        }
    }
    over.sort_by_key(|r| r.start);
    let mut i = 0;
    for b in base {
        while i < over.len() && over[i].end <= b.range.start {
            i += 1;
        }
        // An escape in a query stays visible as one.
        let mut from = b.range.start;
        for o in over[i..].iter().take_while(|o| o.start < b.range.end) {
            if b.kind == Highlight::Escape {
                break;
            }
            if from < o.start {
                spans.push(Span { range: from..o.start, kind: b.kind });
            }
            from = from.max(o.end);
        }
        if from < b.range.end {
            spans.push(Span { range: from..b.range.end, kind: b.kind });
        }
    }
    spans.sort_by_key(|s| s.range.start);
    spans
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Lang, SyntaxTree};

    fn tree(text: &str) -> SyntaxTree {
        let mut t = SyntaxTree::new(Lang::Python);
        t.parse(text);
        t
    }

    fn found(text: &str) -> Vec<SqlString> {
        let t = tree(text);
        sql_strings(t.tree().unwrap(), text, 0..text.len())
    }

    fn sqls(text: &str) -> Vec<String> {
        found(text).into_iter().map(|s| s.sql.replace(SQL_HOLE, "¤")).collect()
    }

    #[test]
    fn queries_in_the_places_that_run_them() {
        for t in [
            "cur.execute('select 1')",
            "cur.execute(\"\"\"\n  select id from users\n\"\"\", (1,))",
            "conn.execute(text('delete from users'))",
            "conn.execute(sa.text('begin'))",
            "pd.read_sql('select id from users', con)",
            "pd.read_sql(sql='select id from users', con=con)",
            "await conn.fetch('select id from users')",
            "query = 'select id from users'",
            "self.user_sql = 'select id from users'",
            "SQL: str = 'pragma journal_mode'",
            "cur.execute(textwrap.dedent('''select id from users'''))",
            "cur.execute('Select * from users')",
            "psycopg2.extras.execute_values(cur, 'insert into t values %s', rows)",
            "cur.execute('-- all of them\\nselect id from users')",
        ] {
            assert_eq!(found(t).len(), 1, "{t}");
        }
    }

    #[test]
    fn whole_statements_anywhere() {
        for t in [
            "SELECT id FROM users",
            "select * from users",
            "select id, name from users",
            "select count(*) from users",
            "select id from users where id = 3",
            "select id from users order by id",
            "(select 1) union (select 2)",
            "SELECT 1",
            "select now()",
            "insert into users (id) values (1)",
            "INSERT OR IGNORE INTO users VALUES (1)",
            "update users set name = 'x'",
            "UPDATE public.users u SET name = %s",
            "delete from users where id = 1",
            "DELETE FROM users",
            "create table if not exists users (id int)",
            "CREATE UNIQUE INDEX i ON t (a)",
            "create or replace view v as select 1",
            "DROP TABLE users",
            "drop table if exists users",
            "alter table users add column age int",
            "with a as (select 1) select * from a",
            "TRUNCATE users",
            "PRAGMA foreign_keys = ON",
            "EXPLAIN ANALYZE SELECT 1",
        ] {
            assert!(is_statement(t), "{t}");
        }
    }

    #[test]
    fn ordinary_text_is_no_query() {
        for t in [
            "Select a file",
            "select a file",
            "SELECT A FILE",
            "Select a file from the list",
            "select an item from a list",
            "select files from folder",
            "Select one or more rows from the table where you want to start",
            "select file(s)",
            "select 3 files",
            "Selected 3 from 5",
            "Update the settings",
            "update settings",
            "Update user set to active",
            "Delete from list",
            "delete from list",
            "Delete from the list where you found it",
            "Create a table for me",
            "create table for two",
            "create view",
            "Insert into the slot",
            "insert into slot",
            "Drop table here",
            "drop files here",
            "with care as always",
            "With love",
            "alter table settings",
            "truncate long lines",
            "explain how to select",
            "from x import y",
            "",
            "   ",
            "(((",
            "Вибрати файл",
        ] {
            assert!(!is_statement(t), "{t}");
            let code = format!("print({t:?})\nst.text({t:?})\nargparse.add(help={t:?})");
            assert!(found(&code).is_empty(), "{t}");
        }
        // A docstring and bytes never are, nor a sentence where SQL is expected.
        assert!(found("def f():\n    'select * from users'\n").is_empty());
        assert!(found("x = b'select * from users'").is_empty());
        assert!(found("query = 'Select a file'\nst.text('Update it')").is_empty());
    }

    #[test]
    fn values_of_the_program() {
        assert_eq!(sqls("q = f'select {cols} from {schema}.t where a = {x!r:>5} and b = {{1}}'"), ["select ¤ from ¤.t where a = ¤ and b = {1}"]);
        let s = &found("q = f'select {a.b} from t where x = {f(1)}'")[0];
        assert_eq!(s.holes.iter().map(|h| h.name.as_str()).collect::<Vec<_>>(), ["a.b", "f(1)"]);
        assert_eq!(sqls("sql = 'select * from {} where a = {name:d}'.format(t, name=1)"), ["select * from ¤ where a = ¤"]);
        assert_eq!(sqls("sql = 'select * from %s where a = %(x)s and b like \"a%%\"' % (t, 1)"), ["select * from ¤ where a = ¤ and b like \"a%\""]);
        assert_eq!(sqls("cur.execute('select * from t where a = %s and b = :b', (1,))"), ["select * from t where a = %s and b = :b"]);
        assert_eq!(sqls("sql = 'select * from ' + table + ' where a = 1'"), ["select * from ¤ where a = 1"]);
        assert_eq!(sqls("sql = ('select * '\n    \"from t \"\n    f'where a = {x}')"), ["select * from t where a = ¤"]);
        // A string inside the value is not part of the query, and may be one itself.
        assert_eq!(sqls("log('a' + run('select * from t'))"), ["select * from t"]);
    }

    #[test]
    fn escapes_and_raw_strings() {
        assert_eq!(sqls(r#"q = 'select \'a\' as x,\n\t\\ from t where b = "\x41"'"#), ["select 'a' as x,\n\t\\ from t where b = \"A\""]);
        assert_eq!(sqls(r#"sql = r'select "\n" from t'"#), [r#"select "\n" from t"#]);
        assert_eq!(sqls("sql = 'select 1 \\\n from t'"), ["select 1  from t"]);
        assert_eq!(sqls("sql = 'select 1 \\\r\n from t'"), ["select 1  from t"]);
        let s = &found(r#"sql = 'select \'a\', b from t'"#)[0];
        assert_eq!(s.written("it's"), Some("it\\'s".into()));
        assert_eq!(s.written("\"X\""), Some("\"X\"".into()));
        assert_eq!(found("sql = r\"select 1\"")[0].written("\"X\""), None);
        assert_eq!(found("sql = f\"select 1\"")[0].written("{"), Some("{{".into()));
        assert_eq!(found("sql = \"\"\"select 1\"\"\"")[0].written("\"X\""), Some("\"X\"".into()));
    }

    #[test]
    fn places_map_both_ways() {
        let t = "sql = 'sel' 'ect \\n é, b from t'";
        let s = &found(t)[0];
        let at = t.find("b from").unwrap();
        let sql = s.to_sql(at).unwrap();
        assert_eq!(&s.sql[sql..sql + 6], "b from");
        assert_eq!(s.to_file(sql), Some(at));
        // Between the two strings there is no SQL.
        assert_eq!(s.to_sql(t.find("' 'ect").unwrap() + 1), None);
        // The end of the text, and an empty string.
        let end = t.len() - 1;
        assert_eq!(s.to_sql(end), Some(s.sql.len()));
        let t = "cur.execute('')";
        let py = tree(t);
        let s = sql_at(py.tree().unwrap(), t, 13).unwrap();
        assert!(!s.sure && s.to_sql(13) == Some(0));
    }

    #[test]
    fn at_the_caret() {
        let at = |t: &str| {
            let caret = t.find('|').unwrap();
            let text = t.replacen('|', "", 1);
            let py = tree(&text);
            sql_at(py.tree().unwrap(), &text, caret).map(|s| (s.sql.replace(SQL_HOLE, "¤"), s.sure))
        };
        assert_eq!(at("cur.execute('select | from t')"), Some(("select  from t".into(), true)));
        assert_eq!(at("cur.execute('se|')"), Some(("se".into(), false)));
        assert_eq!(at("x = 'SELECT a|'"), Some(("SELECT a".into(), false)));
        assert_eq!(at("x = 'Select a|'"), None);
        assert_eq!(at("cur.execute(f'select {a|} from t')"), None);
        assert_eq!(at("cur.execute('select a from t')|"), None);
        assert_eq!(at("cur.execute(f'select {a} fr|om t')"), Some(("select ¤ from t".into(), true)));
        assert_eq!(at("cur.execute('select a ' + b + ' fr|om t')"), Some(("select a ¤ from t".into(), true)));
        // Not finished yet: nothing to complete in, and nothing to break.
        for t in ["cur.execute('select |", "cur.execute('''select |\n\n\n", "f'{|", "'|"] {
            at(t);
        }
    }

    #[test]
    fn colors_of_the_query_and_the_rest() {
        let t = "cur.execute(f\"select a, '%s' from t where x = {y} and z = :z -- é\\n\")";
        let py = tree(t);
        let spans = py.highlights_sql(t, 0..t.len());
        let of = |s: &str| spans.iter().find(|x| t.get(x.range.clone()) == Some(s)).map(|x| x.kind);
        assert_eq!(of("select"), Some(Highlight::Keyword));
        assert_eq!(of("'%s'"), Some(Highlight::String));
        assert_eq!(of("where"), Some(Highlight::Keyword));
        assert_eq!(of(":z"), Some(Highlight::Constant));
        assert_eq!(of("-- é"), Some(Highlight::Comment));
        assert_eq!(of("{"), Some(Highlight::FStringBrace));
        assert_eq!(of("f\""), Some(Highlight::String));
        assert!(spans.windows(2).all(|w| w[0].range.end <= w[1].range.start), "{spans:?}");
        // A part of the file gives the same colors as the whole.
        let part = py.highlights_sql(t, 20..40);
        assert!(part.iter().filter(|s| s.range.start >= 20 && s.range.end <= 40).all(|s| spans.contains(s)), "{part:?}");
        let plain = "print('Select a file')";
        assert_eq!(tree(plain).highlights_sql(plain, 0..plain.len()), tree(plain).highlights(plain, 0..plain.len()));
    }

    #[test]
    fn long_chains_and_long_strings() {
        let t = format!("sql = 'select * from t where a in (' + {} + ')'", vec!["'x'"; 3000].join(" + "));
        found(&t);
        let t = format!("sql = 'select {}'", "a, ".repeat(100_000));
        assert!(found(&t).is_empty());
    }
}
