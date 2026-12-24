//! Keys, the mouse, input methods and the clipboard: one caret or selection.

use super::{BigEvent, BigView, Mode, COPY_LIMIT};
use crate::editor::lines::line_op;
use crate::editor::{line_height, remember_clip};
use bigfile::doc::Selection;
use bigfile::{Doc, Source};
use gpui::{point, px, size, Bounds, ClipboardItem, Context, EntityInputHandler, MouseDownEvent, Pixels, Point, UTF16Selection, Window};
use i18n::{tr, trf};
use keymap::Action;
use std::ops::Range;
use text::TextRope;

/// Text on each side of a place in a file on disk that a word is looked for in.
const NEAR: usize = 2048;

impl BigView {
    /// Runs an action here. False: it is not for this view.
    pub fn perform(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) -> bool {
        use Action as A;
        crate::stall::key_handled();
        crate::paint_now::request(window);
        let page = self.page() as isize;
        let head = self.selection().head;
        match action {
            A::MoveLeft | A::MoveRight | A::SelectLeft | A::SelectRight => {
                let forward = matches!(action, A::MoveRight | A::SelectRight);
                let extend = matches!(action, A::SelectLeft | A::SelectRight);
                let s = self.selection();
                let to = if extend || s.is_empty() {
                    self.step(head, forward, false)
                } else if forward {
                    s.range().end
                } else {
                    s.range().start
                };
                self.move_to(to, extend, cx);
            }
            A::MoveWordLeft | A::MoveWordRight | A::SelectWordLeft | A::SelectWordRight => {
                let to = self.step(head, matches!(action, A::MoveWordRight | A::SelectWordRight), true);
                self.move_to(to, matches!(action, A::SelectWordLeft | A::SelectWordRight), cx);
            }
            A::MoveUp | A::SelectUp => self.move_rows(-1, action == A::SelectUp, cx),
            A::MoveDown | A::SelectDown => self.move_rows(1, action == A::SelectDown, cx),
            A::PageUp | A::PageDown => {
                let n = if action == A::PageUp { 1 - page } else { page - 1 };
                self.scroll_by(0., n as f32 * line_height());
                self.move_rows(n, false, cx);
            }
            A::MoveLineStart | A::SelectLineStart | A::MoveLineEnd | A::SelectLineEnd => {
                let start = matches!(action, A::MoveLineStart | A::SelectLineStart);
                if let Some(row) = self.with_rows(|rows| rows.at(head)) {
                    // The end of a row that goes on is the next row's start: stay before it.
                    let end = if row.last() { row.end } else { self.step(row.end, false, false) };
                    self.move_to(if start { row.start } else { end }, matches!(action, A::SelectLineStart | A::SelectLineEnd), cx);
                }
            }
            A::MoveDocStart | A::SelectDocStart => self.move_to(0, action == A::SelectDocStart, cx),
            A::MoveDocEnd | A::SelectDocEnd => self.move_to(usize::MAX, action == A::SelectDocEnd, cx),
            A::ScrollUp | A::ScrollDown => {
                self.scroll_by(0., if action == A::ScrollUp { -line_height() } else { line_height() });
                self.log_scrolled();
            }
            A::SelectAll => {
                if let Some(s) = self.source() {
                    self.select(Selection { anchor: s.start(), head: s.len() });
                }
            }
            A::ExtendSelection => self.extend_selection(),
            A::EditorEscape => self.select(Selection::caret(head)),
            A::Copy => {
                self.copy(cx);
            }
            A::Find | A::Replace => self.open_find(action == A::Replace, window, cx),
            A::FindNext | A::FindPrevious => self.find_next(action == A::FindNext, window, cx),
            A::ToggleSoftWrap => {
                self.wrap = !self.wrap;
                self.scroll_x = 0.;
                self.snap_top();
            }
            A::Cut
            | A::Paste
            | A::Undo
            | A::Redo
            | A::EditorNewline
            | A::EditorBackspace
            | A::EditorDelete
            | A::EditorDeleteWordBack
            | A::EditorDeleteWordForward
            | A::EditorTab
            | A::EditorUnindent
            | A::DuplicateLine
            | A::DeleteLine
            | A::StartNewLine => self.edit(action, cx),
            _ => match line_op(action) {
                Some(op) => self.run_lines(action, op, cx),
                None => return false,
            },
        }
        cx.notify();
        true
    }

    fn edit(&mut self, action: Action, cx: &mut Context<Self>) {
        use Action as A;
        if !self.may_edit(cx) || (action == A::Cut && !self.copy(cx)) {
            return;
        }
        let Some(d) = &mut self.doc else { return };
        self.marked = None;
        match action {
            A::Cut if d.selection.is_empty() => d.delete_lines(),
            A::Cut => d.delete(|_, at| at),
            A::Paste => match cx.read_from_clipboard().and_then(|c| c.text()) {
                Some(t) => d.paste(&t),
                None => return,
            },
            A::Undo | A::Redo => {
                if !(if action == A::Undo { d.undo() } else { d.redo() }) {
                    return;
                }
            }
            A::EditorNewline => d.newline(),
            A::StartNewLine => {
                d.select(Selection::caret(d.line_end(d.selection.head)));
                d.newline();
            }
            A::EditorBackspace => d.delete(|d, at| d.step_char(at, false)),
            A::EditorDelete => d.delete(|d, at| d.step_char(at, true)),
            A::EditorDeleteWordBack => d.delete(|d, at| d.step_word(at, false)),
            A::EditorDeleteWordForward => d.delete(|d, at| d.step_word(at, true)),
            A::EditorTab => d.indent(true),
            A::EditorUnindent => d.indent(false),
            A::DuplicateLine => d.duplicate(),
            A::DeleteLine => d.delete_lines(),
            _ => return,
        }
        self.edited(cx);
    }

    /// Whether the text can be changed now; says why not.
    pub(super) fn may_edit(&mut self, cx: &mut Context<Self>) -> bool {
        if self.editable() {
            return true;
        }
        let why = if self.loading.is_some() && self.doc.is_some() {
            tr("The file is still loading")
        } else if self.busy.is_some() {
            tr("Wait for the running operation, or cancel it")
        } else {
            tr("This view is read-only")
        };
        self.status(why.into(), false, cx);
        false
    }

    pub(super) fn edited(&mut self, cx: &mut Context<Self>) {
        self.goal = None;
        self.reveal();
        self.text_changed(cx);
    }

    // --- Moving ---------------------------------------------------------------------------

    /// The place one character or word from `at`.
    fn step(&self, at: usize, forward: bool, word: bool) -> usize {
        let go = |d: &Doc, at| if word { d.step_word(at, forward) } else { d.step_char(at, forward) };
        if let Some(d) = &self.doc {
            return go(d, at);
        }
        let Some(s) = self.source() else { return at };
        if s.encoding() == text::encoding::encoding_rs::UTF_8 {
            // A file on disk: the text around is enough.
            let (from, near) = near(&s, at);
            return from + go(&Doc::new(near, "\n"), at - from);
        }
        if forward {
            s.advance(at, 1, s.len())
        } else {
            s.floor(at.saturating_sub(s.unit()))
        }
    }

    pub(super) fn move_to(&mut self, to: usize, extend: bool, cx: &mut Context<Self>) {
        let Some(s) = self.source() else { return };
        let head = to.clamp(s.start(), s.len());
        let anchor = if extend { self.selection().anchor } else { head };
        self.select(Selection { anchor, head });
        self.goal = None;
        self.reveal();
        self.log_scrolled();
        cx.notify();
    }

    /// Shows a place found by search, a line number or an error, with the caret there.
    pub(super) fn go_to(&mut self, at: usize, cx: &mut Context<Self>) {
        self.move_to(at, false, cx);
    }

    /// The caret `n` rows down (up when negative), in the column it began at.
    fn move_rows(&mut self, n: isize, extend: bool, cx: &mut Context<Self>) {
        let (Some(source), head) = (self.source(), self.selection().head) else { return };
        let ansi = self.mode == Mode::Log;
        let found = self.with_rows(|rows| {
            let row = rows.at(head)?;
            let goal = self.goal.unwrap_or_else(|| {
                let shown = source.show(row.start..row.end, ansi);
                shown.text[..shown.shown_at(head.saturating_sub(row.start))].chars().count()
            });
            Some((goal, row, rows.moved(row.start, n)?))
        });
        let Some((goal, from, row)) = found else { return };
        // Already on the first or last row: to its edge.
        let to = if from.start == row.start {
            if n < 0 {
                row.start
            } else {
                row.end
            }
        } else {
            let shown = source.show(row.start..row.end, ansi);
            let byte = shown.text.char_indices().nth(goal).map_or(shown.text.len(), |c| c.0);
            let to = row.start + shown.source_at(byte);
            if to >= row.end && !row.last() {
                self.step(row.end, false, false)
            } else {
                to
            }
        };
        self.move_to(to, extend, cx);
        self.goal = Some(goal);
    }

    /// Go to Line:Column, both from 0; no line: the caret's.
    pub fn go_to_line(&mut self, line: Option<usize>, column: usize, cx: &mut Context<Self>) {
        let Some(s) = self.source() else { return };
        let start = match line {
            Some(n) => s.line_offset(n),
            None => s.line_start(self.selection().head),
        };
        let end = s.text_end(start, s.line_end(start));
        if let Some(n) = line.filter(|n| self.loading.is_some() && *n >= s.lines().0) {
            // Shown when it is read; the last line known so far until then.
            self.wanted = Some((n, column));
        }
        self.go_to(s.advance(start, column, end), cx);
    }

    /// Line and column of the caret, from 1; the line only when it is known.
    pub fn position(&self) -> Option<(Option<usize>, usize)> {
        let s = self.source()?;
        let head = self.selection().head;
        let start = s.line_start(head);
        Some((s.line_number(start).map(|n| n + 1), s.distance(start, head) + 1))
    }

    /// The word, then the line, then everything.
    fn extend_selection(&mut self) {
        let Some(s) = self.source() else { return };
        let now = self.selection().range();
        let start = s.line_start(now.start);
        let line = start..s.text_end(start, s.line_end(now.end)).max(now.end);
        let word = self.word_at(now.start);
        let next = [word, line, s.start()..s.len()].into_iter().find(|r| r.start <= now.start && r.end >= now.end && *r != now);
        if let Some(r) = next {
            self.select(Selection { anchor: r.start, head: r.end });
        }
    }

    fn word_at(&self, at: usize) -> Range<usize> {
        if let Some(d) = &self.doc {
            return d.word_at(at);
        }
        match self.source() {
            Some(s) if s.encoding() == text::encoding::encoding_rs::UTF_8 => {
                let (from, near) = near(&s, at);
                let r = Doc::new(near, "\n").word_at(at - from);
                from + r.start..from + r.end
            }
            _ => at..at,
        }
    }

    // --- The mouse --------------------------------------------------------------------------

    pub(super) fn on_mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus);
        let Some(at) = self.place_at(e.position) else { return };
        self.goal = None;
        match e.click_count {
            2 => {
                let r = self.word_at(at);
                self.select(Selection { anchor: r.start, head: r.end });
            }
            n if n > 2 => {
                if let Some(s) = self.source() {
                    let (start, end) = (s.line_start(at), s.line_end(at));
                    self.select(Selection { anchor: start, head: (end + s.unit()).min(s.len()) });
                }
            }
            _ => {
                let anchor = if e.modifiers.shift { self.selection().anchor } else { at };
                self.select(Selection { anchor, head: at });
                self.dragging = true;
            }
        }
        cx.notify();
    }

    /// The caret goes to a line that is not selected, as in the editor.
    pub(super) fn on_right_click(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus);
        let Some(at) = self.place_at(e.position) else { return };
        if !self.selection().range().contains(&at) {
            self.select(Selection::caret(at));
        }
        cx.emit(BigEvent::Menu(e.position));
        cx.notify();
    }

    /// The text of the caret's line, less the end of one that is very long.
    pub fn caret_line_text(&self) -> Option<String> {
        const LONGEST: usize = 64 << 10;
        let s = self.source()?;
        let head = self.selection().head;
        let start = s.line_start(head);
        Some(s.text(start..s.line_end(head).min(start + LONGEST)))
    }

    // --- The clipboard ------------------------------------------------------------------------

    /// The selected text, or the caret's line; only the shown lines of a filtered log.
    fn copied(&self) -> Option<Result<String, usize>> {
        let s = self.source()?;
        let selection = self.selection();
        let r = if selection.is_empty() {
            let start = s.line_start(selection.head);
            start..(s.line_end(selection.head) + s.unit()).min(s.len())
        } else {
            selection.range()
        };
        let only = self.log.as_ref().filter(|_| self.mode == Mode::Log).and_then(|l| l.shown());
        let Some(only) = only else {
            return Some(if r.len() > COPY_LIMIT { Err(r.len()) } else { Ok(s.text(r)) });
        };
        let first = only.partition_point(|l| s.line_end(*l) < r.start);
        let mut out = String::new();
        for &line in only[first..].iter().take_while(|l| **l < r.end) {
            out += &s.text(line.max(r.start)..(s.line_end(line) + s.unit()).min(r.end));
            if out.len() > COPY_LIMIT {
                return Some(Err(r.len()));
            }
        }
        Some(Ok(out))
    }

    /// False: nothing was copied, so there is nothing to cut either.
    fn copy(&mut self, cx: &mut Context<Self>) -> bool {
        match self.copied() {
            Some(Ok(t)) => {
                remember_clip(&t);
                cx.write_to_clipboard(ClipboardItem::new_string(t));
                true
            }
            Some(Err(n)) => {
                let (size, limit) = (crate::file_open::size_label(n as u64), crate::file_open::size_label(COPY_LIMIT as u64));
                cx.emit(BigEvent::Status(trf("Not copied: {size} is selected, up to {limit} can be copied", &[("size", &size), ("limit", &limit)]), true));
                false
            }
            None => false,
        }
    }
}

/// The text around a place of a file in UTF-8, and where it starts.
fn near(s: &Source, at: usize) -> (usize, TextRope) {
    let from = s.floor(at.saturating_sub(NEAR));
    (from, TextRope::from_str(&s.text(from..s.floor(at + NEAR))))
}

impl BigView {
    fn utf16(&self, r: Range<usize>) -> Option<Range<usize>> {
        let rope = self.doc.as_ref()?.rope();
        let at = |b: usize| rope.char_to_utf16_cu(rope.byte_to_char(b.min(rope.len_bytes())));
        Some(at(r.start)..at(r.end))
    }

    fn bytes_of(&self, utf16: Range<usize>) -> Option<Range<usize>> {
        let rope = self.doc.as_ref()?.rope();
        let at = |u: usize| rope.char_to_byte(rope.utf16_cu_to_char(u.min(rope.len_utf16_cu())));
        Some(at(utf16.start)..at(utf16.end))
    }
}

impl EntityInputHandler for BigView {
    fn text_for_range(&mut self, range: Range<usize>, actual: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        // Input methods ask for a few words around the caret.
        let range = range.start..range.end.min(range.start + NEAR);
        let r = self.bytes_of(range.clone())?;
        *actual = Some(range);
        self.doc.as_ref().map(|d| d.text(r))
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let s = self.selection();
        Some(UTF16Selection { range: self.utf16(s.range())?, reversed: s.head < s.anchor })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.utf16(self.marked.clone()?)
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked = None;
    }

    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        crate::stall::key_handled();
        crate::paint_now::request(window);
        // Ctrl+letter without a shortcut arrives as a control character.
        if text.is_empty() || text.chars().any(|c| c.is_control() && c != '\t') || !self.may_edit(cx) {
            return;
        }
        let marked = self.marked.take();
        let Some(d) = &mut self.doc else { return };
        if let Some(m) = marked {
            d.selection = Selection { anchor: m.start, head: m.end };
        }
        d.insert(text);
        self.edited(cx);
    }

    fn replace_and_mark_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _: Option<Range<usize>>, _: &mut Window, cx: &mut Context<Self>) {
        if !self.may_edit(cx) {
            return;
        }
        let r = self.marked.take().or_else(|| range.and_then(|r| self.bytes_of(r)));
        let Some(d) = &mut self.doc else { return };
        if let Some(r) = r {
            d.selection = Selection { anchor: r.start, head: r.end };
        }
        let start = d.selection.range().start;
        d.insert(text);
        self.marked = (!text.is_empty()).then(|| start..start + text.len());
        self.edited(cx);
    }

    fn bounds_for_range(&mut self, _: Range<usize>, _: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let head = self.selection().head;
        let l = self.laid.as_ref()?;
        let i = l.rows.iter().position(|r| r.row.start <= head && head <= r.row.end)?;
        let at = point(l.text_x - px(self.scroll_x) + l.rows[i].x(head), l.bounds.top() + px(i as f32 * line_height() - self.offset));
        Some(Bounds::new(at, size(px(2.), px(line_height()))))
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}
