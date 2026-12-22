//! Clickable file locations in console output: Python tracebacks
//! (`File "C:\x\app.py", line 12, in f`) and `path.py:12` / `path.py:12:5` (pytest, ruff,
//! mypy, warnings).

use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    /// Character columns in the line (not bytes), for painting on a terminal grid.
    pub cols: Range<usize>,
    pub path: String,
    /// 1-based.
    pub line: usize,
    /// 1-based column of `path.py:12:5`; 0 when the link has none.
    pub col: usize,
}

fn char_col(s: &str, byte: usize) -> usize {
    s[..byte].chars().count()
}

const EXTS: &[&str] = &[
    ".py", ".pyi", ".pyw", ".pyx", ".ipynb", ".js", ".mjs", ".cjs", ".ts", ".mts", ".tsx", ".jsx", ".vue", ".svelte", ".css", ".scss", ".less", ".html", ".jinja",
    ".j2", ".sql", ".toml", ".cfg", ".ini", ".json", ".yaml", ".yml", ".txt", ".md", ".rst", ".sh", ".ps1", ".rs", ".go", ".java", ".kt", ".c", ".h", ".cc", ".cpp",
    ".hpp", ".cs", ".rb", ".php", ".lua",
];

fn digits(s: &str) -> (usize, usize) {
    let n = s.bytes().take_while(u8::is_ascii_digit).count();
    (s[..n].parse().unwrap_or(0), n)
}

pub fn find_links(line: &str) -> Vec<Link> {
    let mut out = Vec::new();
    // Traceback frames.
    let mut from = 0;
    while let Some(i) = line[from..].find("File \"") {
        let s = from + i + 6;
        let Some(e) = line[s..].find('"').map(|e| s + e) else { break };
        let rest = &line[e + 1..];
        if let Some(r) = rest.strip_prefix(", line ") {
            let (n, len) = digits(r);
            if n > 0 && !line[s..e].starts_with('<') {
                let end = e + 1 + ", line ".len() + len;
                out.push(Link { cols: char_col(line, s - 1)..char_col(line, end), path: line[s..e].to_string(), line: n, col: 0 });
            }
        }
        from = e + 1;
    }
    if !out.is_empty() {
        return out;
    }
    // `path.ext:line` — the path is the run of non-space characters before ":<digits>".
    let b = line.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b':' && b.get(i + 1).is_some_and(u8::is_ascii_digit) {
            let before = &line[..i];
            if let Some(ext) = EXTS.iter().find(|x| before.ends_with(*x)) {
                // Just after the separator, whatever its width (a no-break space is two bytes).
                let start =
                    before.char_indices().rev().find(|&(_, c)| c.is_whitespace() || c == '"' || c == '\'' || c == '(').map_or(0, |(p, c)| p + c.len_utf8());
                // A Windows drive letter "C:" is part of the path, not a separator.
                let path = &line[start..i];
                if path.len() > ext.len() {
                    let (n, len) = digits(&line[i + 1..]);
                    let mut end = i + 1 + len;
                    // `:12:5`: a column too.
                    let (col, clen) = match line[end..].strip_prefix(':') {
                        Some(r) => digits(r),
                        None => (0, 0),
                    };
                    if clen > 0 {
                        end += 1 + clen;
                    }
                    out.push(Link { cols: char_col(line, start)..char_col(line, end), path: path.to_string(), line: n.max(1), col });
                    i = end;
                    continue;
                }
            }
        }
        i += 1;
    }
    out
}

/// What the text around character `col` may name as a path, the likeliest reading first.
/// Any word is a candidate (`git status`, `ls`), so the caller keeps the first that exists.
/// `line` is 0 when the text gives none.
pub fn paths_at(line: &str, col: usize) -> Vec<Link> {
    let chars: Vec<char> = line.chars().collect();
    if col >= chars.len() {
        return Vec::new();
    }
    let mut out: Vec<Link> = Vec::new();
    // Quoted: the whole string, spaces included.
    for q in ['"', '\'', '`'] {
        let before = chars[..col].iter().filter(|&&c| c == q).count();
        if before % 2 == 1 {
            let start = chars[..col].iter().rposition(|&c| c == q).map_or(0, |i| i + 1);
            if let Some(end) = chars[col..].iter().position(|&c| c == q) {
                push_path(&chars, start..col + end, &mut out);
            }
        }
    }
    // The word, then the word cut at punctuation that wraps or joins paths.
    let hard = |c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`');
    let soft = |c: char| hard(c) || matches!(c, '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | ',' | ';' | '=' | '|');
    for cut in [&hard as &dyn Fn(char) -> bool, &soft] {
        if cut(chars[col]) {
            continue;
        }
        let start = chars[..col].iter().rposition(|&c| cut(c)).map_or(0, |i| i + 1);
        let end = chars[col..].iter().position(|&c| cut(c)).map_or(chars.len(), |i| col + i);
        push_path(&chars, start..end, &mut out);
    }
    out
}

/// Adds `cols` of the line as a path: with its `:12:5`, `(12,5)` or `(12)` taken as the
/// place, and without the `a/` or `b/` of a diff.
fn push_path(chars: &[char], mut cols: Range<usize>, out: &mut Vec<Link>) {
    while cols.end > cols.start && matches!(chars[cols.end - 1], '.' | ',' | ';' | ':' | '!' | '?') {
        cols.end -= 1;
    }
    let text: String = chars[cols.clone()].iter().collect();
    let mut add = |path: &str, skipped: usize, line: usize, col: usize| {
        let link = Link { cols: cols.start + skipped..cols.end, path: path.to_string(), line, col };
        if !path.is_empty() && !out.contains(&link) {
            out.push(link);
        }
    };
    let (path, line, col) = split_place(&text);
    add(path, 0, line, col);
    if let Some(rest) = path.strip_prefix("a/").or_else(|| path.strip_prefix("b/")) {
        add(rest, 2, line, col);
    }
}

/// `app.py:12:5`, `app.py:12`, `app.ts(12,5)`, `app.ts(12)`: the path, the line and the
/// column (0: none).
fn split_place(text: &str) -> (&str, usize, usize) {
    let number = |s: &str| (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse::<usize>().ok()).flatten();
    if let Some((path, place)) = text.strip_suffix(')').and_then(|t| t.rsplit_once('(')) {
        let (l, c) = place.split_once(',').unwrap_or((place, "0"));
        if let (Some(l), Some(c)) = (number(l.trim()), number(c.trim())) {
            return (path, l, c);
        }
    }
    let Some((head, last)) = text.rsplit_once(':').and_then(|(h, l)| Some((h, number(l)?))) else { return (text, 0, 0) };
    match head.rsplit_once(':').and_then(|(h, l)| Some((h, number(l)?))) {
        Some((path, line)) => (path, line, last),
        None => (head, last, 0),
    }
}

/// `http://` and `https://` links in a line: character columns and the URL (trailing
/// punctuation and closing brackets left out).
pub fn find_urls(line: &str) -> Vec<(Range<usize>, String)> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = ["http://", "https://"].iter().filter_map(|p| line[from..].find(p)).min() {
        let s = from + i;
        let len = line[s..].find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '`')).unwrap_or(line.len() - s);
        let mut url = &line[s..s + len];
        url = url.trim_end_matches(['.', ',', ';', ':', '!', '?']);
        if url.ends_with(')') && !url.contains('(') {
            url = &url[..url.len() - 1];
        }
        if url.len() > "https://".len() {
            out.push((char_col(line, s)..char_col(line, s + url.len()), url.to_string()));
        }
        from = s + len.max(1);
    }
    out
}
