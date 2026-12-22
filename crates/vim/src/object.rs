//! Text objects (`:help text-objects`): what `iw`, `a(`, `it`... select around a position.

use crate::motion::{matching, sentence_starts, unmatched};
use crate::view::{class, View};
use regex::Regex;
use std::ops::Range;
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Object {
    Word { big: bool },
    Sentence,
    Paragraph,
    /// By the opening bracket.
    Bracket(char),
    Quote(char),
    Tag,
    Argument,
    /// A function or a class, from the syntax tree.
    Definition { class: bool },
    /// The next match of the last search.
    Match { back: bool },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub range: Range<usize>,
    pub line: bool,
}

fn chars(range: Range<usize>) -> Option<Found> {
    Some(Found { range, line: false })
}

/// The run of one character class around `p` in its line.
fn run(v: &View, p: usize, big: bool) -> Range<usize> {
    let line = v.line_of(p);
    let (s, e) = (v.start(line), v.eol(line));
    if p >= e {
        return p..p;
    }
    let c = class(v.ch(p), big);
    let a = (s..p).rev().take_while(|&q| class(v.ch(q), big) == c).last().unwrap_or(p);
    let z = (p..e).take_while(|&q| class(v.ch(q), big) == c).last().map_or(p, |q| q + 1);
    a..z
}

/// `iw`, `aw`. In visual mode `p` is the character after the selection.
pub fn word(v: &View, p: usize, big: bool, around: bool, count: usize) -> Option<Found> {
    let e = v.eol(v.line_of(p));
    let blank = |q: usize| class(v.ch(q), big) == 0;
    let mut r = run(v, p, big);
    if !around {
        for _ in 1..count {
            if r.end >= e {
                break;
            }
            r.end = run(v, r.end, big).end;
        }
        return chars(r);
    }
    if r.is_empty() {
        return None;
    }
    let lead = blank(p);
    for i in 0..count {
        if i > 0 {
            if r.end >= e {
                return None;
            }
            r.end = run(v, r.end, big).end;
        }
        // The blanks go with the word after them when the caret is on them, else before.
        if r.end < e && (lead || blank(r.end)) {
            r.end = run(v, r.end, big).end;
        } else if lead {
            return None;
        } else if i + 1 == count && r.start > v.start(v.line_of(p)) && blank(r.start - 1) {
            let before = run(v, r.start - 1, big).start;
            // Not the indentation of the line.
            if before > v.start(v.line_of(p)) {
                r.start = before;
            }
        }
    }
    chars(r)
}

pub fn sentence(v: &View, p: usize, around: bool, count: usize) -> Option<Found> {
    let starts = sentence_starts(v, p);
    let i = starts.iter().rposition(|s| *s <= p).unwrap_or(0);
    let para_end = v.eol((v.line_of(p)..=v.last_line()).take_while(|l| !v.is_empty_line(*l)).last().unwrap_or(v.line_of(p)));
    let n = i + count.max(1);
    let next = starts.get(n).copied().unwrap_or(para_end);
    let mut a = starts[i].min(p);
    let blank = |q: usize| v.ch(q).is_whitespace();
    // The end of the text of the last sentence, before the blanks that follow it.
    let mut z = next;
    while z > a && blank(z - 1) {
        z -= 1;
    }
    if around {
        if next > z {
            z = next;
        } else {
            let first = starts[0];
            while a > first && blank(a - 1) {
                a -= 1;
            }
        }
    }
    chars(a..z)
}

/// `ip`, `ap`: whole lines; lines of only white space separate paragraphs here.
pub fn paragraph(v: &View, line: usize, around: bool, count: usize) -> Option<Found> {
    let last = v.last_line();
    let blank = v.is_blank(line);
    let mut a = line;
    while a > 0 && v.is_blank(a - 1) == blank {
        a -= 1;
    }
    // The last line of the run of lines like the one at `l`.
    let run_end = |l: usize| (l..=last).take_while(|&x| v.is_blank(x) == v.is_blank(l)).last().unwrap_or(l);
    let mut z = run_end(line);
    let steps = if around { count * 2 } else { count };
    for i in 1..steps {
        if z == last {
            // `ap` on the last paragraph takes the blank lines before it.
            if around && i + 1 == steps && !blank {
                while a > 0 && v.is_blank(a - 1) {
                    a -= 1;
                }
                break;
            }
            return None;
        }
        z = run_end(z + 1);
    }
    Some(Found { range: v.start(a)..v.whole(z).end, line: true })
}

/// `i(`, `a{`: around `sel`, the selection or the caret's empty range.
pub fn bracket(v: &View, sel: Range<usize>, open: char, around: bool, count: usize) -> Option<Found> {
    let close = match open {
        '(' => ')',
        '[' => ']',
        '{' => '}',
        _ => '>',
    };
    let mut at = sel.start;
    let mut a = if v.ch(at) == open {
        at
    } else if v.ch(at) == close && sel.is_empty() {
        matching(v, at)?
    } else {
        unmatched(v, at, open)?
    };
    let mut left = count.max(1);
    loop {
        let z = matching(v, a)?;
        let mut r = if around { a..z + 1 } else { a + 1..z };
        let mut line = false;
        if !around && r.start < r.end && v.ch(r.start) == '\n' {
            r.start += 1;
            // Only white space before the closing bracket: the lines between are the object.
            let l = v.line_of(z);
            if r.start < z && (v.start(l)..z).all(|q| v.ch(q).is_whitespace()) {
                r.end = v.start(l).max(r.start);
                line = r.end > r.start;
            }
        }
        let grows = sel.is_empty() || (r.start <= sel.start && r.end >= sel.end && r != sel);
        if grows {
            left -= 1;
            if left == 0 {
                return Some(Found { range: r, line });
            }
        }
        at = a;
        a = unmatched(v, at, open)?;
    }
}

/// `i"`, `a'`: quotes pair up in one line; a caret before them takes the first pair after it.
pub fn quote(v: &View, p: usize, q: char, around: bool) -> Option<Found> {
    let line = v.line_of(p);
    let (s, e) = (v.start(line), v.eol(line));
    let mut marks = Vec::new();
    let mut escaped = false;
    for (i, c) in v.rope.slice(s..e).chars().enumerate() {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == q {
            marks.push(s + i);
        }
    }
    let (a, z) = match marks.iter().position(|m| *m == p) {
        // On a quote: it opens or closes by its number in the line.
        Some(i) => (*marks.get(i & !1)?, *marks.get(i | 1)?),
        None => {
            let after = marks.iter().position(|m| *m > p)?;
            let first = after.saturating_sub(1);
            (marks[first], *marks.get(first + 1)?)
        }
    };
    if !around {
        return chars(a + 1..z);
    }
    let blank = |x: usize| matches!(v.ch(x), ' ' | '\t');
    let mut r = a..z + 1;
    while r.end < e && blank(r.end) {
        r.end += 1;
    }
    if r.end == z + 1 {
        while r.start > s && blank(r.start - 1) {
            r.start -= 1;
        }
    }
    chars(r)
}

/// How far around the caret tags are looked for: a page of minified HTML is not read whole.
const TAG_WINDOW: usize = 200_000;

/// `it`, `at`: the tag pair around `sel`.
pub fn tag(v: &View, sel: Range<usize>, around: bool, count: usize) -> Option<Found> {
    static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"<(/?)([A-Za-z][\w:.-]*)((?:"[^"]*"|'[^']*'|[^'">])*)>"#).expect("a valid pattern"));
    let from = sel.start.saturating_sub(TAG_WINDOW);
    let text = v.slice(from..(sel.end + TAG_WINDOW).min(v.len_chars()));
    let (mut byte, mut ch) = (0, from);
    let mut open: Vec<(&str, Range<usize>)> = Vec::new();
    let mut left = count.max(1);
    for c in TAG.captures_iter(&text) {
        let (Some(m), Some(name)) = (c.get(0), c.get(2)) else { continue };
        let a = ch + text[byte..m.start()].chars().count();
        ch = a + m.as_str().chars().count();
        byte = m.end();
        if &c[1] != "/" {
            if !c[3].ends_with('/') {
                open.push((name.as_str(), a..ch));
            }
            continue;
        }
        let Some(i) = open.iter().rposition(|(n, _)| n.eq_ignore_ascii_case(name.as_str())) else { continue };
        let start = open[i].1.clone();
        open.truncate(i);
        let whole = start.start..ch;
        let inner = start.end..a;
        // The pairs around the selection close from the inner to the outer one.
        let around_sel = whole.start <= sel.start && whole.end >= sel.end.max(sel.start + 1);
        let r = if around { whole } else { inner };
        let grows = sel.is_empty() || (r.start <= sel.start && r.end >= sel.end && r != sel);
        if around_sel && grows {
            left -= 1;
            if left == 0 {
                return chars(r);
            }
        }
    }
    None
}

/// `ia`, `aa`: one argument or element between the brackets around the caret, `aa` with a comma.
pub fn argument(v: &View, p: usize, around: bool, count: usize) -> Option<Found> {
    // The nearest bracket of any kind that is open at the caret.
    let from = if matches!(v.ch(p), ')' | ']' | '}') { p } else { p + usize::from(matches!(v.ch(p), '(' | '[' | '{')) };
    let open = ['(', '[', '{'].into_iter().filter_map(|c| unmatched(v, from, c)).max()?;
    let close = matching(v, open)?;
    let mut cuts = vec![open];
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (i, c) in v.rope.slice(open + 1..close).chars().enumerate() {
        match (quote, c) {
            (Some(_), _) if escaped => escaped = false,
            (Some(_), '\\') => escaped = true,
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '(' | '[' | '{') => depth += 1,
            (None, ')' | ']' | '}') => depth = depth.saturating_sub(1),
            (None, ',') if depth == 0 => cuts.push(open + 1 + i),
            _ => {}
        }
    }
    cuts.push(close);
    let i = cuts.iter().rposition(|c| *c < p.max(open + 1)).unwrap_or(0).min(cuts.len() - 2);
    let j = (i + count.max(1)).min(cuts.len() - 1);
    let blank = |q: usize| v.ch(q).is_whitespace();
    let (mut a, mut z) = (cuts[i] + 1, cuts[j]);
    while a < z && blank(a) {
        a += 1;
    }
    while z > a && blank(z - 1) {
        z -= 1;
    }
    if a == z {
        return None;
    }
    if around {
        if j < cuts.len() - 1 {
            // With the comma after it and the blanks before the next one.
            z = cuts[j] + 1;
            while z < close && blank(z) {
                z += 1;
            }
        } else if i > 0 {
            a = cuts[i];
        }
    }
    chars(a..z)
}
