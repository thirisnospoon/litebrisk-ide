//! Vim's search patterns (`:help pattern`), translated to the `regex` crate's syntax, and the
//! search itself. Lines are searched one at a time without copying the text; only a pattern
//! with a `\n` in it needs the text as one string.

use crate::view::View;
use regex::Regex;
use std::borrow::Cow;
use std::ops::Range;
use std::time::Instant;

#[derive(Clone, Debug)]
pub struct Pattern {
    pub source: String,
    ignore: bool,
    re: Regex,
    /// The group that `\zs` / `\ze` cut out as the match.
    cut: Option<usize>,
    multiline: bool,
}

/// `ignorecase` and `smartcase`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Case {
    pub ignore: bool,
    pub smart: bool,
}

/// One match with its groups, in the searched text's char positions.
pub struct Hit {
    pub range: Range<usize>,
    pub groups: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Magic {
    Very,
    On,
    /// `\V` (and `\M`, which differs in `^` and `$` only).
    No,
}

#[derive(Default)]
struct Translation {
    re: String,
    ignore: Option<bool>,
    upper: bool,
    multiline: bool,
    groups: usize,
    cut: Option<usize>,
}

fn escaped(c: char) -> String {
    regex::escape(c.encode_utf8(&mut [0; 4]))
}

/// A character class that means the same after a backslash in every magic.
fn class(c: char) -> Option<&'static str> {
    Some(match c {
        's' => r"[ \t]",
        'S' => r"[^ \t\n]",
        'd' => "[0-9]",
        'D' => r"[^0-9\n]",
        'w' => "[0-9A-Za-z_]",
        'W' => r"[^0-9A-Za-z_\n]",
        'h' => "[A-Za-z_]",
        'a' => "[A-Za-z]",
        'A' => r"[^A-Za-z\n]",
        'l' => "[a-z]",
        'L' => r"[^a-z\n]",
        'u' => "[A-Z]",
        'U' => r"[^A-Z\n]",
        'x' => "[0-9A-Fa-f]",
        'o' => "[0-7]",
        'i' | 'k' => r"\w",
        't' => r"\t",
        'e' => r"\x1b",
        'r' => r"\r",
        _ => return None,
    })
}

fn translate(pat: &str) -> Result<Translation, String> {
    let mut t = Translation::default();
    let mut magic = Magic::On;
    let chars: Vec<char> = pat.chars().collect();
    let mut i = 0;
    let mut cut_open = false;
    // Where an atom starts: `*` and `^` are special only after or at it.
    let mut fresh = true;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        let (c, slash) = if c == '\\' {
            let Some(&n) = chars.get(i) else { return Err("\\".into()) };
            i += 1;
            (n, true)
        } else {
            (c, false)
        };
        let was_fresh = std::mem::replace(&mut fresh, false);
        // Whether `c` has its special meaning here.
        let special = match magic {
            Magic::Very => !slash,
            _ => slash,
        };
        if slash {
            match c {
                'v' => magic = Magic::Very,
                'm' => magic = Magic::On,
                'M' | 'V' => magic = Magic::No,
                'c' => t.ignore = Some(true),
                'C' => t.ignore = Some(false),
                'n' => {
                    t.multiline = true;
                    t.re.push_str(r"\n");
                    continue;
                }
                'z' if matches!(chars.get(i), Some('s' | 'e')) => {
                    i += 1;
                    if chars[i - 1] == 's' {
                        if t.cut.is_some() {
                            return Err(pat.into());
                        }
                        t.groups += 1;
                        t.cut = Some(t.groups);
                        t.re.push('(');
                        cut_open = true;
                    } else if cut_open {
                        t.re.push(')');
                        cut_open = false;
                    } else {
                        // Everything up to here is the match.
                        t.re = format!("({})", t.re);
                        t.groups += 1;
                        t.cut = Some(1);
                    }
                    continue;
                }
                '1'..='9' => return Err(format!("\\{c}")),
                _ => {}
            }
            if matches!(c, 'v' | 'm' | 'M' | 'V' | 'c' | 'C') {
                fresh = was_fresh;
                continue;
            }
            if let Some(s) = class(c) {
                t.re.push_str(s);
                continue;
            }
        }
        if special {
            match c {
                '<' => t.re.push_str(r"\b{start}"),
                '>' => t.re.push_str(r"\b{end}"),
                '(' => {
                    t.groups += 1;
                    t.re.push('(');
                    fresh = true;
                }
                ')' => t.re.push(')'),
                '|' => {
                    t.re.push('|');
                    fresh = true;
                }
                '+' => t.re.push('+'),
                '?' | '=' => t.re.push('?'),
                '%' if chars.get(i) == Some(&'(') => {
                    i += 1;
                    t.re.push_str("(?:");
                    fresh = true;
                }
                '{' => {
                    let Some(n) = chars[i..].iter().position(|c| *c == '}') else { return Err("\\{".into()) };
                    let body: String = chars[i..i + n].iter().filter(|c| **c != '\\').collect();
                    i += n + 1;
                    let (lazy, body) = match body.strip_prefix('-') {
                        Some(b) => ("?", b),
                        None => ("", body.as_str()),
                    };
                    match body.split_once(',') {
                        None if body.is_empty() => t.re.push('*'),
                        None => t.re.push_str(&format!("{{{body}}}")),
                        Some((a, b)) => t.re.push_str(&format!("{{{},{b}}}", if a.is_empty() { "0" } else { a })),
                    }
                    t.re.push_str(lazy);
                }
                // Lookaround and Vim's own atoms are not in the regex engine.
                '@' | '&' | '%' => return Err(c.to_string()),
                _ if magic != Magic::Very => {
                    // `\.` is a dot; without magic `\.` is any character.
                    match (magic, c) {
                        (Magic::No, '.') => t.re.push('.'),
                        (Magic::No, '*') => t.re.push('*'),
                        (Magic::No, '[') => i = collection(&chars, i, &mut t),
                        _ => t.re.push_str(&escaped(c)),
                    }
                }
                _ => i = plain(c, &chars, i, was_fresh, Magic::Very, &mut t),
            }
            continue;
        }
        if slash {
            t.re.push_str(&escaped(c));
        } else {
            i = plain(c, &chars, i, was_fresh, magic, &mut t);
        }
    }
    if cut_open {
        t.re.push(')');
    }
    Ok(t)
}

/// A character without a backslash; returns where the pattern goes on.
fn plain(c: char, chars: &[char], i: usize, fresh: bool, magic: Magic, t: &mut Translation) -> usize {
    if c.is_uppercase() {
        t.upper = true;
    }
    let ends = |magic: Magic| match chars.get(i) {
        None => true,
        Some('\\') => matches!(chars.get(i + 1), Some('|' | ')' | 'n')),
        Some('|' | ')') => magic == Magic::Very,
        _ => false,
    };
    match c {
        '^' if fresh || magic == Magic::Very => t.re.push('^'),
        '$' if ends(magic) || magic == Magic::Very => t.re.push('$'),
        '.' if magic != Magic::No => t.re.push('.'),
        '*' if magic != Magic::No && !fresh => t.re.push('*'),
        '[' if magic != Magic::No => return collection(chars, i, t),
        _ => t.re.push_str(&escaped(c)),
    }
    i
}

/// `[a-z]` from after the bracket. Without a closing bracket the `[` is itself.
fn collection(chars: &[char], start: usize, t: &mut Translation) -> usize {
    let mut i = start;
    let mut out = String::from("[");
    if chars.get(i) == Some(&'^') {
        out.push('^');
        i += 1;
    }
    let first = i;
    while let Some(&c) = chars.get(i) {
        match c {
            ']' if i > first => {
                out.push(']');
                t.re.push_str(&out);
                return i + 1;
            }
            '[' if chars.get(i + 1) == Some(&':') => {
                if let Some(n) = chars[i..].windows(2).position(|w| w == [':', ']']).filter(|n| *n > 1) {
                    out.extend(&chars[i..i + n + 2]);
                    i += n + 2;
                    continue;
                }
                out.push_str("\\[");
            }
            '\\' if matches!(chars.get(i + 1), Some('\\' | ']' | '^' | '-' | 'n' | 't' | 'r')) => {
                out.push('\\');
                out.push(chars[i + 1]);
                t.multiline |= chars[i + 1] == 'n';
                i += 1;
            }
            '-' => out.push('-'),
            c => out.push_str(&escaped(c)),
        }
        t.upper |= c.is_uppercase();
        i += 1;
    }
    t.re.push_str(r"\[");
    start
}

impl Pattern {
    /// `case` is what the options say; `\c` and `\C` in the pattern win.
    pub fn new(source: &str, case: Case) -> Result<Self, String> {
        let t = translate(source)?;
        let ignore = t.ignore.unwrap_or(case.ignore && !(case.smart && t.upper));
        let re = regex::RegexBuilder::new(&t.re).case_insensitive(ignore).multi_line(true).build().map_err(|_| source.to_string())?;
        Ok(Self { source: source.into(), ignore, re, cut: t.cut, multiline: t.multiline })
    }

    /// `*` and `#`: the word itself. `smartcase` does not apply to them.
    pub fn word(word: &str, whole: bool, case: Case) -> Result<Self, String> {
        let mut source: String = word.chars().flat_map(|c| r"\/.*$^~[]".contains(c).then_some('\\').into_iter().chain([c])).collect();
        if whole {
            source = format!(r"\<{source}\>");
        }
        Self::new(&source, Case { smart: false, ..case })
    }

    /// The matches in one text, as bytes; `line`: it is a line without its break.
    fn in_text<'t>(&'t self, text: &'t str) -> impl Iterator<Item = (Range<usize>, regex::Captures<'t>)> + 't {
        self.re.captures_iter(text).filter_map(|c| c.get(self.cut.unwrap_or(0)).map(|m| (m.range(), c)))
    }

    fn line<'t>(v: &View<'t>, line: usize) -> Cow<'t, str> {
        Self::without_break(v.rope.line(line).into())
    }

    fn without_break(line: Cow<str>) -> Cow<str> {
        match line {
            Cow::Borrowed(s) => Cow::Borrowed(s.strip_suffix('\n').unwrap_or(s)),
            Cow::Owned(mut s) => {
                if s.ends_with('\n') {
                    s.pop();
                }
                Cow::Owned(s)
            }
        }
    }

    /// The matches that start on the lines `lines` (first..end), as char ranges.
    pub fn matches(&self, v: &View, lines: Range<usize>) -> Vec<Range<usize>> {
        self.hits(v, lines).into_iter().map(|h| h.range).collect()
    }

    /// The matches within `lines`, for drawing them: a match with a line break is found there
    /// without reading the whole text.
    pub fn visible(&self, v: &View, lines: Range<usize>) -> Vec<Range<usize>> {
        if !self.multiline {
            return self.matches(v, lines);
        }
        let start = v.start(lines.start);
        let text = v.slice(start..v.rope.line_to_char(lines.end.min(v.rope.len_lines())));
        self.in_text(&text).map(|(r, _)| start + text[..r.start].chars().count()..start + text[..r.end].chars().count()).collect()
    }

    /// Tells two patterns apart, with the case options they were made with.
    pub fn id(&self) -> (&str, bool) {
        (&self.source, self.ignore)
    }

    pub fn hits(&self, v: &View, lines: Range<usize>) -> Vec<Hit> {
        let mut out = Vec::new();
        let groups = |c: &regex::Captures| -> Vec<String> {
            let mut g: Vec<String> = c.iter().map(|m| m.map_or(String::new(), |m| m.as_str().to_string())).collect();
            if let Some(cut) = self.cut {
                // `\0` is what was cut out, and its group is not one of the pattern's own.
                g[0] = g.remove(cut);
            }
            g
        };
        if self.multiline {
            let (a, z) = (v.start(lines.start), v.rope.line_to_char(lines.end.min(v.rope.len_lines())));
            let text = v.slice(0..v.len_chars());
            let (a, z) = (v.rope.char_to_byte(a), v.rope.char_to_byte(z));
            for (r, c) in self.in_text(&text) {
                if r.start >= z {
                    break;
                }
                if r.start >= a {
                    out.push(Hit { range: v.rope.byte_to_char(r.start)..v.rope.byte_to_char(r.end), groups: groups(&c) });
                }
            }
            return out;
        }
        for l in lines {
            let text = Self::line(v, l);
            let start = v.start(l);
            // Bytes to chars in one walk over the line, however many matches it has: they come
            // in order and do not overlap.
            let (mut byte, mut ch) = (0, start);
            for (r, c) in self.in_text(&text) {
                let a = ch + text[byte..r.start].chars().count();
                ch = a + text[r.clone()].chars().count();
                byte = r.end;
                out.push(Hit { range: a..ch, groups: groups(&c) });
            }
        }
        out
    }

    /// The next match from `from`, around the end of the text, and whether the search went
    /// around. `until`: when to give up.
    pub fn find(&self, v: &View, from: usize, forward: bool, until: Option<Instant>) -> Option<(Range<usize>, bool)> {
        let last = v.last_line();
        let here = v.line_of(from);
        let past = |m: &Range<usize>| if forward { m.start > from } else { m.start < from };
        if self.multiline {
            let all = self.matches(v, 0..last + 1);
            let found = if forward { all.iter().find(|m| past(m)) } else { all.iter().rev().find(|m| past(m)) };
            let wrapped = found.is_none();
            return found.or(if forward { all.first() } else { all.last() }).map(|m| (m.clone(), wrapped));
        }
        let pick = |l: usize, want: &dyn Fn(&Range<usize>) -> bool| {
            let all = self.matches(v, l..l + 1);
            if forward {
                all.into_iter().find(|m| want(m))
            } else {
                all.into_iter().rev().find(|m| want(m))
            }
        };
        let any = |_: &Range<usize>| true;
        if let Some(m) = pick(here, &past) {
            return Some((m, false));
        }
        // Line after line from the rope's iterator: looking each one up by its number takes much
        // longer than the pattern, and a search can go through the whole text.
        let first = |lines: Range<usize>| {
            let texts = if forward { v.rope.lines_at(lines.start) } else { v.rope.lines_at(lines.end).reversed() };
            for (i, text) in texts.take(lines.len()).enumerate() {
                if i.is_multiple_of(256) && until.is_some_and(|t| Instant::now() >= t) {
                    return None;
                }
                if self.re.is_match(&Self::without_break(text.into())) {
                    let l = if forward { lines.start + i } else { lines.end - 1 - i };
                    if let Some(m) = pick(l, &any) {
                        return Some(m);
                    }
                }
            }
            None
        };
        let (ahead, around) = if forward { (here + 1..last + 1, 0..here + 1) } else { (0..here, here..last + 1) };
        first(ahead).map(|m| (m, false)).or_else(|| first(around).map(|m| (m, true)))
    }

    pub fn is_match(&self, v: &View, line: usize) -> bool {
        if self.multiline {
            !self.matches(v, line..line + 1).is_empty()
        } else {
            self.re.is_match(&Self::line(v, line))
        }
    }
}

/// The replacement of `:s` for one match: `&` and `\0`-`\9`, `\u \l \U \L \E`, `\r` and `\t`.
pub fn expand(with: &str, groups: &[String]) -> String {
    #[derive(Clone, Copy, PartialEq)]
    enum Fold {
        No,
        Up,
        Low,
    }
    let mut out = String::new();
    let (mut run, mut once) = (Fold::No, Fold::No);
    let mut put = |s: &str, run: Fold, once: &mut Fold| {
        for c in s.chars() {
            match std::mem::replace(once, Fold::No) {
                Fold::Up => out.extend(c.to_uppercase()),
                Fold::Low => out.extend(c.to_lowercase()),
                Fold::No => match run {
                    Fold::Up => out.extend(c.to_uppercase()),
                    Fold::Low => out.extend(c.to_lowercase()),
                    Fold::No => out.push(c),
                },
            }
        }
    };
    let group = |i: usize| groups.get(i).map_or("", String::as_str);
    let mut it = with.chars();
    while let Some(c) = it.next() {
        match c {
            '&' => put(group(0), run, &mut once),
            '\\' => match it.next() {
                Some(d @ '0'..='9') => put(group(d as usize - '0' as usize), run, &mut once),
                Some('u') => once = Fold::Up,
                Some('l') => once = Fold::Low,
                Some('U') => run = Fold::Up,
                Some('L') => run = Fold::Low,
                Some('e' | 'E') => run = Fold::No,
                Some('r' | 'n') => put("\n", run, &mut once),
                Some('t') => put("\t", run, &mut once),
                Some(c) => put(c.encode_utf8(&mut [0; 4]), run, &mut once),
                None => put("\\", run, &mut once),
            },
            c => put(c.encode_utf8(&mut [0; 4]), run, &mut once),
        }
    }
    out
}
