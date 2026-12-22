//! Motions and text objects with what they need of the editor and of the commands before them.

use crate::command::{Motion, Op};
use crate::motion::{self, Span};
use crate::object::{self, Found, Object};
use crate::pattern::Pattern;
use crate::view::is_word;
use crate::{Fail, Goal, Host, Mode, Notice, Shared, View, Vim};
use std::ops::Range;

/// Where a motion went.
pub struct Land {
    pub pos: usize,
    pub span: Span,
    /// The column to keep for the next `j`.
    pub goal: Option<Goal>,
}

impl Vim {
    /// `op`: the motion of an operator, which may end behind the last character of a line.
    pub(crate) fn go(&mut self, m: &Motion, count: Option<usize>, op: Option<Op>, host: &mut dyn Host, shared: &mut Shared) -> Result<Land, Fail> {
        use Motion::*;
        let n = count.unwrap_or(1).max(1);
        let cur = self.cur;
        let span = m.span();
        // The motions that ask the host first: it cannot be borrowed with the text.
        match m {
            Down | Up => {
                let line = View::new(host.buffer()).line_of(cur);
                let to = host.shown_line(line, if *m == Down { n as isize } else { -(n as isize) });
                let v = View::new(host.buffer());
                let to = to.min(v.last_line());
                if to == line {
                    return Err(Fail);
                }
                let goal = self.goal.unwrap_or_else(|| Goal::Column(v.column(cur)));
                self.goal = Some(goal);
                return Ok(Land { pos: self.at_goal(&v, to), span, goal: Some(goal) });
            }
            DisplayDown | DisplayUp => {
                let keep = match self.goal {
                    Some(Goal::Column(c)) => Some(c),
                    _ => None,
                };
                let (pos, col) = host.display_move(cur, if *m == DisplayDown { n as isize } else { -(n as isize) }, keep);
                if pos == cur {
                    return Err(Fail);
                }
                return Ok(Land { pos, span, goal: Some(Goal::Column(col)) });
            }
            DisplayStart | DisplayEnd => return Ok(Land { pos: host.display_edge(cur, *m == DisplayEnd), span, goal: None }),
            WindowTop | WindowMiddle | WindowBottom => {
                let (a, z) = host.window();
                let line = match m {
                    WindowTop => host.shown_line(a, n as isize - 1).min(z),
                    WindowBottom => host.shown_line(z, 1 - n as isize).max(a),
                    _ => {
                        let rows = (a..=z).filter(|&l| host.fold(l).0 == l).count();
                        host.shown_line(a, (rows / 2) as isize)
                    }
                };
                let v = View::new(host.buffer());
                return Ok(Land { pos: v.first_nonblank(line.min(v.last_line())), span, goal: None });
            }
            LineDown | LineUp | Here => {
                let line = View::new(host.buffer()).line_of(cur);
                let rows = match m {
                    LineDown => n as isize,
                    LineUp => -(n as isize),
                    _ => n as isize - 1,
                };
                let to = host.shown_line(line, rows);
                let v = View::new(host.buffer());
                let to = to.min(v.last_line());
                if to == line && rows != 0 {
                    return Err(Fail);
                }
                return Ok(Land { pos: v.first_nonblank(to), span, goal: None });
            }
            _ => {}
        }
        let v = View::new(host.buffer());
        let line = v.line_of(cur);
        // `k` steps of a motion that fails when it does not move at all.
        let steps = |f: &dyn Fn(usize) -> usize| {
            let mut p = cur;
            for _ in 0..n {
                let q = f(p);
                if q == p {
                    break;
                }
                p = q;
            }
            if p == cur {
                Err(Fail)
            } else {
                Ok(p)
            }
        };
        let mut goal = None;
        let mut span = span;
        let pos = match m {
            Left => steps(&|p| if p > v.start(line) { v.prev(p) } else { p })?,
            Right => {
                let max = if op.is_some() { v.eol(line) } else { v.last_on(line) };
                steps(&|p| if p < max { v.next(p).min(max) } else { p })?
            }
            Next => steps(&|p| {
                let l = v.line_of(p);
                if p < v.last_on(l) || (op.is_some() && p < v.eol(l)) {
                    v.next(p)
                } else if l < v.last_line() {
                    v.start(l + 1)
                } else {
                    p
                }
            })?,
            Prev => steps(&|p| {
                let l = v.line_of(p);
                if p > v.start(l) {
                    v.prev(p)
                } else if l > 0 {
                    v.last_on(l - 1)
                } else {
                    p
                }
            })?,
            LineStart => v.start(line),
            FirstNonblank => v.first_nonblank(line),
            LineEnd => {
                goal = Some(Goal::End);
                let l = (line + n - 1).min(v.last_line());
                if op.is_some() {
                    span = Span::Exclusive;
                }
                if op.is_some() || self.mode.is_visual() {
                    v.eol(l)
                } else {
                    v.last_on(l)
                }
            }
            LastNonblank => {
                let l = (line + n - 1).min(v.last_line());
                (v.start(l)..v.eol(l)).rev().find(|&p| !v.ch(p).is_whitespace()).unwrap_or(v.start(l))
            }
            Column => {
                goal = Some(Goal::Column(n - 1));
                v.at_column(line, n - 1).unwrap_or(v.last_on(line))
            }
            Word { big } => {
                let mut p = cur;
                for i in 0..n {
                    let q = motion::word(&v, p, *big);
                    // `dw` on the last word of a line ends with the line (`:help w`).
                    if op.is_some() && i + 1 == n && v.line_of(q) > v.line_of(p) {
                        p = v.eol(v.line_of(p));
                        break;
                    }
                    p = q;
                }
                if op.is_none() && v.clamp(p) == cur {
                    return Err(Fail);
                }
                p
            }
            WordEnd { big } => steps(&|p| motion::word_end(&v, p, *big, false)).or(if op.is_some() { Ok(cur) } else { Err(Fail) })?,
            WordBack { big } => steps(&|p| motion::word_back(&v, p, *big))?,
            WordEndBack { big } => steps(&|p| motion::word_end_back(&v, p, *big))?,
            First | Last => {
                let l = match (count, m) {
                    (Some(n), _) => n.saturating_sub(1).min(v.last_line()),
                    (None, First) => 0,
                    _ => v.last_line(),
                };
                v.first_nonblank(l)
            }
            Percent => match count {
                Some(n) => {
                    span = Span::Line;
                    let lines = v.last_line() + 1;
                    v.first_nonblank((n.min(100) * lines).div_ceil(100).max(1) - 1)
                }
                None => motion::percent(&v, cur).ok_or(Fail)?,
            },
            Paragraph { back: false } => steps(&|p| motion::paragraph(&v, p))?,
            Paragraph { back: true } => steps(&|p| motion::paragraph_back(&v, p))?,
            Sentence { back: false } => steps(&|p| motion::sentence(&v, p))?,
            Sentence { back: true } => steps(&|p| motion::sentence_back(&v, p))?,
            Unmatched(c) => {
                let mut p = cur;
                for _ in 0..n {
                    p = motion::unmatched(&v, p, *c).ok_or(Fail)?;
                }
                if matches!(c, ')' | '}') {
                    span = Span::Exclusive;
                }
                p
            }
            Find { c, forward, till } => {
                shared.find = Some((*c, *forward, *till));
                motion::find(&v, cur, *c, *forward, *till, n, false).ok_or(Fail)?
            }
            FindAgain { reverse } => {
                let (c, forward, till) = shared.find.ok_or(Fail)?;
                let forward = forward != *reverse;
                if forward {
                    span = Span::Inclusive;
                }
                motion::find(&v, cur, c, forward, till, n, true).ok_or(Fail)?
            }
            Search { pattern, forward } => {
                if !pattern.is_empty() {
                    let p = compile(pattern, shared)?;
                    shared.registers.set_special('/', pattern);
                    shared.search = Some((p, *forward));
                } else if let Some((_, f)) = &mut shared.search {
                    *f = *forward;
                }
                self.search(false, n, &v, shared)?
            }
            SearchAgain { reverse } => self.search(*reverse, n, &v, shared)?,
            Star { forward, whole } => {
                let e = v.eol(line);
                let on_word = (cur..e).find(|&p| is_word(v.ch(p)));
                let at = on_word.or_else(|| (cur..e).find(|&p| !v.ch(p).is_whitespace())).ok_or(Fail)?;
                let r = object::word(&v, at, false, false, 1).ok_or(Fail)?.range;
                let word = v.slice(r.clone());
                let p = Pattern::word(&word, *whole && on_word.is_some(), shared.options.case).map_err(|_| Fail)?;
                shared.registers.set_special('/', &p.source);
                shared.search = Some((p, *forward));
                self.cur = r.start;
                let found = self.search(false, n, &v, shared);
                self.cur = cur;
                found?
            }
            Mark { name, line } => {
                let p = self.mark(*name, &v).ok_or_else(|| {
                    shared.tell(Notice::NoMark(*name));
                    Fail
                })?;
                if *line {
                    v.first_nonblank(v.line_of(p))
                } else {
                    p
                }
            }
            // Handled above.
            Down | Up | DisplayDown | DisplayUp | DisplayStart | DisplayEnd | WindowTop | WindowMiddle | WindowBottom | LineDown | LineUp | Here => cur,
        };
        Ok(Land { pos, span, goal })
    }

    pub(crate) fn mark(&self, name: char, v: &View) -> Option<usize> {
        let sel = |end: bool| {
            let l = self.last?;
            let p = if (l.anchor < l.cur) == end { l.cur } else { l.anchor };
            Some(match l.mode {
                Mode::VisualLine if end => v.last_on(v.line_of(p)),
                Mode::VisualLine => v.start(v.line_of(p)),
                _ => p,
            })
        };
        let p = match name {
            '<' => sel(false),
            '>' => sel(true),
            '`' => self.marks.get(&'\'').copied(),
            c => self.marks.get(&c).copied(),
        };
        // The place before the last jump is the start of the text until there was one.
        p.or((matches!(name, '\'' | '`')).then_some(0)).map(|p| v.clamp(p))
    }

    /// The `n`-th match of the last search from the caret.
    fn search(&self, reverse: bool, n: usize, v: &View, shared: &mut Shared) -> Result<usize, Fail> {
        shared.search_hidden = false;
        let Some((p, forward)) = &shared.search else {
            shared.tell(Notice::NoPattern);
            return Err(Fail);
        };
        let mut at = self.cur;
        for _ in 0..n {
            match p.find(v, at, *forward != reverse, None) {
                Some((m, _)) => at = m.start,
                None => {
                    let source = p.source.clone();
                    shared.tell(Notice::NotFound(source));
                    return Err(Fail);
                }
            }
        }
        Ok(at)
    }

    /// The text object at the caret, or around `sel` when something is selected already.
    pub(crate) fn object(&self, o: &Object, around: bool, sel: Option<Range<usize>>, count: usize, host: &mut dyn Host, shared: &mut Shared) -> Result<Found, Fail> {
        let definition = match o {
            Object::Definition { class } => host.definition(self.cur, *class),
            _ => None,
        };
        let v = View::new(host.buffer());
        let at = sel.as_ref().map_or(self.cur, |s| s.end);
        let whole = sel.clone().unwrap_or(self.cur..self.cur);
        let found = match o {
            Object::Word { big } => object::word(&v, at, *big, around, count),
            Object::Sentence => object::sentence(&v, at, around, count),
            Object::Paragraph => object::paragraph(&v, v.line_of(at), around, count),
            Object::Bracket(c) => object::bracket(&v, whole, *c, around, count),
            Object::Quote(c) => object::quote(&v, self.cur, *c, around),
            Object::Tag => object::tag(&v, whole, around, count),
            Object::Argument => object::argument(&v, at, around, count),
            Object::Definition { .. } => definition.map(|d| {
                if !around {
                    return Found { range: d.body, line: true };
                }
                // With the blank lines after it, like a paragraph.
                let mut l = v.line_of(d.whole.end.saturating_sub(1).max(d.whole.start));
                while l < v.last_line() && v.is_blank(l + 1) {
                    l += 1;
                }
                Found { range: d.whole.start..v.whole(l).end, line: true }
            }),
            Object::Match { back } => {
                let Some((p, _)) = &shared.search else {
                    shared.tell(Notice::NoPattern);
                    return Err(Fail);
                };
                // The match the caret is in, else the next one.
                let line = v.line_of(self.cur);
                let here = p.matches(&v, line..line + 1).into_iter().find(|m| m.contains(&self.cur));
                shared.search_hidden = false;
                here.or_else(|| p.find(&v, self.cur, !*back, None).map(|(m, _)| m)).map(|range| Found { range, line: false })
            }
        };
        found.ok_or(Fail)
    }
}

pub fn compile(source: &str, shared: &mut Shared) -> Result<Pattern, Fail> {
    Pattern::new(source, shared.options.case).map_err(|p| {
        shared.tell(Notice::BadPattern(p));
        Fail
    })
}
