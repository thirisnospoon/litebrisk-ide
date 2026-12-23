//! SQL as tokens, for completion: names, strings, parameters. Works on unfinished text, so an
//! open string or quote simply runs to the end.

use crate::Driver;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Word,
    /// A quoted name: `"x"`, `` `x` ``, `[x]`.
    Quoted,
    String,
    Comment,
    Number,
    /// `%s`, `%(n)s`, `:name`, `?`, `$1`, or a value a program puts there.
    Param,
    /// `;`, or a `$tag$` around a function body: the statements in it are complete by themselves.
    End,
    Punct(u8),
    /// `::`.
    Cast,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    pub kind: Kind,
    pub start: usize,
    pub end: usize,
    /// A string, quoted name or comment that was not closed.
    pub open: bool,
}

/// Stands for a value a program puts into the text (an f-string's `{x}`): one operand or name.
pub const HOLE: char = '\u{FFFC}';

/// The end of a string or name that starts at `i` with `quote`; a doubled quote is part of it.
fn quoted_end(b: &[u8], i: usize, quote: u8, backslash: bool) -> (usize, bool) {
    let mut i = i + 1;
    while i < b.len() {
        if b[i] == b'\\' && backslash {
            i += 2;
        } else if b[i] == quote {
            if b.get(i + 1) != Some(&quote) {
                return (i + 1, false);
            }
            i += 2;
        } else {
            i += 1;
        }
    }
    (b.len(), true)
}

fn line_end(b: &[u8], i: usize) -> usize {
    b[i..].iter().position(|c| *c == b'\n').map_or(b.len(), |n| i + n)
}

fn word_byte(c: u8) -> bool {
    c == b'_' || c.is_ascii_alphanumeric() || c >= 0x80
}

pub fn tokens(text: &str, driver: Option<Driver>) -> Vec<Token> {
    let b = text.as_bytes();
    let mysql = driver == Some(Driver::Mysql);
    let backslash = matches!(driver, Some(Driver::Mysql | Driver::Clickhouse));
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let start = i;
        let next = b.get(i + 1).copied().unwrap_or(0);
        let mut open = false;
        let kind = match c {
            _ if c.is_ascii_whitespace() => {
                i += 1;
                continue;
            }
            b'-' if next == b'-' => {
                i = line_end(b, i);
                open = i == b.len();
                Kind::Comment
            }
            b'#' if mysql => {
                i = line_end(b, i);
                open = i == b.len();
                Kind::Comment
            }
            b'/' if next == b'*' => {
                let end = text[i + 2..].find("*/");
                open = end.is_none();
                i = end.map_or(b.len(), |n| i + 2 + n + 2);
                Kind::Comment
            }
            b'\'' => {
                // `E'\''` in PostgreSQL; MySQL and ClickHouse always.
                let e_string = i > 0 && matches!(b[i - 1], b'e' | b'E') && (i < 2 || !word_byte(b[i - 2]));
                (i, open) = quoted_end(b, i, c, backslash || (e_string && matches!(driver, Some(Driver::Postgres | Driver::DuckDb))));
                Kind::String
            }
            b'"' if mysql => {
                (i, open) = quoted_end(b, i, c, true);
                Kind::String
            }
            b'"' | b'`' => {
                (i, open) = quoted_end(b, i, c, false);
                Kind::Quoted
            }
            b'[' if matches!(driver, Some(Driver::Sqlite | Driver::SqlServer)) => {
                let line = &b[i..line_end(b, i)];
                let end = line.iter().position(|c| *c == b']');
                open = end.is_none();
                i += end.map_or(line.len(), |n| n + 1);
                Kind::Quoted
            }
            b';' => {
                i += 1;
                Kind::End
            }
            b'$' if next.is_ascii_digit() => {
                i += 1 + b[i + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
                Kind::Param
            }
            b'$' if next == b'$' || word_byte(next) => {
                let end = i + 1 + b[i + 1..].iter().take_while(|c| word_byte(**c)).count();
                let tag = b.get(end) == Some(&b'$');
                i = if tag { end + 1 } else { end };
                // `$name` alone is a parameter (SQLite).
                if tag {
                    Kind::End
                } else {
                    Kind::Param
                }
            }
            b':' if next == b':' => {
                i += 2;
                Kind::Cast
            }
            b':' | b'@' if word_byte(next) => {
                i += 1 + b[i + 1..].iter().take_while(|c| word_byte(**c)).count();
                Kind::Param
            }
            b'%' if next == b's' && !b.get(i + 2).is_some_and(|c| word_byte(*c)) => {
                i += 2;
                Kind::Param
            }
            b'%' if next == b'(' => match text[i + 2..].find(')').filter(|n| b.get(i + 3 + n) == Some(&b's') && b[i + 2..i + 2 + n].iter().all(|c| word_byte(*c))) {
                Some(n) => {
                    i += n + 4;
                    Kind::Param
                }
                None => {
                    i += 1;
                    Kind::Punct(c)
                }
            },
            b'?' => {
                i += 1;
                Kind::Param
            }
            _ if text[i..].starts_with(HOLE) => {
                i += HOLE.len_utf8();
                Kind::Param
            }
            _ if c.is_ascii_digit() => {
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'.') {
                    i += 1;
                }
                Kind::Number
            }
            _ if word_byte(c) => {
                while i < b.len() && (word_byte(b[i]) || b[i] == b'$') && !text[i..].starts_with(HOLE) {
                    i += text[i..].chars().next().map_or(1, char::len_utf8);
                }
                Kind::Word
            }
            _ => {
                i += 1;
                Kind::Punct(c)
            }
        };
        i = i.min(b.len());
        out.push(Token { kind, start, end: i, open });
    }
    out
}

/// The name a word or quoted token stands for.
pub fn name_of(text: &str, t: &Token) -> String {
    let s = &text[t.start..t.end];
    if t.kind != Kind::Quoted {
        return s.to_string();
    }
    let quote = &s[..1];
    let close = if quote == "[" { "]" } else { quote };
    let body = if t.open { &s[1..] } else { &s[1..s.len() - 1] };
    body.replace(&close.repeat(2), close)
}
