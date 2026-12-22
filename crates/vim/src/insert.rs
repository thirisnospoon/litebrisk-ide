//! Insert and replace mode. The editor does the typing; a [`Session`] follows what became of
//! the text around the caret, so that `.` and macros repeat the result.

use crate::command::{Act, At, Command, Op, What};
use crate::key::Key;
use crate::register::Step;
use crate::{Done, Fail, Goal, Host, Mode, Shared, View, Vim};
use std::ops::Range;
use text::{Buffer, Movement, Selection};

/// What one stay in insert mode did at the caret: characters taken away before and after it,
/// and the text put there.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Typed {
    pub before: usize,
    pub after: usize,
    pub text: String,
}

/// How much a selection covered, to repeat its command on as much text from the caret.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    /// Lines, and characters on the last of them.
    Chars { lines: usize, chars: usize },
    Lines(usize),
    /// Lines and columns; None: to the ends of the lines.
    Block { lines: usize, columns: Option<usize> },
}

/// A command that changed the text, for `.`.
#[derive(Clone, Debug)]
pub struct Change {
    pub command: Command,
    pub shape: Option<Shape>,
    pub typed: Option<Typed>,
}

/// One stay in insert or replace mode.
pub struct Session {
    /// The text before the command that began it.
    pub undo: u64,
    pub change: Option<Change>,
    version: u64,
    /// What was typed is here.
    at: Range<usize>,
    before: usize,
    after: usize,
    /// How often the text comes (`3i`), each time on a line of its own for `3o`.
    times: usize,
    new_lines: bool,
    /// The caret's line got its indentation by itself: it goes when nothing is typed there.
    indented: bool,
    /// Where the caret goes afterwards, for a block.
    home: Option<usize>,
    /// Replace mode: what the typed characters are over; None for those after the line's end.
    over: Vec<Option<String>>,
}

impl Session {
    fn new(b: &Buffer, times: usize) -> Self {
        let at = b.primary().head;
        Self {
            undo: b.undo_state(),
            change: None,
            version: b.version(),
            at: at..at,
            before: 0,
            after: 0,
            times,
            new_lines: false,
            indented: false,
            home: None,
            over: Vec::new(),
        }
    }

    /// Take in the edits since the last look. Those next to or over the typed text belong to
    /// it (a completion replaces the word before the caret), the others (an import added at
    /// the top of the file) do not.
    pub fn follow(&mut self, b: &Buffer) {
        let changes = if self.version == b.version() { Some(Vec::new()) } else { b.changes_since(self.version) };
        self.version = b.version();
        let Some(changes) = changes else {
            self.restart(b.primary().head);
            return;
        };
        for (start, removed, inserted) in changes {
            let end = start + removed;
            if end < self.at.start {
                self.at.start = self.at.start + inserted - removed;
                self.at.end = self.at.end + inserted - removed;
            } else if start <= self.at.end {
                self.before += self.at.start.saturating_sub(start);
                self.after += end.saturating_sub(self.at.end);
                self.at = self.at.start.min(start)..self.at.end.max(end) + inserted - removed;
            }
            // What is typed at the block's corner goes after it.
            if let Some(h) = self.home.as_mut().filter(|h| start < **h) {
                *h = text::map_through(*h, &[(start, removed, inserted)]);
            }
        }
    }

    /// The caret went elsewhere: what is typed from here on is the text to repeat.
    fn restart(&mut self, at: usize) {
        self.at = at..at;
        (self.before, self.after, self.times) = (0, 0, 1);
        (self.new_lines, self.indented) = (false, false);
        self.over.clear();
    }

    fn typed(&self, b: &Buffer) -> Typed {
        Typed { before: self.before, after: self.after, text: b.slice(self.at.start..self.at.end.min(b.len_chars())) }
    }
}

impl Vim {
    /// Start typing at the buffer's carets.
    pub(crate) fn begin(&mut self, times: usize, host: &dyn Host) {
        self.mode = Mode::Insert;
        self.goal = None;
        self.others.clear();
        self.session = Some(Session::new(host.buffer(), times));
    }

    fn begin_at(&mut self, at: usize, times: usize, host: &mut dyn Host) {
        host.buffer_mut().set_caret(at, false);
        self.begin(times, host);
    }

    /// `cc`, `o`: the indentation before the caret is the editor's, not typed.
    pub(crate) fn begin_indented(&mut self, at: usize, times: usize, host: &mut dyn Host) {
        self.begin_at(at, times, host);
        if let Some(s) = &mut self.session {
            s.indented = true;
        }
    }

    fn typing_allowed(&self, host: &dyn Host, shared: &mut Shared) -> Done {
        if host.editable() {
            return Ok(());
        }
        shared.tell(crate::Notice::ReadOnly);
        Err(Fail)
    }

    pub(crate) fn insert_at(&mut self, at: At, count: usize, host: &mut dyn Host, shared: &mut Shared) -> Done {
        self.typing_allowed(host, shared)?;
        let v = View::new(host.buffer());
        let place = |p: usize| {
            let l = v.line_of(p);
            match at {
                At::Here => p,
                At::After => v.next(p).min(v.eol(l)),
                At::LineStart => v.first_nonblank(l).max(if v.is_blank(l) { v.eol(l) } else { 0 }),
                At::Column0 => v.start(l),
                At::LineEnd => v.eol(l),
                At::Last => self.marks.get(&'^').map_or(p, |m| (*m).min(v.eol(v.line_of(*m)))),
            }
        };
        let carets: Vec<Selection> = self.others.iter().chain([&self.cur]).map(|p| Selection::caret(place(*p))).collect();
        host.buffer_mut().set_selections(carets);
        self.begin(count, host);
        Ok(())
    }

    pub(crate) fn open_line(&mut self, above: bool, count: usize, host: &mut dyn Host, shared: &mut Shared) -> Done {
        self.typing_allowed(host, shared)?;
        let line = View::new(host.buffer()).line_of(self.cur);
        let (first, last) = host.fold(line);
        let b = host.buffer_mut();
        let v = View::new(b);
        let at = if above { v.start(first) } else { v.start(last) };
        // A caret in the line itself is what undo comes back to.
        b.set_caret(if first == last { self.cur } else { at }, false);
        b.start_new_line(above);
        if !above {
            // The new line of an open bracket goes one step in, as after Enter.
            let v = View::new(b);
            let opened = (v.start(last)..v.eol(last)).rev().map(|p| v.ch(p)).find(|c| !c.is_whitespace());
            if matches!(opened, Some('(' | '[' | '{')) {
                let unit = b.indent_unit.clone();
                b.insert(&unit);
            }
        }
        let at = b.primary().head;
        self.begin_indented(at, count, host);
        if let Some(s) = &mut self.session {
            s.new_lines = true;
        }
        Ok(())
    }

    /// `I` and `A` with a block: a caret on each of its lines. In the other visual modes at the
    /// start and the end of the selection.
    pub(crate) fn block_insert(&mut self, after: bool, host: &mut dyn Host, shared: &mut Shared) -> Done {
        self.typing_allowed(host, shared)?;
        let crate::edit::Extent::Block { first, last, cols, to_end } = self.extent(host) else {
            let ranges = self.extent(host).ranges(host.buffer());
            let v = View::new(host.buffer());
            let line = self.mode == Mode::VisualLine;
            let carets: Vec<usize> = if line {
                // On every line of the selection.
                let (a, z) = (v.line_of(ranges[0].start), v.line_of(self.anchor.max(self.cur)));
                (a..=z).map(|l| if after { v.eol(l) } else { v.start(l) }).collect()
            } else {
                ranges.iter().map(|r| if after { r.end.min(v.eol(v.line_of(r.end.saturating_sub(1).max(r.start)))) } else { r.start }).collect()
            };
            return self.begin_block(carets, host);
        };
        if after && !to_end {
            // Short lines grow to the block's edge.
            let v = View::new(host.buffer());
            let pad: Vec<_> = (first..=last)
                .filter_map(|l| {
                    let w = v.line_width(l);
                    let e = v.eol(l);
                    (w < cols.end).then(|| (e..e, " ".repeat(cols.end - w)))
                })
                .collect();
            if !pad.is_empty() {
                host.buffer_mut().replace_ranges(pad);
            }
        }
        let v = View::new(host.buffer());
        let carets = (first..=last)
            .filter_map(|l| match (after, to_end) {
                (true, true) => Some(v.eol(l)),
                (true, false) => Some(v.block_part(l, &cols).end),
                // Lines that end before the block are left alone.
                (false, _) => v.at_column(l, cols.start),
            })
            .collect();
        self.begin_block(carets, host)
    }

    /// Carets on the lines of a block; the last one is what the session follows.
    pub(crate) fn begin_block(&mut self, carets: Vec<usize>, host: &mut dyn Host) -> Done {
        let home = *carets.first().ok_or(Fail)?;
        host.buffer_mut().set_selections(carets.into_iter().map(Selection::caret).collect());
        self.begin(1, host);
        if let Some(s) = &mut self.session {
            s.home = Some(home);
        }
        Ok(())
    }

    pub(crate) fn start_replace(&mut self, count: usize, host: &mut dyn Host, shared: &mut Shared) -> Done {
        self.typing_allowed(host, shared)?;
        self.begin_at(self.cur, count, host);
        self.mode = Mode::Replace;
        Ok(())
    }

    /// The caret left the typed text (arrows, a click): only what comes now is repeated.
    pub(crate) fn check_caret(&mut self, host: &dyn Host, shared: &mut Shared) {
        let Some(s) = &mut self.session else { return };
        let at = host.buffer().primary().head;
        if (s.at.start..=s.at.end).contains(&at) {
            return;
        }
        let typed = s.typed(host.buffer());
        s.restart(at);
        record_typed(typed, shared);
    }

    /// A key in insert or replace mode. False: the editor's own.
    pub(crate) fn typing_key(&mut self, key: Key, host: &mut dyn Host, shared: &mut Shared) -> bool {
        self.check_caret(host, shared);
        if key == Key::Esc {
            self.finish_typing(host, shared);
            self.record(key, shared);
            return true;
        }
        let playing = shared.is_playing();
        if self.mode == Mode::Replace {
            let c = match key {
                Key::Char { typed, .. } => typed,
                Key::Enter => '\n',
                Key::Tab => '\t',
                Key::Backspace => {
                    self.restore_replaced(host);
                    return true;
                }
                _ => return self.move_typing(key, playing, host, shared),
            };
            self.replace_char(c, host);
            return true;
        }
        if !playing {
            return self.move_typing(key, false, host, shared);
        }
        let b = host.buffer_mut();
        match key {
            Key::Char { typed, .. } => b.insert(typed.encode_utf8(&mut [0; 4])),
            Key::Enter => b.newline(),
            Key::Tab => b.indent(),
            Key::Backspace => b.backspace(),
            Key::Delete => b.delete_forward(),
            _ => return self.move_typing(key, true, host, shared),
        }
        true
    }

    /// The caret keys: the editor moves the caret, or a macro does it here.
    fn move_typing(&mut self, key: Key, playing: bool, host: &mut dyn Host, shared: &mut Shared) -> bool {
        let m = match key {
            Key::Left => Movement::Left,
            Key::Right => Movement::Right,
            Key::Up => Movement::Up,
            Key::Down => Movement::Down,
            Key::Home => Movement::LineStart,
            Key::End => Movement::LineEnd,
            Key::CtrlLeft => Movement::WordLeft,
            Key::CtrlRight => Movement::WordRight,
            _ => return false,
        };
        if playing {
            host.buffer_mut().move_carets(m, false);
            self.check_caret(host, shared);
            return true;
        }
        if let (Some(s), true) = (&mut self.session, shared.recording.is_some()) {
            let typed = s.typed(host.buffer());
            s.restart(host.buffer().primary().head);
            record_typed(typed, shared);
            self.record(key, shared);
        }
        false
    }

    fn replace_char(&mut self, c: char, host: &mut dyn Host) {
        let b = host.buffer_mut();
        let at = b.primary().head;
        let v = View::new(b);
        let over = (c != '\n' && at < v.eol(v.line_of(at))).then(|| at..v.next(at));
        let old = over.clone().map(|r| v.slice(r));
        b.replace_ranges(vec![(over.unwrap_or(at..at), c.to_string())]);
        b.set_caret(at + 1, false);
        if let Some(s) = &mut self.session {
            // The replaced characters are not part of the typed text: it is typed over again.
            s.at.end = at + 1;
            s.version = b.version();
            s.over.push(old);
        }
    }

    /// Backspace in replace mode puts back what was there.
    fn restore_replaced(&mut self, host: &mut dyn Host) {
        let b = host.buffer_mut();
        let at = b.primary().head;
        let Some(s) = &mut self.session else { return };
        match s.over.pop() {
            Some(old) => {
                b.replace_ranges(vec![(at - 1..at, old.unwrap_or_default())]);
                b.set_caret(at - 1, false);
                s.at.end = at - 1;
                s.version = b.version();
            }
            None => {
                let v = View::new(b);
                let to = if at > v.start(v.line_of(at)) { v.prev(at) } else { at };
                b.set_caret(to, false);
                s.restart(to);
            }
        }
    }

    /// Esc: the text once more for a count, one undo step, the caret one to the left.
    pub(crate) fn finish_typing(&mut self, host: &mut dyn Host, shared: &mut Shared) {
        self.escape = None;
        let replace = self.mode == Mode::Replace;
        self.follow_session(host);
        let Some(s) = self.session.take() else { return };
        let mut typed = s.typed(host.buffer());
        record_typed(typed.clone(), shared);
        if s.times > 1 && host.buffer().selections.len() == 1 && !(typed.text.is_empty() && !s.new_lines) {
            let extra = s.times - 1;
            if replace {
                self.session = Some(s);
                for c in typed.text.repeat(extra).chars() {
                    self.replace_char(c, host);
                }
                let Some(back) = self.session.take() else { return };
                return self.end_session(back, typed, host, shared);
            }
            let once = if s.new_lines {
                let v = View::new(host.buffer());
                format!("\n{}", v.slice(v.start(v.line_of(s.at.start))..s.at.end))
            } else {
                typed.text.clone()
            };
            host.buffer_mut().set_caret(s.at.end, false);
            host.buffer_mut().insert(&once.repeat(extra));
        }
        // An indentation nobody typed after goes.
        let b = host.buffer_mut();
        let v = View::new(b);
        let at = b.primary().head;
        let line = v.line_of(at);
        let bare = (s.indented && typed == Typed::default()) || typed.text.rsplit_once('\n').is_some_and(|(_, l)| l.trim().is_empty());
        if bare && !replace && b.selections.len() == 1 && v.is_blank(line) && !v.is_empty_line(line) {
            let r = v.start(line)..v.eol(line);
            b.replace_ranges(vec![(r, String::new())]);
        }
        if replace {
            // Nothing is taken away before the caret: the text goes over what is there.
            (typed.before, typed.after) = (0, 0);
        }
        self.end_session(s, typed, host, shared);
    }

    fn follow_session(&mut self, host: &dyn Host) {
        if let Some(s) = &mut self.session {
            s.follow(host.buffer());
        }
    }

    fn end_session(&mut self, s: Session, typed: Typed, host: &mut dyn Host, shared: &mut Shared) {
        let b = host.buffer_mut();
        let at = b.primary().head;
        self.marks.insert('^', at);
        self.marks.insert('[', s.at.start.min(at));
        self.marks.insert(']', at);
        if !typed.text.is_empty() {
            shared.registers.set_special('.', &typed.text);
        }
        b.merge_undo_since(s.undo);
        b.break_undo_group();
        let v = View::new(b);
        let to = match s.home {
            Some(h) => h.min(v.len_chars()),
            None if at > v.start(v.line_of(at)) => v.prev(at),
            None => at,
        };
        self.settle(to);
        if let Some(mut c) = s.change {
            c.typed = Some(typed);
            shared.change = Some(c);
        }
    }

    /// Do again in insert mode what was typed before.
    pub(crate) fn play_typed(&mut self, t: &Typed, host: &mut dyn Host, shared: &mut Shared) {
        match self.mode {
            Mode::Insert => {
                let b = host.buffer_mut();
                let len = b.len_chars();
                if t.before + t.after > 0 {
                    let sels = b.selections.iter().map(|s| Selection { anchor: s.head.saturating_sub(t.before), head: (s.head + t.after).min(len), goal_col: None }).collect();
                    b.set_selections(sels);
                }
                b.insert(&t.text);
                self.follow_text(host.buffer_mut());
            }
            Mode::Replace => t.text.chars().for_each(|c| self.replace_char(c, host)),
            // The command before it failed to start insert mode: the text is not commands.
            _ => shared.playing.clear(),
        }
    }

    /// What `.` would repeat of a command; None when it changes nothing.
    pub(crate) fn as_change(&self, cmd: &Command, host: &dyn Host) -> Option<Change> {
        let changes = match &cmd.what {
            What::Operate(op, ..) | What::Selection { op, .. } => *op != Op::Yank,
            What::Act(a) => matches!(
                a,
                Act::Insert(_)
                    | Act::Open { .. }
                    | Act::ReplaceMode
                    | Act::ToggleChar
                    | Act::Put { .. }
                    | Act::Join { .. }
                    | Act::BlockInsert { .. }
                    | Act::Add { .. }
                    | Act::DeleteSurround(_)
                    | Act::ChangeSurround(..)
                    | Act::RepeatSubstitute { .. }
            ),
            What::Move(_) => false,
        };
        changes.then(|| Change { command: cmd.clone(), shape: self.shape(host), typed: None })
    }

    fn shape(&self, host: &dyn Host) -> Option<Shape> {
        let v = View::new(host.buffer());
        let (a, z) = (self.anchor.min(self.cur), self.anchor.max(self.cur));
        let lines = v.line_of(z) - v.line_of(a) + 1;
        Some(match self.mode {
            Mode::Visual => Shape::Chars { lines, chars: if lines == 1 { z - a } else { z - v.start(v.line_of(z)) } },
            Mode::VisualLine => Shape::Lines(lines),
            Mode::VisualBlock => {
                let (ca, cc) = (v.columns(self.anchor), v.columns(self.cur));
                Shape::Block { lines, columns: (self.goal != Some(Goal::End)).then(|| ca.end.max(cc.end) - ca.start.min(cc.start)) }
            }
            _ => return None,
        })
    }

    /// `.`.
    pub(crate) fn repeat(&mut self, count: Option<usize>, host: &mut dyn Host, shared: &mut Shared) -> Done {
        let mut change = shared.change.clone().ok_or(Fail)?;
        if count.is_some() {
            change.command.count = count;
        }
        // `"1p` and then `.` puts the older deleted texts (`:help redo-register`).
        if let Some(r @ '1'..='8') = change.command.register {
            change.command.register = Some(char::from(r as u8 + 1));
        }
        if let Some(shape) = change.shape {
            self.select_shape(shape, host);
        }
        self.execute(&change.command, host, shared)?;
        if let Some(t) = change.typed.clone().filter(|_| self.mode.is_typing()) {
            self.play_typed(&t, host, shared);
            let recording = shared.recording.take();
            self.finish_typing(host, shared);
            shared.recording = recording;
        }
        shared.change = Some(change);
        Ok(())
    }

    fn select_shape(&mut self, shape: Shape, host: &dyn Host) {
        let v = View::new(host.buffer());
        let line = v.line_of(self.cur);
        self.anchor = self.cur;
        self.goal = None;
        let down = |n: usize| (line + n - 1).min(v.last_line());
        match shape {
            Shape::Chars { lines, chars } => {
                self.mode = Mode::Visual;
                let from = if lines == 1 { self.cur } else { v.start(down(lines)) };
                self.cur = (from + chars).min(v.last_on(down(lines))).max(self.anchor);
            }
            Shape::Lines(n) => {
                self.mode = Mode::VisualLine;
                self.cur = v.start(down(n)).max(self.cur);
            }
            Shape::Block { lines, columns } => {
                self.mode = Mode::VisualBlock;
                let l = down(lines);
                match columns {
                    // The width counts even where the last line is short.
                    Some(w) => {
                        self.width = Some(w);
                        self.cur = v.at_column(l, v.column(self.cur)).unwrap_or(v.last_on(l));
                    }
                    None => {
                        self.goal = Some(Goal::End);
                        self.cur = v.eol(l);
                    }
                }
            }
        }
    }
}

fn record_typed(t: Typed, shared: &mut Shared) {
    if shared.playing.is_empty() && t != Typed::default() {
        if let Some(r) = &mut shared.recording {
            r.steps.push(Step::Typed(t));
        }
    }
}
