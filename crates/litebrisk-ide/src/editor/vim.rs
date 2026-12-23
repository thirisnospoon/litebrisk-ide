//! Vim mode in the editor. The `vim` crate has the modes and the commands; here is what they
//! need of this editor (folds, wrapped rows, scrolling, the clipboard), the keys translated for
//! them, and what is drawn: the block caret, the matches, the command line.

use super::{char_to_byte, line_height, remember_clip, Editor, EditorEvent};
use crate::theme::Theme;
use gpui::{div, prelude::*, px, ClipboardItem, Context};
use i18n::trf;
use std::cell::RefCell;
use std::ops::Range;
use text::{Buffer, Selection};
use vim::{Definition, Event, Host, Key, Layout, Mode, PromptKind, Scroll, Shared, View, Vim};

thread_local! {
    /// Registers, macros and the last search are the same in all editors, which live on this
    /// thread.
    static SHARED: RefCell<Shared> = RefCell::default();
}

/// What the commands asked the IDE to do since the last call.
pub fn take_events() -> Vec<Event> {
    SHARED.with_borrow_mut(|s| std::mem::take(&mut s.events))
}

pub fn is_playing() -> bool {
    SHARED.with_borrow(Shared::is_playing)
}

/// The register a macro is being recorded in.
pub fn recording() -> Option<char> {
    SHARED.with_borrow(Shared::recording)
}

/// No editor can go on with the macro.
pub fn stop_macro() {
    SHARED.with_borrow_mut(Shared::stop);
}

/// What an editor keeps for Vim mode while it is on.
pub struct VimState {
    vim: Vim,
    /// The scroll position a search began at: Esc goes back to it.
    search_from: Option<f32>,
    /// The matches of the last search on the lines shown.
    marks: Marks,
}

#[derive(Default, PartialEq)]
struct MarksKey {
    version: u64,
    lines: Range<usize>,
    pattern: String,
    ignore_case: bool,
}

#[derive(Default)]
struct Marks {
    key: MarksKey,
    ranges: Vec<Range<usize>>,
}

/// The caret Vim mode draws instead of the thin one.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum VimCaret {
    Block,
    Underline,
}

/// The Ctrl keys that are Vim's in normal and visual mode (Settings › Editor › Vim). The others
/// stay the IDE's: Ctrl+C, Ctrl+S, Ctrl+Z, Ctrl+P...
const CTRL: &str = "abdefioruvwxy]";

/// A key press for the engine; None: not a key it knows, the IDE's shortcuts have it.
fn key_of(k: &gpui::Keystroke, layout: Layout) -> Option<Key> {
    let m = k.modifiers;
    // AltGr arrives as Ctrl+Alt with the character it types.
    let typed = crate::keys::typed_text(k).filter(|t| t.chars().count() == 1).and_then(|t| t.chars().next());
    if m.platform || (m.alt && !(m.control && typed.is_some())) {
        return None;
    }
    if m.control && !m.alt {
        if m.shift {
            return None;
        }
        return Some(match k.key.as_str() {
            "left" => Key::CtrlLeft,
            "right" => Key::CtrlRight,
            "home" => Key::CtrlHome,
            "end" => Key::CtrlEnd,
            s => {
                let mut c = s.chars();
                match (c.next(), c.next()) {
                    (Some(c), None) => Key::Ctrl(layout.position(c)),
                    _ => return None,
                }
            }
        });
    }
    let named = match k.key.as_str() {
        "escape" => Key::Esc,
        "enter" => Key::Enter,
        "tab" => Key::Tab,
        "backspace" => Key::Backspace,
        "delete" => Key::Delete,
        "insert" => Key::Insert,
        "left" => Key::Left,
        "right" => Key::Right,
        "up" => Key::Up,
        "down" => Key::Down,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        s => {
            let typed = typed?;
            // The key's letter comes from its place for every layout; other keys are looked up.
            let letter = s.chars().next().filter(|c| s.len() == 1 && c.is_ascii_alphabetic());
            let cmd = match letter {
                Some(c) if !typed.is_ascii() => {
                    if typed.is_uppercase() {
                        c.to_ascii_uppercase()
                    } else {
                        c
                    }
                }
                _ if layout == Layout::Latin && ('\u{400}'..='\u{52f}').contains(&typed) => Layout::Russian.position(typed),
                _ => layout.position(typed),
            };
            return Some(Key::Char { cmd, typed });
        }
    };
    // Shift+arrow selects, as everywhere in the IDE; the selection then is Vim's visual mode.
    (!m.shift).then_some(named)
}

/// The editor as the engine sees it.
struct Desk<'a, 'b> {
    ed: &'a mut Editor,
    cx: &'a mut Context<'b, Editor>,
    /// A command placed the view itself: it is not moved to the caret afterwards.
    scrolled: bool,
}

impl Host for Desk<'_, '_> {
    fn buffer(&self) -> &Buffer {
        &self.ed.buffer
    }

    fn buffer_mut(&mut self) -> &mut Buffer {
        &mut self.ed.buffer
    }

    fn editable(&self) -> bool {
        !self.ed.edits_blocked()
    }

    fn window(&self) -> (usize, usize) {
        let (top, lh) = (self.ed.scroll_target(), line_height());
        let first = self.ed.line_of_row((top / lh).ceil() as usize);
        let last = self.ed.line_of_row((((top + self.ed.text_height()) / lh).floor() as usize).saturating_sub(1));
        (first, last.max(first))
    }

    fn rows(&self) -> usize {
        ((self.ed.text_height() / line_height()) as usize).max(1)
    }

    fn shown_line(&self, line: usize, rows: isize) -> usize {
        let to = self.ed.fold_row_of(line).saturating_add_signed(rows);
        let mut line = to;
        for (a, z) in self.ed.hidden_lines() {
            if a > line {
                break;
            }
            line += z + 1 - a;
        }
        let last = View::new(&self.ed.buffer).last_line();
        if line > last {
            self.fold(last).0
        } else {
            line
        }
    }

    fn fold(&self, line: usize) -> (usize, usize) {
        // The hidden lines hang on the line before them.
        self.ed.hidden_lines().find(|(a, z)| *a <= line + 1 && line <= *z).map_or((line, line), |(a, z)| (a.saturating_sub(1), z))
    }

    fn display_move(&mut self, pos: usize, rows: isize, goal: Option<usize>) -> (usize, usize) {
        if !self.ed.wrap_active() {
            let v = View::new(&self.ed.buffer);
            let col = goal.unwrap_or_else(|| v.column(pos));
            let line = self.shown_line(v.line_of(pos), rows);
            return (v.at_column(line, col).unwrap_or_else(|| v.last_on(line)), col);
        }
        self.ed.refresh_wrap();
        let kept = std::mem::replace(&mut self.ed.buffer.selections, vec![Selection { goal_col: goal, ..Selection::caret(pos) }]);
        for _ in 0..rows.unsigned_abs().min(self.ed.display_rows()) {
            self.ed.wrap_move_vertical(rows < 0, false);
        }
        let s = std::mem::replace(&mut self.ed.buffer.selections, kept)[0];
        (View::new(&self.ed.buffer).clamp(s.head), s.goal_col.unwrap_or(0))
    }

    fn display_edge(&self, pos: usize, end: bool) -> usize {
        let b = &self.ed.buffer;
        let v = View::new(b);
        let (line, col) = b.pos_to_line_col(pos);
        if !self.ed.wrap_active() {
            return if end { v.last_on(line) } else { v.start(line) };
        }
        let (a, z) = self.ed.wrap_segment(line, self.ed.wrap_sub(line, col));
        v.start(line) + if end { z.saturating_sub(1).max(a) } else { a }
    }

    fn scroll(&mut self, how: Scroll, pos: usize) {
        self.scrolled = true;
        let ed = &mut *self.ed;
        let (h, lh) = (ed.text_height(), line_height());
        ed.refresh_wrap();
        let (line, col) = ed.buffer.pos_to_line_col(pos);
        let y = (ed.row_of(line) + ed.wrap_sub(line, col)) as f32 * lh;
        let shown = ed.begin_scroll();
        ed.scroll_y = match how {
            Scroll::Top => y,
            Scroll::Middle => y - ((h / lh / 2.).floor() * lh),
            Scroll::Bottom => y + lh - h,
            Scroll::Lines(n) => ed.scroll_y + n as f32 * lh,
        };
        ed.clamp_scroll();
        ed.end_scroll(shown, Editor::jump_duration());
    }

    fn clipboard(&mut self) -> Option<String> {
        self.cx.read_from_clipboard().and_then(|c| c.text())
    }

    fn set_clipboard(&mut self, text: String) {
        remember_clip(&text);
        self.cx.write_to_clipboard(ClipboardItem::new_string(text));
    }

    fn toggle_comment(&mut self, first: usize, last: usize) {
        let b = &mut self.ed.buffer;
        b.set_selections(vec![Selection { anchor: b.line_start(first), head: b.line_end(last), goal_col: None }]);
        if !self.ed.toggle_line_block_comment(self.cx) {
            let b = &mut self.ed.buffer;
            (b.comment_first_column, b.comment_space) = settings::line_comment_style();
            b.toggle_line_comment();
        }
    }

    fn definition(&mut self, pos: usize, class: bool) -> Option<Definition> {
        self.ed.reparse();
        let b = &self.ed.buffer;
        let v = View::new(b);
        let kinds: &[&str] = if class {
            &["class_definition", "class_declaration"]
        } else {
            &["function_definition", "function_declaration", "method_definition", "arrow_function"]
        };
        let byte = b.rope().char_to_byte(pos.max(v.first_nonblank(v.line_of(pos))));
        let root = self.ed.syntax.as_ref()?.tree()?.root_node();
        let mut node = root.descendant_for_byte_range(byte, byte)?;
        // A decorator belongs to what it decorates.
        while !kinds.contains(&node.kind()) {
            let inner = if node.kind() == "decorated_definition" { node.child_by_field_name("definition").filter(|d| kinds.contains(&d.kind())) } else { None };
            node = match inner {
                Some(d) => d,
                None => node.parent()?,
            };
        }
        let outer = node.parent().filter(|p| p.kind() == "decorated_definition").unwrap_or(node);
        let len = b.rope().len_bytes();
        let line = |byte: usize| b.rope().byte_to_line(byte.min(len));
        let last = line(outer.end_byte().saturating_sub(1)).min(v.last_line());
        let whole = v.start(line(outer.start_byte()))..v.whole(last).end;
        let body = node.child_by_field_name("body")?;
        let head = line(node.start_byte());
        let (mut a, mut z) = (line(body.start_byte()), line(body.end_byte().saturating_sub(1)).min(last));
        if v.ch(b.rope().byte_to_char(body.start_byte().min(len))) == '{' {
            // Between the braces.
            (a, z) = (a + 1, z.checked_sub(1)?);
        }
        // The body on the line of the `def` itself has no lines of its own.
        (a > head && a <= z).then(|| Definition { whole, body: v.start(a)..v.whole(z).end })
    }

    fn text_width(&self) -> Option<usize> {
        self.ed.right_margin
    }
}

impl Editor {
    /// Vim mode works in code editors: not in one-line fields, the commit message, consoles
    /// and notebook cells.
    pub fn vim_on(&self) -> bool {
        settings::vim_mode() && self.show_gutter && !self.is_field && !self.fit_height && self.read_error.is_none()
    }

    pub fn vim_mode(&self) -> Option<Mode> {
        self.vim.as_ref().map(|s| s.vim.mode())
    }

    /// The caret of normal and visual mode, which is on a character. None too after something
    /// else moved the carets, until `vim_sync` takes over.
    pub(super) fn vim_caret_pos(&self) -> Option<usize> {
        self.vim.as_ref().filter(|s| s.vim.is_synced(&self.buffer)).and_then(|s| s.vim.caret())
    }

    /// The columns of the character at `pos` with its combining marks; None on a tab and at
    /// the end of a line.
    pub(super) fn char_cols(&self, pos: usize) -> Option<Range<usize>> {
        let v = View::new(&self.buffer);
        let (line, col) = self.buffer.pos_to_line_col(pos);
        (pos < v.eol(line) && v.ch(pos) != '\t').then(|| col..v.next(pos) - v.start(line))
    }

    /// Smoke: the display row the block caret was painted on, and the drawn text under it.
    #[cfg(feature = "smoke")]
    pub fn vim_block_for_smoke(&self) -> Option<(usize, String)> {
        let l = self.layout.as_ref()?;
        let block = l.vim_block?;
        let row = (f32::from(block.top() - l.bounds.top()) + self.scroll_y) / line_height();
        let row = row.round() as usize;
        let line = self.line_of_row(row);
        let shaped = l.shaped(line)?;
        let text = self.buffer.line(line);
        let sub = row.saturating_sub(self.row_of(line));
        let x0 = match sub {
            0 => l.text_x,
            _ => {
                let (start, _) = self.wrap_segment(line, sub);
                l.text_x + l.char_w * self.wrap_indent(line) as f32 - shaped.x_for_index(self.display_byte(line, &text, super::char_to_byte(&text, start)))
            }
        };
        let under = |i: usize, c: char| {
            let mid = x0 + (shaped.x_for_index(i) + shaped.x_for_index(i + c.len_utf8())) / 2.;
            block.left() <= mid && mid < block.right()
        };
        Some((row, shaped.shaped.text.char_indices().filter(|(i, c)| under(*i, *c)).map(|(_, c)| c).collect()))
    }

    fn text_height(&self) -> f32 {
        self.layout.as_ref().map_or(600., |l| f32::from(l.bounds.size.height))
    }

    /// The engine with this editor as its host. True: a command placed the view itself.
    fn with_vim<R>(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Vim, &mut Desk, &mut Shared) -> R) -> (R, bool) {
        let state = self.vim.take();
        let mut desk = Desk { ed: self, cx, scrolled: false };
        let mut state = state.unwrap_or_else(|| Box::new(VimState { vim: Vim::new(&mut desk), search_from: None, marks: Marks::default() }));
        let mut shared = SHARED.take();
        let s = settings::current();
        shared.registers.use_clipboard = s.vim_clipboard;
        let mut leave = s.vim_escape.as_str().chars();
        shared.options.escape = leave.next().zip(leave.next()).map(|(a, z)| [a, z]);
        let r = f(&mut state.vim, &mut desk, &mut shared);
        let scrolled = desk.scrolled;
        SHARED.set(shared);
        self.vim = Some(state);
        (r, scrolled)
    }

    /// Run commands and keep what they show in view.
    fn run_vim<R>(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Vim, &mut Desk, &mut Shared) -> R) -> R {
        let (version, caret, y) = (self.buffer.version(), self.caret_pos(), self.scroll_target());
        let (r, scrolled) = self.with_vim(cx, f);
        let moved = self.caret_pos() != caret || self.buffer.version() != version;
        let Some(state) = self.vim.as_mut() else { return r };
        let prompt = state.vim.prompt().filter(|p| p.kind != PromptKind::Command);
        let found = prompt.and_then(|p| p.found.clone());
        let from = if prompt.is_some() { Some(*state.search_from.get_or_insert(y)) } else { state.search_from.take() };
        match (found, from) {
            (Some(m), _) => self.vim_show_place(m.start),
            // Nothing found yet, or the search was given up.
            (None, Some(y)) if !moved => {
                let shown = self.begin_scroll();
                self.scroll_y = y;
                self.clamp_scroll();
                self.end_scroll(shown, Self::jump_duration());
            }
            _ if moved && !scrolled => self.ensure_caret_visible(),
            _ => {}
        }
        cx.notify();
        r
    }

    /// Scroll to a match while its pattern is still being typed.
    fn vim_show_place(&mut self, pos: usize) {
        let (line, _) = self.buffer.pos_to_line_col(pos);
        let (y, h, lh) = (self.row_of(line) as f32 * line_height(), self.text_height(), line_height());
        let shown = self.begin_scroll();
        if y < self.scroll_y || y + 2. * lh > self.scroll_y + h {
            self.scroll_y = (y - h / 3.).max(0.);
            self.clamp_scroll();
        }
        self.end_scroll(shown, Self::jump_duration());
    }

    /// Before a frame of the focused editor: take over what a click or an action did to the
    /// caret, or forget everything when the mode was switched off.
    pub(super) fn vim_sync(&mut self, cx: &mut Context<Self>) {
        if !self.vim_on() {
            if self.vim.is_some() {
                self.with_vim(cx, |v, host, shared| v.reset(host, shared));
                self.vim = None;
            }
            return;
        }
        // A selection being dragged is taken over at its end.
        if self.selecting || self.drag.is_some() {
            return;
        }
        let place = std::mem::take(&mut self.selection_is_place);
        if self.vim.as_ref().is_some_and(|s| s.vim.is_synced(&self.buffer)) && !(self.template_active() && !self.vim_typing()) {
            return;
        }
        let template = self.template_active();
        self.with_vim(cx, |v, host, _| {
            if template {
                v.start_insert(host);
            }
            v.sync(host, !place);
        });
    }

    pub(super) fn vim_typing(&self) -> bool {
        self.vim_mode().is_some_and(Mode::is_typing)
    }

    /// A key press in this editor. False: the IDE's shortcuts and the text input have it.
    pub fn vim_key(&mut self, k: &gpui::Keystroke, cx: &mut Context<Self>) -> bool {
        self.vim_sync(cx);
        let layout = Layout::from_id(cx.keyboard_layout().id());
        let Some(key) = key_of(k, layout) else { return false };
        let (typing, pending) = self.vim.as_ref().map_or((false, false), |s| (s.vim.mode().is_typing(), s.vim.has_pending()));
        match key {
            // Characters of insert mode, of replace mode and of the command line come as text.
            Key::Char { .. } if typing || self.vim.as_ref().is_some_and(|s| s.vim.prompt().is_some()) => return false,
            Key::Ctrl('v') if pending && self.vim.as_ref().is_some_and(|s| s.vim.prompt().is_some()) => {
                let line = cx.read_from_clipboard().and_then(|c| c.text()).and_then(|t| t.lines().next().map(str::to_string));
                return self.vim_text(&line.unwrap_or_default(), cx);
            }
            Key::Ctrl('[') => {}
            Key::Ctrl(c) if typing || !(pending || (settings::current().vim_ctrl_keys && CTRL.contains(c))) => return false,
            _ => {}
        }
        // Popups close first; the mode stays.
        if matches!(key, Key::Esc | Key::Ctrl('[')) && (self.vcs_popup.take().is_some() || self.close_insight() || self.clear_asked_results(cx)) {
            cx.notify();
            return true;
        }
        if matches!(key, Key::Esc | Key::Ctrl('[')) && typing {
            self.end_template();
        }
        let taken = self.run_vim(cx, |v, host, shared| v.key(key, host, shared));
        if taken {
            self.hover = None;
            self.caret_tip = None;
            self.type_ghost = None;
            self.insight.doc = None;
        }
        taken
    }

    /// Text from the keyboard or an input method. False: it is typed as usual.
    pub(super) fn vim_text(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        self.vim_sync(cx);
        let taken = self.run_vim(cx, |v, host, shared| v.text(text, host, shared));
        if taken {
            self.insight.completion = None;
            cx.emit(EditorEvent::Vim);
        }
        taken
    }

    /// Go on with a macro after the IDE did what it asked for.
    pub fn vim_play(&mut self, cx: &mut Context<Self>) {
        self.vim_sync(cx);
        self.run_vim(cx, |v, host, shared| v.play(host, shared));
    }

    /// False: there was nothing to undo.
    pub fn vim_undo(&mut self, count: usize, redo: bool, cx: &mut Context<Self>) -> bool {
        self.run_vim(cx, |v, host, _| v.undo(count, redo, host))
    }

    /// The mode for the status bar, with the keys of an unfinished command and the register
    /// that is recorded: `NORMAL  2d`.
    pub fn vim_status(&self) -> Option<String> {
        if !self.vim_on() {
            return None;
        }
        let state = self.vim.as_ref();
        let mode = match state.map(|s| s.vim.mode()).unwrap_or_default() {
            Mode::Normal => "NORMAL",
            Mode::Insert => "INSERT",
            Mode::Replace => "REPLACE",
            Mode::Visual => "VISUAL",
            Mode::VisualLine => "V-LINE",
            Mode::VisualBlock => "V-BLOCK",
        };
        let pending = state.map(|s| s.vim.pending()).unwrap_or_default();
        let recording = recording().map(|c| format!("@{c}"));
        Some([Some(mode.to_string()), recording, (!pending.is_empty()).then_some(pending)].into_iter().flatten().collect::<Vec<_>>().join("  "))
    }

    /// The shape of the caret; None: the thin one.
    pub(super) fn vim_caret(&self) -> Option<VimCaret> {
        match self.vim.as_ref()?.vim.mode() {
            Mode::Insert => None,
            Mode::Replace => Some(VimCaret::Underline),
            _ => Some(VimCaret::Block),
        }
    }

    /// The bytes of the text under the block caret when it is on `line`, to draw them in the
    /// background's colour.
    pub(super) fn vim_block_on(&self, line: usize) -> Option<Range<usize>> {
        let pos = self.vim_caret_pos()?;
        let (at, _) = self.buffer.pos_to_line_col(pos);
        let cols = self.char_cols(pos).filter(|_| at == line)?;
        let start = self.buffer.line_start(line);
        let rope = self.buffer.rope();
        Some(rope.char_to_byte(start + cols.start)..rope.char_to_byte(start + cols.end))
    }

    /// Numbers are counted from the caret's line.
    pub(super) fn vim_relative_numbers(&self) -> bool {
        self.vim_on() && settings::current().vim_relative_numbers
    }

    /// The matches of the last search, or of the pattern being typed, on `lines`.
    pub(super) fn update_vim_marks(&mut self, lines: Range<usize>) {
        let Some(state) = self.vim.as_mut() else { return };
        SHARED.with_borrow(|shared| {
            let typed = state.vim.prompt().and_then(|p| p.pattern(shared.options.case));
            let Some(p) = typed.as_ref().or(shared.highlighted()) else {
                state.marks = Marks::default();
                return;
            };
            let (pattern, ignore_case) = p.id();
            let key = MarksKey { version: self.buffer.version(), lines, pattern: pattern.into(), ignore_case };
            if state.marks.key != key {
                let v = View::new(&self.buffer);
                let ranges = p.visible(&v, key.lines.start..key.lines.end.min(v.last_line() + 1));
                state.marks = Marks { key, ranges };
            }
        });
    }

    /// The matches to draw; true: the one that the caret, the typed pattern or the question of
    /// `:s///c` is at.
    pub(super) fn vim_matches(&self) -> Vec<(Range<usize>, bool)> {
        let Some(s) = self.vim.as_ref() else { return Vec::new() };
        let asked = s.vim.confirm().and_then(|c| c.current()).map(|(r, _)| r);
        let at = match &asked {
            Some(r) => Some(r.start),
            None => s.vim.prompt().and_then(|p| p.found.as_ref()).map(|r| r.start).or(s.vim.caret()),
        };
        let marked = s.marks.ranges.iter().filter(|r| asked.as_ref() != Some(*r)).map(|r| (r.clone(), at == Some(r.start)));
        marked.chain(asked.clone().map(|r| (r, true))).collect()
    }

    /// The line at the bottom where `:`, `/` and `?` are typed, or the question of `:s///c`.
    pub(super) fn render_vim_line(&self) -> Option<gpui::AnyElement> {
        let vim = &self.vim.as_ref()?.vim;
        let line = || {
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(px(line_height()))
                .px(px(8.))
                .flex()
                .items_center()
                .overflow_hidden()
                .whitespace_nowrap()
                .bg(Theme::panel())
                .border_t_1()
                .border_color(Theme::border())
                .text_color(Theme::text())
                .text_size(px(settings::font_size()))
                .font_family(settings::editor_font())
        };
        if let Some((at, with)) = vim.confirm().and_then(|c| c.current()) {
            let (l, _) = self.buffer.pos_to_line_col(at.start);
            // The replacement can have parts of the text in it.
            let hidden = self.secrets_of(l, &self.buffer.line(l)).iter().any(|s| s.clear.iter().any(|k| *k < 1.));
            let shown = if hidden { "\u{2026}".to_string() } else { with.chars().take(60).collect() };
            let question = trf("Replace with \u{201c}{text}\u{201d}? y: yes, n: no, a: all, l: this one and stop, q: stop", &[("text", &shown)]);
            return Some(line().child(question).into_any_element());
        }
        let p = vim.prompt()?;
        let at = char_to_byte(&p.text, p.caret);
        let caret = div().w(px(2.)).h(px(settings::font_size() * 1.2)).flex_shrink_0().bg(Theme::caret());
        // The end of a long line stays in view: the part before the caret gives way.
        Some(
            line()
                .child(div().flex_shrink_0().child(p.sign().to_string()))
                .child(div().min_w_0().flex().justify_end().overflow_hidden().child(p.text[..at].to_string()))
                .child(caret)
                .child(p.text[at..].to_string())
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stroke(key: &str, typed: Option<&str>, mods: gpui::Modifiers) -> gpui::Keystroke {
        gpui::Keystroke { modifiers: mods, key: key.into(), key_char: typed.map(Into::into) }
    }

    #[test]
    fn keys_of_other_layouts_are_commands_by_position() {
        let none = gpui::Modifiers::default();
        let ctrl = gpui::Modifiers { control: true, ..none };
        let shift = gpui::Modifiers { shift: true, ..none };
        let key = |k: &str, t: Option<&str>, m, l| key_of(&stroke(k, t, m), l);
        let ch = |cmd, typed| Some(Key::Char { cmd, typed });
        assert_eq!(key("d", Some("d"), none, Layout::Latin), ch('d', 'd'));
        assert_eq!(key("d", Some("D"), shift, Layout::Latin), ch('D', 'D'));
        assert_eq!(key("space", None, none, Layout::Latin), ch(' ', ' '));
        // Windows names the letter keys by their place, the others by what they type.
        assert_eq!(key("d", Some("в"), none, Layout::Russian), ch('d', 'в'));
        assert_eq!(key("s", Some("і"), none, Layout::Ukrainian), ch('s', 'і'));
        assert_eq!(key("w", Some("Ц"), shift, Layout::Latin), ch('W', 'Ц'));
        assert_eq!(key("ж", Some("Ж"), shift, Layout::Russian), ch(':', 'Ж'));
        assert_eq!(key("ж", Some("ж"), none, Layout::Latin), ch(';', 'ж'));
        assert_eq!(key(";", Some(";"), none, Layout::Russian), ch('$', ';'));
        assert_eq!(key("х", None, ctrl, Layout::Russian), Some(Key::Ctrl('[')));
        // A French or German keyboard: the command is the character it types.
        assert_eq!(key("a", Some("a"), none, Layout::Latin), ch('a', 'a'));
        assert_eq!(key("ü", Some("ü"), none, Layout::Latin), ch('ü', 'ü'));
        assert_eq!(key("7", Some("{"), gpui::Modifiers { control: true, alt: true, ..none }, Layout::Latin), ch('{', '{'));
        // The IDE's own.
        assert_eq!(key("j", None, gpui::Modifiers { alt: true, ..none }, Layout::Latin), None);
        assert_eq!(key("left", None, shift, Layout::Latin), None);
        assert_eq!(key("f3", None, none, Layout::Latin), None);
        assert_eq!(key("z", None, gpui::Modifiers { control: true, shift: true, ..none }, Layout::Latin), None);
    }
}
