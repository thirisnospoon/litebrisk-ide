//! What operators and the other editing commands do to the text.

use crate::command::{Command, Motion, Op, Target, Wrap};
use crate::motion::Span;
use crate::object::{self, Object};
use crate::register::{Kind, Register, Taken};
use crate::{Done, Fail, Goal, Host, Mode, Notice, Shared, View, Vim};
use std::iter;
use std::ops::Range;
use text::Buffer;

/// The text a command works on.
#[derive(Clone, Debug)]
pub enum Extent {
    /// Usually one range; several with several selections.
    Chars(Vec<Range<usize>>),
    Lines(usize, usize),
    Block { first: usize, last: usize, cols: Range<usize>, to_end: bool },
}

impl Extent {
    fn one(r: Range<usize>) -> Self {
        Extent::Chars(iter::once(r).collect())
    }

    /// The characters, line by line for a block; whole lines are with their breaks.
    pub fn ranges(&self, b: &Buffer) -> Vec<Range<usize>> {
        let v = View::new(b);
        match self {
            Extent::Chars(r) => r.clone(),
            Extent::Lines(a, z) => iter::once(v.start(*a)..v.whole(*z).end).collect(),
            Extent::Block { first, last, cols, to_end } => (*first..=*last)
                .map(|l| {
                    let r = v.block_part(l, cols);
                    if *to_end {
                        r.start..v.eol(l)
                    } else {
                        r
                    }
                })
                .collect(),
        }
    }

    fn lines(&self, v: &View) -> (usize, usize) {
        match self {
            Extent::Chars(r) => {
                let (a, z) = (r.first().map_or(0, |r| r.start), r.last().map_or(0, |r| r.end));
                (v.line_of(a), v.line_of(z.saturating_sub(1).max(a)))
            }
            Extent::Lines(a, z) => (*a, *z),
            Extent::Block { first, last, .. } => (*first, *last),
        }
    }

    fn register(&self, b: &Buffer) -> Register {
        let v = View::new(b);
        let mut text = self.ranges(b).into_iter().map(|r| v.slice(r)).collect::<Vec<_>>().join("\n");
        let kind = match self {
            Extent::Chars(_) => Kind::Chars,
            Extent::Block { .. } => Kind::Block,
            Extent::Lines(..) => {
                if !text.ends_with('\n') {
                    text.push('\n');
                }
                Kind::Lines
            }
        };
        Register { text, kind }
    }
}

fn unit(b: &Buffer) -> String {
    b.indent_unit.clone()
}

/// The columns an indentation takes.
fn width_of(ws: &str) -> usize {
    ws.chars().fold(0, |c, ch| if ch == '\t' { c + crate::view::TAB - c % crate::view::TAB } else { c + 1 })
}

/// An indentation of `cols` columns, in the file's own characters.
fn indentation(cols: usize, unit: &str) -> String {
    if unit.starts_with('\t') {
        let tab = crate::view::TAB;
        "\t".repeat(cols / tab) + &" ".repeat(cols % tab)
    } else {
        " ".repeat(cols)
    }
}

fn change_case(op: Op, s: &str) -> String {
    s.chars()
        .flat_map(|c| {
            let up = match op {
                Op::Upper => true,
                Op::Lower => false,
                _ => c.is_lowercase(),
            };
            if up { c.to_uppercase().collect::<Vec<_>>() } else { c.to_lowercase().collect() }
        })
        .collect()
}

/// The text before and after what is surrounded. An opening bracket has a space inside.
fn wrap_ends(w: &Wrap) -> (String, String) {
    match w {
        Wrap::Tag(t) => {
            let name: String = t.chars().take_while(|c| !c.is_whitespace() && *c != '/').collect();
            (format!("<{t}>"), format!("</{name}>"))
        }
        Wrap::Char(c) => match c {
            '(' => ("( ".into(), " )".into()),
            '[' => ("[ ".into(), " ]".into()),
            '{' => ("{ ".into(), " }".into()),
            ')' => ("(".into(), ")".into()),
            ']' => ("[".into(), "]".into()),
            '}' => ("{".into(), "}".into()),
            '>' => ("<".into(), ">".into()),
            c => (c.to_string(), c.to_string()),
        },
    }
}

impl Vim {
    /// What is selected in visual mode.
    pub(crate) fn extent(&self, host: &dyn Host) -> Extent {
        let v = View::new(host.buffer());
        let (a, z) = (self.anchor.min(self.cur), self.anchor.max(self.cur));
        match self.mode {
            Mode::VisualLine => Extent::Lines(host.fold(v.line_of(a)).0, host.fold(v.line_of(z)).1.min(v.last_line())),
            Mode::VisualBlock => {
                let (x, y) = (v.columns(a), v.columns(z));
                let mut cols = x.start.min(y.start)..x.end.max(y.end);
                if let Some(w) = self.width {
                    cols = x.start..x.start + w;
                }
                Extent::Block { first: v.line_of(a), last: v.line_of(z), cols, to_end: self.goal == Some(Goal::End) }
            }
            _ => {
                let sels = &host.buffer().selections;
                // Several selections of the IDE's own.
                if sels.len() > 1 && *sels == self.shown && sels.iter().all(|s| !s.is_empty()) {
                    return Extent::Chars(sels.iter().map(|s| s.range()).collect());
                }
                Extent::one(a..v.next(z).min(v.len_chars()))
            }
        }
    }

    fn edit(&self, edits: Vec<(Range<usize>, String)>, host: &mut dyn Host, shared: &mut Shared) -> Done {
        if !host.editable() {
            shared.tell(Notice::ReadOnly);
            return Err(Fail);
        }
        if edits.iter().any(|(r, s)| !r.is_empty() || !s.is_empty()) {
            host.buffer_mut().replace_ranges(edits);
        }
        Ok(())
    }

    fn mark_change(&mut self, start: usize, end: usize) {
        self.marks.insert('[', start);
        self.marks.insert(']', end);
    }

    fn store(&self, ext: &Extent, taken: Taken, host: &mut dyn Host, shared: &mut Shared) {
        let reg = ext.register(host.buffer());
        if let Some(clip) = shared.registers.store(reg, taken) {
            host.set_clipboard(clip);
        }
    }

    /// An operator with its motion or text object.
    pub(crate) fn operate_over(&mut self, op: Op, target: &Target, wrap: Option<&Wrap>, cmd: &Command, host: &mut dyn Host, shared: &mut Shared) -> Done {
        let count = cmd.count.unwrap_or(1).max(1);
        let from = self.cur;
        let mut caret = from;
        let mut big = false;
        let ext = match target {
            Target::Lines => {
                let first = View::new(host.buffer()).line_of(from);
                let last = host.shown_line(first, count as isize - 1);
                // `yss`: the text of the line without its indentation.
                if op == Op::Surround {
                    let v = View::new(host.buffer());
                    Extent::one(v.first_nonblank(first)..v.eol(last.min(v.last_line())))
                } else {
                    self.whole_folds(first, last, host)
                }
            }
            Target::Object { object, around } => {
                let f = self.object(object, *around, None, count, host, shared)?;
                caret = f.range.start;
                let v = View::new(host.buffer());
                if f.line {
                    // `ci{`, `cif`: the lines go, one stays to type in.
                    Extent::Lines(v.line_of(f.range.start), v.line_of(f.range.end.saturating_sub(1).max(f.range.start)))
                } else {
                    Extent::one(f.range)
                }
            }
            Target::Motion(m) | Target::Forced(_, m) => {
                let on_word = matches!(m, Motion::Word { .. }) && op == Op::Change && !View::new(host.buffer()).ch(from).is_whitespace();
                let nothing = op == Op::Change && *m == Motion::Right && {
                    let v = View::new(host.buffer());
                    v.is_empty_line(v.line_of(from))
                };
                let land = if nothing {
                    // `s` on an empty line still starts insert mode.
                    crate::go::Land { pos: from, span: Span::Exclusive, goal: None }
                } else if on_word {
                    // `cw` changes to the end of the word and leaves the blanks (`:help cw`).
                    let Motion::Word { big } = m else { return Err(Fail) };
                    let v = View::new(host.buffer());
                    let end = (0..count).fold(from, |p, i| crate::motion::word_end(&v, p, *big, i == 0));
                    crate::go::Land { pos: end, span: Span::Inclusive, goal: None }
                } else {
                    let keep = self.goal;
                    let land = self.go(m, cmd.count, Some(op), host, shared)?;
                    self.goal = keep;
                    land
                };
                big = m.is_big();
                let v = View::new(host.buffer());
                if let Op::Replace(_) = op {
                    // `5rx` needs five characters.
                    let have = (from..v.eol(v.line_of(from))).filter(|p| !crate::view::is_mark(v.ch(*p))).count();
                    if have < count {
                        return Err(Fail);
                    }
                }
                caret = from.min(land.pos);
                self.moved_over(from, &land, target, host)
            }
        };
        self.apply(op, ext, wrap, Taken { register: cmd.register, delete: op != Op::Yank, big }, caret, 1, host, shared)?;
        if matches!(op, Op::Replace(c) if c != '\n') {
            // `3rx` leaves the caret on the last of them.
            self.cur = from + count - 1;
        }
        Ok(())
    }

    /// Whole lines with those that closed folds hide behind them.
    fn whole_folds(&self, first: usize, last: usize, host: &dyn Host) -> Extent {
        let end = View::new(host.buffer()).last_line();
        Extent::Lines(host.fold(first).0, host.fold(last.min(end)).1.min(end))
    }

    /// The text between the caret and where a motion went (`:help exclusive-linewise`).
    fn moved_over(&self, from: usize, land: &crate::go::Land, target: &Target, host: &dyn Host) -> Extent {
        use crate::command::Force;
        let v = View::new(host.buffer());
        let (a, z) = (from.min(land.pos), from.max(land.pos));
        let (first, last) = (v.line_of(a), v.line_of(z));
        let mut span = land.span;
        if let Target::Forced(f, _) = target {
            match f {
                Force::Block => {
                    let (x, y) = (v.columns(a), v.columns(z));
                    return Extent::Block { first, last, cols: x.start.min(y.start)..x.end.max(y.end), to_end: false };
                }
                Force::Lines => span = Span::Line,
                // `v` turns an exclusive motion into an inclusive one and back.
                Force::Chars if span == Span::Exclusive => span = Span::Inclusive,
                Force::Chars => span = Span::Exclusive,
            }
        }
        match span {
            Span::Line => self.whole_folds(first, last, host),
            Span::Inclusive => Extent::one(a..v.next(z).min(v.eol(last)).max(a)),
            Span::Exclusive => {
                let ends_line = matches!(target, Target::Motion(Motion::LineEnd));
                if last > first && z == v.start(last) && !ends_line && matches!(target, Target::Motion(_)) {
                    if a <= v.first_nonblank(first) {
                        return self.whole_folds(first, last - 1, host);
                    }
                    return Extent::one(a..v.eol(last - 1));
                }
                Extent::one(a..z)
            }
        }
    }

    /// An operator on the selection.
    pub(crate) fn operate_selection(&mut self, op: Op, lines: bool, wrap: Option<&Wrap>, cmd: &Command, host: &mut dyn Host, shared: &mut Shared) -> Done {
        let mut ext = self.extent(host);
        let v = View::new(host.buffer());
        let block_end = lines && self.mode == Mode::VisualBlock && matches!(op, Op::Delete | Op::Change);
        if block_end {
            // `D` and `C` with a block: to the ends of its lines.
            if let Extent::Block { to_end, .. } = &mut ext {
                *to_end = true;
            }
        } else if lines {
            let (a, z) = ext.lines(&v);
            ext = Extent::Lines(a, z);
        }
        let caret = match &ext {
            Extent::Block { first, cols, .. } => v.at_column(*first, cols.start).unwrap_or(v.last_on(*first)),
            Extent::Lines(a, _) => v.start(*a),
            Extent::Chars(r) => r[0].start,
        };
        self.settle(caret);
        let count = cmd.count.unwrap_or(1).max(1);
        self.apply(op, ext, wrap, Taken { register: cmd.register, delete: op != Op::Yank, big: false }, caret, count, host, shared)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn apply(&mut self, op: Op, ext: Extent, wrap: Option<&Wrap>, taken: Taken, caret: usize, times: usize, host: &mut dyn Host, shared: &mut Shared) -> Done {
        let ranges = ext.ranges(host.buffer());
        let (first, last) = ext.lines(&View::new(host.buffer()));
        let start = ranges[0].start;
        if !matches!(op, Op::Yank) && !host.editable() {
            shared.tell(Notice::ReadOnly);
            return Err(Fail);
        }
        match op {
            Op::Yank => {
                self.mark_change(start, ranges[ranges.len() - 1].end.saturating_sub(1).max(start));
                self.store(&ext, taken, host, shared);
                self.settle(caret);
                if last > first + 1 && shared.playing.is_empty() {
                    shared.tell(Notice::Lines { deleted: false, count: last - first + 1 });
                }
                Ok(())
            }
            Op::Delete => {
                if ranges.iter().all(|r| r.is_empty()) && !matches!(ext, Extent::Lines(..)) {
                    return if matches!(ext, Extent::Block { .. }) { Ok(()) } else { Err(Fail) };
                }
                self.store(&ext, taken, host, shared);
                if matches!(ext, Extent::Lines(..)) {
                    self.delete_lines(first, last, host, shared)?;
                    if last > first + 1 && shared.playing.is_empty() {
                        shared.tell(Notice::Lines { deleted: true, count: last - first + 1 });
                    }
                    return Ok(());
                }
                self.edit(ranges.into_iter().map(|r| (r, String::new())).collect(), host, shared)?;
                self.mark_change(start, start);
                self.settle(start);
                Ok(())
            }
            Op::Change => self.change(ext, ranges, taken, host, shared),
            Op::Indent | Op::Dedent => {
                self.shift(first, last, times, op == Op::Indent, host, shared)?;
                self.go_to_line(first, host);
                Ok(())
            }
            Op::Reindent => {
                self.reindent(first, last, host, shared)?;
                self.go_to_line(first, host);
                Ok(())
            }
            Op::ToggleCase | Op::Lower | Op::Upper => {
                let v = View::new(host.buffer());
                let edits: Vec<_> = ranges
                    .into_iter()
                    .filter_map(|r| {
                        let old = v.slice(r.clone());
                        let new = change_case(op, &old);
                        (new != old).then_some((r, new))
                    })
                    .collect();
                self.edit(edits, host, shared)?;
                self.settle(caret);
                Ok(())
            }
            Op::Replace(c) => self.replace_with(c, ranges, host, shared),
            Op::Comment => {
                host.toggle_comment(first, last);
                let v = View::new(host.buffer());
                let line = v.line_of(caret);
                self.settle(if matches!(ext, Extent::Lines(..)) { v.first_nonblank(first.min(line)) } else { caret });
                Ok(())
            }
            Op::Surround => self.surround(ext, ranges, wrap.ok_or(Fail)?, host, shared),
            Op::Join { spaces } => self.join(first, last.max(first + 1), spaces, host, shared),
            Op::Format => self.format(first, last, host, shared),
        }
    }

    fn go_to_line(&mut self, line: usize, host: &dyn Host) {
        let v = View::new(host.buffer());
        self.settle(v.first_nonblank(line.min(v.last_line())));
    }

    fn delete_lines(&mut self, first: usize, last: usize, host: &mut dyn Host, shared: &mut Shared) -> Done {
        let v = View::new(host.buffer());
        let mut r = v.start(first)..v.whole(last).end;
        // The last line of a text without a final newline takes the break before it along.
        if r.end == v.len_chars() && first > 0 && (r.is_empty() || v.ch(r.end - 1) != '\n') {
            r.start -= 1;
        }
        self.edit(vec![(r, String::new())], host, shared)?;
        self.go_to_line(first, host);
        self.mark_change(self.cur, self.cur);
        Ok(())
    }

    fn change(&mut self, ext: Extent, ranges: Vec<Range<usize>>, taken: Taken, host: &mut dyn Host, shared: &mut Shared) -> Done {
        self.store(&ext, taken, host, shared);
        let start = ranges[0].start;
        match ext {
            Extent::Lines(first, last) => {
                let v = View::new(host.buffer());
                let indent = v.indent(first);
                let at = start + indent.chars().count();
                self.edit(vec![(at..v.eol(last), String::new())], host, shared)?;
                self.begin_indented(at, 1, host);
                Ok(())
            }
            Extent::Chars(_) => {
                // The carets of several selections all type.
                self.edit(ranges.iter().map(|r| (r.clone(), String::new())).collect(), host, shared)?;
                let mut gone = 0;
                let carets = ranges
                    .iter()
                    .map(|r| {
                        let at = r.start - gone;
                        gone += r.len();
                        text::Selection::caret(at)
                    })
                    .collect();
                host.buffer_mut().set_selections(carets);
                self.begin(1, host);
                Ok(())
            }
            Extent::Block { first, last, cols, .. } => {
                let v = View::new(host.buffer());
                let long: Vec<usize> = (first..=last).filter(|&l| v.line_width(l) > cols.start).collect();
                self.edit(ranges.into_iter().map(|r| (r, String::new())).collect(), host, shared)?;
                let v = View::new(host.buffer());
                let carets = long.into_iter().map(|l| v.at_column(l, cols.start).unwrap_or(v.eol(l))).collect();
                self.begin_block(carets, host)
            }
        }
    }

    pub(crate) fn shift(&mut self, first: usize, last: usize, times: usize, right: bool, host: &mut dyn Host, shared: &mut Shared) -> Done {
        let b = host.buffer();
        let (v, unit) = (View::new(b), unit(b));
        let step = width_of(&unit).max(1) * times;
        let edits = (first..=last)
            .filter(|&l| !v.is_blank(l) || (!right && !v.is_empty_line(l)))
            .map(|l| {
                let s = v.start(l);
                let ws = v.indent(l);
                let cols = width_of(&ws);
                let new = if right { cols + step } else { cols.saturating_sub(step) };
                (s..s + ws.chars().count(), indentation(new, &unit))
            })
            .collect();
        self.edit(edits, host, shared)
    }

    /// `=`: the lines move as one block to where the line before them puts it. In languages
    /// with braces every line goes to its own depth.
    fn reindent(&mut self, first: usize, last: usize, host: &mut dyn Host, shared: &mut Shared) -> Done {
        let b = host.buffer();
        let (v, unit) = (View::new(b), unit(b));
        let step = width_of(&unit).max(1);
        let braces = b.line_comment.as_deref() == Some("//");
        let before = (0..first).rev().find(|&l| !v.is_blank(l));
        let opens = |l: usize| {
            let t = v.line(l);
            let t = t.trim_end();
            t.ends_with(['(', '[', '{']) || (!braces && t.ends_with(':'))
        };
        let width = |l: usize| width_of(&v.indent(l));
        // Where a line belongs after the line `l`, itself `cols` deep.
        let after = |l: usize, cols: usize| if opens(l) { cols + step } else { cols };
        let Some(top) = (first..=last).find(|&l| !v.is_blank(l)) else { return Ok(()) };
        let mut edits = Vec::new();
        let mut put = |l: usize, cols: usize| {
            let s = v.start(l);
            let ws = v.indent(l);
            let new = indentation(cols, &unit);
            if new != ws {
                edits.push((s..s + ws.chars().count(), new));
            }
        };
        if braces {
            let (mut prev, mut cols) = (before, before.map_or(0, width));
            for l in (first..=last).filter(|&l| !v.is_blank(l)) {
                let mut to = prev.map_or(0, |p| after(p, cols));
                if v.line(l).trim_start().starts_with([')', ']', '}']) {
                    to = to.saturating_sub(step);
                }
                put(l, to);
                (prev, cols) = (Some(l), to);
            }
        } else {
            let now = width(top);
            let to = match before {
                None => 0,
                Some(p) if opens(p) => width(p) + step,
                // Any block that is open at the line before is a right place; else its own.
                Some(p) => {
                    let mut level = width(p);
                    let mut fits = now == level;
                    for l in (0..p).rev().filter(|&l| !v.is_blank(l)) {
                        if fits || level == 0 {
                            break;
                        }
                        if width(l) < level {
                            level = width(l);
                            fits = now == level;
                        }
                    }
                    if fits {
                        now
                    } else {
                        width(p)
                    }
                }
            };
            for l in (first..=last).filter(|&l| !v.is_blank(l)) {
                put(l, (width(l) + to).saturating_sub(now));
            }
        }
        self.edit(edits, host, shared)
    }

    fn replace_with(&mut self, c: char, ranges: Vec<Range<usize>>, host: &mut dyn Host, shared: &mut Shared) -> Done {
        let v = View::new(host.buffer());
        let start = ranges[0].start;
        if c == '\n' {
            // `r<Enter>` breaks the line, once for all the characters.
            let line = v.line_of(start);
            let edit = (start..ranges[ranges.len() - 1].end, format!("\n{}", v.indent(line)));
            self.edit(vec![edit], host, shared)?;
            self.go_to_line(line + 1, host);
            return Ok(());
        }
        let edits: Vec<_> = ranges
            .iter()
            .map(|r| {
                let new = v.slice(r.clone()).chars().filter(|x| !crate::view::is_mark(*x)).map(|x| if x == '\n' { x } else { c }).collect::<String>();
                (r.clone(), new)
            })
            .collect();
        self.edit(edits, host, shared)?;
        self.settle(start);
        Ok(())
    }

    pub(crate) fn join(&mut self, first: usize, last: usize, spaces: bool, host: &mut dyn Host, shared: &mut Shared) -> Done {
        let v = View::new(host.buffer());
        let last = last.min(v.last_line());
        if last <= first {
            return Err(Fail);
        }
        let mut edits = Vec::new();
        let mut grown = 0isize;
        let mut caret = self.cur;
        // What the joined line ends with so far.
        let mut end = (v.eol(first) > v.start(first)).then(|| v.ch(v.eol(first) - 1));
        for l in first..last {
            let (eol, e) = (v.eol(l), v.eol(l + 1));
            let mut to = v.start(l + 1);
            if spaces {
                while to < e && matches!(v.ch(to), ' ' | '\t') {
                    to += 1;
                }
            }
            let next = (to < e).then(|| v.ch(to));
            let space = spaces && end.is_some_and(|c| c != ' ' && c != '\t') && next.is_some_and(|c| c != ')');
            caret = eol.saturating_add_signed(grown);
            edits.push((eol..to, if space { " ".to_string() } else { String::new() }));
            grown += isize::from(space) - (to - eol) as isize;
            if to < e {
                end = Some(v.ch(e - 1));
            }
        }
        self.edit(edits, host, shared)?;
        self.settle(caret);
        Ok(())
    }

    /// `gq`: the words of each paragraph in lines up to the right margin. A comment's mark
    /// stays before every line.
    fn format(&mut self, first: usize, last: usize, host: &mut dyn Host, shared: &mut Shared) -> Done {
        let width = host.text_width().unwrap_or(79);
        let b = host.buffer();
        let v = View::new(b);
        let mark = b.line_comment.clone();
        // The indentation with the comment mark, and the text after them.
        let split = |l: usize| {
            let line = v.line(l);
            let ws = v.indent(l);
            let rest = &line[ws.len()..];
            match mark.as_deref().filter(|m| rest.starts_with(m)) {
                Some(m) => (format!("{ws}{m} "), rest[m.len()..].to_string()),
                None => (ws, rest.to_string()),
            }
        };
        let mut out: Vec<String> = Vec::new();
        // The paragraph's prefix, and the columns of the line that is being filled.
        let mut open: Option<(String, usize)> = None;
        for l in first..=last {
            let (prefix, rest) = split(l);
            if rest.trim().is_empty() {
                out.push(prefix.trim_end().to_string());
                open = None;
                continue;
            }
            if open.as_ref().is_none_or(|(p, _)| p.trim() != prefix.trim()) {
                out.push(prefix.clone());
                open = Some((prefix.clone(), 0));
            }
            let (prefix, cols) = open.get_or_insert((prefix, 0));
            for w in rest.split_whitespace() {
                let n = w.chars().count();
                let line = out.last_mut().ok_or(Fail)?;
                if *cols > 0 && width_of(prefix) + *cols + 1 + n > width {
                    out.push(format!("{prefix}{w}"));
                    *cols = n;
                } else {
                    if *cols > 0 {
                        line.push(' ');
                        *cols += 1;
                    }
                    line.push_str(w);
                    *cols += n;
                }
            }
        }
        let r = v.start(first)..v.eol(last);
        let new = out.join("\n");
        if v.slice(r.clone()) != new {
            self.edit(vec![(r, new)], host, shared)?;
        }
        self.go_to_line(first + out.len() - 1, host);
        Ok(())
    }

    /// `~`.
    pub(crate) fn toggle_chars(&mut self, count: usize, host: &mut dyn Host, shared: &mut Shared) -> Done {
        let v = View::new(host.buffer());
        let e = v.eol(v.line_of(self.cur));
        let end = (0..count).fold(self.cur, |p, _| if p < e { v.next(p).min(e) } else { p });
        if end == self.cur {
            return Err(Fail);
        }
        let new = change_case(Op::ToggleCase, &v.slice(self.cur..end));
        let to = self.cur + new.chars().count();
        self.edit(vec![(self.cur..end, new)], host, shared)?;
        self.settle(to);
        Ok(())
    }

    fn surround(&mut self, ext: Extent, ranges: Vec<Range<usize>>, w: &Wrap, host: &mut dyn Host, shared: &mut Shared) -> Done {
        let b = host.buffer();
        let v = View::new(b);
        let start = ranges[0].start;
        let (open, close) = wrap_ends(w);
        let edits = if let Extent::Lines(first, last) = ext {
            // Whole lines: the ends get lines of their own, what is between goes one step in.
            let (ws, unit) = (v.indent(first), unit(b));
            let mut edits = vec![(start..start, format!("{ws}{}\n", open.trim()))];
            edits.extend((first..=last).filter(|&l| !v.is_blank(l)).map(|l| (v.start(l)..v.start(l), unit.clone())));
            edits.push((v.eol(last)..v.eol(last), format!("\n{ws}{}", close.trim())));
            edits
        } else {
            ranges
                .iter()
                .flat_map(|r| {
                    let mut e = r.end;
                    // `ysaw"`: the blanks after a word stay outside.
                    while matches!(ext, Extent::Chars(_)) && e > r.start + 1 && matches!(v.ch(e - 1), ' ' | '\t' | '\n') {
                        e -= 1;
                    }
                    [(r.start..r.start, open.clone()), (e..e, close.clone())]
                })
                .collect()
        };
        self.edit(edits, host, shared)?;
        self.settle(start);
        Ok(())
    }

    /// `ds`, `cs`: the ends of the pair around the caret go or become others.
    pub(crate) fn change_surround(&mut self, from: &Wrap, to: Option<&Wrap>, host: &mut dyn Host, shared: &mut Shared) -> Done {
        let v = View::new(host.buffer());
        let here = self.cur..self.cur;
        let (whole, mut inner, trim) = match from {
            Wrap::Tag(_) => {
                let whole = object::tag(&v, here.clone(), true, 1).ok_or(Fail)?.range;
                (whole, object::tag(&v, here, false, 1).ok_or(Fail)?.range, false)
            }
            Wrap::Char(c) => match c {
                '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' => {
                    let (o, trim) = match c {
                        ')' => ('(', false),
                        ']' => ('[', false),
                        '}' => ('{', false),
                        '>' => ('<', false),
                        c => (*c, true),
                    };
                    let whole = object::bracket(&v, here, o, true, 1).ok_or(Fail)?.range;
                    (whole.clone(), whole.start + 1..whole.end - 1, trim)
                }
                c => {
                    let inner = object::quote(&v, self.cur, *c, false).ok_or(Fail)?.range;
                    (inner.start - 1..inner.end + 1, inner, false)
                }
            },
        };
        if trim {
            // An opening bracket names the pair with the blanks inside it.
            while inner.start < inner.end && matches!(v.ch(inner.start), ' ' | '\t') {
                inner.start += 1;
            }
            while inner.end > inner.start && matches!(v.ch(inner.end - 1), ' ' | '\t') {
                inner.end -= 1;
            }
        }
        let (open, close) = to.map(wrap_ends).unwrap_or_default();
        self.edit(vec![(whole.start..inner.start, open), (inner.end..whole.end, close)], host, shared)?;
        self.settle(whole.start);
        Ok(())
    }

    fn register(&self, name: Option<char>, host: &mut dyn Host, shared: &mut Shared) -> Result<Register, Fail> {
        let reg = if shared.registers.is_clipboard(name) {
            host.clipboard().filter(|t| !t.is_empty()).map(|t| shared.registers.clipboard_register(t))
        } else {
            shared.registers.get(name).cloned()
        };
        reg.ok_or_else(|| {
            shared.tell(Notice::EmptyRegister(name.unwrap_or('"')));
            Fail
        })
    }

    /// `p`, `P`, `gp`, `gP`.
    pub(crate) fn put(&mut self, before: bool, after_text: bool, cmd: &Command, host: &mut dyn Host, shared: &mut Shared) -> Done {
        let reg = self.register(cmd.register, host, shared)?;
        let count = cmd.count.unwrap_or(1).max(1);
        let line = View::new(host.buffer()).line_of(self.cur);
        let (first, last) = host.fold(line);
        let v = View::new(host.buffer());
        match reg.kind {
            Kind::Chars => {
                let at = if before || v.is_empty_line(line) { self.cur } else { v.next(self.cur).min(v.eol(line)) };
                self.put_chars(at, &reg.text.repeat(count), after_text, host, shared)
            }
            Kind::Lines => self.put_lines(if before { first } else { last.min(v.last_line()) + 1 }, &reg.text.repeat(count), after_text, host, shared),
            Kind::Block => {
                let cols = v.columns(self.cur);
                let col = if before || v.is_empty_line(line) { cols.start } else { cols.end };
                self.put_block(line, col, &reg.text, count, after_text, host, shared)
            }
        }
    }

    fn put_chars(&mut self, at: usize, text: &str, after_text: bool, host: &mut dyn Host, shared: &mut Shared) -> Done {
        let n = text.chars().count();
        self.edit(vec![(at..at, text.to_string())], host, shared)?;
        self.mark_change(at, at + n - 1);
        // Text of several lines leaves the caret at its start.
        self.settle(if after_text { at + n } else if text.contains('\n') { at } else { at + n - 1 });
        Ok(())
    }

    /// Whole lines before `line`, which may be the one after the last.
    pub(crate) fn put_lines(&mut self, line: usize, text: &str, after_text: bool, host: &mut dyn Host, shared: &mut Shared) -> Done {
        let v = View::new(host.buffer());
        let count = text.matches('\n').count();
        let at = if line > v.last_line() { v.whole(v.last_line()).end } else { v.start(line) };
        let text = if at == v.len_chars() && at > 0 && v.ch(at - 1) != '\n' || (line > v.last_line() && at == 0) {
            format!("\n{}", text.strip_suffix('\n').unwrap_or(text))
        } else {
            text.to_string()
        };
        self.edit(vec![(at..at, text)], host, shared)?;
        let v = View::new(host.buffer());
        let start = v.start(line.min(v.last_line()));
        self.mark_change(start, v.last_on((line + count - 1).min(v.last_line())));
        self.settle(if after_text { v.start((line + count).min(v.last_line())) } else { v.first_nonblank(line.min(v.last_line())) });
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn put_block(&mut self, line: usize, col: usize, text: &str, count: usize, after_text: bool, host: &mut dyn Host, shared: &mut Shared) -> Done {
        let v = View::new(host.buffer());
        let rows: Vec<&str> = text.split('\n').collect();
        let wide = rows.iter().map(|r| r.chars().count()).max().unwrap_or(0);
        let mut edits = Vec::new();
        let mut below = String::new();
        let mut end = 0;
        for (i, row) in rows.iter().enumerate() {
            let gap = " ".repeat(wide - row.chars().count());
            let l = line + i;
            if l > v.last_line() {
                below.push('\n');
                below.push_str(&" ".repeat(col));
                below.push_str(&format!("{row}{gap}").repeat(count));
                continue;
            }
            let (pad, at) = match v.at_column(l, col) {
                Some(p) => (0, p),
                None => (col - v.line_width(l), v.eol(l)),
            };
            // Nothing after the block in the line: no blanks at its end.
            let full = format!("{row}{gap}").repeat(count - 1) + row + if at < v.eol(l) { &gap } else { "" };
            if i == 0 {
                end = at + pad + full.chars().count();
            }
            edits.push((at..at, " ".repeat(pad) + &full));
        }
        if !below.is_empty() {
            let e = v.end();
            match edits.last_mut().filter(|(r, _)| r.start == e) {
                Some((_, s)) => s.push_str(&below),
                None => edits.push((e..e, below)),
            }
        }
        let start = v.at_column(line, col).unwrap_or(v.eol(line) + col.saturating_sub(v.line_width(line)));
        self.edit(edits, host, shared)?;
        self.mark_change(start, end.saturating_sub(1).max(start));
        self.settle(if after_text { end } else { start });
        Ok(())
    }

    /// `p` over a selection: it goes to the unnamed register, with `P` it does not.
    pub(crate) fn put_over(&mut self, before: bool, after_text: bool, cmd: &Command, host: &mut dyn Host, shared: &mut Shared) -> Done {
        let reg = self.register(cmd.register, host, shared)?;
        let ext = self.extent(host);
        let count = cmd.count.unwrap_or(1).max(1);
        let text = reg.text.repeat(count);
        if !host.editable() {
            shared.tell(Notice::ReadOnly);
            return Err(Fail);
        }
        if !before {
            self.store(&ext, Taken { register: None, delete: true, big: false }, host, shared);
        }
        let ranges = ext.ranges(host.buffer());
        let start = ranges[0].start;
        match (&ext, reg.kind) {
            (Extent::Lines(first, last), kind) => {
                let (first, last) = (*first, *last);
                let v = View::new(host.buffer());
                let body = if kind == Kind::Lines { text.strip_suffix('\n').unwrap_or(&text) } else { &text };
                let n = body.matches('\n').count() + 1;
                self.edit(vec![(v.start(first)..v.eol(last), body.to_string())], host, shared)?;
                let v = View::new(host.buffer());
                self.mark_change(v.start(first), v.last_on((first + n - 1).min(v.last_line())));
                self.settle(if after_text { v.start((first + n).min(v.last_line())) } else { v.first_nonblank(first) });
                Ok(())
            }
            (Extent::Chars(_), Kind::Lines) => {
                let line = View::new(host.buffer()).line_of(start);
                self.edit(ranges.into_iter().map(|r| (r, format!("\n{text}"))).collect(), host, shared)?;
                self.go_to_line(line + 1, host);
                Ok(())
            }
            (Extent::Chars(_), _) => {
                let n = text.chars().count();
                self.edit(ranges.into_iter().map(|r| (r, text.clone())).collect(), host, shared)?;
                self.mark_change(start, start + n - 1);
                self.settle(if after_text { start + n } else if text.contains('\n') { start } else { start + n - 1 });
                Ok(())
            }
            (Extent::Block { first, last, cols, .. }, kind) => {
                let (first, last, col) = (*first, *last, cols.start);
                // One line of text goes into every line of the block.
                let each = kind == Kind::Chars && !text.contains('\n');
                self.edit(ranges.into_iter().map(|r| (r, if each { text.clone() } else { String::new() })).collect(), host, shared)?;
                match kind {
                    Kind::Lines => self.put_lines(last + 1, &text, after_text, host, shared),
                    Kind::Block => self.put_block(first, col, &reg.text, count, after_text, host, shared),
                    Kind::Chars if each => {
                        self.settle(start);
                        Ok(())
                    }
                    Kind::Chars => self.put_chars(start, &text, after_text, host, shared),
                }
            }
        }
    }

    /// Ctrl+A, Ctrl+X: the number at or after the caret; with a selection the first number of
    /// each line, by one more from line to line when `progressive`.
    pub(crate) fn add(&mut self, up: bool, progressive: bool, count: usize, host: &mut dyn Host, shared: &mut Shared) -> Done {
        let by = if up { count as i128 } else { -(count as i128) };
        if !self.mode.is_visual() {
            let v = View::new(host.buffer());
            let line = v.line_of(self.cur);
            let (r, new) = number_at(&v, v.start(line), self.cur, v.eol(line), by).ok_or(Fail)?;
            let end = r.start + new.chars().count() - 1;
            self.edit(vec![(r, new)], host, shared)?;
            self.settle(end);
            return Ok(());
        }
        let ext = self.extent(host);
        let v = View::new(host.buffer());
        let mut parts = ext.ranges(host.buffer());
        if !matches!(ext, Extent::Block { .. }) {
            parts = parts
                .into_iter()
                .flat_map(|r| {
                    let (a, z) = (v.line_of(r.start), v.line_of(r.end.saturating_sub(1).max(r.start)));
                    (a..=z).map(move |l| r.start.max(v.start(l))..r.end.min(v.eol(l)).max(r.start.max(v.start(l))))
                })
                .collect();
        }
        let start = parts.first().map_or(self.cur, |r| r.start);
        let mut n = 0;
        let edits = parts
            .into_iter()
            .filter_map(|r| {
                let e = number_at(&v, r.start, r.start, r.end, if progressive { by * (n + 1) } else { by })?;
                n += 1;
                Some(e)
            })
            .collect();
        self.edit(edits, host, shared)?;
        self.settle(start);
        Ok(())
    }

    /// A text object in visual mode: it becomes the selection, or the selection grows by it.
    pub(crate) fn select_object(&mut self, o: &Object, around: bool, count: usize, host: &mut dyn Host, shared: &mut Shared) -> Done {
        let visual = self.mode.is_visual();
        let v = View::new(host.buffer());
        let grown = visual && self.anchor != self.cur;
        let backward = grown && self.cur < self.anchor;
        // Objects that follow each other in the text continue the selection at its end.
        let series = matches!(o, Object::Word { .. } | Object::Sentence | Object::Paragraph | Object::Argument);
        if backward && series {
            let at = v.prev(self.cur);
            if at == self.cur {
                return Err(Fail);
            }
            let f = self.object(o, around, Some(at..at), 1, host, shared)?;
            self.cur = f.range.start;
            return Ok(());
        }
        let sel = if !grown {
            None
        } else if series {
            let at = if *o == Object::Paragraph { v.whole(v.line_of(self.cur)).end } else { v.next(self.cur) };
            if at >= v.len_chars() {
                return Err(Fail);
            }
            Some(at..at)
        } else {
            let (a, z) = (self.anchor.min(self.cur), self.anchor.max(self.cur));
            Some(a..v.next(z))
        };
        let f = self.object(o, around, sel, count, host, shared)?;
        let v = View::new(host.buffer());
        if !(grown && series) {
            self.anchor = f.range.start;
        }
        self.cur = v.prev(f.range.end.max(f.range.start + 1)).max(self.anchor);
        self.goal = None;
        self.others.clear();
        // The lines of a paragraph are lines; those in brackets are characters to go on from.
        if f.line && matches!(o, Object::Paragraph | Object::Definition { .. }) {
            self.mode = Mode::VisualLine;
        } else if !visual || self.mode == Mode::VisualLine {
            self.mode = Mode::Visual;
        }
        Ok(())
    }
}

/// The number that touches or follows `from` in `start..end`, changed by `by`.
fn number_at(v: &View, start: usize, from: usize, end: usize, by: i128) -> Option<(Range<usize>, String)> {
    let line: Vec<char> = v.rope.slice(start..end).chars().collect();
    let from = from - start;
    let digits = |i: usize, radix: u32| line[i..].iter().take_while(|c| c.is_digit(radix)).count();
    let mut i = 0;
    while i < line.len() {
        if !line[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let prefix = |a: char, b: char, radix: u32| line[i] == '0' && line.get(i + 1).is_some_and(|c| *c == a || *c == b) && line.get(i + 2).is_some_and(|c| c.is_digit(radix));
        let radix = if prefix('x', 'X', 16) {
            16
        } else if prefix('b', 'B', 2) {
            2
        } else {
            10
        };
        let body = if radix == 10 { i } else { i + 2 };
        let n = digits(body, radix);
        let stop = body + n;
        if stop <= from {
            i = stop;
            continue;
        }
        let text: String = line[body..stop].iter().collect();
        let value = i128::from_str_radix(&text, radix).ok()?;
        if radix != 10 {
            // Without a sign they go around at 64 bits, as Vim's do.
            let new = value.wrapping_add(by).rem_euclid(1 << 64);
            let new = match radix {
                16 if text.contains(|c: char| c.is_ascii_uppercase()) => format!("{new:0n$X}"),
                16 => format!("{new:0n$x}"),
                _ => format!("{new:0n$b}"),
            };
            return Some((start + body..start + stop, new));
        }
        let minus = i > 0 && line[i - 1] == '-';
        let new = if minus { -value } else { value } + by;
        // Leading zeros keep the number's length.
        let width = if text.starts_with('0') && n > 1 { n } else { 0 };
        let new = format!("{}{:0width$}", if new < 0 { "-" } else { "" }, new.unsigned_abs());
        return Some((start + i - usize::from(minus)..start + stop, new));
    }
    None
}
