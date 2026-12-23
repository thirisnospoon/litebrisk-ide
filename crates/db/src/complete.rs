//! Completion in SQL: what can stand at the caret of a statement that is still being written.
//! Works on the tokens of the statement around the caret and a [`Catalog`] read before, so it
//! asks the database nothing. The caller runs it off the UI thread.

use crate::dialect;
use crate::tokens::{name_of, tokens, Kind, Token};
use crate::{quote_ident, Driver, Schema, Table, TableKind};
use std::collections::HashSet;
use std::ops::Range;

/// A foreign key between two tables of the catalog.
#[derive(Clone, Debug, PartialEq)]
pub struct ForeignKey {
    pub schema: String,
    pub table: String,
    pub columns: Vec<String>,
    pub ref_schema: String,
    pub ref_table: String,
    pub ref_columns: Vec<String>,
}

/// What a data source holds, as far as it is known. Empty without a connection: completion
/// then offers the words of the dialect and the names the text itself uses.
#[derive(Clone, Copy, Default)]
pub struct Catalog<'a> {
    pub driver: Option<Driver>,
    pub schemas: &'a [Schema],
    pub keys: &'a [ForeignKey],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemKind {
    Column,
    Table,
    View,
    Schema,
    Alias,
    Function,
    Keyword,
    /// A whole join condition, from a foreign key.
    Join,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub label: String,
    /// What goes into the text: the name with quotes when it needs them.
    pub insert: String,
    pub detail: String,
    pub kind: ItemKind,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Completion {
    /// The byte the completed word starts at.
    pub start: usize,
    /// Best first.
    pub items: Vec<Item>,
}

/// How much text around the caret is looked at: a dump of a gigabyte is one file too.
const WINDOW: usize = 128 * 1024;
/// Queries inside queries that are followed for the columns of a derived table.
const MAX_DEPTH: usize = 12;
/// Columns offered before FROM names a table (they come from every table of the catalog).
const MAX_LOOSE: usize = 300;
/// Names taken from the text without a connection.
const MAX_NAMES: usize = 2000;

#[derive(Clone, Debug, PartialEq)]
struct Col {
    name: String,
    detail: String,
}

/// A table, view, CTE or derived table a query reads, under the name it has there.
#[derive(Clone, Debug)]
struct Ref {
    /// The alias, or the table's own name.
    name: String,
    aliased: bool,
    /// Schema and table in the catalog, for foreign keys.
    table: Option<(String, String)>,
    cols: Vec<Col>,
}

struct Cte {
    name: String,
    cols: Vec<Col>,
}

/// What completion offers at the caret.
enum Want {
    Nothing,
    Statement,
    Tables,
    /// These columns only (an INSERT's column list, USING, SET).
    Columns(Vec<Col>),
    JoinOn,
    Dotted(Vec<String>),
    Types,
    /// The place of an alias, or after a finished operand: only words can follow.
    Words,
    /// These words, after the first half of a pair (LEFT, GROUP, INSERT).
    Follow(&'static [&'static str]),
    /// Functions and words: a value where no column can be named.
    Value,
    Expression,
}

/// Completion at the byte `caret` of `text`. Without `explicit` (Ctrl+Space) it stays quiet
/// where a name of the user's own is as likely as a word of SQL. None: nothing to offer.
pub fn complete(text: &str, caret: usize, cat: Catalog, explicit: bool) -> Option<Completion> {
    let base = window_start(text, caret);
    let mut end = (caret + WINDOW).min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let text = &text[base..end];
    let caret = caret - base;
    let all = tokens(text, cat.driver);
    let current = all.iter().position(|t| t.start < caret && (caret < t.end || (caret == t.end && !matches!(t.kind, Kind::End | Kind::Punct(_) | Kind::Cast))));
    let mut start = caret;
    let mut quote = None;
    if let Some(t) = current.map(|i| &all[i]) {
        match t.kind {
            Kind::Word => start = t.start,
            Kind::Quoted if caret < t.end || t.open => {
                start = t.start + 1;
                quote = Some(t.open);
            }
            // `"x"|` and the end of a block comment or a string: something new starts here.
            Kind::Quoted | Kind::String if !t.open && caret == t.end => return None,
            Kind::Comment if !t.open && caret == t.end && text[..t.end].ends_with("*/") => {}
            _ => return None,
        }
    }
    let typed = text.get(start..caret)?;
    let toks: Vec<Token> = all.iter().enumerate().filter(|(i, t)| t.kind != Kind::Comment && Some(*i) != current).map(|(_, t)| *t).collect();
    let at = toks.partition_point(|t| t.start < start);
    let q = Query::new(text, &toks, at, cat);
    let (want, levels, ctes, part) = q.want();
    if matches!(want, Want::Words) && !explicit && typed.chars().count() < 2 {
        return None;
    }
    let mut out = Items { q: &q, typed, quote, upper: q.upper(typed), items: Vec::new(), seen: HashSet::new() };
    out.fill(want, &levels, &ctes, part, &all, current);
    let items = out.items;
    (!items.is_empty()).then_some(Completion { start: base + start, items })
}

/// Where to start reading for a caret at `caret`: the text's start, or in a big one a line
/// after a `;` that is at most [`WINDOW`] before the caret.
fn window_start(text: &str, caret: usize) -> usize {
    if caret <= WINDOW {
        return 0;
    }
    let mut from = caret - WINDOW;
    while !text.is_char_boundary(from) {
        from += 1;
    }
    let part = &text[from..caret];
    part.find(";\n").map(|i| i + 2).or_else(|| part.find(";\r\n").map(|i| i + 3)).or_else(|| part.find('\n').map(|i| i + 1)).map_or(from, |i| from + i)
}

/// The statement around the caret.
struct Query<'a> {
    text: &'a str,
    toks: &'a [Token],
    /// Words in lower case; empty for anything else and for a name after a dot.
    low: Vec<String>,
    /// For `(`: its `)`, or the end of the statement while it is missing. For others 0.
    close: Vec<usize>,
    /// Tokens before this one are before the caret.
    at: usize,
    cat: Catalog<'a>,
}

const CLAUSES: &[&str] = &[
    "select", "from", "join", "where", "on", "set", "having", "by", "limit", "offset", "returning", "values", "into", "update", "using", "table", "window", "with", "references",
];
const STARTERS: &[&str] =
    &["select", "insert", "update", "delete", "with", "create", "alter", "drop", "truncate", "begin", "commit", "rollback", "explain", "replace", "merge", "pragma", "show"];

impl<'a> Query<'a> {
    fn new(text: &'a str, all: &'a [Token], at: usize, cat: Catalog<'a>) -> Self {
        let r = Self::statement(text, all, at);
        let toks = &all[r.clone()];
        let at = at - r.start;
        let low = toks
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let after_dot = i > 0 && i != at && toks[i - 1].kind == Kind::Punct(b'.') && toks[i - 1].end == t.start;
                if t.kind == Kind::Word && !after_dot {
                    text[t.start..t.end].to_ascii_lowercase()
                } else {
                    String::new()
                }
            })
            .collect();
        let mut close = vec![0; toks.len()];
        let mut open = Vec::new();
        for (i, t) in toks.iter().enumerate() {
            match t.kind {
                Kind::Punct(b'(') => open.push(i),
                Kind::Punct(b')') => {
                    if let Some(o) = open.pop() {
                        close[o] = i;
                    }
                }
                _ => {}
            }
        }
        for o in open {
            close[o] = toks.len();
        }
        Self { text, toks, low, close, at, cat }
    }

    /// The tokens of the statement around `at`: between two `;`, and also cut where a blank
    /// line is followed by the start of another statement, as the `;` is often typed last.
    fn statement(text: &str, all: &[Token], at: usize) -> Range<usize> {
        let starts = |i: usize| {
            let t = &all[i];
            let prev = &all[i - 1];
            let word = |t: &Token| text[t.start..t.end].to_ascii_lowercase();
            t.kind == Kind::Word
                && text[prev.end..t.start].split('\n').count() > 2
                && STARTERS.contains(&word(t).as_str())
                && !matches!(prev.kind, Kind::Punct(b'(' | b',' | b'='))
                && !matches!(word(prev).as_str(), "union" | "all" | "except" | "intersect" | "as" | "explain" | "do" | "for" | "on" | "or" | "then" | "begin")
        };
        let mut lo = at;
        let mut depth = 0i32;
        while lo > 0 && all[lo - 1].kind != Kind::End {
            lo -= 1;
            match all[lo].kind {
                Kind::Punct(b')') => depth += 1,
                Kind::Punct(b'(') => depth -= 1,
                _ => {}
            }
            if lo > 0 && depth <= 0 && starts(lo) {
                break;
            }
        }
        let mut hi = at;
        depth = 0;
        while hi < all.len() && all[hi].kind != Kind::End {
            if hi > lo && depth <= 0 && starts(hi) {
                break;
            }
            match all[hi].kind {
                Kind::Punct(b'(') => depth += 1,
                Kind::Punct(b')') => depth -= 1,
                _ => {}
            }
            hi += 1;
        }
        lo..hi
    }

    fn is(&self, i: usize, w: &str) -> bool {
        self.low.get(i).is_some_and(|x| x == w)
    }

    fn word(&self, i: usize) -> &str {
        self.low.get(i).map_or("", String::as_str)
    }

    fn punct(&self, i: usize, c: u8) -> bool {
        self.toks.get(i).is_some_and(|t| t.kind == Kind::Punct(c))
    }

    /// The token after `i`, past the whole group when `i` opens one.
    fn next(&self, i: usize) -> usize {
        self.close[i].max(i) + 1
    }

    /// The token before `i`, past the whole group when `)` stands there.
    fn back(&self, i: usize) -> Option<usize> {
        let p = i.checked_sub(1)?;
        if self.punct(p, b')') {
            return self.close[..p].iter().rposition(|c| *c == p);
        }
        Some(p)
    }

    fn is_query(&self, i: usize) -> bool {
        let mut i = i;
        while self.punct(i, b'(') {
            i += 1;
        }
        matches!(self.word(i), "select" | "with" | "values" | "insert" | "update" | "delete")
    }

    fn reserved(&self, i: usize) -> bool {
        !self.word(i).is_empty() && dialect::is_reserved(self.cat.driver, self.word(i))
    }

    fn is_name(&self, i: usize) -> bool {
        self.toks.get(i).is_some_and(|t| match t.kind {
            Kind::Quoted | Kind::Param => true,
            Kind::Word => !self.reserved(i),
            _ => false,
        })
    }

    fn name(&self, i: usize) -> String {
        name_of(self.text, &self.toks[i])
    }

    /// Keywords in the case of what is typed, else of the statement's last keyword.
    fn upper(&self, typed: &str) -> bool {
        if typed.chars().any(char::is_alphabetic) {
            return !typed.chars().any(char::is_lowercase);
        }
        let before = (0..self.at).rev().find(|&i| self.reserved(i));
        before.is_none_or(|i| self.text[self.toks[i].start..self.toks[i].end].chars().all(|c| !c.is_lowercase()))
    }

    // --- What the statement reads ---

    fn find_table(&self, schema: Option<&str>, name: &str) -> Option<(&'a Schema, &'a Table)> {
        let schemas = || self.cat.schemas.iter().filter(move |s| schema.is_none_or(|n| s.name.eq_ignore_ascii_case(n)));
        let pick = |same: &dyn Fn(&str) -> bool| {
            // A bare name means the default schema first.
            let hits = || schemas().filter_map(|s| s.tables.iter().find(|t| same(&t.name)).map(|t| (s, t)));
            hits().find(|(s, _)| matches!(s.name.as_str(), "public" | "main")).or_else(|| hits().next())
        };
        pick(&|t| t == name).or_else(|| pick(&|t| t.eq_ignore_ascii_case(name) || t.to_lowercase() == name.to_lowercase()))
    }

    fn table_cols(t: &Table) -> Vec<Col> {
        t.columns.iter().map(|c| Col { name: c.name.clone(), detail: c.type_name.clone() }).collect()
    }

    fn resolve(&self, path: &[String], ctes: &[Cte]) -> Ref {
        let name = path.last().cloned().unwrap_or_default();
        if path.len() == 1 {
            if let Some(c) = ctes.iter().rev().find(|c| c.name.eq_ignore_ascii_case(&name)) {
                return Ref { name, aliased: false, table: None, cols: c.cols.clone() };
            }
        }
        let schema = path.len().checked_sub(2).map(|i| path[i].as_str());
        match self.find_table(schema, &name) {
            Some((s, t)) => Ref { name, aliased: false, table: Some((s.name.clone(), t.name.clone())), cols: Self::table_cols(t) },
            None => Ref { name, aliased: false, table: None, cols: Vec::new() },
        }
    }

    /// `schema.table` from token `i`: its parts and the token after.
    fn path(&self, i: usize) -> Option<(Vec<String>, usize)> {
        if !self.is_name(i) {
            return None;
        }
        let mut parts = vec![self.name(i)];
        let mut i = i + 1;
        while self.punct(i, b'.') && i + 1 != self.at && self.toks.get(i + 1).is_some_and(|t| matches!(t.kind, Kind::Word | Kind::Quoted | Kind::Param)) {
            parts.push(self.name(i + 1));
            i += 2;
        }
        Some((parts, i))
    }

    /// One table of a FROM list from token `i` (up to `hi`), into `out`; the token after it.
    fn table_ref(&self, mut i: usize, hi: usize, ctes: &[Cte], depth: usize, out: &mut Vec<Ref>) -> usize {
        while matches!(self.word(i), "only" | "lateral") {
            i += 1;
        }
        if i >= hi {
            return hi;
        }
        let mut found = if self.punct(i, b'(') {
            let end = self.close[i].min(hi);
            let inner = i + 1..end;
            i = end + 1;
            if !self.is_query(inner.start) {
                // `FROM (a JOIN b ON …)`: the tables inside keep their names.
                let first = self.table_ref(inner.start, inner.end, ctes, depth, out);
                self.refs(first..inner.end, ctes, depth, out);
                return i.min(hi);
            }
            Ref { name: String::new(), aliased: false, table: None, cols: self.output(inner, ctes, depth + 1) }
        } else {
            let Some((path, next)) = self.path(i) else { return i };
            let list = i > 0 && matches!(self.word(i - 1), "into" | "references" | "on" | "table" | "exists");
            i = next;
            if self.punct(i, b'(') && !list {
                // A function that returns rows; its columns are not known.
                i = self.next(i);
                Ref { name: path.last().cloned().unwrap_or_default(), aliased: false, table: None, cols: Vec::new() }
            } else {
                self.resolve(&path, ctes)
            }
        };
        // The caret is where the alias would be: what follows is not one.
        let as_word = self.is(i, "as");
        let a = i + usize::from(as_word);
        if a < hi && a != self.at && self.is_name(a) && !(self.toks[a].kind == Kind::Word && self.follows_table(a)) {
            found.name = self.name(a);
            found.aliased = true;
            i = a + 1;
            if self.punct(i, b'(') && !found.cols.is_empty() {
                let names = self.names_in(i);
                for (c, n) in found.cols.iter_mut().zip(names) {
                    c.name = n;
                }
                i = self.next(i);
            }
        }
        out.push(found);
        i.min(hi)
    }

    /// A word that is no alias though the dialect does not reserve it.
    fn follows_table(&self, i: usize) -> bool {
        matches!(self.word(i), "values" | "value" | "force" | "ignore" | "use" | "indexed" | "tablesample" | "straight_join" | "partition" | "fetch" | "for" | "window" | "add" | "rename" | "conflict")
    }

    /// The names of a list in parentheses.
    fn names_in(&self, open: usize) -> Vec<String> {
        (open + 1..self.close[open]).filter(|&i| self.is_name(i) && (self.punct(i - 1, b'(') || self.punct(i - 1, b','))).map(|i| self.name(i)).collect()
    }

    /// The tables of one SELECT (or UPDATE, INSERT, DELETE) in `r`, without its subqueries.
    fn refs(&self, r: Range<usize>, ctes: &[Cte], depth: usize, out: &mut Vec<Ref>) {
        let mut i = r.start;
        while i < r.end {
            let first = i == r.start;
            let list = match self.word(i) {
                "from" => i == 0 || !self.is(i - 1, "distinct"),
                "using" => !self.punct(i + 1, b'(') || self.is_query(i + 2),
                "join" | "straight_join" | "into" | "references" => true,
                "update" => first,
                "table" => i > 0 && matches!(self.word(i - 1), "alter" | "drop" | "truncate"),
                "on" => self.word(r.start) == "create" && (r.start..i).any(|j| matches!(self.word(j), "index" | "trigger")),
                _ => {
                    i = self.next(i);
                    continue;
                }
            };
            let many = matches!(self.word(i), "from" | "using" | "update");
            i += 1;
            if !list {
                continue;
            }
            if self.is(i, "if") {
                while matches!(self.word(i), "if" | "not" | "exists") {
                    i += 1;
                }
            }
            i = self.table_ref(i, r.end, ctes, depth, out);
            while many && i < r.end && self.punct(i, b',') {
                i = self.table_ref(i + 1, r.end, ctes, depth, out);
            }
        }
    }

    /// Reads `WITH a AS (…), b AS (…)` at the start of `r` into `ctes`; the token of the query
    /// after them. Stops at the CTE whose body holds the caret when `inside` asks for that.
    fn ctes(&self, r: Range<usize>, ctes: &mut Vec<Cte>, depth: usize, inside: bool) -> (usize, Option<usize>) {
        let mut i = r.start;
        if !self.is(i, "with") {
            return (i, None);
        }
        i += 1;
        if self.is(i, "recursive") {
            i += 1;
        }
        while i < r.end && self.is_name(i) {
            let name = self.name(i);
            i += 1;
            let mut names = Vec::new();
            if self.punct(i, b'(') {
                names = self.names_in(i);
                i = self.next(i);
            }
            while matches!(self.word(i), "as" | "not" | "materialized") {
                i += 1;
            }
            if i >= r.end || !self.punct(i, b'(') {
                ctes.push(Cte { name, cols: Vec::new() });
                break;
            }
            let end = self.close[i].min(r.end);
            if inside && i < self.at && self.at <= end {
                // Its own name is known inside it (a recursive query).
                let cols = names.into_iter().map(|name| Col { name, detail: String::new() }).collect();
                ctes.push(Cte { name, cols });
                return (end, Some(i));
            }
            let mut cols = self.output(i + 1..end, ctes, depth + 1);
            for (k, n) in names.into_iter().enumerate() {
                match cols.get_mut(k) {
                    Some(c) => c.name = n,
                    None => cols.push(Col { name: n, detail: String::new() }),
                }
            }
            ctes.push(Cte { name, cols });
            i = end + 1;
            if self.punct(i, b',') {
                i += 1;
            } else {
                break;
            }
        }
        (i.min(r.end), None)
    }

    /// The parts of `r` between UNION, INTERSECT and EXCEPT.
    fn parts(&self, r: Range<usize>) -> Vec<Range<usize>> {
        let mut out = Vec::new();
        let mut from = r.start;
        let mut i = r.start;
        while i < r.end {
            if matches!(self.word(i), "union" | "intersect" | "except") {
                out.push(from..i);
                i += 1;
                if matches!(self.word(i), "all" | "distinct") {
                    i += 1;
                }
                from = i;
                continue;
            }
            i = self.next(i);
        }
        out.push(from..r.end);
        out
    }

    /// The columns a query gives to the one around it.
    fn output(&self, r: Range<usize>, outer: &[Cte], depth: usize) -> Vec<Col> {
        if depth > MAX_DEPTH || r.start >= r.end {
            return Vec::new();
        }
        if self.punct(r.start, b'(') {
            return self.output(r.start + 1..self.close[r.start].min(r.end), outer, depth + 1);
        }
        let mut ctes: Vec<Cte> = outer.iter().map(|c| Cte { name: c.name.clone(), cols: c.cols.clone() }).collect();
        let (main, _) = self.ctes(r.clone(), &mut ctes, depth, false);
        let Some(part) = self.parts(main..r.end).into_iter().next() else { return Vec::new() };
        let mut refs = Vec::new();
        self.refs(part.clone(), &ctes, depth, &mut refs);
        self.select_list(part, &refs)
    }

    /// The columns of the select list (or RETURNING) of one query over `refs`.
    fn select_list(&self, part: Range<usize>, refs: &[Ref]) -> Vec<Col> {
        let mut i = part.start;
        while i < part.end && !matches!(self.word(i), "select" | "returning") {
            i = self.next(i);
        }
        i += 1;
        while matches!(self.word(i), "distinct" | "all") {
            i += 1;
            if self.is(i, "on") && self.punct(i + 1, b'(') {
                i = self.next(i + 1);
            }
        }
        let mut out = Vec::new();
        while i < part.end {
            let from = i;
            while i < part.end && !self.punct(i, b',') && !matches!(self.word(i), "from" | "into" | "where" | "order" | "group" | "limit" | "having") {
                i = self.next(i);
            }
            let end = i.min(part.end);
            if end > from {
                self.select_item(from..end, refs, &mut out);
            }
            if !self.punct(i, b',') {
                break;
            }
            i += 1;
        }
        out
    }

    fn select_item(&self, r: Range<usize>, refs: &[Ref], out: &mut Vec<Col>) {
        let last = r.end - 1;
        if self.punct(last, b'*') && (r.len() == 1 || self.punct(last - 1, b'.')) {
            let of = (r.len() > 2).then(|| self.name(last - 2));
            for t in refs.iter().filter(|t| of.as_ref().is_none_or(|n| t.name.eq_ignore_ascii_case(n))) {
                out.extend(t.cols.iter().cloned());
            }
            return;
        }
        if self.toks[last].kind == Kind::Param || !matches!(self.toks[last].kind, Kind::Word | Kind::Quoted) || self.is(last, "end") {
            return;
        }
        let name = self.name(last);
        // `a`, `t.a`, `t.a AS b`, `t.a b`: the type is the column's.
        let source = if r.len() == 1 || self.punct(last - 1, b'.') {
            Some(last)
        } else {
            let e = last - usize::from(self.is(last - 1, "as"));
            (e > r.start && (e - r.start == 1 || self.punct(e - 2, b'.'))).then(|| e - 1)
        };
        let of = source.filter(|s| *s >= r.start + 2 && self.punct(s - 1, b'.')).map(|s| self.name(s - 2));
        let detail = source
            .map(|s| self.name(s))
            .and_then(|c| {
                let cols = refs.iter().filter(|t| of.as_ref().is_none_or(|n| t.name.eq_ignore_ascii_case(n))).flat_map(|t| &t.cols);
                cols.into_iter().find(|x| x.name.eq_ignore_ascii_case(&c)).map(|x| x.detail.clone())
            })
            .unwrap_or_default();
        out.push(Col { name, detail });
    }

    // --- The caret ---

    /// The innermost `(` around the caret in `r`.
    fn paren(&self, r: Range<usize>) -> Option<usize> {
        (r.start..self.at.min(r.end)).rev().find(|&i| self.punct(i, b'(') && self.at <= self.close[i])
    }

    /// The outermost `(` around the caret in `r`.
    fn outer_paren(&self, r: Range<usize>) -> Option<usize> {
        let mut i = r.start;
        while i < self.at.min(r.end) {
            if self.punct(i, b'(') && self.at <= self.close[i] {
                return Some(i);
            }
            i = self.next(i);
        }
        None
    }

    /// The last clause word before `i` at its depth, not further back than `lo`.
    fn clause(&self, mut i: usize, lo: usize) -> Option<usize> {
        while let Some(p) = self.back(i).filter(|p| *p >= lo) {
            if self.punct(p, b'(') && self.close[p] >= i {
                return None;
            }
            if CLAUSES.contains(&self.word(p)) && !(self.is(p, "from") && p > 0 && self.is(p - 1, "distinct")) {
                return Some(p);
            }
            i = p;
        }
        None
    }

    /// The tables in reach of the caret, the innermost query first, the CTEs, and the tokens
    /// of the innermost query.
    fn scopes(&self) -> (Vec<Vec<Ref>>, Vec<Cte>, Range<usize>) {
        let mut ctes = Vec::new();
        let mut levels: Vec<Vec<Ref>> = Vec::new();
        let mut r = 0..self.toks.len();
        loop {
            let (main, body) = self.ctes(r.clone(), &mut ctes, 0, true);
            if let Some(p) = body {
                // The query that uses the CTE is not visible in it.
                r = p + 1..self.close[p];
                continue;
            }
            let parts = self.parts(main..r.end);
            let part = parts.iter().find(|p| self.at <= p.end).or(parts.last()).cloned().unwrap_or(main..r.end);
            // `INSERT INTO t SELECT …`: the query does not see the columns of `t`.
            if matches!(self.word(part.start), "insert" | "replace") {
                let mut i = part.start;
                let mut query = None;
                while i < self.at.min(part.end) {
                    match self.word(i) {
                        "select" | "with" => query = query.or(Some(i)),
                        "conflict" | "returning" | "duplicate" => query = None,
                        _ => {}
                    }
                    i = self.next(i);
                }
                if let Some(q) = query {
                    r = q..part.end;
                    continue;
                }
            }
            let mut refs = Vec::new();
            self.refs(part.clone(), &ctes, 0, &mut refs);
            // Parentheses that hold no query belong to this one: a call, a list, a join.
            let mut p = self.outer_paren(part.clone());
            while let Some(i) = p.filter(|i| !self.is_query(i + 1) || self.at <= i + 1) {
                p = self.outer_paren(i + 1..self.close[i]);
            }
            let Some(p) = p else {
                levels.insert(0, refs);
                return (levels, ctes, part);
            };
            let from = self.clause(p, part.start).is_some_and(|c| matches!(self.word(c), "from" | "join" | "using"));
            if !from || (p > 0 && self.is(p - 1, "lateral")) {
                levels.insert(0, refs);
            } else {
                levels.clear();
            }
            r = p + 1..self.close[p];
        }
    }

    fn want(&self) -> (Want, Vec<Vec<Ref>>, Vec<Cte>, Range<usize>) {
        let (levels, ctes, part) = self.scopes();
        let want = self.want_in(&levels, &ctes, &part);
        (want, levels, ctes, part)
    }

    fn want_in(&self, levels: &[Vec<Ref>], ctes: &[Cte], part: &Range<usize>) -> Want {
        let Some(prev) = self.at.checked_sub(1) else { return Want::Statement };
        let refs = levels.first().map_or(&[][..], Vec::as_slice);
        let first = self.word(part.start);
        let kind = self.toks[prev].kind;
        let paren = self.paren(part.clone());
        let clause = self.clause(self.at, part.start).map_or("", |c| self.word(c));
        let call = paren.is_some_and(|p| p > 0 && !self.is_query(p + 1) && (self.is_name(p - 1) || matches!(self.word(p - 1), "left" | "right" | "cast")));
        match kind {
            Kind::Punct(b'.') => {
                let mut path = Vec::new();
                let mut i = prev;
                while i > 0 && matches!(self.toks[i - 1].kind, Kind::Word | Kind::Quoted) {
                    path.insert(0, self.name(i - 1));
                    match i.checked_sub(2) {
                        Some(d) if self.punct(d, b'.') => i = d,
                        _ => break,
                    }
                }
                return if path.is_empty() { Want::Nothing } else { Want::Dotted(path) };
            }
            Kind::Cast => return Want::Types,
            _ => {}
        }
        if let Some(p) = paren.filter(|_| matches!(kind, Kind::Punct(b'(' | b','))) {
            if let Some(w) = self.list_want(p, refs, ctes) {
                return w;
            }
        }
        let table_word = |i: usize| match self.word(i) {
            "from" => !call && !(i > 0 && self.is(i - 1, "distinct")),
            "join" | "straight_join" | "into" | "references" | "table" | "only" => true,
            "truncate" | "describe" => true,
            "view" => i > 0 && matches!(self.word(i - 1), "drop" | "alter"),
            "exists" => i > 1 && self.is(i - 1, "if") && matches!(self.word(i - 2), "table" | "view"),
            "update" => i == part.start,
            "using" => matches!(first, "delete" | "merge"),
            "on" => first == "create" && !(part.start..i).any(|j| matches!(self.word(j), "table" | "from" | "view")),
            _ => false,
        };
        if table_word(prev) {
            return if first == "create" && matches!(self.word(prev), "table" | "exists") { Want::Nothing } else { Want::Tables };
        }
        let in_tables = matches!(clause, "from" | "join" | "update" | "into") || (clause == "using" && matches!(first, "delete" | "merge"));
        match kind {
            Kind::Punct(b',') if in_tables && paren.is_none_or(|p| self.is_query(p + 1)) => return Want::Tables,
            Kind::Punct(b'(') if prev > 0 && table_word(prev - 1) => return Want::Tables,
            Kind::Punct(b',') if clause == "set" && first != "set" => return Want::Columns(refs.first().map(|r| r.cols.clone()).unwrap_or_default()),
            _ => {}
        }
        match self.word(prev) {
            "as" if paren.is_some_and(|p| p > 0 && matches!(self.word(p - 1), "cast" | "try_cast")) => return Want::Types,
            "as" if first == "create" && !(part.start..prev).any(|i| self.is(i, "select")) => return Want::Statement,
            "as" | "limit" | "offset" => return Want::Nothing,
            "explain" | "begin" => return Want::Statement,
            "on" if clause == "on" && refs.len() > 1 => return Want::JoinOn,
            "set" if first == "set" => return Want::Nothing,
            "set" => return Want::Columns(refs.first().map(|r| r.cols.clone()).unwrap_or_default()),
            "left" | "right" | "full" => return Want::Follow(&["join", "outer join"]),
            "outer" | "inner" | "cross" | "natural" => return Want::Follow(&["join"]),
            "group" | "order" | "partition" => return Want::Follow(&["by"]),
            "insert" => return Want::Follow(&["into"]),
            "replace" if prev == part.start => return Want::Follow(&["into"]),
            "delete" => return Want::Follow(&["from"]),
            "primary" | "foreign" => return Want::Follow(&["key"]),
            "is" => return Want::Follow(&["null", "not null", "distinct from", "not distinct from"]),
            "union" | "intersect" | "except" => return Want::Follow(&["all", "select"]),
            "create" => {
                return Want::Follow(&["table", "table if not exists", "view", "index", "unique index", "or replace view", "temporary table", "trigger"]);
            }
            "drop" | "alter" if prev == part.start => return Want::Follow(&["table", "view", "index", "table if exists", "trigger", "schema"]),
            _ => {}
        }
        // The columns a CREATE TABLE lists: a name of one's own, then its type.
        let created = first == "create" && paren.is_some_and(|p| (part.start..p).any(|i| self.is(i, "table")) && self.paren(part.start..p).is_none() && !self.is_query(p + 1));
        if created && matches!(kind, Kind::Punct(b'(' | b',')) {
            return Want::Follow(&["primary key", "foreign key", "unique", "check", "constraint"]);
        }
        let new_name = created && prev > 0 && matches!(self.toks[prev - 1].kind, Kind::Punct(b'(' | b','));
        if self.is_name(prev) && (new_name || (first == "alter" && matches!(self.word(prev - 1), "column" | "add"))) {
            return Want::Types;
        }
        let star = kind == Kind::Punct(b'*') && prev > 0 && (self.punct(prev - 1, b'.') || self.punct(prev - 1, b',') || self.punct(prev - 1, b'(') || self.reserved(prev - 1));
        let operand = star
            || matches!(kind, Kind::Number | Kind::String | Kind::Quoted | Kind::Param | Kind::Punct(b')' | b']'))
            || (kind == Kind::Word && (!self.reserved(prev) || matches!(self.word(prev), "null" | "true" | "false" | "end" | "asc" | "desc" | "current_date" | "current_time" | "current_timestamp")));
        if operand {
            return Want::Words;
        }
        if paren.is_some_and(|p| p > 0 && self.clause(p, part.start).is_some_and(|c| self.is(c, "values"))) && first != "select" {
            return Want::Value;
        }
        Want::Expression
    }

    /// The columns that can stand in the list opened at `p`: `INSERT INTO t (…)`, `USING (…)`,
    /// `REFERENCES t (…)`, `ON t (…)` of an index, `ON CONFLICT (…)`.
    fn list_want(&self, p: usize, refs: &[Ref], ctes: &[Cte]) -> Option<Want> {
        let before = p.checked_sub(1)?;
        match self.word(before) {
            "conflict" => return Some(Want::Columns(refs.first()?.cols.clone())),
            "using" => {
                // A join's USING: the columns both sides have.
                let (joined, rest) = refs.split_last()?;
                let shared = |c: &&Col| rest.iter().any(|r| r.cols.iter().any(|x| x.name.eq_ignore_ascii_case(&c.name)));
                return Some(Want::Columns(joined.cols.iter().filter(shared).cloned().collect()));
            }
            _ => {}
        }
        // Back over `schema.table` to the word that names it.
        let mut i = before;
        while i >= 2 && self.is_after_dot(i) {
            i -= 2;
        }
        let word = i.checked_sub(1).map_or("", |w| self.word(w));
        let index = word == "on" && (0..i).any(|j| self.is(j, "index"));
        if !(matches!(word, "into" | "references") || index) {
            return None;
        }
        let (path, _) = self.path(i)?;
        Some(Want::Columns(self.resolve(&path, ctes).cols))
    }

    fn is_after_dot(&self, i: usize) -> bool {
        i > 0 && self.punct(i - 1, b'.')
    }
}

/// The list being built.
struct Items<'q, 'a> {
    q: &'q Query<'a>,
    typed: &'q str,
    /// Inside a quoted name; true while its closing quote is missing.
    quote: Option<bool>,
    upper: bool,
    items: Vec<Item>,
    seen: HashSet<(String, String)>,
}

impl Items<'_, '_> {
    fn add(&mut self, label: String, insert: String, detail: String, kind: ItemKind) {
        // The same name twice says the same thing twice.
        if self.seen.insert((label.clone(), detail.clone())) {
            self.items.push(Item { label, insert, detail, kind });
        }
    }

    /// `name` as it is written here: bare, in quotes, or as the rest of an open quote.
    fn written(&self, name: &str) -> String {
        let driver = self.q.cat.driver;
        let quoted = || match driver {
            Some(d) => quote_ident(d, name),
            None => format!("\"{}\"", name.replace('"', "\"\"")),
        };
        match self.quote {
            Some(open) => {
                let q = quoted();
                q[1..if open { q.len() } else { q.len() - 1 }].to_string()
            }
            None if dialect::is_bare_name(driver, name) => name.to_string(),
            None => quoted(),
        }
    }

    fn name(&mut self, name: &str, detail: String, kind: ItemKind) {
        let w = self.written(name);
        self.add(name.to_string(), w, detail, kind);
    }

    fn words(&mut self, words: impl Iterator<Item = &'static str>) {
        if self.quote.is_some() {
            return;
        }
        for w in words {
            let w = if self.upper { w.to_ascii_uppercase() } else { w.to_string() };
            self.add(w.clone(), w, String::new(), ItemKind::Keyword);
        }
    }

    fn functions(&mut self) {
        if self.quote.is_some() {
            return;
        }
        for f in dialect::functions(self.q.cat.driver) {
            let f = if self.upper && !self.typed.is_empty() { f.to_ascii_uppercase() } else { f.to_string() };
            self.add(f.clone(), f, String::new(), ItemKind::Function);
        }
    }

    fn columns(&mut self, refs: &[Ref]) {
        let mut count = std::collections::HashMap::new();
        for c in refs.iter().flat_map(|r| &r.cols) {
            *count.entry(c.name.to_lowercase()).or_insert(0usize) += 1;
        }
        for r in refs {
            for c in &r.cols {
                let detail = join_detail(&c.detail, &r.name);
                let mut insert = self.written(&c.name);
                // Two tables have this column: only the full name means one of them.
                if count[&c.name.to_lowercase()] > 1 && self.quote.is_none() && !r.name.is_empty() {
                    insert = format!("{}.{insert}", self.written(&r.name));
                }
                self.add(c.name.clone(), insert, detail, ItemKind::Column);
            }
        }
    }

    fn tables(&mut self, schema: Option<&str>, related: &[(String, String)]) {
        let q = self.q;
        let several = q.cat.schemas.iter().filter(|s| !s.tables.is_empty()).count() > 1;
        let mut hits: Vec<(&Schema, &Table)> =
            q.cat.schemas.iter().filter(|s| schema.is_none_or(|n| s.name.eq_ignore_ascii_case(n))).flat_map(|s| s.tables.iter().map(move |t| (s, t))).collect();
        // Tables a foreign key leads to come first, then the default schema.
        hits.sort_by_key(|(s, t)| (!related.iter().any(|(rs, rt)| *rs == s.name && *rt == t.name), !matches!(s.name.as_str(), "public" | "main")));
        for (s, t) in hits {
            let kind = if t.kind == TableKind::View { ItemKind::View } else { ItemKind::Table };
            let mut insert = self.written(&t.name);
            // A bare name finds the table of the default schema (or of the only one).
            let hidden = several && schema.is_none() && q.find_table(None, &t.name).is_some_and(|(f, _)| f.name != s.name);
            if hidden && self.quote.is_none() {
                insert = format!("{}.{insert}", self.written(&s.name));
            }
            let detail = if several { s.name.clone() } else { String::new() };
            self.add(t.name.clone(), insert, detail, kind);
        }
    }

    /// Tables that a foreign key joins with one of `refs`.
    fn related(&self, refs: &[Ref]) -> Vec<(String, String)> {
        let has = |s: &str, t: &str| refs.iter().any(|r| r.table.as_ref().is_some_and(|(rs, rt)| rs == s && rt == t));
        let mut out = Vec::new();
        for k in self.q.cat.keys {
            if has(&k.schema, &k.table) {
                out.push((k.ref_schema.clone(), k.ref_table.clone()));
            }
            if has(&k.ref_schema, &k.ref_table) {
                out.push((k.schema.clone(), k.table.clone()));
            }
        }
        out
    }

    /// The conditions foreign keys give for joining the last table before the caret.
    fn joins(&mut self, refs: &[Ref]) {
        let q = self.q;
        let before = {
            // Tables after the caret belong to later joins.
            let mut v = Vec::new();
            let (_, ctes, part) = q.scopes();
            q.refs(part.start..q.at, &ctes, 0, &mut v);
            v.len().min(refs.len())
        };
        let Some((joined, rest)) = refs[..before].split_last() else { return };
        let Some((js, jt)) = &joined.table else { return };
        for k in q.cat.keys {
            for r in rest {
                let Some((rs, rt)) = &r.table else { continue };
                let from_joined = k.schema == *js && k.table == *jt && k.ref_schema == *rs && k.ref_table == *rt;
                let to_joined = k.schema == *rs && k.table == *rt && k.ref_schema == *js && k.ref_table == *jt;
                for (on, a, b) in [(from_joined, joined, r), (to_joined, r, joined)] {
                    if on && k.columns.len() == k.ref_columns.len() {
                        let side = |r: &Ref, c: &str| format!("{}.{}", self.written(&r.name), self.written(c));
                        let text = k.columns.iter().zip(&k.ref_columns).map(|(x, y)| format!("{} = {}", side(a, x), side(b, y))).collect::<Vec<_>>();
                        let text = text.join(if self.upper { " AND " } else { " and " });
                        self.add(text.clone(), text, String::new(), ItemKind::Join);
                    }
                }
            }
        }
    }

    fn aliases(&mut self, refs: &[Ref]) {
        for r in refs.iter().filter(|r| !r.name.is_empty() && !r.name.contains(crate::tokens::HOLE)) {
            let detail = r.table.as_ref().filter(|_| r.aliased).map(|t| t.1.clone()).unwrap_or_default();
            self.name(&r.name, detail, ItemKind::Alias);
        }
    }

    fn fill(&mut self, want: Want, levels: &[Vec<Ref>], ctes: &[Cte], part: Range<usize>, all: &[Token], current: Option<usize>) {
        let q = self.q;
        let driver = q.cat.driver;
        let inner = levels.first().map_or(&[][..], Vec::as_slice);
        match want {
            Want::Nothing => {}
            Want::Statement => self.words(dialect::statements(driver)),
            Want::Types => self.words(dialect::types(driver)),
            Want::Words => self.words(dialect::words(driver)),
            // MySQL has no IS DISTINCT FROM.
            Want::Follow(w) => self.words(w.iter().copied().filter(|w| driver != Some(Driver::Mysql) || !w.contains("distinct"))),
            Want::Tables => {
                for c in ctes.iter().rev() {
                    self.name(&c.name, String::new(), ItemKind::Alias);
                }
                let related = self.related(inner);
                self.tables(None, &related);
                for s in q.cat.schemas {
                    self.name(&s.name, String::new(), ItemKind::Schema);
                }
                if q.cat.schemas.is_empty() {
                    self.file_names(all, current, Names::Tables);
                }
                self.words(["select", "lateral"].into_iter().filter(|_| q.at > 0 && q.punct(q.at - 1, b'(')));
            }
            Want::Columns(cols) => {
                for c in &cols {
                    self.name(&c.name, c.detail.clone(), ItemKind::Column);
                }
                if cols.is_empty() {
                    self.file_names(all, current, Names::Any);
                }
            }
            Want::Dotted(path) => self.dotted(&path, levels, ctes, all, current),
            Want::Value => {
                self.functions();
                self.words(dialect::words(driver));
            }
            Want::JoinOn => {
                self.joins(inner);
                self.expression(levels, part, all, current);
            }
            Want::Expression => self.expression(levels, part, all, current),
        }
    }

    fn expression(&mut self, levels: &[Vec<Ref>], part: Range<usize>, all: &[Token], current: Option<usize>) {
        let q = self.q;
        let inner = levels.first().map_or(&[][..], Vec::as_slice);
        self.columns(inner);
        if q.clause(q.at, part.start).is_some_and(|c| matches!(q.word(c), "by" | "having")) {
            // ORDER BY can name what the select list calls its columns.
            for c in q.select_list(part, inner) {
                if !inner.iter().any(|r| r.cols.iter().any(|x| x.name == c.name)) {
                    self.name(&c.name, c.detail, ItemKind::Alias);
                }
            }
        }
        self.aliases(inner);
        for outer in levels.iter().skip(1) {
            self.columns(outer);
            self.aliases(outer);
        }
        if q.cat.schemas.is_empty() {
            self.file_names(all, current, Names::Any);
        } else if levels.iter().all(Vec::is_empty) && !self.typed.is_empty() {
            // Before FROM is written: any column that starts like this, then the tables.
            let typed = self.typed.to_lowercase();
            let hits = q.cat.schemas.iter().flat_map(|s| &s.tables).flat_map(|t| t.columns.iter().map(move |c| (t, c)));
            for (t, c) in hits.filter(|(_, c)| c.name.to_lowercase().starts_with(&typed)).take(MAX_LOOSE) {
                self.name(&c.name, join_detail(&c.type_name, &t.name), ItemKind::Column);
            }
            self.tables(None, &[]);
        }
        self.functions();
        self.words(dialect::words(q.cat.driver));
    }

    fn dotted(&mut self, path: &[String], levels: &[Vec<Ref>], ctes: &[Cte], all: &[Token], current: Option<usize>) {
        let q = self.q;
        let same = |a: &str, b: &str| a.to_lowercase() == b.to_lowercase();
        let last = &path[path.len() - 1];
        if path.len() == 1 {
            // `excluded` in ON CONFLICT is the row that could not be inserted.
            let conflict = levels.first().and_then(|l| l.first()).filter(|_| same(last, "excluded") && (0..q.at).any(|i| q.is(i, "conflict")));
            if let Some(r) = levels.iter().flatten().find(|r| same(&r.name, last) && !r.cols.is_empty()).or(conflict) {
                for c in &r.cols {
                    self.name(&c.name, c.detail.clone(), ItemKind::Column);
                }
            } else if q.cat.schemas.iter().any(|s| same(&s.name, last)) {
                self.tables(Some(last), &[]);
            } else {
                for c in q.resolve(path, ctes).cols {
                    self.name(&c.name, c.detail, ItemKind::Column);
                }
            }
        } else {
            for c in q.resolve(path, &[]).cols {
                self.name(&c.name, c.detail, ItemKind::Column);
            }
        }
        if self.items.is_empty() {
            self.file_names(all, current, Names::Dotted);
        }
    }

    /// Names the text itself uses, without the word being typed.
    fn file_names(&mut self, all: &[Token], current: Option<usize>, which: Names) {
        let q = self.q;
        let driver = q.cat.driver;
        let low = |i: usize| q.text[all[i].start..all[i].end].to_ascii_lowercase();
        let dot = |i: usize| all.get(i).is_some_and(|t| t.kind == Kind::Punct(b'.'));
        // What completion offers as SQL anyway is not a name of the file.
        let words: HashSet<&str> = dialect::statements(driver).chain(dialect::types(driver)).chain(dialect::words(driver)).chain(dialect::functions(driver)).collect();
        let mut names = HashSet::new();
        for (i, t) in all.iter().enumerate() {
            let closed = t.kind == Kind::Quoted && !t.open && t.end - t.start > 2;
            if Some(i) == current || !(closed || t.kind == Kind::Word) {
                continue;
            }
            let after_dot = i > 0 && dot(i - 1);
            let fits = match which {
                Names::Dotted => after_dot && !dot(i + 1),
                Names::Tables => {
                    let first = if after_dot && i > 2 { i - 2 } else { i };
                    first > 0 && matches!(low(first - 1).as_str(), "from" | "join" | "into" | "update" | "table" | "exists" | "references")
                }
                Names::Any => true,
            };
            let name = if fits { name_of(q.text, t) } else { continue };
            if t.kind == Kind::Word && (words.contains(low(i).as_str()) || dialect::is_reserved(driver, &name)) || !names.insert(name.clone()) {
                continue;
            }
            self.name(&name, String::new(), if which == Names::Tables { ItemKind::Table } else { ItemKind::Alias });
            if names.len() == MAX_NAMES {
                return;
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Names {
    Tables,
    Dotted,
    Any,
}

fn join_detail(a: &str, b: &str) -> String {
    match (a.is_empty(), b.is_empty()) {
        (true, _) => b.to_string(),
        (_, true) => a.to_string(),
        _ => format!("{a}  {b}"),
    }
}
