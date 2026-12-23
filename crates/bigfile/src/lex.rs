//! Colors for a row of a big file from the row alone, without a syntax tree: strings, numbers,
//! comments and words. Good enough to read by; a row in the middle of a long line guesses
//! from a little text before it whether it begins inside a string.

use std::ops::Range;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Token {
    Key,
    Str,
    Number,
    Word,
    Comment,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Json,
    Sql,
    /// XML and HTML.
    Markup,
    /// YAML, TOML, ini: `key: value` / `key = value`, `#` comments.
    Config,
    /// Python, shell and others with `#` comments.
    Hash,
    /// C-like: `//` comments.
    Slash,
}

impl Lang {
    pub fn of(path: &Path) -> Option<Lang> {
        Some(match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "json" | "jsonc" | "json5" | "jsonl" | "ndjson" | "geojson" | "ipynb" | "har" | "webmanifest" => Lang::Json,
            "sql" | "ddl" | "pgsql" | "mysql" | "dump" => Lang::Sql,
            "xml" | "html" | "htm" | "xhtml" | "svg" | "xsd" | "xsl" | "plist" | "gpx" | "kml" => Lang::Markup,
            "yaml" | "yml" | "toml" | "ini" | "cfg" | "conf" | "env" | "properties" => Lang::Config,
            "py" | "pyi" | "sh" | "bash" | "rb" | "r" | "pl" => Lang::Hash,
            "js" | "mjs" | "cjs" | "ts" | "tsx" | "jsx" | "c" | "h" | "cpp" | "hpp" | "cs" | "java" | "rs" | "go" | "css" | "scss" | "less" | "php" | "kt"
            | "swift" => Lang::Slash,
            _ => return None,
        })
    }
}

const SQL: &[&str] = &[
    "select", "insert", "into", "values", "update", "set", "delete", "from", "where", "create", "table", "drop", "alter", "add", "index", "key", "primary",
    "foreign", "references", "not", "null", "default", "unique", "if", "exists", "and", "or", "in", "is", "as", "on", "join", "left", "right", "inner", "outer",
    "group", "order", "by", "limit", "copy", "begin", "commit", "lock", "unlock", "tables", "constraint", "engine", "view", "with", "true", "false", "use",
];
const CODE: &[&str] = &[
    "if", "else", "for", "while", "return", "def", "class", "import", "from", "function", "const", "let", "var", "true", "false", "null", "None", "True",
    "False", "new", "in", "not", "and", "or", "try", "except", "catch", "raise", "throw", "with", "as", "async", "await", "fn", "pub", "struct", "static",
    "public", "private", "void", "int", "this", "self", "switch", "case", "break", "continue", "do", "elif", "then", "fi", "done", "lambda", "yield",
];

/// Whether a JSON row begins inside a string, from the text before it in its line. A quote next
/// to punctuation (`":`, `",`, `{"`) says for certain which side of a string it is on.
pub fn in_string(before: &str) -> bool {
    let b = before.as_bytes();
    let mut quotes = 0;
    for i in (0..b.len()).rev() {
        if b[i] != b'"' || (i > 0 && b[i - 1] == b'\\') {
            continue;
        }
        let next = b.get(i + 1);
        if matches!(next, Some(b':' | b',' | b'}' | b']')) && !(i > 0 && matches!(b[i - 1], b'{' | b'[' | b',' | b':')) {
            // This one closes a string.
            return quotes % 2 == 1;
        }
        quotes += 1;
    }
    quotes % 2 == 1
}

fn string_end(b: &[u8], from: usize, q: u8, doubled: bool) -> usize {
    let mut i = from;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            c if c == q && doubled && b.get(i + 1) == Some(&q) => i += 2,
            c if c == q => return i + 1,
            _ => i += 1,
        }
    }
    b.len()
}

/// The colored parts of `text`, in order. `inside`: it begins inside a string.
pub fn tokens(lang: Lang, text: &str, inside: bool) -> Vec<(Range<usize>, Token)> {
    let b = text.as_bytes();
    let mut out: Vec<(Range<usize>, Token)> = Vec::new();
    let mut i = 0;
    if inside {
        i = string_end(b, 0, b'"', false);
        out.push((0..i, Token::Str));
    }
    if lang == Lang::Config && !text.trim_start().starts_with(['#', '-', ';', '[']) {
        if let Some(n) = text.find(['=', ':']).filter(|n| !text[..*n].contains(['"', '\'', '#'])) {
            out.push((0..n, Token::Key));
            i = n;
        }
    }
    while i < b.len() {
        let start = i;
        let c = b[i];
        let comment = match lang {
            Lang::Json | Lang::Slash => text[i..].starts_with("//"),
            Lang::Sql => text[i..].starts_with("--"),
            Lang::Config | Lang::Hash => c == b'#' && (i == 0 || b[i - 1] == b' '),
            Lang::Markup => text[i..].starts_with("<!--"),
        };
        if comment {
            i = if lang == Lang::Markup { text[i..].find("-->").map_or(b.len(), |n| i + n + 3) } else { b.len() };
            out.push((start..i, Token::Comment));
            continue;
        }
        if lang != Lang::Markup && text[i..].starts_with("/*") {
            i = text[i + 2..].find("*/").map_or(b.len(), |n| i + n + 4);
            out.push((start..i, Token::Comment));
            continue;
        }
        match c {
            b'"' | b'\'' | b'`' if lang != Lang::Markup || out.last().is_some_and(|t| t.1 == Token::Word) => {
                // An apostrophe in a word (`don't`) in a config value opens nothing.
                if lang == Lang::Config && i > 0 && b[i - 1].is_ascii_alphanumeric() {
                    i += 1;
                    continue;
                }
                i = string_end(b, i + 1, c, lang == Lang::Sql).min(b.len());
                while !text.is_char_boundary(i) {
                    i += 1;
                }
                let key = lang == Lang::Json && text[i..].trim_start().starts_with(':');
                out.push((start..i, if key { Token::Key } else { Token::Str }));
            }
            b'<' if lang == Lang::Markup => {
                i += 1 + (b.get(i + 1) == Some(&b'/')) as usize;
                let n = text[i..].find(|c: char| !(c.is_alphanumeric() || matches!(c, ':' | '-' | '_' | '!' | '?' | '.'))).unwrap_or(text.len() - i);
                out.push((i..i + n, Token::Word));
                i += n;
            }
            b'0'..=b'9' if lang != Lang::Markup => {
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'.' || (matches!(b[i], b'+' | b'-') && matches!(b[i - 1], b'e' | b'E'))) {
                    i += 1;
                }
                out.push((start..i, Token::Number));
            }
            _ if c.is_ascii_alphabetic() || c == b'_' || c >= 0x80 => {
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] >= 0x80) {
                    i += 1;
                }
                let word = &text[start..i];
                let known = match lang {
                    Lang::Json | Lang::Config => matches!(word, "true" | "false" | "null" | "yes" | "no" | "NaN" | "Infinity"),
                    Lang::Sql => word.len() <= 10 && SQL.contains(&word.to_ascii_lowercase().as_str()),
                    Lang::Hash | Lang::Slash => CODE.contains(&word),
                    Lang::Markup => false,
                };
                if known {
                    out.push((start..i, Token::Word));
                }
            }
            _ => i += 1,
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(lang: Lang, s: &str) -> Vec<(&str, Token)> {
        tokens(lang, s, false).into_iter().map(|(r, k)| (&s[r], k)).collect()
    }

    #[test]
    fn rows() {
        use Token::*;
        assert_eq!(t(Lang::Json, r#"{"ключ": -1.5e+3, "s\"x": "v", b: true // c"#), [
            ("\"ключ\"", Key), ("1.5e+3", Number), ("\"s\\\"x\"", Key), ("\"v\"", Str), ("true", Word), ("// c", Comment)
        ]);
        assert_eq!(t(Lang::Sql, "INSERT INTO `t` VALUES (1,'it''s -- no'); -- yes"), [
            ("INSERT", Word), ("INTO", Word), ("`t`", Str), ("VALUES", Word), ("1", Number), ("'it''s -- no'", Str), ("-- yes", Comment)
        ]);
        assert_eq!(t(Lang::Markup, "<a href=\"x\">don't</a><!-- c -->"), [("a", Word), ("\"x\"", Str), ("a", Word), ("<!-- c -->", Comment)][..].to_vec());
        assert_eq!(t(Lang::Config, "key: 5 # c"), [("key", Key), ("5", Number), ("# c", Comment)]);
    }

    #[test]
    fn any_text_is_safe() {
        for s in ["\"\\", "'漢\\", "\"\\漢", "/*", "<", "</", "漢字 \"", "0e", "\\", "#", "<!--"] {
            for l in [Lang::Json, Lang::Sql, Lang::Markup, Lang::Config, Lang::Hash, Lang::Slash] {
                for inside in [false, true] {
                    let mut at = 0;
                    for (r, _) in tokens(l, s, inside) {
                        assert!(r.start >= at && s.get(r.clone()).is_some(), "{s:?} {r:?}");
                        at = r.end;
                    }
                }
            }
        }
    }

    #[test]
    fn rows_that_begin_inside_a_string() {
        let t = r#"[{"name": "a long, value: with {odd} text", "n": 5}, {"k": "x"}]"#;
        for (i, _) in t.char_indices() {
            let real = t[..i].matches('"').count() % 2 == 1;
            // Right after an opening quote nothing tells yet; everywhere else it is known.
            assert_eq!(in_string(&t[..i]), real, "{:?}", &t[..i]);
        }
        assert!(in_string("tail of a string\", \"open"));
        assert!(!in_string("tail of a string\", 5"));
    }
}
