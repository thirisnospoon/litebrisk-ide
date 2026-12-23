//! Tables in Markdown files (`markdown::table` does the work on the text): Tab, Shift+Tab and
//! Enter go from cell to cell and add rows, the columns are lined up on the way and when the
//! caret leaves the table, rows copied from a spreadsheet become a table, and the table with
//! the caret has handles over its columns and by its row, each with a menu.

use super::{line_height, Editor, EditorEvent};
use crate::theme::Theme;
use gpui::prelude::*;
use gpui::{canvas, fill, point, px, size, AnyElement, Bounds, Context, CursorStyle, HitboxBehavior, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels};
use markdown::table::{self, Edited, Op, Step, Table};
use std::ops::Range;
use text::Selection;

/// Code fences are looked for in files up to this size; in larger ones every table counts.
const MAX_FENCE_SCAN: usize = 4 << 20;
/// How thick a handle is, and thicker under the mouse.
const THIN: f32 = 4.;
const THICK: f32 = 7.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    Column(usize),
    /// From the header's 0.
    Row(usize),
}

/// The table the caret is in, to line it up when it leaves.
#[derive(Default)]
pub(super) struct State {
    visit: Option<Visit>,
    hover: Option<Handle>,
}

struct Visit {
    /// The buffer's version when the caret came, and the last one seen with it inside.
    came: u64,
    seen: u64,
    line: usize,
    /// The first line of the table.
    first: usize,
}

/// A table and the caret in it.
struct Place {
    lines: Range<usize>,
    table: Table,
    row: usize,
    column: usize,
}

impl Editor {
    fn has_md_tables(&self) -> bool {
        settings::markdown_tables() && !self.is_field && self.read_error.is_none() && self.path.as_deref().is_some_and(crate::workspace::is_markdown_path)
    }

    fn table_lines(&self, line: usize) -> Option<Range<usize>> {
        table::find(self.buffer.len_lines(), line, |l| self.buffer.line(l))
    }

    fn in_code(&self, line: usize) -> bool {
        let rope = self.buffer.rope();
        if rope.len_bytes() > MAX_FENCE_SCAN {
            return false;
        }
        let mut open = None;
        for l in rope.lines().take(line) {
            // Only a line that starts with a fence matters: the others are not copied.
            if l.chars().find(|c| !matches!(c, ' ' | '\t' | '>')).is_some_and(|c| matches!(c, '`' | '~')) {
                open = table::fence_after(open, &l.to_string());
            }
        }
        open.is_some()
    }

    /// The table with the one caret there is, or with a selection inside one line.
    fn table_place(&self) -> Option<Place> {
        if !self.has_md_tables() || self.buffer.selections.len() != 1 {
            return None;
        }
        let s = self.buffer.primary();
        let ((from, _), (line, col)) = (self.buffer.pos_to_line_col(s.anchor), self.buffer.pos_to_line_col(s.head));
        let lines = self.table_lines(line).filter(|_| from == line)?;
        if self.in_code(lines.start) {
            return None;
        }
        let text: Vec<String> = lines.clone().map(|l| self.buffer.line(l)).collect();
        let at = line - lines.start;
        let (row, column) = table::cell_at(at, &text[at], super::char_to_byte(&text[at], col));
        Some(Place { table: Table::parse(&text)?, lines, row, column })
    }

    /// Writes the table's lines, those that changed; one step to undo.
    fn write_table(&mut self, lines: Range<usize>, new: &[String], caret: Option<(usize, Range<usize>)>) {
        let b = &mut self.buffer;
        let (mut edits, common) = (Vec::new(), lines.len().min(new.len()));
        for (i, text) in new.iter().enumerate().take(common) {
            let l = lines.start + i;
            if b.line(l) != *text {
                edits.push((b.line_start(l)..b.line_end(l), text.clone()));
            }
        }
        let last = b.line_end(lines.end - 1);
        if new.len() > common {
            edits.push((last..last, format!("\n{}", new[common..].join("\n"))));
        } else if lines.len() > common {
            edits.push((b.line_end(lines.start + common - 1)..last, String::new()));
        }
        b.own_undo_step(|b| {
            if !edits.is_empty() {
                b.replace_ranges(edits);
            }
            if let Some((line, bytes)) = caret {
                let start = b.line_start(lines.start + line);
                let text = &new[line];
                let at = |byte: usize| start + text[..byte].chars().count();
                b.set_selections(vec![Selection { anchor: at(bytes.start), head: at(bytes.end), goal_col: None }]);
            }
        });
    }

    fn write_edited(&mut self, lines: Range<usize>, e: Edited, cx: &mut Context<Self>) {
        self.write_table(lines, &e.lines, Some(e.caret));
        self.after_table_edit(cx);
    }

    fn after_table_edit(&mut self, cx: &mut Context<Self>) {
        self.track_table();
        self.ensure_caret_visible();
        cx.notify();
    }

    /// Tab, Shift+Tab and Enter in a table; false outside one.
    pub(super) fn table_key(&mut self, step: Step, cx: &mut Context<Self>) -> bool {
        let Some(mut p) = self.table_place() else { return false };
        // Enter before the table's first character makes room above it.
        let (_, col) = self.buffer.pos_to_line_col(self.buffer.primary().head);
        if step == Step::Down && col == 0 {
            return false;
        }
        match p.table.step(p.row, p.column, step) {
            Some(e) => self.write_edited(p.lines, e, cx),
            None => {
                // Enter in the empty row at the end: the row goes, the caret is after the table.
                let (last, mut lines) = (p.lines.end - 1, p.table.lines());
                lines.push(String::new());
                self.write_table(p.lines, &lines, None);
                let at = self.buffer.line_start(last);
                self.buffer.set_caret(at, false);
                self.after_table_edit(cx);
            }
        }
        true
    }

    /// Pastes rows of cells: over the table with the caret, or as a new table. False when the
    /// text is no table, or this is no place for one.
    pub(super) fn table_paste(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        if !self.has_md_tables() || self.buffer.selections.len() != 1 {
            return false;
        }
        let Some(rows) = table::copied_rows(text) else { return false };
        if let Some(mut p) = self.table_place() {
            let e = p.table.paste(p.row, p.column, &rows);
            self.write_edited(p.lines, e, cx);
            return true;
        }
        let r = self.buffer.primary().range();
        let ((line, col), (end_line, end_col)) = (self.buffer.pos_to_line_col(r.start), self.buffer.pos_to_line_col(r.end));
        let before: String = self.buffer.line(line).chars().take(col).collect();
        let after: String = self.buffer.line(end_line).chars().skip(end_col).collect();
        // In the middle of a sentence or of code it is only text.
        if !before.trim_matches([' ', '\t', '>']).is_empty() || !after.trim().is_empty() || self.in_code(line) {
            return false;
        }
        let Some(t) = Table::from_rows(&rows, &before) else { return false };
        let above = line > 0 && !self.buffer.line(line - 1).trim_matches([' ', '\t', '>']).is_empty();
        let mut lines = t.lines();
        // Under a line of text a table needs an empty one between them.
        if above {
            lines.insert(0, before.trim_end().to_string());
        }
        let start = r.start - col;
        let new = lines.join("\n");
        let end = start + new.chars().count();
        self.buffer.own_undo_step(|b| {
            b.replace_ranges(vec![(start..r.end, new)]);
            b.set_caret(end, false);
        });
        self.after_table_edit(cx);
        true
    }

    /// An entry of a handle's menu.
    pub fn table_op(&mut self, op: Op, cx: &mut Context<Self>) {
        let Some(mut p) = self.table_place() else { return };
        if let Some(e) = p.table.apply(op, (p.row, p.column)) {
            self.write_edited(p.lines, e, cx);
        }
    }

    /// Whether the menus of the table with the caret can do `op`, and a column's alignment.
    pub fn table_allows(&self, op: Op) -> bool {
        self.table_place().is_some_and(|p| p.table.allows(op))
    }

    pub fn table_align(&self, column: usize) -> Option<markdown::Align> {
        self.table_place().map(|p| p.table.align(column))
    }

    /// The cell with the caret, as (row, column), and where a menu for it goes.
    pub fn table_cell(&self) -> Option<(usize, usize, gpui::Point<Pixels>)> {
        let p = self.table_place()?;
        let l = self.layout.as_ref()?;
        let y = l.bounds.top() + px((self.row_of(p.lines.start) + 1) as f32 * line_height() - self.scroll_y);
        Some((p.row, p.column, point(l.caret_xy.map_or(l.text_left, |c| c.x), y.clamp(l.bounds.top(), l.bounds.bottom()))))
    }

    /// After every key and click: remembers the table the caret is in, and lines it up when
    /// the caret has left it changed.
    pub(super) fn track_table(&mut self) {
        if !self.has_md_tables() {
            return;
        }
        let version = self.buffer.version();
        let line = self.buffer.pos_to_line_col(self.buffer.primary().head).0;
        let here = self.table_lines(line);
        match (&mut self.md_table.visit, &here) {
            (Some(v), Some(r)) if v.first == r.start => {
                (v.seen, v.line) = (version, line);
                return;
            }
            _ => {}
        }
        // A change that was made elsewhere, or together with the move, is not looked into.
        let left = self.md_table.visit.take().filter(|v| v.seen == version && v.came != version);
        if let Some(lines) = left.and_then(|v| self.table_lines(v.line)).filter(|r| !self.in_code(r.start)) {
            let text: Vec<String> = lines.clone().map(|l| self.buffer.line(l)).collect();
            if let Some(t) = Table::parse(&text) {
                self.write_table(lines, &t.lines(), None);
            }
        }
        let version = self.buffer.version();
        self.md_table.visit = here.map(|r| Visit { came: version, seen: version, line, first: r.start });
    }

    /// Undo and Redo are not edits to line up after: that would drop what can be redone.
    pub(super) fn table_unchanged(&mut self) {
        self.md_table.visit = None;
    }

    /// Where the handles of the table with the caret are, from the text as it was just laid out.
    fn table_handles(&self) -> Vec<(Handle, Bounds<Pixels>)> {
        let (Some(l), Some(p)) = (self.layout.as_ref(), self.table_place()) else { return Vec::new() };
        let mut out = Vec::new();
        let y_of = |line: usize| {
            let y = l.bounds.top() + px(self.row_of(line) as f32 * line_height() - self.scroll_y);
            (y > l.bounds.top() - px(line_height()) && y < l.bounds.bottom()).then_some(y)
        };
        let (h, thick) = (px(line_height()), px(THICK));
        // Over the header, or over the first line that is on screen.
        let on_screen = p.lines.clone().filter(|i| *i != p.lines.start + 1).find_map(|i| Some((i, y_of(i)?)));
        if let Some((line, y)) = on_screen {
            let text = self.buffer.line(line);
            if let Some(shaped) = l.shaped(line) {
                let x = |byte: usize| l.text_x + shaped.x_for_index(self.display_byte(line, &text, byte));
                let pipes: Vec<usize> = std::iter::once(0).chain(table::cells(&text).iter().map(|c| c.end)).collect();
                for c in 0..p.table.columns().min(pipes.len() - 1) {
                    let from = if c == 0 { text.find('|').unwrap_or(0) } else { text[pipes[c]..].find('|').map_or(pipes[c], |i| pipes[c] + i) };
                    let to = text[pipes[c + 1]..].find('|').map_or(text.len(), |i| pipes[c + 1] + i);
                    let (a, b) = ((x(from) + l.char_w).max(l.text_left), x(to) - px(2.));
                    if b > a + px(6.) && a < l.bounds.right() {
                        let top = (y - thick).max(l.bounds.top());
                        out.push((Handle::Column(c), Bounds::new(point(a, top), size(b - a, thick))));
                    }
                }
            }
        }
        let line = p.lines.start + if p.row == 0 { 0 } else { p.row + 1 };
        if let Some(y) = y_of(line) {
            let x = l.text_x - thick - px(1.);
            if x >= l.text_left - thick - px(2.) {
                out.push((Handle::Row(p.row), Bounds::new(point(x, y + px(2.)), size(thick, h - px(4.)))));
            }
        }
        out
    }

    /// Painted over the text. A canvas after the text element sees the layout of this frame.
    pub(super) fn render_table_handles(&self, focused: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !focused || !self.has_md_tables() || self.md_table.visit.is_none() {
            return None;
        }
        let (this, that) = (cx.entity(), cx.entity());
        Some(
            canvas(
                move |_, window, cx| {
                    let handles = this.read(cx).table_handles();
                    handles.into_iter().map(|(h, b)| (h, window.insert_hitbox(b, HitboxBehavior::BlockMouseExceptScroll))).collect::<Vec<_>>()
                },
                move |_, handles, window, cx| {
                    let hover = that.read(cx).md_table.hover;
                    for (h, hitbox) in &handles {
                        let hot = hover == Some(*h);
                        let b = hitbox.bounds;
                        let thin = px(if hot { THICK } else { THIN });
                        let b = match h {
                            Handle::Column(_) => Bounds::new(point(b.left(), b.bottom() - thin), size(b.size.width, thin)),
                            Handle::Row(_) => Bounds::new(point(b.right() - thin, b.top()), size(thin, b.size.height)),
                        };
                        let color = if hot { Theme::accent() } else { Theme::scroll_thumb() };
                        window.paint_quad(fill(b, color).corner_radii(px(2.)));
                        window.set_cursor_style(CursorStyle::PointingHand, hitbox);
                    }
                    let at = move |p: gpui::Point<Pixels>| handles.iter().find(|(_, b)| b.bounds.contains(&p)).map(|(h, _)| *h);
                    let (ed, find) = (that.clone(), at.clone());
                    window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                        let now = find(e.position);
                        if phase.bubble() && ed.read(cx).md_table.hover != now {
                            ed.update(cx, |e, cx| {
                                e.md_table.hover = now;
                                cx.notify();
                            });
                        }
                    });
                    window.on_mouse_event(move |e: &MouseDownEvent, phase, _, cx| {
                        if !phase.bubble() || e.button == MouseButton::Middle {
                            return;
                        }
                        if let Some(h) = at(e.position) {
                            cx.stop_propagation();
                            that.update(cx, |_, cx| cx.emit(EditorEvent::TableMenu(h, e.position)));
                        }
                    });
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .into_any_element(),
        )
    }

    /// The handles as they were last drawn (smokes).
    #[cfg(feature = "smoke")]
    pub fn table_handle_list(&self) -> Vec<(Handle, Bounds<Pixels>)> {
        self.table_handles()
    }
}
