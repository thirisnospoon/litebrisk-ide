//! Motions over the text alone. What depends on the window, folds or soft wrap is in the engine.

use crate::view::{class, View};

/// What an operator takes between the caret and where the motion went (`:help exclusive`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Span {
    Exclusive,
    Inclusive,
    Line,
}

/// An empty line's break at `p`: the word and paragraph motions stop there.
fn empty_line_at(v: &View, p: usize) -> bool {
    v.ch(p) == '\n' && (p == 0 || v.ch(p - 1) == '\n')
}

/// `w`: the start of the next word, or the end of the text.
pub fn word(v: &View, p: usize, big: bool) -> usize {
    let (mut q, end) = (p, v.end());
    let c = class(v.ch(p), big);
    while c != 0 && q < end && class(v.ch(q), big) == c {
        q += 1;
    }
    while q < end && class(v.ch(q), big) == 0 {
        if q > p && empty_line_at(v, q) {
            return q;
        }
        q += 1;
    }
    q
}

/// `e`: the last character of the word. `stay`: an end the caret is on already counts (`cw`).
pub fn word_end(v: &View, p: usize, big: bool, stay: bool) -> usize {
    let end = v.end();
    let mut q = if stay { p } else { p + 1 };
    while q < end && class(v.ch(q), big) == 0 {
        q += 1;
    }
    if q >= end {
        return v.clamp(end);
    }
    let c = class(v.ch(q), big);
    while q + 1 < end && class(v.ch(q + 1), big) == c {
        q += 1;
    }
    q
}

/// `b`: the start of the word before.
pub fn word_back(v: &View, p: usize, big: bool) -> usize {
    let mut q = p.saturating_sub(1);
    while q > 0 && class(v.ch(q), big) == 0 {
        if empty_line_at(v, q) {
            return q;
        }
        q -= 1;
    }
    let c = class(v.ch(q), big);
    while q > 0 && c != 0 && class(v.ch(q - 1), big) == c {
        q -= 1;
    }
    q
}

/// `ge`: the end of the word before.
pub fn word_end_back(v: &View, p: usize, big: bool) -> usize {
    let mut q = p;
    let c = class(v.ch(p), big);
    while q > 0 && c != 0 && class(v.ch(q), big) == c {
        q -= 1;
    }
    while q > 0 && class(v.ch(q), big) == 0 {
        if q < p && empty_line_at(v, q) {
            break;
        }
        q -= 1;
    }
    q
}

/// `}`: the empty line after the paragraph, or the end of the text.
pub fn paragraph(v: &View, p: usize) -> usize {
    let last = v.last_line();
    let mut l = v.line_of(p);
    while l < last && v.is_empty_line(l) {
        l += 1;
    }
    while l < last && !v.is_empty_line(l) {
        l += 1;
    }
    if v.is_empty_line(l) {
        v.start(l)
    } else {
        v.end()
    }
}

/// `{`: the empty line before the paragraph, or the start of the text.
pub fn paragraph_back(v: &View, p: usize) -> usize {
    let mut l = v.line_of(p);
    while l > 0 && v.is_empty_line(l) {
        l -= 1;
    }
    while l > 0 && !v.is_empty_line(l) {
        l -= 1;
    }
    v.start(l)
}

/// The starts of the sentences in the paragraph of `p` (`:help sentence`): after a `.`, `!` or
/// `?`, any closing `)]"'`, and white space or the end of the line. An empty line is its own.
pub fn sentence_starts(v: &View, p: usize) -> Vec<usize> {
    let line = v.line_of(p);
    if v.is_empty_line(line) {
        return vec![v.start(line)];
    }
    let (mut a, mut z) = (line, line);
    while a > 0 && !v.is_empty_line(a - 1) {
        a -= 1;
    }
    while z < v.last_line() && !v.is_empty_line(z + 1) {
        z += 1;
    }
    let (start, end) = (v.start(a), v.eol(z));
    let mut out = Vec::new();
    // 0: inside a sentence, 1: after its end mark, 2: in the blanks before the next one.
    let mut state = 2;
    for (i, c) in v.rope.slice(start..end).chars().enumerate() {
        state = match (state, c) {
            (2, c) if c.is_whitespace() => 2,
            (1, c) if c.is_whitespace() => 2,
            (1, ')' | ']' | '"' | '\'') => 1,
            (s, c) => {
                if s == 2 {
                    out.push(start + i);
                }
                if matches!(c, '.' | '!' | '?') {
                    1
                } else {
                    0
                }
            }
        };
    }
    if out.is_empty() {
        out.push(start);
    }
    out
}

/// `)`.
pub fn sentence(v: &View, p: usize) -> usize {
    if let Some(s) = sentence_starts(v, p).into_iter().find(|s| *s > p) {
        return s;
    }
    let (last, mut l) = (v.last_line(), v.line_of(p));
    if v.is_empty_line(l) {
        while l < last && v.is_blank(l) {
            l += 1;
        }
        return if v.is_blank(l) { v.end() } else { v.first_nonblank(l) };
    }
    paragraph(v, p)
}

/// `(`.
pub fn sentence_back(v: &View, p: usize) -> usize {
    if let Some(s) = sentence_starts(v, p).into_iter().rfind(|s| *s < p) {
        return s;
    }
    let mut l = v.line_of(p);
    let on_text = !v.is_empty_line(l);
    while l > 0 && !v.is_empty_line(l) {
        l -= 1;
    }
    if l == 0 || on_text {
        return v.start(l);
    }
    while l > 0 && v.is_empty_line(l) {
        l -= 1;
    }
    sentence_starts(v, v.start(l)).pop().unwrap_or(0)
}

fn partner(c: char) -> Option<(char, bool)> {
    Some(match c {
        '(' => (')', true),
        '[' => (']', true),
        '{' => ('}', true),
        '<' => ('>', true),
        ')' => ('(', false),
        ']' => ('[', false),
        '}' => ('{', false),
        '>' => ('<', false),
        _ => return None,
    })
}

/// The bracket that closes or opens the one at `p`.
pub fn matching(v: &View, p: usize) -> Option<usize> {
    let c = v.ch(p);
    let (other, forward) = partner(c)?;
    let mut depth = 0usize;
    let mut step = |x: char| {
        depth = if x == c {
            depth + 1
        } else if x == other {
            depth - 1
        } else {
            depth
        };
        depth == 0
    };
    if forward {
        v.rope.slice(p..).chars().position(&mut step).map(|i| p + i)
    } else {
        v.rope.chars_at(p + 1).reversed().position(step).map(|i| p - i)
    }
}

/// `%`: the partner of the first bracket at or after the caret in its line.
pub fn percent(v: &View, p: usize) -> Option<usize> {
    let e = v.eol(v.line_of(p));
    (p..e).find(|&q| matches!(v.ch(q), '(' | ')' | '[' | ']' | '{' | '}')).and_then(|q| matching(v, q))
}

/// `[(`, `])`: the nearest bracket `c` around `p` that is not closed on the way.
pub fn unmatched(v: &View, p: usize, c: char) -> Option<usize> {
    let (other, opens) = partner(c)?;
    let mut depth = 0usize;
    let mut step = |x: char| {
        if x == other {
            depth += 1;
        } else if x == c {
            if depth == 0 {
                return true;
            }
            depth -= 1;
        }
        false
    };
    if opens {
        v.rope.chars_at(p.min(v.len_chars())).reversed().position(step).map(|i| p - 1 - i)
    } else {
        v.rope.slice((p + 1).min(v.len_chars())..).chars().position(&mut step).map(|i| p + 1 + i)
    }
}

/// `f F t T` in the caret's line. `skip`: `;` after `t` does not stay before the same character.
pub fn find(v: &View, p: usize, c: char, forward: bool, till: bool, count: usize, skip: bool) -> Option<usize> {
    let line = v.line_of(p);
    let (s, e) = (v.start(line), v.eol(line));
    let mut q = p;
    let mut left = count;
    if skip && till && count == 1 {
        let next = if forward { p + 1 } else { p.wrapping_sub(1) };
        if (s..e).contains(&next) && v.ch(next) == c {
            left += 1;
        }
    }
    while left > 0 {
        q = if forward { (q + 1..e).find(|&x| v.ch(x) == c)? } else { (s..q).rev().find(|&x| v.ch(x) == c)? };
        left -= 1;
    }
    Some(match (till, forward) {
        (false, _) => q,
        (true, true) => v.prev(q),
        (true, false) => v.next(q),
    })
}
