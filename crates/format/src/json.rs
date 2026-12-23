//! JSON, JSONC, JSON5 and JSON Lines, as a stream: bytes go in by pieces, the formatted text
//! comes out by pieces, and nothing but the open brackets is remembered, so a file of hundreds
//! of megabytes needs no tree. One member or element per line, `key: value`, empty `{}` / `[]`
//! kept short. Comments stay where they were (a trailing one on its line). Strings, numbers,
//! duplicate keys and key order go through byte for byte. A text that does not parse is an
//! error with its place.

use memchr::{memchr, memchr3};

/// What the output looks like.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Style {
    /// One item per line, indented with this unit.
    Pretty(String),
    /// No spaces or line breaks between tokens. Comments go (they need their line breaks).
    Minify,
    /// JSON Lines: every record stays on a line of its own, with a space after `:` and `,`.
    Lines,
}

/// Where a text stops being JSON.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    /// Byte offset in the input.
    pub at: usize,
    pub message: String,
}

/// Deeper nesting is refused when indenting: the indentation grows with depth × lines, and a
/// hostile file of brackets would become terabytes.
pub const MAX_DEPTH: usize = 1000;

/// What may come next inside the innermost bracket (or at the top level).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Expect {
    /// A value, or the closing bracket right after `[` or a comma.
    Item,
    /// A key, or the closing brace.
    Key,
    Colon,
    /// The value of a member.
    Value,
    /// A comma or the closing bracket; at the top level, the next record.
    Comma,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lex {
    Between,
    /// Inside a string with this quote; `true` right after a backslash.
    Str(u8, bool),
    Word,
    /// After a `/` that must begin a comment. `bool`: a line break came before it.
    Slash(bool),
    LineComment(bool),
    /// `true`: the last byte was `*`.
    BlockComment(bool, bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Last {
    Nothing,
    Open,
    Close,
    Comma,
    Colon,
    Atom,
    Comment,
}

pub struct Formatter {
    style: Style,
    /// Formatted text not taken by the caller yet.
    pub out: Vec<u8>,
    /// Bytes of `out` the caller has already taken ([`Formatter::take`]).
    taken: usize,
    /// Bytes of input before the current piece.
    base: usize,
    stack: Vec<u8>,
    expect: Expect,
    lex: Lex,
    last: Last,
    /// A line break came in the input since the last token.
    newline: bool,
    /// Nothing may follow on this line (it ends in a comment).
    must_break: bool,
    /// Nothing but indentation is on the current output line.
    fresh: bool,
    /// Where the token being read began in the input.
    token_at: usize,
    /// Comment text collected so far (comments are short and rare).
    comment: Vec<u8>,
    /// Input offsets to translate, and where they are in the output.
    marks: Vec<(usize, Option<usize>)>,
}

impl Formatter {
    pub fn new(style: Style) -> Self {
        Formatter {
            style,
            out: Vec::new(),
            taken: 0,
            base: 0,
            stack: Vec::new(),
            expect: Expect::Item,
            lex: Lex::Between,
            last: Last::Nothing,
            newline: false,
            must_break: false,
            fresh: true,
            token_at: 0,
            comment: Vec::new(),
            marks: Vec::new(),
        }
    }

    /// Follow these places of the input (the caret, the top of the view) into the output.
    pub fn follow(&mut self, offsets: &[usize]) {
        self.marks = offsets.iter().map(|&o| (o, None)).collect();
    }

    /// Where the [`Formatter::follow`]ed places are in the output.
    pub fn followed(&self) -> Vec<usize> {
        self.marks.iter().map(|m| m.1.unwrap_or(self.written())).collect()
    }

    /// The output so far, moved out.
    pub fn take(&mut self) -> Vec<u8> {
        self.taken += self.out.len();
        std::mem::take(&mut self.out)
    }

    fn written(&self) -> usize {
        self.taken + self.out.len()
    }

    fn err<T>(&self, at: usize, message: impl Into<String>) -> Result<T, Error> {
        Err(Error { at, message: message.into() })
    }

    /// Marks inside the copied input `from..to` (its copy begins at the current end of `out`).
    fn mark(&mut self, from: usize, to: usize) {
        let w = self.written();
        for m in &mut self.marks {
            if m.1.is_none() && m.0 < to {
                m.1 = Some(w + m.0.saturating_sub(from));
            }
        }
    }

    fn copy(&mut self, piece: &[u8], at: usize) {
        if !self.marks.is_empty() {
            self.mark(at, at + piece.len());
        }
        self.out.extend_from_slice(piece);
        self.fresh = false;
    }

    fn line_break(&mut self) {
        if self.written() == 0 {
            return;
        }
        self.out.push(b'\n');
        self.fresh = true;
        if let Style::Pretty(unit) = &self.style {
            for _ in 0..self.stack.len() {
                self.out.extend_from_slice(unit.as_bytes());
            }
        }
    }

    /// What goes between the previous token and a value or key beginning now.
    fn before_item(&mut self, at: usize) -> Result<(), Error> {
        match self.expect {
            Expect::Colon => return self.err(at, "expected ':' after the key"),
            Expect::Comma if !self.stack.is_empty() => return self.err(at, "expected ',' between items"),
            _ => {}
        }
        let next_record = self.stack.is_empty() && self.last != Last::Nothing;
        let next_item = matches!(self.last, Last::Open | Last::Comma);
        let pretty = matches!(self.style, Style::Pretty(_));
        if self.must_break || next_record || (pretty && next_item) {
            self.line_break();
        } else if self.last == Last::Comment || (self.style == Style::Lines && self.last == Last::Comma) {
            self.out.push(b' ');
        }
        self.must_break = false;
        Ok(())
    }

    fn after_value(&mut self) {
        self.expect = match self.expect {
            Expect::Key => Expect::Colon,
            _ => Expect::Comma,
        };
    }

    fn token(&mut self, c: u8, at: usize) -> Result<(), Error> {
        let pretty = matches!(self.style, Style::Pretty(_));
        match c {
            b'{' | b'[' => {
                if self.expect == Expect::Key {
                    return self.err(at, "expected a key");
                }
                self.before_item(at)?;
                if pretty && self.stack.len() >= MAX_DEPTH {
                    return self.err(at, format!("nested deeper than {MAX_DEPTH} levels"));
                }
                self.copy(&[c], at);
                self.stack.push(c);
                self.expect = if c == b'{' { Expect::Key } else { Expect::Item };
                self.last = Last::Open;
            }
            b'}' | b']' => {
                let Some(&open) = self.stack.last() else { return self.err(at, format!("unexpected '{}'", c as char)) };
                if (open == b'{') != (c == b'}') {
                    return self.err(at, format!("'{}' closed by '{}'", open as char, c as char));
                }
                match self.expect {
                    Expect::Colon => return self.err(at, "expected ':' after the key"),
                    Expect::Value => return self.err(at, "expected a value"),
                    _ => {}
                }
                self.stack.pop();
                if self.must_break || (pretty && self.last != Last::Open) {
                    self.line_break();
                }
                self.must_break = false;
                self.copy(&[c], at);
                self.expect = Expect::Comma;
                self.last = Last::Close;
            }
            b',' => {
                if self.stack.is_empty() || self.expect != Expect::Comma {
                    return self.err(at, "unexpected ','");
                }
                if self.must_break {
                    // A comma after a line comment cannot join its line.
                    self.line_break();
                    self.must_break = false;
                }
                self.copy(b",", at);
                self.expect = if self.stack.last() == Some(&b'{') { Expect::Key } else { Expect::Item };
                self.last = Last::Comma;
            }
            _ => {
                if self.expect != Expect::Colon {
                    return self.err(at, "unexpected ':'");
                }
                if self.must_break {
                    self.line_break();
                    self.must_break = false;
                }
                self.copy(b":", at);
                if self.style != Style::Minify {
                    self.out.push(b' ');
                }
                self.expect = Expect::Value;
                self.last = Last::Colon;
            }
        }
        self.newline = false;
        Ok(())
    }

    /// A whole comment has been read. `own_line`: a line break came before it.
    fn end_comment(&mut self, own_line: bool) {
        let mut text = std::mem::take(&mut self.comment);
        while text.last().is_some_and(|b| matches!(b, b' ' | b'\t' | b'\r')) {
            text.pop();
        }
        if self.style == Style::Minify {
            return;
        }
        let pretty = matches!(self.style, Style::Pretty(_));
        let line = text.starts_with(b"//");
        if !self.fresh {
            if self.must_break || (own_line && (pretty || line)) || (pretty && self.last == Last::Open) {
                self.line_break();
            } else if self.last != Last::Colon {
                self.out.push(b' ');
            }
        }
        let at = self.token_at;
        self.copy(&text, at);
        self.must_break = line || (pretty && (own_line || matches!(self.last, Last::Comma | Last::Open)));
        self.last = Last::Comment;
        self.newline = false;
    }

    /// The next piece of the input. Pieces may end anywhere, even inside a token; when they end
    /// at character boundaries, so does the output.
    pub fn push(&mut self, piece: &[u8]) -> Result<(), Error> {
        let base = self.base;
        let mut i = 0;
        while i < piece.len() {
            let c = piece[i];
            match self.lex {
                Lex::Between => match c {
                    b' ' | b'\t' | b'\r' => i += 1,
                    b'\n' => {
                        self.newline = true;
                        i += 1;
                    }
                    b'{' | b'}' | b'[' | b']' | b',' | b':' => {
                        self.token(c, base + i)?;
                        i += 1;
                    }
                    b'"' | b'\'' => {
                        self.before_item(base + i)?;
                        self.token_at = base + i;
                        self.copy(&[c], base + i);
                        self.lex = Lex::Str(c, false);
                        i += 1;
                    }
                    b'/' => {
                        self.token_at = base + i;
                        self.lex = Lex::Slash(self.newline);
                        i += 1;
                    }
                    0xEF if base + i == 0 && piece.starts_with(&[0xEF, 0xBB, 0xBF]) => {
                        self.copy(&piece[..3], 0);
                        self.fresh = true;
                        i += 3;
                    }
                    0..=0x1F => return self.err(base + i, "unexpected control character"),
                    _ => {
                        self.before_item(base + i)?;
                        self.token_at = base + i;
                        self.lex = Lex::Word;
                    }
                },
                // A string goes on after a backslash and a line break, `\r\n` too.
                Lex::Str(_, true) if c == b'\r' => i += 1,
                Lex::Str(quote, true) => {
                    self.copy(&piece[i..=i], base + i);
                    self.lex = Lex::Str(quote, false);
                    i += 1;
                    // The rest of a character of several bytes follows as plain text.
                }
                Lex::Str(quote, false) => {
                    let rest = &piece[i..];
                    let Some(n) = memchr3(quote, b'\\', b'\n', rest) else {
                        self.copy(rest, base + i);
                        break;
                    };
                    match rest[n] {
                        b'\n' => return self.err(self.token_at, "unclosed string"),
                        b'\\' => self.lex = Lex::Str(quote, true),
                        _ => {
                            self.lex = Lex::Between;
                            self.last = Last::Atom;
                            self.newline = false;
                            self.after_value();
                        }
                    }
                    self.copy(&rest[..=n], base + i);
                    i += n + 1;
                }
                Lex::Word => {
                    let rest = &piece[i..];
                    let n = rest.iter().position(|b| matches!(b, 0..=b' ' | b'{' | b'}' | b'[' | b']' | b',' | b':' | b'"' | b'\'' | b'/')).unwrap_or(rest.len());
                    self.copy(&rest[..n], base + i);
                    i += n;
                    if i < piece.len() {
                        self.end_word();
                    }
                }
                Lex::Slash(own_line) => {
                    self.comment = vec![b'/', c];
                    self.lex = match c {
                        b'/' => Lex::LineComment(own_line),
                        b'*' => Lex::BlockComment(own_line, false),
                        _ => return self.err(self.token_at, "unexpected '/'"),
                    };
                    i += 1;
                }
                Lex::LineComment(own_line) => {
                    let rest = &piece[i..];
                    match memchr(b'\n', rest) {
                        Some(n) => {
                            self.comment.extend_from_slice(&rest[..n]);
                            i += n;
                            self.lex = Lex::Between;
                            self.end_comment(own_line);
                        }
                        None => {
                            self.comment.extend_from_slice(rest);
                            break;
                        }
                    }
                }
                Lex::BlockComment(own_line, star) => {
                    // Its line breaks become the formatted text's own.
                    if c != b'\r' {
                        self.comment.push(c);
                    }
                    i += 1;
                    if star && c == b'/' {
                        self.lex = Lex::Between;
                        self.end_comment(own_line);
                    } else {
                        self.lex = Lex::BlockComment(own_line, c == b'*');
                    }
                }
            }
        }
        self.base += piece.len();
        Ok(())
    }

    fn end_word(&mut self) {
        self.lex = Lex::Between;
        self.last = Last::Atom;
        self.newline = false;
        self.after_value();
    }

    /// The input is over: the last of the output, with one final line break.
    pub fn finish(&mut self) -> Result<(), Error> {
        match self.lex {
            Lex::Word => self.end_word(),
            Lex::LineComment(own_line) => {
                self.lex = Lex::Between;
                self.end_comment(own_line);
            }
            Lex::Str(..) => return self.err(self.token_at, "unclosed string"),
            Lex::Slash(_) => return self.err(self.token_at, "unexpected '/'"),
            Lex::BlockComment(..) => return self.err(self.token_at, "unclosed comment"),
            Lex::Between => {}
        }
        if let Some(open) = self.stack.last() {
            return self.err(self.base, format!("'{}' is not closed", *open as char));
        }
        if self.written() > 0 && self.style != Style::Minify {
            self.out.push(b'\n');
        }
        Ok(())
    }
}

/// `line 3, column 14: message` for an error at a byte of `text`.
pub fn place(text: &str, e: &Error) -> String {
    let mut at = e.at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    let before = &text[..at];
    let line = before.matches('\n').count() + 1;
    let column = before[before.rfind('\n').map_or(0, |n| n + 1)..].chars().count() + 1;
    format!("line {line}, column {column}: {}", e.message)
}

/// The whole of `text` in `style`.
pub fn format(text: &str, style: Style) -> Result<String, String> {
    let mut f = Formatter::new(style);
    f.push(text.as_bytes()).and_then(|()| f.finish()).map_err(|e| place(text, &e))?;
    String::from_utf8(f.take()).map_err(|e| e.to_string())
}

/// One member of an object: byte ranges in the text.
#[derive(Clone, Copy)]
struct Member {
    key: (u32, u32),
    /// From the start of the key to the end of the value.
    end: u32,
}

/// An object: where its braces are, and its members (sorted) in the shared list.
#[derive(Clone, Copy, Default)]
struct Object {
    open: u32,
    close: u32,
    first: u32,
    count: u32,
}

/// `text` with the members of every object in the order of their keys, minified. Members with
/// the same key keep their order. Text with comments is refused: a comment belongs to the
/// lines around it, and those move.
pub fn sort_keys(text: &str) -> Result<String, String> {
    if u32::try_from(text.len()).is_err() {
        return Err("too large to sort".into());
    }
    let mut check = Formatter::new(Style::Minify);
    check.push(text.as_bytes()).and_then(|()| check.finish()).map_err(|e| place(text, &e))?;
    // Minified: the only bytes outside strings and words are punctuation.
    let min = check.take();
    drop(check);
    if has_comment(text) {
        return Err("the file has comments, which belong to the lines around them; keys were not sorted".into());
    }
    let mut objects: Vec<Object> = Vec::new();
    let mut members: Vec<Member> = Vec::new();
    /// An open bracket: its object (none for an array), its members so far, the key being read.
    struct Frame {
        object: Option<usize>,
        members: Vec<Member>,
        key: Option<(u32, u32)>,
        start: u32,
    }
    let mut stack: Vec<Frame> = Vec::new();
    let mut i = 0;
    while i < min.len() {
        let at = i as u32;
        match min[i] {
            q @ (b'"' | b'\'') => {
                i += 1;
                while min[i] != q {
                    i += if min[i] == b'\\' { 2 } else { 1 };
                }
            }
            c @ (b'{' | b'[') => {
                let object = (c == b'{').then(|| {
                    objects.push(Object { open: at, ..Object::default() });
                    objects.len() - 1
                });
                stack.push(Frame { object, members: Vec::new(), key: None, start: at + 1 });
            }
            b':' => {
                if let Some(f) = stack.last_mut() {
                    f.key = Some((f.start, at));
                }
            }
            c @ (b',' | b'}' | b']') => {
                if let Some(f) = stack.last_mut() {
                    if let Some(key) = f.key.take() {
                        f.members.push(Member { key, end: at });
                    }
                    f.start = at + 1;
                }
                if c != b',' {
                    if let Some(Frame { object: Some(o), members: mut own, .. }) = stack.pop() {
                        own.sort_by(|a, b| min[a.key.0 as usize..a.key.1 as usize].cmp(&min[b.key.0 as usize..b.key.1 as usize]));
                        objects[o] = Object { open: objects[o].open, close: at, first: members.len() as u32, count: own.len() as u32 };
                        members.extend(own);
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    // Written without recursion, so deep nesting cannot overflow the stack.
    enum Job {
        /// This piece, with the objects inside it sorted.
        Span(u32, u32),
        Byte(u8),
    }
    let mut out = Vec::with_capacity(min.len());
    let mut jobs = vec![Job::Span(0, min.len() as u32)];
    while let Some(job) = jobs.pop() {
        match job {
            Job::Byte(b) => out.push(b),
            Job::Span(from, to) => {
                let next = objects.partition_point(|o| o.open < from);
                let Some(o) = objects.get(next).filter(|o| o.open < to) else {
                    out.extend_from_slice(&min[from as usize..to as usize]);
                    continue;
                };
                out.extend_from_slice(&min[from as usize..=o.open as usize]);
                jobs.push(Job::Span(o.close, to));
                // Last first: the jobs come off the end.
                for k in (0..o.count).rev() {
                    let m = members[(o.first + k) as usize];
                    if k + 1 < o.count {
                        jobs.push(Job::Byte(b','));
                    }
                    jobs.push(Job::Span(m.key.0, m.end));
                }
            }
        }
    }
    String::from_utf8(out).map_err(|e| e.to_string())
}

/// Whether text that is known to parse has a comment in it.
fn has_comment(text: &str) -> bool {
    let b = text.as_bytes();
    let mut i = 0;
    while let Some(n) = memchr3(b'"', b'\'', b'/', &b[i..]) {
        i += n;
        let q = b[i];
        if q == b'/' {
            return true;
        }
        i += 1;
        while b[i] != q {
            i += if b[i] == b'\\' { 2 } else { 1 };
        }
        i += 1;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Rng;

    fn pretty(t: &str, unit: &str) -> Result<String, String> {
        format(t, Style::Pretty(unit.into()))
    }

    #[test]
    fn minified_becomes_readable() {
        let t = r#"{"a":1,"b":[1,2,{"c":null}],"d":{},"e":[],"s":"x, {y}: z"}"#;
        let want = "{\n  \"a\": 1,\n  \"b\": [\n    1,\n    2,\n    {\n      \"c\": null\n    }\n  ],\n  \"d\": {},\n  \"e\": [],\n  \"s\": \"x, {y}: z\"\n}\n";
        assert_eq!(pretty(t, "  ").unwrap(), want);
        // Formatting twice changes nothing.
        assert_eq!(pretty(want, "  ").unwrap(), want);
        assert_eq!(format(want, Style::Minify).unwrap(), t);
    }

    #[test]
    fn comments_stay() {
        let t = "{\n// head\n\"a\": 1, // one\n/* block */\n\"b\": 2,\n}";
        let got = pretty(t, "    ").unwrap();
        assert_eq!(got, "{\n    // head\n    \"a\": 1, // one\n    /* block */\n    \"b\": 2,\n}\n");
        assert_eq!(pretty(&got, "    ").unwrap(), got);
        assert_eq!(format(t, Style::Minify).unwrap(), "{\"a\":1,\"b\":2,}");
    }

    #[test]
    fn comment_right_after_a_value() {
        // A comment glued to a number or a word is a comment, not part of the value.
        let got = pretty("[1// x, y\n, true/* c, d */, 2]", "  ").unwrap();
        assert_eq!(got, "[\n  1 // x, y\n  ,\n  true /* c, d */,\n  2\n]\n");
        assert_eq!(pretty(&got, "  ").unwrap(), got);
    }

    #[test]
    fn json5_and_odd_values_go_through() {
        let t = "{unquoted: 'single \\' quote', hex: 0xDEADbeef, n: +.5, inf: -Infinity, big: 1234567890123456789012345678901234567890.10e+05, 'a': 1, 'a': 2,}";
        let got = pretty(t, "  ").unwrap();
        for part in ["unquoted: 'single \\' quote'", "0xDEADbeef", "+.5", "-Infinity", "1234567890123456789012345678901234567890.10e+05", "'a': 1,\n  'a': 2,\n}"] {
            assert!(got.contains(part), "{part} in {got}");
        }
        // Escapes stay as written, in any script.
        let t = r#"["\u00e9\/\n", "кирилиця 漢字 🎉", "é"]"#;
        assert_eq!(format(&pretty(t, "\t").unwrap(), Style::Minify).unwrap(), t.replace(", ", ","));
    }

    #[test]
    fn json_lines_keep_their_lines() {
        let t = "{\"a\":1,\"b\":[1,2]}\r\n\n{\"a\" : 2}\n";
        let got = format(t, Style::Lines).unwrap();
        assert_eq!(got, "{\"a\": 1, \"b\": [1, 2]}\n{\"a\": 2}\n");
        assert_eq!(format(&got, Style::Lines).unwrap(), got);
        // Several records in a .json file are not glued together.
        assert_eq!(pretty("{\"a\":1}\n{}\n1 2", "  ").unwrap(), "{\n  \"a\": 1\n}\n{}\n1\n2\n");
    }

    #[test]
    fn errors_say_where() {
        let e = |t: &str| pretty(t, "  ").unwrap_err();
        assert_eq!(e("{\"a\": [1, 2}"), "line 1, column 12: '[' closed by '}'");
        assert_eq!(e("{\n  \"я\": \"x}\n}"), "line 2, column 8: unclosed string");
        assert_eq!(e("[1, 2"), "line 1, column 6: '[' is not closed");
        assert!(e("[1 2]").contains("column 4: expected ','"));
        assert!(e("{\"a\" 1}").contains("expected ':'"));
        assert!(e("{\"a\":}").contains("expected a value"));
        assert!(e("[1,,2]").contains("unexpected ','"));
        assert!(e("[1] ]").contains("unexpected ']'"));
        assert!(e("[1 /* x").contains("unclosed comment"));
        assert!(e("[1 / 2]").contains("unexpected '/'"));
        assert!(e(&"[".repeat(5000)).contains("nested deeper"));
    }

    #[test]
    fn deep_nesting_minifies() {
        let n = 200_000;
        let t = format!("{}1{}", "[ ".repeat(n), " ]".repeat(n));
        assert_eq!(super::format(&t, Style::Minify).unwrap().len(), 2 * n + 1);
        let t = format!("{}1{}", "{\"b\":".repeat(n), ",\"a\":2}".repeat(n));
        assert!(sort_keys(&t).unwrap().starts_with("{\"a\":2,\"b\":{\"a\":2,"));
    }

    #[test]
    fn keys_sort_at_every_level() {
        let t = r#"{"b": [{"z": 1, "y": {"d": 1, "c": [ ]}}, 5], "a": "x,}", "b": 0}"#;
        assert_eq!(sort_keys(t).unwrap(), r#"{"a":"x,}","b":[{"y":{"c":[],"d":1},"z":1},5],"b":0}"#);
        assert_eq!(sort_keys("[1, {}]").unwrap(), "[1,{}]");
        assert!(sort_keys("{/* c */ \"a\": 1}").unwrap_err().contains("comments"));
        assert!(sort_keys("{\"a\": \"// no\"}").is_ok());
        assert!(sort_keys("{\"a\"").is_err());
    }

    /// Random JSON5-like text: values, nesting, comments, odd spacing.
    fn random(rng: &mut Rng, depth: usize, comments: bool, out: &mut String) {
        let space = |rng: &mut Rng, out: &mut String| {
            const PLAIN: [&str; 5] = ["", " ", "\n", "\t", "\r\n  "];
            const NOTES: [&str; 3] = ["// it's {odd, \n", "/* b, ] */", " /* two\n lines */ "];
            out.push_str(if comments && rng.below(6) == 0 { NOTES[rng.below(3)] } else { PLAIN[rng.below(5)] });
        };
        space(rng, out);
        match rng.below(if depth > 5 { 4 } else { 7 }) {
            0 => out.push_str(["0", "-1.50e+10", "123456789012345678901234567890"][rng.below(3)]),
            1 => out.push_str(["true", "null", "Infinity"][rng.below(3)]),
            2 | 3 => out.push_str(["\"\"", "\"a \\\" , { b\"", "\"\\\\\"", "'it\\'s'", "\"жовтий 漢 🎉\""][rng.below(5)]),
            4 | 5 => {
                out.push('{');
                for k in 0..rng.below(5) {
                    if k > 0 {
                        out.push(',');
                    }
                    space(rng, out);
                    out.push_str(["\"k\"", "\"dup\"", "bare", "'ї'"][rng.below(4)]);
                    space(rng, out);
                    out.push(':');
                    random(rng, depth + 1, comments, out);
                }
                space(rng, out);
                out.push('}');
            }
            _ => {
                out.push('[');
                for k in 0..rng.below(5) {
                    if k > 0 {
                        out.push(',');
                    }
                    random(rng, depth + 1, comments, out);
                }
                space(rng, out);
                out.push(']');
            }
        }
        space(rng, out);
    }

    #[test]
    fn formatting_twice_is_formatting_once_and_tokens_stay() {
        let mut rng = Rng::new(7);
        for round in 0..3000 {
            let mut t = String::new();
            random(&mut rng, 0, round % 2 == 0, &mut t);
            let once = pretty(&t, "  ").unwrap_or_else(|e| panic!("{e}: {t:?}"));
            assert_eq!(pretty(&once, "  ").unwrap(), once, "{t:?}");
            // Minifying drops only spaces and comments: equal minified texts, equal tokens.
            assert_eq!(format(&once, Style::Minify).unwrap(), format(&t, Style::Minify).unwrap(), "{t:?}");
            let notes = |s: &str| s.matches("it's {odd").count() + s.matches("b, ]").count() + s.matches("two").count();
            assert_eq!(notes(&t), notes(&once));
            let lines = format(&once, Style::Minify).unwrap();
            assert_eq!(format(&format(&lines, Style::Lines).unwrap(), Style::Minify).unwrap(), lines);
        }
    }

    #[test]
    fn pieces_of_any_size_give_the_same() {
        let mut rng = Rng::new(3);
        for _ in 0..400 {
            let mut t = String::new();
            random(&mut rng, 0, true, &mut t);
            let whole = pretty(&t, "  ").unwrap();
            let mut f = Formatter::new(Style::Pretty("  ".into()));
            let mut got = Vec::new();
            let mut rest = t.as_bytes();
            while !rest.is_empty() {
                let n = (1 + rng.below(9)).min(rest.len());
                f.push(&rest[..n]).unwrap();
                got.extend(f.take());
                rest = &rest[n..];
            }
            f.finish().unwrap();
            got.extend(f.take());
            assert_eq!(String::from_utf8(got).unwrap(), whole, "{t:?}");
        }
    }

    #[test]
    fn places_are_followed() {
        let t = "{\"a\":1,\"key\":[10,20]}";
        let mut f = Formatter::new(Style::Pretty("  ".into()));
        let at = [0, t.find("ey").unwrap(), t.find("20").unwrap() + 1, t.len()];
        f.follow(&at);
        for b in t.as_bytes().chunks(3) {
            f.push(b).unwrap();
        }
        f.finish().unwrap();
        let got = f.followed();
        let out = String::from_utf8(f.take()).unwrap();
        assert_eq!(got[0], 0);
        assert!(out[got[1]..].starts_with("ey\""));
        assert!(out[got[2]..].starts_with("0\n"));
        assert_eq!(got[3], out.len());
    }
}
