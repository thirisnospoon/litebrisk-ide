//! The menus of a Markdown table's handles (`editor/md_table.rs`): rows and columns added,
//! moved, deleted and aligned.

use super::menu_ui::Entry;
use super::Workspace;
use crate::editor::{Editor, TableHandle};
use gpui::{Context, Entity, Pixels, Point, Window};
use i18n::tr;
use markdown::table::Op;
use markdown::Align;
use std::rc::Rc;

impl Workspace {
    fn table_entry(&self, ed: &Entity<Editor>, label: &str, op: Op, cx: &Context<Self>) -> Entry {
        let enabled = ed.read(cx).table_allows(op);
        let ed = ed.clone();
        Entry::Item { label: label.into(), shortcut: String::new(), enabled, run: Rc::new(move |_, _, cx| ed.update(cx, |e, cx| e.table_op(op, cx))) }
    }

    fn table_row_entries(&self, ed: &Entity<Editor>, row: usize, cx: &Context<Self>) -> Vec<Entry> {
        let item = |label: &str, op: Op| self.table_entry(ed, label, op, cx);
        let mut v = Vec::new();
        // Nothing goes over the header, and there is always one.
        if row > 0 {
            v.push(item(tr("Insert Row Above"), Op::InsertRow(row)));
        }
        v.push(item(tr("Insert Row Below"), Op::InsertRow(row + 1)));
        if row > 0 {
            v.push(Entry::Separator);
            v.push(item(tr("Move Row Up"), Op::SwapRows(row - 1)));
            v.push(item(tr("Move Row Down"), Op::SwapRows(row)));
            v.push(Entry::Separator);
            v.push(item(tr("Delete Row"), Op::DeleteRow(row)));
        }
        v
    }

    fn table_column_entries(&self, ed: &Entity<Editor>, column: usize, cx: &Context<Self>) -> Vec<Entry> {
        let item = |label: &str, op: Op| self.table_entry(ed, label, op, cx);
        let now = ed.read(cx).table_align(column);
        let align = |label: &str, a: Align| item(&if now == Some(a) { format!("✓ {label}") } else { label.to_string() }, Op::Align(column, a));
        let mut v = vec![item(tr("Insert Column Left"), Op::InsertColumn(column)), item(tr("Insert Column Right"), Op::InsertColumn(column + 1)), Entry::Separator];
        if column > 0 {
            v.push(item(tr("Move Column Left"), Op::SwapColumns(column - 1)));
        }
        v.push(item(tr("Move Column Right"), Op::SwapColumns(column)));
        v.extend([
            Entry::Separator,
            align(tr("Default Alignment"), Align::None),
            align(tr("Align Left"), Align::Left),
            align(tr("Align Center"), Align::Center),
            align(tr("Align Right"), Align::Right),
            Entry::Separator,
            item(tr("Delete Column"), Op::DeleteColumn(column)),
        ]);
        v
    }

    pub(super) fn open_table_menu(&mut self, ed: Entity<Editor>, handle: TableHandle, at: Point<Pixels>, cx: &mut Context<Self>) {
        let v = match handle {
            TableHandle::Row(r) => self.table_row_entries(&ed, r, cx),
            TableHandle::Column(c) => self.table_column_entries(&ed, c, cx),
        };
        self.open_menu(at, v, cx);
    }

    /// Markdown Table Actions: both menus for the cell with the caret, without the mouse.
    pub(super) fn table_actions(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let place = self.active_editor().cloned().and_then(|e| {
            let (row, column, at) = e.read(cx).table_cell()?;
            Some((e, row, column, at))
        });
        let Some((ed, row, column, at)) = place else {
            self.status = tr("Put the caret in a table of a Markdown file").into();
            cx.notify();
            return;
        };
        let mut v = self.table_row_entries(&ed, row, cx);
        v.push(Entry::Separator);
        v.extend(self.table_column_entries(&ed, column, cx));
        self.open_menu(at, v, cx);
        if let Some(m) = &mut self.menu {
            m.selected = Some(0);
        }
    }
}
