//! Repeated code in a project's Python, JavaScript and TypeScript files.
//!
//! A file becomes a list of tokens in which every name is the same token, and so is every number
//! and every string; blanks and comments are left out. Winnowing (a few hashes of short token
//! runs per file, chosen so that equal stretches choose the same ones) finds where two files
//! may repeat each other without comparing all of them; those places are compared and grown to
//! whole statements. In the end the names count again: they have to be renamed the same way
//! throughout, or two pieces of code only look alike.
//!
//! Four bytes per token are kept while it runs, up to [`MAX_TOKENS`].

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;

/// A shorter repetition is not worth a function: about ten lines of ordinary code.
pub const MIN_TOKENS: usize = 80;
pub const MIN_LINES: usize = 5;
/// Tables and lists of settings repeat few kinds of tokens many times.
const MIN_KINDS: usize = 12;
/// The run a hash is made of. Any stretch of `GRAM + WINDOW - 1` equal tokens shares a hash.
const GRAM: usize = 24;
const WINDOW: usize = MIN_TOKENS - GRAM + 1;
const MAX_FILE: u64 = 1024 * 1024;
const MAX_TOKENS: usize = 20_000_000;
/// All pairs of up to this many places with one hash are compared; of more, neighbours only.
const ALL_PAIRS: usize = 16;
const MAX_GROUPS: usize = 500;
/// How many of the names have to be renamed the same way.
const SAME_NAMES: f32 = 0.8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fragment {
    pub path: PathBuf,
    /// 0-based, the last one not included.
    pub lines: Range<usize>,
}

/// Fragments that repeat each other, two or more.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    /// The size of one of them.
    pub tokens: usize,
    pub fragments: Vec<Fragment>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// The largest first.
    pub groups: Vec<Group>,
    pub files: usize,
    /// The project or the list was too long: some of it is missing.
    pub truncated: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Syntax {
    Python,
    Script,
}

fn syntax_of(path: &Path) -> Option<Syntax> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "py" | "pyw" => Some(Syntax::Python),
        "js" | "mjs" | "cjs" | "jsx" | "ts" | "mts" | "cts" | "tsx" => Some(Syntax::Script),
        _ => None,
    }
}

const NAME: u32 = 1;
const NUMBER: u32 = 2;
const STRING: u32 = 3;
/// The end of a Python statement.
const NEWLINE: u32 = 4;

const PYTHON_WORDS: &str = "False None True and as assert async await break class continue def del elif else except finally for from global if import in is lambda nonlocal not or pass raise return try while with yield self cls";
const SCRIPT_WORDS: &str = "async await break case catch class const continue default delete do else enum export extends false finally for function if implements import in instanceof interface let new null of return static super switch this throw true try type typeof undefined var void while yield";

/// A keyword's token: its text, hashed (FNV-1a), away from the fixed ones.
fn word_token(w: &str) -> u32 {
    w.bytes().fold(0x811c_9dc5u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193)) | 0x100
}

/// Calls `emit(token, bytes)` for every token of `text`.
fn lex(syntax: Syntax, text: &str, mut emit: impl FnMut(u32, Range<usize>)) {
    let words: HashSet<&str> = if syntax == Syntax::Python { PYTHON_WORDS } else { SCRIPT_WORDS }.split(' ').collect();
    let b = text.as_bytes();
    let python = syntax == Syntax::Python;
    let (mut i, mut depth, mut last) = (0, 0usize, NEWLINE);
    let mut last_byte = b';';
    while i < b.len() {
        let c = b[i];
        let from = i;
        if c == b'\n' {
            if python && depth == 0 && last != NEWLINE && last_byte != b'\\' {
                last = NEWLINE;
                emit(NEWLINE, i..i);
            }
            i += 1;
        } else if c.is_ascii_whitespace() {
            i += 1;
        } else if (python && c == b'#') || (!python && b[i..].starts_with(b"//")) {
            i = memchr::memchr(b'\n', &b[i..]).map_or(b.len(), |n| i + n);
        } else if !python && b[i..].starts_with(b"/*") {
            i = text[i + 2..].find("*/").map_or(b.len(), |n| i + n + 4);
        } else if matches!(c, b'"' | b'\'') || (!python && c == b'`') {
            i = string_end(b, i, python);
            last = STRING;
            last_byte = c;
            emit(STRING, from..i);
        } else if c.is_ascii_digit() {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'.' | b'_')) {
                i += 1;
            }
            last = NUMBER;
            last_byte = c;
            emit(NUMBER, from..i);
        } else if c.is_ascii_alphabetic() || matches!(c, b'_' | b'$') || c >= 0x80 {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'_' | b'$') || b[i] >= 0x80) {
                i += 1;
            }
            let word = &text[from..i];
            // The letters before a string: `rb"…"`.
            if python && word.len() <= 2 && i < b.len() && matches!(b[i], b'"' | b'\'') && word.bytes().all(|c| b"rbfutRBFUT".contains(&c)) {
                continue;
            }
            last = if words.contains(word) { word_token(word) } else { NAME };
            last_byte = c;
            emit(last, from..i);
        } else if !python && c == b'/' && (matches!(last_byte, b'(' | b',' | b'=' | b':' | b'[' | b'!' | b'&' | b'|' | b'?' | b'{' | b'}' | b';') || last == word_token("return")) {
            i = regex_end(b, i);
            last = STRING;
            last_byte = c;
            emit(STRING, from..i);
        } else {
            match c {
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => depth = depth.saturating_sub(1),
                _ => {}
            }
            i += 1;
            last = 0x20 + u32::from(c);
            last_byte = c;
            // A line continuation is only layout.
            if !(python && c == b'\\') {
                emit(last, from..i);
            }
        }
    }
    if python && last != NEWLINE {
        emit(NEWLINE, b.len()..b.len());
    }
}

fn string_end(b: &[u8], at: usize, python: bool) -> usize {
    let q = b[at];
    let triple = python && b[at..].starts_with(&[q; 3]);
    let mut i = at + if triple { 3 } else { 1 };
    while i < b.len() {
        match b[i] {
            b'\\' => i += 1,
            b'\n' if !triple && q != b'`' => return i,
            c if c == q && (!triple || b[i..].starts_with(&[q; 3])) => return i + if triple { 3 } else { 1 },
            _ => {}
        }
        i += 1;
    }
    b.len()
}

fn regex_end(b: &[u8], at: usize) -> usize {
    let (mut i, mut class) = (at + 1, false);
    while i < b.len() && b[i] != b'\n' {
        match b[i] {
            b'\\' => i += 1,
            b'[' => class = true,
            b']' => class = false,
            b'/' if !class => return i + 1,
            _ => {}
        }
        i += 1;
    }
    // A division after all.
    at + 1
}

/// Whether a statement can end with this token.
fn ends_statement(t: u32) -> bool {
    t == NEWLINE || b";{}".iter().any(|c| t == 0x20 + u32::from(*c))
}

/// Text written by a tool, or for one.
fn generated(text: &str) -> bool {
    let mut end = text.len().min(600);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let head = &text[..end];
    let lines = memchr::memchr_iter(b'\n', text.as_bytes()).count() + 1;
    text.len() / lines > 200 || head.contains("@generated") || head.contains("DO NOT EDIT") || head.contains("Generated by")
}

fn read(path: &Path) -> Option<String> {
    if std::fs::metadata(path).ok()?.len() > MAX_FILE {
        return None;
    }
    String::from_utf8(std::fs::read(path).ok()?).ok()
}

fn tokens_of(syntax: Syntax, text: &str) -> Vec<u32> {
    let mut out = Vec::new();
    lex(syntax, text, |t, _| out.push(t));
    out.shrink_to_fit();
    out
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Print {
    hash: u64,
    file: u32,
    at: u32,
}

/// The hashes of `GRAM` tokens that winnowing keeps: the smallest of every window.
fn prints(file: u32, tokens: &[u32], out: &mut Vec<Print>) {
    const BASE: u64 = 0x9e37_79b9_7f4a_7c15;
    if tokens.len() < MIN_TOKENS {
        return;
    }
    let top = (1..GRAM).fold(1u64, |p, _| p.wrapping_mul(BASE));
    let mix = |h: u64| (h ^ (h >> 31)).wrapping_mul(0xbf58_476d_1ce4_e5b9) ^ (h >> 29);
    // The window's candidates, their hashes rising.
    let mut queue: std::collections::VecDeque<(u64, usize)> = Default::default();
    let mut h = 0u64;
    let mut last = usize::MAX;
    for i in 0..tokens.len() {
        if i >= GRAM {
            h = h.wrapping_sub(u64::from(tokens[i - GRAM]).wrapping_mul(top));
        }
        h = h.wrapping_mul(BASE).wrapping_add(u64::from(tokens[i]));
        let Some(at) = (i + 1).checked_sub(GRAM) else { continue };
        let mixed = mix(h);
        while queue.back().is_some_and(|q| q.0 >= mixed) {
            queue.pop_back();
        }
        queue.push_back((mixed, at));
        if queue.front().is_some_and(|q| q.1 + WINDOW <= at) {
            queue.pop_front();
        }
        if at + 1 >= WINDOW {
            if let Some(&(hash, at)) = queue.front().filter(|q| q.1 != last) {
                last = at;
                out.push(Print { hash, file, at: at as u32 });
            }
        }
    }
}

/// A stretch of a file's tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Span {
    file: u32,
    at: u32,
    len: u32,
}

/// The whole statements around the equal tokens at `a` and `b`, as (start in a, start in b, len).
fn grow(x: &[u32], y: &[u32], a: usize, b: usize, same_file: bool) -> Option<(usize, usize, usize)> {
    let mut back = 0;
    while back < a.min(b) && x[a - back - 1] == y[b - back - 1] {
        back += 1;
    }
    let (mut a, mut b) = (a - back, b - back);
    let mut len = x[a..].iter().zip(&y[b..]).take_while(|(p, q)| p == q).count();
    if same_file {
        // They must not run into each other.
        len = len.min(a.abs_diff(b));
    }
    let starts = |a: usize, b: usize| (a == 0 || ends_statement(x[a - 1])) && (b == 0 || ends_statement(y[b - 1]));
    let skip = (0..len).find(|i| starts(a + i, b + i))?;
    a += skip;
    b += skip;
    len -= skip;
    len = x[a..a + len].iter().rposition(|t| ends_statement(*t))? + 1;
    let kinds: HashSet<u32> = x[a..a + len].iter().copied().collect();
    (len >= MIN_TOKENS && kinds.len() >= MIN_KINDS).then_some((a, b, len))
}

/// The repeated code of the files `rel` of `root`. `done` counts the files read; `cancel` stops
/// it, with nothing found.
pub fn find(root: &Path, rel: &[String], cancel: &AtomicBool, done: &AtomicUsize) -> Found {
    let files: Vec<(PathBuf, Syntax)> = rel
        .iter()
        .filter(|r| !r.split(['/', '\\']).any(|d| d == "migrations"))
        .filter_map(|r| Some((root.join(r), syntax_of(Path::new(r))?)))
        .collect();
    let tokens = read_all(&files, cancel, done);
    let total: usize = tokens.iter().flatten().map(Vec::len).sum();
    let read_files = tokens.iter().flatten().count();
    let mut all = Vec::new();
    for (i, t) in tokens.iter().enumerate() {
        prints(i as u32, t.as_deref().unwrap_or_default(), &mut all);
    }
    all.sort_unstable();
    let mut groups = match_prints(&all, &tokens, cancel);
    drop(all);
    if cancel.load(Ordering::Relaxed) {
        return Found::default();
    }
    drop_covered(&mut groups);
    let truncated = total >= MAX_TOKENS || groups.len() > MAX_GROUPS;
    groups.truncate(MAX_GROUPS);
    let mut out = locate(&files, &tokens, groups);
    out.sort_by(|a, b| (b.tokens * b.fragments.len()).cmp(&(a.tokens * a.fragments.len())).then_with(|| a.fragments[0].path.cmp(&b.fragments[0].path)));
    Found { groups: out, files: read_files, truncated }
}

/// The tokens of every file, read on all cores; `None` for one that is left out.
fn read_all(files: &[(PathBuf, Syntax)], cancel: &AtomicBool, done: &AtomicUsize) -> Vec<Option<Vec<u32>>> {
    let out = Mutex::new(vec![None; files.len()]);
    let (next, total) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8).min(files.len().max(1));
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some((path, syntax)) = files.get(i) else { break };
                if cancel.load(Ordering::Relaxed) || total.load(Ordering::Relaxed) >= MAX_TOKENS {
                    break;
                }
                let tokens = read(path).filter(|t| !generated(t)).map(|t| tokens_of(*syntax, &t));
                total.fetch_add(tokens.as_ref().map_or(0, Vec::len), Ordering::Relaxed);
                done.fetch_add(1, Ordering::Relaxed);
                if let Ok(mut out) = out.lock() {
                    out[i] = tokens;
                }
            });
        }
    });
    out.into_inner().unwrap_or_default()
}

/// Compares the places that share a hash and gathers the equal stretches.
fn match_prints(all: &[Print], tokens: &[Option<Vec<u32>>], cancel: &AtomicBool) -> Vec<Vec<Span>> {
    let of = |file: u32| tokens[file as usize].as_deref().unwrap_or_default();
    // How far each pair of files is compared already, per shift between them.
    let mut covered: HashMap<(u32, u32, i64), usize> = HashMap::new();
    let mut found: HashMap<(u64, u32), HashSet<Span>> = HashMap::new();
    let mut from = 0;
    while from < all.len() {
        if cancel.load(Ordering::Relaxed) {
            return Vec::new();
        }
        let n = all[from..].iter().take_while(|p| p.hash == all[from].hash).count();
        let same = &all[from..from + n];
        from += n;
        for (i, p) in same.iter().enumerate() {
            let reach = if n <= ALL_PAIRS { n } else { (i + 2).min(n) };
            for q in &same[i + 1..reach] {
                let (a, b) = (p.at as usize, q.at as usize);
                let key = (p.file, q.file, b as i64 - a as i64);
                if covered.get(&key).is_some_and(|end| a < *end) {
                    continue;
                }
                let (x, y) = (of(p.file), of(q.file));
                let run = x[a..].iter().zip(&y[b..]).take_while(|(s, t)| s == t).count();
                covered.insert(key, a + run.max(1));
                let Some((a, b, len)) = grow(x, y, a, b, p.file == q.file) else { continue };
                let hash = x[a..a + len].iter().fold(0u64, |h, t| (h ^ u64::from(*t)).wrapping_mul(0x0000_0100_0000_01b3).rotate_left(5));
                let group = found.entry((hash, len as u32)).or_default();
                group.insert(Span { file: p.file, at: a as u32, len: len as u32 });
                group.insert(Span { file: q.file, at: b as u32, len: len as u32 });
            }
        }
    }
    let mut out: Vec<Vec<Span>> = found
        .into_values()
        .map(|g| {
            let mut g: Vec<Span> = g.into_iter().collect();
            g.sort_unstable();
            // Copies in one file that overlap are one place.
            g.dedup_by(|b, a| a.file == b.file && b.at < a.at + a.len);
            g
        })
        .filter(|g| g.len() > 1)
        .collect();
    out.sort_unstable_by(|a, b| b[0].len.cmp(&a[0].len).then_with(|| b.len().cmp(&a.len())).then_with(|| a.cmp(b)));
    out
}

/// Drops the groups that say nothing new: every fragment lies in one of a longer group.
fn drop_covered(groups: &mut Vec<Vec<Span>>) {
    let mut taken: HashMap<u32, Vec<Range<u32>>> = HashMap::new();
    groups.retain(|g| {
        let inside = |s: &Span| taken.get(&s.file).is_some_and(|t| t.iter().any(|r| r.start <= s.at && s.at + s.len <= r.end));
        if g.iter().all(inside) {
            return false;
        }
        for s in g {
            taken.entry(s.file).or_default().push(s.at..s.at + s.len);
        }
        true
    });
}

/// The lines of the groups' fragments, and the check of the names. The files are read again: one
/// that changed meanwhile is left out.
fn locate(files: &[(PathBuf, Syntax)], tokens: &[Option<Vec<u32>>], groups: Vec<Vec<Span>>) -> Vec<Group> {
    type Source = (String, Vec<Range<u32>>);
    let mut sources: HashMap<u32, Option<Source>> = HashMap::new();
    for s in groups.iter().flatten() {
        sources.entry(s.file).or_insert_with(|| {
            let (path, syntax) = &files[s.file as usize];
            let text = read(path)?;
            let (mut now, mut bytes) = (Vec::new(), Vec::new());
            lex(*syntax, &text, |t, r| {
                now.push(t);
                bytes.push(r.start as u32..r.end as u32);
            });
            (Some(&now) == tokens[s.file as usize].as_ref()).then_some((text, bytes))
        });
    }
    let mut out = Vec::new();
    for g in groups {
        let mut kept: Vec<(Vec<&str>, Fragment)> = Vec::new();
        for s in &g {
            let Some(Some((text, bytes))) = sources.get(&s.file) else { continue };
            let range = s.at as usize..(s.at + s.len) as usize;
            let row = |b: u32| memchr::memchr_iter(b'\n', &text.as_bytes()[..b as usize]).count();
            // The last token can be the end of a statement, which has no width.
            let lines = row(bytes[range.start].start)..row(bytes[range.end - 1].end) + 1;
            let kinds = &tokens[s.file as usize].as_ref().map_or(&[][..], |t| &t[range.clone()]);
            let names = bytes[range].iter().zip(kinds.iter()).filter(|(_, k)| **k == NAME).map(|(r, _)| &text[r.start as usize..r.end as usize]).collect();
            if lines.len() >= MIN_LINES {
                kept.push((names, Fragment { path: files[s.file as usize].0.clone(), lines }));
            }
        }
        // The copies of the first one, then those of the first that is left.
        while kept.len() > 1 {
            let (first, rest) = (kept.remove(0), std::mem::take(&mut kept));
            let (same, other): (Vec<_>, Vec<_>) = rest.into_iter().partition(|k| renamed_alike(&first.0, &k.0));
            kept = other;
            if !same.is_empty() {
                let fragments = std::iter::once(first).chain(same).map(|(_, f)| f).collect();
                out.push(Group { tokens: g[0].len as usize, fragments });
            }
        }
    }
    out
}

/// Whether the names of `b` are those of `a` with each one renamed the same way (nearly)
/// everywhere.
fn renamed_alike(a: &[&str], b: &[&str]) -> bool {
    let (mut there, mut back): (HashMap<&str, &str>, HashMap<&str, &str>) = Default::default();
    let same = a.iter().zip(b).filter(|(x, y)| *there.entry(*x).or_insert(y) == **y && *back.entry(*y).or_insert(x) == **x).count();
    same as f32 >= a.len() as f32 * SAME_NAMES
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: &str = "def load(path, limit):\n    rows = []\n    with open(path) as f:\n        for line in f:\n            if not line.strip():\n                continue\n            name, value = line.split('=', 1)\n            rows.append((name.strip(), int(value)))\n            if len(rows) >= limit:\n                break\n    total = sum(v for _, v in rows)\n    return {'rows': rows, 'total': total}\n";

    fn project(name: &str, files: &[(&str, &str)]) -> (PathBuf, Vec<String>) {
        let dir = std::env::temp_dir().join(format!("litebrisk-dup-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (f, t) in files {
            let p = dir.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, t).unwrap();
        }
        (dir, files.iter().map(|f| f.0.to_string()).collect())
    }

    fn groups(name: &str, files: &[(&str, &str)]) -> Vec<Vec<(String, Range<usize>)>> {
        let (dir, rel) = project(name, files);
        let found = find(&dir, &rel, &AtomicBool::new(false), &AtomicUsize::new(0));
        let _ = std::fs::remove_dir_all(&dir);
        let short = |f: &Fragment| (f.path.strip_prefix(&dir).unwrap().to_string_lossy().replace('\\', "/"), f.lines.clone());
        found.groups.iter().map(|g| g.fragments.iter().map(short).collect()).collect()
    }

    /// Renamed, reformatted, commented, with CRLF, deeper in a class.
    fn copy() -> String {
        let renamed = ONE.replace("rows", "items").replace("limit", "most").replace("load", "read_all").replace("'='", "\":\"");
        let wrapped = renamed.replace("int(value)))", "int(\n                    value  # number\n                )))");
        let method: String = wrapped.lines().map(|l| format!("    {l}\r\n")).collect();
        format!("import os\r\n\r\nclass Reader:\r\n    x = 1\r\n\r\n{method}\r\n    y = 2\r\n")
    }

    #[test]
    fn renamed_and_reformatted() {
        let copy = copy();
        let g = groups("renamed", &[("a.py", &format!("import re\n\n{ONE}\nif x: pass\n")), ("пакет/b c.py", &copy), ("c.py", "x = 1\n")]);
        assert_eq!(g, [[("a.py".to_string(), 2..14), ("пакет/b c.py".to_string(), 5..19)]]);
    }

    #[test]
    fn copies_make_one_group() {
        let same_file = format!("{ONE}\n\nz = 3\n\n{ONE}");
        let g = groups("one", &[("a.py", &same_file), ("b.py", ONE)]);
        assert_eq!(g.len(), 1, "{g:?}");
        assert_eq!(g[0].len(), 3);
    }

    #[test]
    fn nothing_to_say() {
        // Short, a table, the same shape with unrelated names, generated, a migration, broken.
        let table: String = (0..200).map(|i| format!("    'k{i}': {i},\n")).collect();
        let table = format!("T = {{\n{table}}}\n");
        let unlike = {
            let mut n = 0;
            let mut out = String::new();
            for part in ONE.split_inclusive(|c: char| !(c.is_alphanumeric() || c == '_')) {
                let word = part.trim_end_matches(|c: char| !(c.is_alphanumeric() || c == '_'));
                if word.is_empty() || PYTHON_WORDS.split(' ').any(|w| w == word) || word.starts_with(|c: char| c.is_ascii_digit()) {
                    out.push_str(part);
                } else {
                    n += 1;
                    out.push_str(&format!("n{n}{}", &part[word.len()..]));
                }
            }
            out
        };
        let generated = format!("# @generated\n{ONE}");
        let files = [("a.py", ONE), ("t.py", &table), ("t2.py", &table), ("u.py", &unlike), ("g.py", &generated), ("app/migrations/1.py", ONE), ("s.py", "x = 1\n"), ("e.py", ""), ("n.txt", ONE), ("q.py", "'''")];
        assert_eq!(groups("nothing", &files), Vec::<Vec<_>>::new());
    }

    #[test]
    fn scripts() {
        let js = "export function load(path, cb) {\n  const re = /['\"\\/]+/g; // quotes\n  for (const line of path.split(`\n`)) {\n    if (!line || line === 'x') {\n      continue;\n    }\n    const [k, v] = line.split('=');\n    cb(k.trim(), v ? Number(v) / 2 : null);\n  }\n  return cb.done({ ok: true, n: path.length });\n}\n";
        let ts = js.replace("load", "run").replace("line", "row").replace("  ", "\t").replace("// quotes", "/* other */");
        assert_eq!(groups("js", &[("a.js", js), ("b.ts", &ts)]).len(), 1);
    }

    #[test]
    fn cancel_and_missing_files() {
        let (dir, mut rel) = project("cancel", &[("a.py", ONE), ("b.py", ONE)]);
        rel.push("gone.py".into());
        let done = AtomicUsize::new(0);
        assert_eq!(find(&dir, &rel, &AtomicBool::new(true), &done), Found::default());
        let f = find(&dir, &rel, &AtomicBool::new(false), &done);
        assert_eq!((f.groups.len(), f.files, done.load(Ordering::Relaxed)), (1, 2, 3));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `cargo test -p search --release -- --ignored duplicates_speed --nocapture`
    #[test]
    #[ignore]
    fn duplicates_speed() {
        let root = PathBuf::from(std::env::var("DUP_ROOT").expect("DUP_ROOT: a folder with Python files"));
        let list = project::FileList::scan(&root);
        let t = std::time::Instant::now();
        let f = find(&root, &list.files, &AtomicBool::new(false), &AtomicUsize::new(0));
        eprintln!("{} files, {} groups, truncated {}, {:?}", f.files, f.groups.len(), f.truncated, t.elapsed());
        for g in f.groups.iter().take(12) {
            eprintln!("{} tokens: {:?}", g.tokens, g.fragments.iter().map(|f| format!("{}:{}-{}", f.path.strip_prefix(&root).unwrap().display(), f.lines.start + 1, f.lines.end)).collect::<Vec<_>>());
        }
    }
}
