//! An editable text of up to several hundred megabytes: one caret or selection over a rope.
//! A rope shares its unchanged parts with its copies, so an undo step is simply the text before
//! it, whatever the edit was: a letter costs a few kilobytes, formatting the whole file the
//! size of the old text once.

use std::ops::Range;
use std::time::{Duration, Instant};
use text::TextRope;

/// A pause this long begins a new undo step while typing.
const PAUSE: Duration = Duration::from_millis(800);
const MAX_STEPS: usize = 1000;
/// Text kept only for undo. The newest step stays whatever its size.
const MAX_UNDO_BYTES: usize = 512 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
}

impl Selection {
    pub fn caret(at: usize) -> Self {
        Selection { anchor: at, head: at }
    }
    pub fn range(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }
    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Typing,
    Deleting,
    Other,
}

struct Step {
    rope: TextRope,
    selection: Selection,
    state: u64,
    /// Bytes the edit after it replaced: what this copy keeps alive, about.
    bytes: usize,
}

pub struct Doc {
    rope: TextRope,
    pub selection: Selection,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// Goes up with every change of the text, undo too.
    version: u64,
    /// Names the text: undoing back to it gives the same name.
    state: u64,
    saved: u64,
    next_state: u64,
    last: Option<(Kind, Instant)>,
    /// The file's line break, for Enter and pasted text.
    pub line_break: &'static str,
    pub indent: String,
    /// Old texts nobody needs: freeing hundreds of megabytes takes a while, so the owner
    /// passes them to another thread.
    pub trash: Vec<TextRope>,
}

impl Doc {
    pub fn new(rope: TextRope, line_break: &'static str) -> Doc {
        Doc {
            rope,
            selection: Selection::default(),
            undo: Vec::new(),
            redo: Vec::new(),
            version: 0,
            state: 0,
            saved: 0,
            next_state: 1,
            last: None,
            line_break,
            indent: "    ".into(),
            trash: Vec::new(),
        }
    }

    pub fn rope(&self) -> &TextRope {
        &self.rope
    }
    pub fn version(&self) -> u64 {
        self.version
    }
    /// Names the present text; pass it to [`Doc::mark_saved`] once it is on disk.
    pub fn state(&self) -> u64 {
        self.state
    }
    pub fn dirty(&self) -> bool {
        self.state != self.saved
    }
    pub fn mark_saved(&mut self, state: u64) {
        self.saved = state;
    }

    /// The text while it is still loading: no undo, nothing to save.
    pub fn set_loading(&mut self, rope: TextRope) {
        self.rope = rope;
        self.version += 1;
    }

    /// Text another program added at the end of the file. The steps before it would take it
    /// away again, so they go.
    pub fn append_saved(&mut self, tail: &str) {
        self.trash.extend(self.undo.drain(..).chain(self.redo.drain(..)).map(|s| s.rope));
        self.rope.append(TextRope::from_str(tail));
        self.last = None;
        self.changed();
        self.saved = self.state;
    }

    pub fn text(&self, range: Range<usize>) -> String {
        self.rope.byte_slice(range).to_string()
    }

    fn step(&mut self, bytes: usize) {
        self.trash.extend(self.redo.drain(..).map(|s| s.rope));
        self.undo.push(Step { rope: self.rope.clone(), selection: self.selection, state: self.state, bytes });
        let mut total: usize = self.undo.iter().map(|s| s.bytes).sum();
        while self.undo.len() > 1 && (self.undo.len() > MAX_STEPS || total > MAX_UNDO_BYTES) {
            let s = self.undo.remove(0);
            total -= s.bytes;
            self.trash.push(s.rope);
        }
    }

    fn changed(&mut self) {
        self.state = self.next_state;
        self.next_state += 1;
        self.version += 1;
    }

    /// Replaces `range` with `text`; the caret goes after it.
    pub fn replace(&mut self, range: Range<usize>, text: &str, kind: Kind) {
        if range.is_empty() && text.is_empty() {
            return;
        }
        let now = Instant::now();
        // A run of typing is one step; a new line begins the next.
        let joins = kind != Kind::Other
            && self.last.is_some_and(|(k, at)| k == kind && now - at < PAUSE)
            && !self.undo.is_empty()
            && self.state != self.saved
            && !text.contains('\n');
        if !joins {
            self.step(range.len() + text.len());
        }
        let (a, b) = (self.rope.byte_to_char(range.start), self.rope.byte_to_char(range.end));
        self.rope.remove(a..b);
        self.rope.insert(a, text);
        self.selection = Selection::caret(range.start + text.len());
        self.last = Some((kind, now));
        self.changed();
    }

    /// Another whole text (formatted, everything replaced) as one step.
    pub fn set_rope(&mut self, rope: TextRope, selection: Selection) {
        self.set_part(rope, self.rope.len_bytes(), selection);
    }

    /// A text that differs from the present one in about `replaced` bytes of it, as one step.
    pub fn set_part(&mut self, rope: TextRope, replaced: usize, selection: Selection) {
        self.step(replaced);
        self.rope = rope;
        self.selection = selection;
        self.last = None;
        self.changed();
    }

    /// The caret was moved: typing after it is a new step.
    pub fn select(&mut self, selection: Selection) {
        self.selection = selection;
        self.last = None;
    }

    pub fn undo(&mut self) -> bool {
        Self::swap(&mut self.undo, &mut self.redo, &mut self.rope, &mut self.selection, &mut self.state) && self.swapped()
    }

    pub fn redo(&mut self) -> bool {
        Self::swap(&mut self.redo, &mut self.undo, &mut self.rope, &mut self.selection, &mut self.state) && self.swapped()
    }

    fn swapped(&mut self) -> bool {
        self.version += 1;
        self.last = None;
        true
    }

    fn swap(from: &mut Vec<Step>, to: &mut Vec<Step>, rope: &mut TextRope, selection: &mut Selection, state: &mut u64) -> bool {
        let Some(mut s) = from.pop() else { return false };
        std::mem::swap(rope, &mut s.rope);
        std::mem::swap(selection, &mut s.selection);
        std::mem::swap(state, &mut s.state);
        to.push(s);
        true
    }

    // --- Places -------------------------------------------------------------------------

    fn char(&self, at: usize) -> Option<char> {
        (at < self.rope.len_bytes()).then(|| self.rope.char(self.rope.byte_to_char(at)))
    }

    /// The next character's end, or the previous one's start; `\r\n` is one character.
    pub fn step_char(&self, at: usize, forward: bool) -> usize {
        let c = self.rope.byte_to_char(at);
        if forward {
            if c >= self.rope.len_chars() {
                return at;
            }
            let next = self.rope.char_to_byte(c + 1);
            let pair = self.rope.char(c) == '\r' && self.char(next) == Some('\n');
            next + pair as usize
        } else {
            if c == 0 {
                return 0;
            }
            let prev = self.rope.char_to_byte(c - 1);
            let pair = c > 1 && self.rope.char(c - 1) == '\n' && self.rope.char(c - 2) == '\r';
            prev - pair as usize
        }
    }

    /// Where Ctrl+Left / Ctrl+Right goes from `at`.
    pub fn step_word(&self, at: usize, forward: bool) -> usize {
        let class = |c: char| match c {
            '\n' | '\r' => 0,
            c if c.is_whitespace() => 1,
            c if c.is_alphanumeric() || c == '_' => 2,
            _ => 3,
        };
        let from = self.rope.byte_to_char(at);
        if forward {
            let mut it = self.rope.chars_at(from).map(class).peekable();
            let Some(&first) = it.peek() else { return at };
            if first == 0 {
                return self.step_char(at, true);
            }
            let mut n = 0;
            while it.next_if_eq(&first).is_some() {
                n += 1;
            }
            while first != 1 && it.next_if_eq(&1).is_some() {
                n += 1;
            }
            self.rope.char_to_byte(from + n)
        } else {
            let mut chars = self.rope.chars_at(from);
            let mut it = std::iter::from_fn(|| chars.prev()).map(class).peekable();
            let mut n = 0;
            while it.next_if_eq(&1).is_some() {
                n += 1;
            }
            match it.peek().copied() {
                None => {}
                Some(0) if n == 0 => return self.step_char(at, false),
                Some(0) => {}
                Some(first) => {
                    while it.next_if_eq(&first).is_some() {
                        n += 1;
                    }
                }
            }
            self.rope.char_to_byte(from - n)
        }
    }

    /// The word around `at`, for a double click.
    pub fn word_at(&self, at: usize) -> Range<usize> {
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let c = self.rope.byte_to_char(at);
        let after = self.rope.chars_at(c).take_while(|c| word(*c)).count();
        let mut back = self.rope.chars_at(c);
        let before = std::iter::from_fn(|| back.prev()).take_while(|c| word(*c)).count();
        if after + before == 0 {
            return at..self.step_char(at, true);
        }
        self.rope.char_to_byte(c - before)..self.rope.char_to_byte(c + after)
    }

    pub fn line_start(&self, at: usize) -> usize {
        self.rope.line_to_byte(self.rope.byte_to_line(at))
    }

    /// The end of the text of the line of `at`, before its line break.
    pub fn line_end(&self, at: usize) -> usize {
        let l = self.rope.byte_to_line(at);
        if l + 1 >= self.rope.len_lines() {
            return self.rope.len_bytes();
        }
        self.step_char(self.rope.line_to_byte(l + 1), false)
    }

    /// The spaces and tabs at the start of the line of `at`, up to `at`.
    fn leading(&self, at: usize) -> String {
        let start = self.line_start(at);
        let c = self.rope.byte_to_char(start);
        let max = self.rope.byte_to_char(at) - c;
        self.rope.chars_at(c).take(max).take_while(|c| matches!(c, ' ' | '\t')).collect()
    }

    /// The lines the selection covers, from the first one's start to the start of the line
    /// after them. A selection that ends at a line's start does not include it.
    fn lines(&self) -> Range<usize> {
        let (first, last) = self.selected_lines();
        self.rope.line_to_byte(first)..if last + 1 < self.rope.len_lines() { self.rope.line_to_byte(last + 1) } else { self.rope.len_bytes() }
    }

    /// The first and the last line of [`Doc::lines`].
    fn selected_lines(&self) -> (usize, usize) {
        let r = self.selection.range();
        let last = if !r.is_empty() && r.end == self.line_start(r.end) { self.step_char(r.end, false) } else { r.end };
        (self.rope.byte_to_line(r.start), self.rope.byte_to_line(last))
    }

    /// What a Lines operation works on: the lines of a selection over two or more, else all of
    /// them. Sorting one line does nothing, so a word or a Find match does not narrow it.
    pub fn line_scope(&self) -> Range<usize> {
        let (first, last) = self.selected_lines();
        if first == last { 0..self.rope.len_bytes() } else { self.lines() }
    }

    // --- Editing ------------------------------------------------------------------------

    pub fn insert(&mut self, text: &str) {
        let kind = if self.selection.is_empty() && text.chars().count() == 1 { Kind::Typing } else { Kind::Other };
        self.replace(self.selection.range(), text, kind);
    }

    /// Text from outside, with the file's line breaks.
    pub fn paste(&mut self, text: &str) {
        let t = text.replace("\r\n", "\n");
        let t = if self.line_break == "\n" { t } else { t.replace('\n', self.line_break) };
        self.replace(self.selection.range(), &t, Kind::Other);
    }

    pub fn newline(&mut self) {
        let r = self.selection.range();
        let t = format!("{}{}", self.line_break, self.leading(r.start));
        self.replace(r, &t, Kind::Other);
    }

    pub fn delete(&mut self, to: impl Fn(&Doc, usize) -> usize) {
        let r = self.selection.range();
        if !r.is_empty() {
            return self.replace(r, "", Kind::Other);
        }
        let other = to(self, r.start);
        self.replace(r.start.min(other)..r.start.max(other), "", Kind::Deleting);
    }

    pub fn delete_lines(&mut self) {
        let mut r = self.lines();
        // The last line has no line break of its own: the one before it goes.
        if r.end == self.rope.len_bytes() && self.char_before(r.end) != Some('\n') && r.start > 0 {
            r.start = self.step_char(r.start, false);
        }
        self.replace(r.clone(), "", Kind::Other);
        self.selection = Selection::caret(self.line_start(self.selection.head));
    }

    fn char_before(&self, at: usize) -> Option<char> {
        self.rope.byte_to_char(at).checked_sub(1).map(|c| self.rope.char(c))
    }

    /// The selection again after itself, or the caret's line under itself.
    pub fn duplicate(&mut self) {
        let r = self.selection.range();
        if !r.is_empty() {
            let t = self.text(r.clone());
            self.replace(r.end..r.end, &t, Kind::Other);
            self.selection = Selection { anchor: r.end, head: r.end + t.len() };
            return;
        }
        let (start, end) = (self.line_start(r.start), self.line_end(r.start));
        let t = format!("{}{}", self.line_break, self.text(start..end));
        self.replace(end..end, &t, Kind::Other);
        self.selection = Selection::caret(r.start + t.len());
    }

    /// The selected lines moved one unit right or left; with only a caret, Tab types the unit.
    pub fn indent(&mut self, add: bool) {
        if add && self.selection.is_empty() {
            let unit = self.indent.clone();
            return self.insert(&unit);
        }
        let r = self.lines();
        let old = self.text(r.clone());
        let mut new = String::with_capacity(old.len());
        for l in old.split_inclusive('\n') {
            if add {
                if !l.trim().is_empty() {
                    new.push_str(&self.indent);
                }
                new.push_str(l);
            } else if let Some(rest) = l.strip_prefix('\t') {
                new.push_str(rest);
            } else {
                let n = l.bytes().take(self.indent.len()).take_while(|b| *b == b' ').count();
                new.push_str(&l[n..]);
            }
        }
        if new == old {
            return;
        }
        let caret = self.selection.is_empty().then(|| (self.selection.head + new.len()).saturating_sub(old.len()).max(r.start));
        self.replace(r.clone(), &new, Kind::Other);
        self.selection = caret.map_or(Selection { anchor: r.start, head: r.start + new.len() }, Selection::caret);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(t: &str) -> Doc {
        Doc::new(TextRope::from_str(t), if t.contains("\r\n") { "\r\n" } else { "\n" })
    }
    fn text(d: &Doc) -> String {
        d.rope().to_string()
    }

    #[test]
    fn lines_added_by_another_program_are_not_undone() {
        let mut d = doc("a\n");
        d.insert("x");
        let saved = d.state();
        d.mark_saved(saved);
        d.append_saved("b\n");
        assert_eq!((text(&d).as_str(), d.dirty(), d.undo()), ("xa\nb\n", false, false));
    }

    #[test]
    fn typing_is_one_step_and_saved_text_is_known() {
        let mut d = doc("ab");
        d.select(Selection::caret(1));
        for c in ["x", "ї", "🎉"] {
            d.insert(c);
        }
        assert_eq!(text(&d), "axї🎉b");
        assert!(d.dirty());
        let saved = d.state();
        d.mark_saved(saved);
        d.insert("!");
        assert!(d.dirty() && d.undo());
        // Typing after a save is a step of its own: undo stops at the saved text.
        assert_eq!((text(&d).as_str(), d.dirty()), ("axї🎉b", false));
        assert!(d.undo());
        assert_eq!((text(&d).as_str(), d.dirty(), d.selection.head), ("ab", true, 1));
        assert!(d.redo() && !d.dirty());
        assert!(d.redo() && !d.redo());
        assert_eq!(text(&d), "axї🎉!b");
    }

    #[test]
    fn crlf_is_one_character() {
        let mut d = doc("  a\r\nb");
        assert_eq!(d.step_char(3, true), 5);
        assert_eq!(d.step_char(5, false), 3);
        assert_eq!(d.line_end(0), 3);
        d.select(Selection::caret(3));
        d.newline();
        assert_eq!(text(&d), "  a\r\n  \r\nb");
        d.paste("1\n2\r\n3");
        assert_eq!(text(&d), "  a\r\n  1\r\n2\r\n3\r\nb");
        d.select(Selection::caret(5));
        d.delete(|d, at| d.step_char(at, false));
        assert_eq!(text(&d), "  a  1\r\n2\r\n3\r\nb");
    }

    #[test]
    fn words() {
        let d = doc("ab  їжак, x\ny");
        let stops = |mut at: usize, fwd: bool| {
            let mut v = Vec::new();
            loop {
                let n = d.step_word(at, fwd);
                if n == at {
                    return v;
                }
                v.push(n);
                at = n;
            }
        };
        assert_eq!(stops(0, true), [4, 12, 14, 15, 16, 17]);
        assert_eq!(stops(17, false), [16, 15, 14, 12, 4, 0]);
        assert_eq!(d.word_at(6), 4..12);
        assert_eq!(d.word_at(12), 4..12);
        assert_eq!(d.word_at(17), 16..17);
    }

    #[test]
    fn line_operations() {
        let mut d = doc("a\nbb\nc");
        d.select(Selection::caret(3));
        d.duplicate();
        assert_eq!((text(&d).as_str(), d.selection.head), ("a\nbb\nbb\nc", 6));
        d.delete_lines();
        assert_eq!((text(&d).as_str(), d.selection.head), ("a\nbb\nc", 5));
        d.delete_lines();
        assert_eq!(text(&d), "a\nbb");
        d.select(Selection { anchor: 0, head: 3 });
        d.indent(true);
        assert_eq!(text(&d), "    a\n    bb");
        d.indent(false);
        assert_eq!(text(&d), "a\nbb");
        d.select(Selection::caret(0));
        d.indent(true);
        assert_eq!((text(&d).as_str(), d.selection.head), ("    a\nbb", 4));
        let mut e = doc("");
        e.delete_lines();
        e.duplicate();
        assert_eq!(text(&e), "\n");
        e.delete(|d, at| d.step_char(at, false));
        assert_eq!(text(&e), "");
    }

    #[test]
    fn lines_to_work_on() {
        let mut d = doc("a\nbb\nc\nd");
        let mut scope = |anchor, head| {
            d.select(Selection { anchor, head });
            d.line_scope()
        };
        for all in [(0, 0), (2, 4), (2, 5), (8, 7)] {
            assert_eq!(scope(all.0, all.1), 0..8, "{all:?}");
        }
        assert_eq!(scope(1, 3), 0..5);
        assert_eq!(scope(7, 3), 2..7);
        assert_eq!(scope(3, 8), 2..8);
        assert_eq!(doc("").line_scope(), 0..0);
    }

    #[test]
    fn a_new_whole_text_is_one_step() {
        let mut d = doc("abc");
        d.set_rope(TextRope::from_str("a b c"), Selection::caret(2));
        assert!(d.undo());
        assert_eq!(text(&d), "abc");
        d.insert("z");
        assert_eq!(d.trash.len(), 1);
        assert!(!d.redo());
    }
}
