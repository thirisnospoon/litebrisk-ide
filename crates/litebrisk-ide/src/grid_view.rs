//! Result grid: query output in the Services window and "Edit Data" tabs.
//! Only visible rows are built (uniform_list), so a 500-row page costs the same as 20.
//!
//! - Pages: ◀ ▶ in the header, the page size (a setting) next to them.
//! - Sort by a header click and a WHERE field, on a table's tab and on a console's results
//!   (which are then queried as `SELECT * FROM (statement)`).
//! - A table with a primary key can be edited: Enter or a double click
//!   edits a cell, Alt+Insert adds a row, Ctrl+Y deletes rows, Ctrl+Alt+N sets NULL. The
//!   changes stay in the grid until Ctrl+Enter (or Submit) shows their SQL and runs it in one
//!   transaction; Ctrl+Alt+Z reverts them.
//! - Shift+arrows or Shift+click select a range; Ctrl+C copies it as tab-separated values.
//!   Export writes all rows of the result as CSV, JSON or SQL INSERTs.
//! - The same grid shows the rows of a CSV file ([`FileRows`], from `csv_view.rs`): read from
//!   the file's text as they come into view, for viewing only.
//! - Dragging a header's right edge sets the column's width, a double click there fits it.

use crate::editor::{column_color, masked_value, Editor};
use crate::scrollbar::{scrollbar, BarState, Source, BAR};
use crate::theme::{mono_font, ui_font, Theme};
use crate::ui_kit;
use db::{Driver, QueryOutput, RowChange, TableView};
use tabular::compare::{Mark, Status};
use gpui::prelude::*;
use gpui::{
    div, px, uniform_list, App, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, Keystroke, MouseButton, MouseMoveEvent,
    ScrollHandle, ScrollStrategy, Task, UniformListScrollHandle, Window,
};
use i18n::{tr, trf};
use std::collections::{BTreeSet, HashMap};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

const ROW_H: f32 = 22.;
const NUM_W: f32 = 52.;
const CHAR_W: f32 = 7.0;
const MIN_COL_W: f32 = 56.;
const MAX_COL_W: f32 = 420.;
/// Columns are built this far outside the view too.
const OVERSCAN: f32 = 200.;
/// A cell of a file is read up to this many characters to be drawn.
const CELL_CHARS: usize = 400;
/// More rows than this are copied in the background.
const COPY_ROWS: usize = 5000;
/// The page sizes the header's chip steps through.
const PAGE_SIZES: [u32; 5] = [100, 500, 1000, 5000, 20000];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportFormat {
    Csv,
    Json,
    Inserts,
}

impl ExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            ExportFormat::Csv => "csv",
            ExportFormat::Json => "json",
            ExportFormat::Inserts => "sql",
        }
    }
}

pub enum GridEvent {
    Reload,
    Cancel,
    /// The sort or filter changed: run [`GridView::table_query`].
    Query,
    /// Show the page starting after this many rows.
    Page(usize),
    /// Run these statements in one transaction (the reviewed changes).
    Submit(Vec<db::Statement>),
    /// Write all rows of the result to this file.
    Export(ExportFormat, PathBuf),
    /// A click on a header of a file's column: sort by it.
    SortFile(usize),
    /// Enter or a double click in a cell of a file, or of a store whose values are shown apart:
    /// (shown row, column).
    Open(usize, usize),
}

/// The rows of a CSV file.
pub struct FileRows {
    /// Of two compared tables: what each row is, by its place below the header.
    pub marks: Option<Arc<Vec<Mark>>>,
    pub table: Arc<tabular::Table>,
    /// The rows to show, in order; None for all of them as they stand in the file.
    pub order: Option<Arc<Vec<u32>>>,
    /// The first row holds the names of the columns.
    pub header: bool,
    pub names: Vec<String>,
    /// Columns of numbers stand on the right.
    pub numeric: Vec<bool>,
    pub sort: Option<tabular::Sort>,
}

impl FileRows {
    pub fn len(&self) -> usize {
        self.order.as_ref().map_or(self.table.len().saturating_sub(self.header as usize), |o| o.len())
    }

    /// The table's row that is shown in row `r`.
    pub fn row(&self, r: usize) -> usize {
        self.order.as_ref().map_or(r + self.header as usize, |o| o[r] as usize)
    }

    fn mark(&self, r: usize) -> Option<&Mark> {
        self.marks.as_ref()?.get(self.row(r).checked_sub(self.header as usize)?)
    }

    /// A cell as it is drawn (smokes).
    #[cfg(feature = "smoke")]
    pub fn shown(&self, r: usize, c: usize) -> Option<String> {
        self.cells(r, c..c + 1).pop().flatten()
    }

    /// The cells of a shown row in `columns` as they are drawn; None where the row has fewer.
    fn cells(&self, r: usize, columns: Range<usize>) -> Vec<Option<String>> {
        let hide = settings::hide_secrets();
        let mut fields = self.table.fields(self.row(r)).skip(columns.start);
        columns
            .map(|c| {
                let text = self.table.preview(fields.next()?, CELL_CHARS);
                Some(if hide { masked_value(&self.names[c], &text) } else { text })
            })
            .collect()
    }
}

/// The width of a column whose longest text has `chars` characters.
pub fn fit_width(chars: usize) -> f32 {
    (chars as f32 * CHAR_W + 18.).clamp(MIN_COL_W, MAX_COL_W)
}

pub enum GridState {
    Empty,
    Running { sql: String, since: Instant },
    Done { out: Arc<QueryOutput>, message: String },
    Failed(String),
}

/// Changes made in the grid and not submitted yet.
#[derive(Default)]
struct Edits {
    /// (row, column) of a loaded row → its new value (`None`: NULL).
    cells: HashMap<(usize, usize), Option<String>>,
    deleted: BTreeSet<usize>,
    /// New rows; a cell left alone (`None`) gets the column's default.
    added: Vec<Vec<Option<Option<String>>>>,
}

impl Edits {
    fn is_empty(&self) -> bool {
        self.cells.is_empty() && self.deleted.is_empty() && self.added.is_empty()
    }
}

/// How a cell is drawn.
enum Cell {
    Value(Option<String>, bool),
    Default,
}

pub struct GridView {
    pub title: String,
    /// Data source id and query, for reload (Ctrl+F5) and the tab title.
    pub source: Option<(String, String)>,
    pub state: GridState,
    /// Sort and WHERE filter: a table's data tab, or a console's results (with `base`).
    pub table: Option<TableView>,
    pub driver: Option<Driver>,
    /// The table's primary key columns; editing needs them.
    pub pk: Vec<String>,
    /// Where Export suggests saving (the project).
    pub export_dir: Option<PathBuf>,
    /// The next result is a console's: offer sort and filter around its statement.
    pub fresh_console: bool,
    filter: Option<Entity<Editor>>,
    debounce: Option<Task<()>>,
    /// The console file and the line and column (0-based) where the statement starts, to put
    /// the caret on an error.
    pub origin: Option<(PathBuf, usize, usize)>,
    edits: Edits,
    /// The cell being edited and its field.
    editing: Option<(usize, usize, Entity<Editor>)>,
    /// The SQL of the changes, shown before they run.
    preview: Option<Vec<db::Statement>>,
    export_open: bool,
    /// A message over the result's summary (a failed submit, "Read-only", an export).
    note: Option<(String, bool)>,
    focus: FocusHandle,
    sel: (usize, usize),
    /// The other corner of a range selection.
    anchor: Option<(usize, usize)>,
    widths: Vec<f32>,
    /// A header's edge being dragged: (column, the pointer's x at the start, the width then).
    resize: Option<(usize, f32, f32)>,
    scroll: UniformListScrollHandle,
    hscroll: ScrollHandle,
    bar: BarState,
    file: Option<FileRows>,
}

impl EventEmitter<GridEvent> for GridView {}

fn one_line(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (n, c) in s.chars().enumerate() {
        if n >= max_chars {
            out.push('…');
            break;
        }
        out.push(match c {
            '\n' => '⏎',
            '\r' | '\t' => ' ',
            c => c,
        });
    }
    out
}

fn field(text: &str, cx: &mut Context<GridView>) -> Entity<Editor> {
    cx.new(|cx| {
        let mut e = Editor::scratch(text, cx);
        e.buffer.auto_pairs = false;
        e.is_field = true;
        e
    })
}

impl GridView {
    pub fn new(title: impl Into<String>, cx: &mut Context<Self>) -> Self {
        Self {
            title: title.into(),
            source: None,
            state: GridState::Empty,
            table: None,
            driver: None,
            pk: Vec::new(),
            export_dir: None,
            fresh_console: false,
            filter: None,
            debounce: None,
            origin: None,
            edits: Edits::default(),
            editing: None,
            preview: None,
            export_open: false,
            note: None,
            focus: cx.focus_handle(),
            sel: (0, 0),
            anchor: None,
            widths: Vec::new(),
            resize: None,
            scroll: UniformListScrollHandle::new(),
            hscroll: ScrollHandle::new(),
            bar: BarState::default(),
            file: None,
        }
    }

    /// Sort and filter this grid with `view` (a table, or a console statement as its `base`).
    pub fn set_table(&mut self, view: TableView, driver: Driver, cx: &mut Context<Self>) {
        match &self.filter {
            Some(f) => {
                let text = view.filter.clone();
                f.update(cx, |e, cx| {
                    e.buffer.set_text(&text);
                    cx.notify();
                });
            }
            None => {
                let f = field(&view.filter, cx);
                cx.observe(&f, |this: &mut Self, f, cx| this.filter_changed(f, cx)).detach();
                self.filter = Some(f);
            }
        }
        self.table = Some(view);
        self.driver = Some(driver);
    }

    /// The WHERE field (for the smoke test and focus).
    #[cfg(feature = "smoke")]
    pub fn filter_field(&self) -> Option<Entity<Editor>> {
        self.filter.clone()
    }

    fn filter_text(&self, cx: &App) -> Option<String> {
        Some(self.filter.as_ref()?.read(cx).text_string().replace(['\r', '\n'], " ").trim().to_string())
    }

    /// The filter as typed: run it once typing pauses (or at once on Enter).
    fn filter_changed(&mut self, _: Entity<Editor>, cx: &mut Context<Self>) {
        let Some(text) = self.filter_text(cx) else { return };
        if self.table.as_ref().is_none_or(|t| t.filter == text) {
            return;
        }
        self.debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(900)).await;
            let _ = this.update(cx, |this, cx| this.apply_filter(text, cx));
        }));
    }

    fn apply_filter(&mut self, text: String, cx: &mut Context<Self>) {
        self.debounce = None;
        if let Some(t) = &mut self.table {
            if t.filter != text {
                t.filter = text;
                cx.emit(GridEvent::Query);
            }
        }
    }

    /// The query with the sort and filter.
    pub fn table_query(&self) -> Option<String> {
        Some(self.table.as_ref()?.query(self.driver?))
    }

    /// A header click: ascending, descending, unsorted.
    pub fn sort_by(&mut self, col: usize, cx: &mut Context<Self>) {
        // Redis gives its keys in no order.
        if self.driver == Some(Driver::Redis) {
            return;
        }
        let Some(name) = self.output().and_then(|o| o.columns.get(col).cloned()) else { return };
        if let Some(t) = &mut self.table {
            t.cycle_sort(&name);
            cx.emit(GridEvent::Query);
        }
    }

    /// The first row's offset and whether there is a next page.
    fn paging(&self) -> Option<(usize, bool)> {
        let o = self.output()?;
        (o.offset > 0 || o.truncated).then_some((o.offset, o.truncated))
    }

    /// The next page (▶), if there is one.
    #[cfg(feature = "smoke")]
    pub fn next_page(&self, cx: &mut Context<Self>) -> bool {
        match (self.paging(), self.output()) {
            (Some((offset, true)), Some(o)) => {
                cx.emit(GridEvent::Page(offset + o.rows.len()));
                true
            }
            _ => false,
        }
    }

    /// Step the page size (a setting for all grids) and load the page again.
    fn cycle_page_size(&mut self, cx: &mut Context<Self>) {
        let now = settings::db_page_size() as u32;
        let next = PAGE_SIZES.iter().copied().find(|n| *n > now).unwrap_or(PAGE_SIZES[0]);
        if let Err(e) = settings::set_db_page_size(next) {
            self.note = Some((trf("Cannot save the page size: {error}", &[("error", &e.to_string())]), true));
        }
        if let Some(o) = self.output() {
            cx.emit(GridEvent::Page(o.offset));
        }
        cx.notify();
    }

    pub fn is_running(&self) -> bool {
        matches!(self.state, GridState::Running { .. })
    }

    pub fn set_running(&mut self, sql: &str, cx: &mut Context<Self>) {
        self.state = GridState::Running { sql: sql.trim().to_string(), since: Instant::now() };
        self.note = None;
        cx.notify();
        // Tick the elapsed time while waiting.
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
            let running = this.update(cx, |g, cx| {
                cx.notify();
                g.is_running()
            });
            if !matches!(running, Ok(true)) {
                break;
            }
        })
        .detach();
    }

    /// Show a statement's output; for row-less statements show the message only. Unsubmitted
    /// changes of the old rows are dropped.
    pub fn set_output(&mut self, out: QueryOutput, message: String, cx: &mut Context<Self>) {
        let ncol = out.columns.len();
        self.widths = (0..ncol)
            .map(|c| {
                let mut w = out.columns[c].chars().count();
                for r in out.rows.iter().take(200) {
                    let n = r[c].as_ref().map_or(6, |v| v.chars().count().min(60));
                    w = w.max(n);
                }
                fit_width(w)
            })
            .collect();
        self.sel = (0, 0);
        self.anchor = None;
        self.edits = Edits::default();
        self.editing = None;
        self.preview = None;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.hscroll.set_offset(gpui::point(px(0.), px(0.)));
        self.state = GridState::Done { out: Arc::new(out), message };
        cx.notify();
    }

    /// Show the rows of a file. The widths change with the columns only, so an edit or another
    /// order keeps those set by hand.
    pub fn set_file(&mut self, rows: FileRows, widths: Vec<f32>, cx: &mut Context<Self>) {
        if self.file.as_ref().is_none_or(|f| f.names != rows.names) {
            self.widths = widths;
        }
        self.sel = (self.sel.0.min(rows.len().saturating_sub(1)), self.sel.1.min(rows.names.len().saturating_sub(1)));
        self.anchor = None;
        self.file = Some(rows);
        cx.notify();
    }

    /// Forget the file's rows (its text is another one now).
    pub fn clear_file(&mut self) {
        self.file = None;
    }

    pub fn file(&self) -> Option<&FileRows> {
        self.file.as_ref()
    }

    /// The column's width that fits what is in view (and its name).
    fn fit_column(&mut self, c: usize, cx: &mut Context<Self>) {
        let name = self.column_name(c).chars().count() + 3;
        let first = (-f32::from(self.scroll.0.borrow().base_handle.offset().y) / ROW_H) as usize;
        let out = self.output().cloned();
        let chars = (first..(first + 200).min(self.row_count())).map(|r| match (&self.file, &out) {
            (Some(f), _) => f.cells(r, c..c + 1).pop().flatten().map_or(0, |t| t.chars().count()),
            (None, Some(o)) => match self.cell(o, r, c) {
                Cell::Value(Some(v), _) => v.chars().count(),
                _ => 9,
            },
            _ => 0,
        });
        let w = fit_width(chars.fold(name, usize::max));
        if let Some(x) = self.widths.get_mut(c) {
            *x = w;
        }
        cx.notify();
    }

    pub fn set_error(&mut self, e: String, cx: &mut Context<Self>) {
        self.state = GridState::Failed(e);
        cx.notify();
    }

    /// A submit failed: the changes stay for another try.
    pub fn submit_failed(&mut self, e: String, cx: &mut Context<Self>) {
        self.note = Some((e, true));
        self.preview = None;
        cx.notify();
    }

    pub fn set_note(&mut self, note: String, error: bool, cx: &mut Context<Self>) {
        self.note = Some((note, error));
        cx.notify();
    }

    pub fn output(&self) -> Option<&Arc<QueryOutput>> {
        match &self.state {
            GridState::Done { out, .. } if out.has_rows() => Some(out),
            _ => None,
        }
    }

    /// The SQL shown before a submit, and the header's note (for the smoke test).
    #[cfg(feature = "smoke")]
    pub fn preview_sql(&self) -> Option<Vec<String>> {
        Some(self.preview.as_ref()?.iter().map(|s| s.shown.clone()).collect())
    }

    #[cfg(feature = "smoke")]
    pub fn note_text(&self) -> Option<&str> {
        self.note.as_ref().map(|n| n.0.as_str())
    }

    pub fn has_changes(&self) -> bool {
        !self.edits.is_empty()
    }

    // --- Cells, selection, clipboard -------------------------------------------------------

    #[cfg(feature = "smoke")]
    pub fn rows_for_smoke(&self) -> usize {
        self.row_count()
    }

    /// The rows or the error; None while it runs.
    #[cfg(feature = "smoke")]
    #[allow(clippy::type_complexity)]
    pub fn result_for_smoke(&self) -> Option<Result<Vec<Vec<Option<String>>>, String>> {
        match &self.state {
            GridState::Done { out, .. } => Some(Ok(out.rows.clone())),
            GridState::Failed(e) => Some(Err(e.clone())),
            _ => None,
        }
    }

    /// Loaded rows plus added ones.
    fn row_count(&self) -> usize {
        if let Some(f) = &self.file {
            return f.len();
        }
        self.output().map_or(0, |o| o.rows.len()) + self.edits.added.len()
    }

    fn column_name(&self, c: usize) -> &str {
        let names = self.file.as_ref().map(|f| &f.names).or(self.output().map(|o| &o.columns));
        names.and_then(|n| n.get(c)).map_or("", String::as_str)
    }

    /// The width of the row numbers.
    fn num_w(&self) -> f32 {
        let last = self.file.as_ref().map_or(0, |f| f.table.len());
        NUM_W.max(last.max(1).ilog10() as f32 * CHAR_W + CHAR_W + 14.)
    }

    /// The columns in view (and a little around), and the width of those before them. A file
    /// may have thousands.
    fn shown_columns(&self) -> (Range<usize>, f32) {
        let view = f32::from(self.hscroll.bounds().size.width);
        // Not laid out yet: as wide as a screen.
        let view = if view > 0. { view } else { 2000. };
        let left = -f32::from(self.hscroll.offset().x) - OVERSCAN;
        let right = left + view + 2. * OVERSCAN;
        let (mut x, mut start, mut before) = (self.num_w(), 0, 0.);
        for (c, w) in self.widths.iter().enumerate() {
            if x >= right {
                return (start..c, before);
            }
            x += w;
            if x < left {
                (start, before) = (c + 1, x - self.num_w());
            }
        }
        (start..self.widths.len(), before)
    }

    fn cell(&self, out: &QueryOutput, r: usize, c: usize) -> Cell {
        let n = out.rows.len();
        if r >= n {
            return match self.edits.added.get(r - n).and_then(|row| row.get(c)).cloned().flatten() {
                Some(v) => Cell::Value(v, true),
                None => Cell::Default,
            };
        }
        match self.edits.cells.get(&(r, c)) {
            Some(v) => Cell::Value(v.clone(), true),
            None => Cell::Value(out.rows[r].get(c).cloned().flatten(), false),
        }
    }

    fn range(&self) -> ((usize, usize), (usize, usize)) {
        let (a, b) = (self.anchor.unwrap_or(self.sel), self.sel);
        ((a.0.min(b.0), a.1.min(b.1)), (a.0.max(b.0), a.1.max(b.1)))
    }

    /// Ctrl+C: the selected value, or the selected range as tab-separated values.
    /// The selected cell, whole; None: NULL, or nothing is selected.
    pub fn selected_text(&self) -> Option<String> {
        let (r, c) = self.sel;
        match &self.file {
            Some(f) => (r < f.len()).then(|| f.table.fields(f.row(r)).nth(c).map(|x| f.table.value(x).into_owned()))?,
            None => self.output()?.rows.get(r)?.get(c)?.clone(),
        }
    }

    pub fn copy(&self, cx: &mut App) -> bool {
        if let Some(f) = &self.file {
            self.copy_file(f, cx);
            return true;
        }
        let Some(out) = self.output().cloned() else { return false };
        let ((r0, c0), (r1, c1)) = self.range();
        let value = |r: usize, c: usize| match self.cell(&out, r, c) {
            Cell::Value(v, _) => v,
            Cell::Default => None,
        };
        let text = if (r0, c0) == (r1, c1) {
            value(r0, c0).unwrap_or_else(|| "NULL".into())
        } else {
            let part = QueryOutput {
                columns: out.columns[c0..=c1].to_vec(),
                rows: (r0..=r1.min(self.row_count().saturating_sub(1))).map(|r| (c0..=c1).map(|c| value(r, c)).collect()).collect(),
                ..Default::default()
            };
            db::to_tsv(&part)
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        true
    }

    fn copy_file(&self, f: &FileRows, cx: &mut App) {
        let ((r0, c0), (r1, c1)) = self.range();
        let rows: Vec<usize> = (r0..(r1 + 1).min(f.len())).map(|r| f.row(r)).collect();
        let table = f.table.clone();
        if rows.len() <= COPY_ROWS {
            cx.write_to_clipboard(ClipboardItem::new_string(table.tsv(&rows, c0..c1 + 1)));
            return;
        }
        let text = cx.background_executor().spawn(async move { table.tsv(&rows, c0..c1 + 1) });
        cx.spawn(async move |cx| {
            let text = text.await;
            let _ = cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(text)));
        })
        .detach();
    }

    /// All loaded rows as TSV with a header row, for pasting into a spreadsheet.
    fn copy_all(&mut self, cx: &mut Context<Self>) {
        let Some(out) = self.output().cloned() else { return };
        let text = format!("{}\n{}", out.columns.join("\t"), db::to_tsv(&out));
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.note = Some((trf("Copied {n} rows as TSV", &[("n", &out.rows.len().to_string())]), false));
        self.export_open = false;
        cx.notify();
    }

    /// Grid keys the keymap leaves alone. Returns false for keys the grid doesn't use.
    pub fn key(&mut self, k: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.file.is_none() && self.output().is_none() {
            return false;
        }
        let (nr, nc) = (self.row_count(), self.widths.len());
        if nr == 0 || nc == 0 {
            return false;
        }
        let m = k.modifiers;
        let (mut r, mut c) = self.sel;
        let page = 15;
        match k.key.as_str() {
            "enter" | "f2" if !m.control && !m.alt && self.opens_rows() => {
                cx.emit(GridEvent::Open(r, c));
                return true;
            }
            "enter" | "f2" if !m.control && !m.alt => {
                self.start_edit(r, c, window, cx);
                return true;
            }
            "escape" if self.preview.is_some() || self.export_open => {
                self.preview = None;
                self.export_open = false;
                cx.notify();
                return true;
            }
            "a" if m.control => {
                self.anchor = Some((0, 0));
                self.sel = (nr - 1, nc - 1);
                cx.notify();
                return true;
            }
            "up" => r = r.saturating_sub(1),
            "down" => r = (r + 1).min(nr - 1),
            "left" => c = c.saturating_sub(1),
            "right" | "tab" => c = (c + 1).min(nc - 1),
            "pageup" => r = r.saturating_sub(page),
            "pagedown" => r = (r + page).min(nr - 1),
            "home" if m.control => (r, c) = (0, 0),
            "end" if m.control => (r, c) = (nr - 1, nc - 1),
            "home" => c = 0,
            "end" => c = nc - 1,
            _ => return false,
        }
        if m.shift {
            self.anchor.get_or_insert(self.sel);
        } else {
            self.anchor = None;
        }
        self.select(r, c, cx);
        true
    }

    /// Select one cell (dropping a range).
    #[cfg(feature = "smoke")]
    pub fn select_cell(&mut self, r: usize, c: usize, cx: &mut Context<Self>) {
        self.anchor = None;
        self.select(r, c, cx);
    }

    fn select(&mut self, r: usize, c: usize, cx: &mut Context<Self>) {
        self.sel = (r, c);
        self.scroll.scroll_to_item(r, ScrollStrategy::Top);
        // Horizontal: bring the column into view.
        let num_w = self.num_w();
        let x0: f32 = num_w + self.widths[..c.min(self.widths.len())].iter().sum::<f32>();
        let x1 = x0 + self.widths.get(c).copied().unwrap_or(0.);
        let view_w = f32::from(self.hscroll.bounds().size.width);
        let off = -f32::from(self.hscroll.offset().x);
        if view_w > 0. {
            let new = if x0 < off + num_w {
                (x0 - num_w).max(0.)
            } else if x1 > off + view_w {
                x1 - view_w
            } else {
                off
            };
            if new != off {
                self.hscroll.set_offset(gpui::point(px(-new), px(0.)));
            }
        }
        cx.notify();
    }

    // --- Editing ----------------------------------------------------------------------

    /// Can rows be changed here? Only a table's own data (not a console's results), and only
    /// with a primary key to find the rows by.
    pub fn editable(&self) -> Result<(), String> {
        if let Some(s) = self.driver.map(|d| d.spec()).filter(|s| !s.edit) {
            return Err(trf("Read-only: rows of {database} are changed with statements in a console", &[("database", s.title)]));
        }
        match &self.table {
            Some(t) if t.base.is_none() && self.driver.is_some() => {
                if self.pk.is_empty() {
                    Err(trf("Read-only: {table} has no primary key", &[("table", &t.table)]))
                } else {
                    Ok(())
                }
            }
            _ => Err(tr("Read-only: query results. Open the table (F4 in the Database tree) to edit its data").into()),
        }
    }

    /// Enter shows the row apart: a file's record, a key of Redis, a document of MongoDB.
    fn opens_rows(&self) -> bool {
        self.file.is_some() || (self.driver.is_some_and(|d| !d.spec().sql) && self.table.as_ref().is_some_and(|t| t.base.is_none()))
    }

    fn filter_name(&self) -> &'static str {
        match self.driver {
            Some(Driver::Redis) => "MATCH",
            Some(Driver::MongoDb) => "find",
            _ => "WHERE",
        }
    }

    fn check_editable(&mut self, cx: &mut Context<Self>) -> bool {
        match self.editable() {
            Ok(()) => true,
            Err(e) => {
                self.note = Some((e, false));
                cx.notify();
                false
            }
        }
    }

    pub fn start_edit(&mut self, r: usize, c: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(out) = self.output().cloned() else { return };
        if !self.check_editable(cx) || self.edits.deleted.contains(&r) || r >= self.row_count() {
            return;
        }
        let text = match self.cell(&out, r, c) {
            Cell::Value(v, _) => v.unwrap_or_default(),
            Cell::Default => String::new(),
        };
        let f = field(&text, cx);
        f.update(cx, |e, cx| {
            let end = e.buffer.rope().len_chars();
            e.buffer.set_caret(end, false);
            cx.notify();
        });
        window.focus(&f.read(cx).focus_handle(cx));
        self.sel = (r, c);
        self.anchor = None;
        self.editing = Some((r, c, f));
        cx.notify();
    }

    /// The edited cell's field, for the smoke test.
    #[cfg(feature = "smoke")]
    pub fn edit_field(&self) -> Option<Entity<Editor>> {
        self.editing.as_ref().map(|e| e.2.clone())
    }

    /// Enter in the cell's field: keep the value as a change.
    pub fn commit_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((r, c, f)) = self.editing.take() else { return };
        let value = f.read(cx).text_string().to_string();
        self.set_cell(r, c, Some(value), cx);
        window.focus(&self.focus);
    }

    fn cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = None;
        window.focus(&self.focus);
        cx.notify();
    }

    fn set_cell(&mut self, r: usize, c: usize, value: Option<String>, cx: &mut Context<Self>) {
        let Some(out) = self.output().cloned() else { return };
        let n = out.rows.len();
        if r >= n {
            if let Some(cell) = self.edits.added.get_mut(r - n).and_then(|row| row.get_mut(c)) {
                *cell = Some(value);
            }
        } else if out.rows[r].get(c) == Some(&value) {
            self.edits.cells.remove(&(r, c));
        } else {
            self.edits.cells.insert((r, c), value);
        }
        self.preview = None;
        cx.notify();
    }

    /// The grid's database actions: Add Row, Delete Rows, Set NULL, Submit, Revert, Export.
    pub fn action(&mut self, a: keymap::Action, window: &mut Window, cx: &mut Context<Self>) {
        use keymap::Action as A;
        if self.file.is_some() {
            return;
        }
        if a == A::GridExport {
            self.export_open = !self.export_open;
            cx.notify();
            return;
        }
        let Some(out) = self.output().cloned() else { return };
        if !self.check_editable(cx) {
            return;
        }
        let n = out.rows.len();
        match a {
            A::GridAddRow => {
                self.edits.added.push(vec![None; out.columns.len()]);
                let r = n + self.edits.added.len() - 1;
                self.preview = None;
                self.select(r, 0, cx);
                self.start_edit(r, 0, window, cx);
            }
            A::GridDeleteRows => {
                let ((r0, _), (r1, _)) = self.range();
                // Added rows go away; loaded ones are marked (again: unmarked).
                for r in (r0..=r1).rev() {
                    if r >= n {
                        if r - n < self.edits.added.len() {
                            self.edits.added.remove(r - n);
                        }
                    } else if !self.edits.deleted.remove(&r) {
                        self.edits.deleted.insert(r);
                        self.edits.cells.retain(|(x, _), _| *x != r);
                    }
                }
                self.anchor = None;
                self.sel.0 = self.sel.0.min(self.row_count().saturating_sub(1));
                self.preview = None;
                cx.notify();
            }
            A::GridSetNull => {
                let ((r0, c0), (r1, c1)) = self.range();
                for r in r0..=r1 {
                    for c in c0..=c1 {
                        if !self.edits.deleted.contains(&r) {
                            self.set_cell(r, c, None, cx);
                        }
                    }
                }
            }
            A::GridRevert => {
                self.edits = Edits::default();
                self.editing = None;
                self.preview = None;
                self.note = Some((tr("Changes reverted").into(), false));
                cx.notify();
            }
            A::GridSubmit => {
                if self.editing.is_some() {
                    self.commit_edit(window, cx);
                }
                let stmts = self.change_sql();
                if stmts.is_empty() {
                    self.note = Some((tr("No changes to submit").into(), false));
                } else if self.preview.as_ref() == Some(&stmts) {
                    self.preview = None;
                    cx.emit(GridEvent::Submit(stmts));
                } else {
                    // First Ctrl+Enter: show what will run; the second one runs it.
                    self.preview = Some(stmts);
                }
                cx.notify();
            }
            _ => {}
        }
    }

    /// The changes as SQL, in the order they run: updates, deletes, inserts.
    pub fn change_sql(&self) -> Vec<db::Statement> {
        let (Some(out), Some(t), Some(driver)) = (self.output(), &self.table, self.driver) else { return Vec::new() };
        let table = db::table_name(driver, &t.schema, &t.table);
        let col = |name: &str| out.columns.iter().position(|c| c == name);
        let key = |r: usize| -> Vec<(String, Option<String>)> { self.pk.iter().map(|k| (k.clone(), col(k).and_then(|c| out.rows[r][c].clone()))).collect() };
        let mut changes = Vec::new();
        let mut rows: Vec<usize> = self.edits.cells.keys().map(|(r, _)| *r).collect();
        rows.sort();
        rows.dedup();
        for r in rows {
            let mut set: Vec<(usize, Option<String>)> = self.edits.cells.iter().filter(|((x, _), _)| *x == r).map(|((_, c), v)| (*c, v.clone())).collect();
            set.sort_by_key(|x| x.0);
            let set = set.into_iter().map(|(c, v)| (out.columns[c].clone(), v)).collect();
            changes.push(RowChange::Update { key: key(r), set });
        }
        for r in &self.edits.deleted {
            changes.push(RowChange::Delete { key: key(*r) });
        }
        for row in &self.edits.added {
            changes.push(RowChange::Insert(row.iter().enumerate().filter_map(|(c, v)| Some((out.columns[c].clone(), v.clone()?))).collect()));
        }
        changes.iter().map(|ch| db::change_sql(driver, &table, ch)).collect()
    }

    // --- Export -----------------------------------------------------------------------

    fn export(&mut self, format: ExportFormat, cx: &mut Context<Self>) {
        self.export_open = false;
        let dir = self.export_dir.clone().unwrap_or_else(std::env::temp_dir);
        let name = format!("{}.{}", self.table.as_ref().filter(|t| t.base.is_none()).map_or("result", |t| t.table.as_str()), format.extension());
        let rx = cx.prompt_for_new_path(&dir, Some(&name));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(to))) = rx.await else { return };
            let _ = this.update(cx, |_, cx| cx.emit(GridEvent::Export(format, to)));
        })
        .detach();
        cx.notify();
    }

    // --- Drawing ----------------------------------------------------------------------

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (text, color) = match (&self.note, &self.state) {
            (_, GridState::Running { sql, since }) => (
                trf("Running {seconds} s… {sql}", &[("seconds", &format!("{:.1}", since.elapsed().as_secs_f32())), ("sql", &one_line(sql, 80))]),
                Theme::text_muted(),
            ),
            (Some((n, err)), _) => (one_line(n, 400), if *err { Theme::error() } else { Theme::text_muted() }),
            (None, GridState::Empty) => (tr("Run a statement with Ctrl+Enter in a query console").to_string(), Theme::text_muted()),
            (None, GridState::Done { message, .. }) => (message.clone(), Theme::text_muted()),
            (None, GridState::Failed(e)) => (one_line(e, 400), Theme::error()),
        };
        let running = self.is_running();
        let reload = self.source.is_some() && !running;
        let paging = if running { None } else { self.paging() };
        let has_rows = self.output().is_some() && !running;
        let shown = self.output().map_or(0, |o| o.rows.len());
        let changes = self.has_changes();
        let btn = |id: &'static str, glyph: &'static str| {
            div().id(id).px(px(6.)).rounded(px(4.)).cursor_pointer().hover(|s| s.bg(Theme::hover_row())).child(crate::icons::glyph(
                glyph,
                14.,
                Theme::text_muted(),
            ))
        };
        let size = settings::db_page_size();
        div()
            .h(px(28.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .border_b_1()
            .border_color(Theme::divider())
            .text_size(px(12.))
            .when(reload, |d| d.child(btn("grid-reload", "⟳").on_click(cx.listener(|_, _, _, cx| cx.emit(GridEvent::Reload)))))
            .when(running, |d| d.child(btn("grid-cancel", "■").text_color(Theme::error()).on_click(cx.listener(|_, _, _, cx| cx.emit(GridEvent::Cancel)))))
            .when(changes, |d| {
                d.child(small_button("grid-submit", tr("Submit")).on_click(cx.listener(|this, _, w, cx| this.action(keymap::Action::GridSubmit, w, cx))))
                    .child(small_button("grid-revert", tr("Revert")).on_click(cx.listener(|this, _, w, cx| this.action(keymap::Action::GridRevert, w, cx))))
            })
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_color(color).child(text))
            .when_some(paging, |d, (offset, more)| {
                let page = |id: &'static str, glyph: &'static str, on: bool, to: usize| {
                    btn(id, glyph)
                        .when(!on, |d| d.opacity(0.35).cursor_default())
                        .when(on, |d| d.on_click(cx.listener(move |_, _, _, cx| cx.emit(GridEvent::Page(to)))))
                };
                d.child(page("grid-prev", "◀", offset > 0, offset.saturating_sub(size)))
                    .child(div().flex_shrink_0().text_color(Theme::text_muted()).child(format!("{}–{}", offset + 1, offset + shown)))
                    .child(page("grid-next", "▶", more, offset + shown))
            })
            .when(has_rows, |d| {
                d.child(
                    div()
                        .id("grid-page-size")
                        .flex_shrink_0()
                        .px(px(6.))
                        .rounded(px(4.))
                        .cursor_pointer()
                        .text_color(Theme::text_muted())
                        .hover(|s| s.bg(Theme::hover_row()))
                        .tooltip(|_, cx| cx.new(|_| crate::workspace::Tip(tr("Page size: click for the next size").into())).into())
                        .child(format!("{size} ▾"))
                        .on_click(cx.listener(|this, _, _, cx| this.cycle_page_size(cx))),
                )
                .child(btn("grid-export", "⤓").on_click(cx.listener(|this, _, w, cx| this.action(keymap::Action::GridExport, w, cx))))
            })
    }

    /// Export choices, under the header when ⤓ is open.
    fn render_export(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if !self.export_open {
            return None;
        }
        let choice = |id: &'static str, label: &'static str| small_button(id, label);
        Some(
            div()
                .h(px(32.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(8.))
                .border_b_1()
                .border_color(Theme::divider())
                .font_family(ui_font())
                .text_size(px(12.))
                .child(div().text_color(Theme::text_muted()).child(tr("Export all rows:")))
                .child(choice("exp-csv", "CSV").on_click(cx.listener(|this, _, _, cx| this.export(ExportFormat::Csv, cx))))
                .child(choice("exp-json", "JSON").on_click(cx.listener(|this, _, _, cx| this.export(ExportFormat::Json, cx))))
                .child(choice("exp-sql", "SQL INSERTs").on_click(cx.listener(|this, _, _, cx| this.export(ExportFormat::Inserts, cx))))
                .child(div().w(px(8.)))
                .child(choice("exp-tsv", tr("Copy page as TSV")).on_click(cx.listener(|this, _, _, cx| this.copy_all(cx)))),
        )
    }

    /// The WHERE field.
    fn render_filter(&self, window: &Window, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let f = self.filter.as_ref()?;
        let focused = f.read(cx).focus_handle(cx).is_focused(window);
        let hint = if self.table.as_ref().is_some_and(|t| t.base.is_some()) { tr("filter the results: total > 10") } else { "price > 10 and name like 'a%'" };
        Some(
            div()
                .h(px(32.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(8.))
                .border_b_1()
                .border_color(Theme::divider())
                .font_family(ui_font())
                .child(div().text_size(px(12.)).text_color(Theme::text_muted()).child(self.filter_name()))
                // Enter applies the filter at once.
                .capture_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                    if e.keystroke.key == "enter" && !e.keystroke.modifiers.modified() {
                        if let Some(t) = this.filter_text(cx) {
                            this.apply_filter(t, cx);
                        }
                        cx.stop_propagation();
                    }
                }))
                .child(ui_kit::editor_field(f, hint, focused, false, ui_kit::COMPACT_H, cx).flex_1().min_w_0().max_w(px(520.))),
        )
    }

    /// The SQL a Submit will run, with Submit and Cancel.
    fn render_preview(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let stmts = self.preview.as_ref()?;
        let text: String = stmts.iter().map(|s| format!("{};\n", s.shown)).collect();
        Some(
            div()
                .flex_shrink_0()
                .max_h(px(180.))
                .flex()
                .flex_col()
                .border_t_1()
                .border_color(Theme::divider())
                .bg(Theme::panel_alt())
                .child(
                    div()
                        .h(px(30.))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .px(px(8.))
                        .font_family(ui_font())
                        .text_size(px(12.))
                        .child(
                            div()
                                .flex_1()
                                .text_color(Theme::text_muted())
                                .child(trf("{n} statement(s) will run in one transaction", &[("n", &stmts.len().to_string())])),
                        )
                        .child(
                            small_button("prev-submit", tr("Submit (Ctrl+Enter)"))
                                .on_click(cx.listener(|this, _, w, cx| this.action(keymap::Action::GridSubmit, w, cx))),
                        )
                        .child(small_button("prev-cancel", tr("Cancel")).on_click(cx.listener(|this, _, _, cx| {
                            this.preview = None;
                            cx.notify();
                        }))),
                )
                .child(div().id("grid-preview-sql").flex_1().min_h_0().overflow_y_scroll().px(px(10.)).pb(px(6.)).whitespace_normal().child(text)),
        )
    }

    fn render_table(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let num_w = self.num_w();
        let total_w: f32 = num_w + self.widths.iter().sum::<f32>();
        let (columns, before) = self.shown_columns();
        let sortable = self.table.is_some() || self.file.is_some();
        let sort = match &self.file {
            Some(f) => f.sort.map(|s| (s.column, s.ascending)),
            None => self.table.as_ref().and_then(|t| t.sort.clone()).and_then(|(name, up)| Some((self.output()?.columns.iter().position(|c| *c == name)?, up))),
        };
        let offset = self.output().map_or(0, |o| o.offset);
        let colors = self.file.is_some() && settings::csv_colors();
        let pk = self.pk.clone();
        let header = div()
            .h(px(ROW_H + 2.))
            .flex()
            .flex_shrink_0()
            .bg(Theme::panel_alt())
            .border_b_1()
            .border_color(Theme::divider())
            .child(div().w(px(num_w + before)).flex_shrink_0())
            .children(columns.clone().map(|c| {
                let (name, w) = (self.column_name(c), self.widths[c]);
                let arrow = sort.filter(|s| s.0 == c).map(|s| if s.1 { "▲" } else { "▼" });
                let key = pk.iter().any(|k| k == name);
                div()
                    .id(("grid-col", c))
                    .relative()
                    .when(colors, |d| d.text_color(column_color(c)))
                    .w(px(w))
                    .flex_shrink_0()
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .border_r_1()
                    .border_color(Theme::divider())
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .gap(px(4.))
                    .when(key, |d| d.child(div().text_color(Theme::hues().orange).child("⚷")))
                    .child(one_line(name, ((w - 12. - if arrow.is_some() { 14. } else { 0. } - if key { 14. } else { 0. }) / CHAR_W) as usize))
                    .when_some(arrow, |d, a| d.child(div().text_size(px(9.)).text_color(Theme::accent()).child(a)))
                    .when(sortable, |d| {
                        d.cursor_pointer().hover(|s| s.bg(Theme::hover_row())).on_click(cx.listener(move |this, _, window, cx| {
                            window.focus(&this.focus);
                            match this.file {
                                Some(_) => cx.emit(GridEvent::SortFile(c)),
                                None => this.sort_by(c, cx),
                            }
                        }))
                    })
                    .child(
                        div()
                            .id(("grid-col-edge", c))
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .right_0()
                            .w(px(6.))
                            .cursor_col_resize()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    if e.click_count >= 2 {
                                        this.fit_column(c, cx);
                                    } else {
                                        this.resize = Some((c, f32::from(e.position.x), this.widths[c]));
                                    }
                                }),
                            ),
                    )
            }));
        let n = self.row_count();
        let list = uniform_list(
            "grid-rows",
            n,
            cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                let focused = this.focus.is_focused(window);
                let out = this.output().cloned();
                if out.is_none() && this.file.is_none() {
                    return Vec::new();
                }
                let loaded = out.as_ref().map_or(usize::MAX, |o| o.rows.len());
                let ((r0, c0), (r1, c1)) = this.range();
                let editing = this.editing.as_ref().map(|(r, c, f)| (*r, *c, f.clone()));
                range
                    .map(|r| {
                        let deleted = this.edits.deleted.contains(&r);
                        let added = r >= loaded;
                        let number = match &this.file {
                            Some(f) => (f.row(r) + 1 - f.header as usize).to_string(),
                            None if added => "+".to_string(),
                            None => (offset + r + 1).to_string(),
                        };
                        let mark = this.file.as_ref().and_then(|f| f.mark(r)).cloned();
                        let status = mark.as_ref().map(|m| m.status);
                        let mut texts = this.file.as_ref().map(|f| f.cells(r, columns.clone()).into_iter());
                        div()
                            .id(("grid-row", r))
                            .h(px(ROW_H))
                            .flex()
                            .when(r % 2 == 1, |d| d.bg(Theme::panel_alt()))
                            .when(deleted, |d| d.bg(Theme::diff_deleted_bg()).line_through())
                            .when(added || status == Some(Status::Added), |d| d.bg(Theme::diff_added_bg()))
                            .when(status == Some(Status::Removed), |d| d.bg(Theme::diff_deleted_bg()))
                            .child(
                                div()
                                    .w(px(num_w))
                                    .flex_shrink_0()
                                    .px(px(6.))
                                    .flex()
                                    .items_center()
                                    .justify_end()
                                    .text_color(Theme::text_dim())
                                    .child(number),
                            )
                            .child(div().w(px(before)).flex_shrink_0())
                            .children(columns.clone().map(|c| {
                                let w = this.widths[c];
                                let selected = (r0..=r1).contains(&r) && (c0..=c1).contains(&c);
                                let max = ((w - 12.) / CHAR_W).max(1.) as usize;
                                let cell = div()
                                    .id(("cell", r * tabular::MAX_COLUMNS + c))
                                    .w(px(w))
                                    .flex_shrink_0()
                                    .px(px(6.))
                                    .flex()
                                    .items_center()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .border_r_1()
                                    .border_color(Theme::indent_guide())
                                    .when(selected, |d| d.bg(if focused { Theme::selection() } else { Theme::hover_row() }))
                                    .on_click(cx.listener(move |this, e: &gpui::ClickEvent, window, cx| {
                                        if this.editing.is_some() {
                                            this.commit_edit(window, cx);
                                        }
                                        window.focus(&this.focus);
                                        if e.modifiers().shift {
                                            this.anchor.get_or_insert(this.sel);
                                        } else {
                                            this.anchor = None;
                                        }
                                        this.select(r, c, cx);
                                        if e.click_count() >= 2 {
                                            match this.opens_rows() {
                                                true => cx.emit(GridEvent::Open(r, c)),
                                                false => this.start_edit(r, c, window, cx),
                                            }
                                        }
                                    }));
                                if let Some((_, _, f)) = editing.as_ref().filter(|(er, ec, _)| (*er, *ec) == (r, c)) {
                                    return cell
                                        .px(px(0.))
                                        .capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| match e.keystroke.key.as_str() {
                                            "enter" if !e.keystroke.modifiers.modified() => {
                                                this.commit_edit(window, cx);
                                                cx.stop_propagation();
                                            }
                                            "tab" if !e.keystroke.modifiers.modified() => {
                                                let (r, c) = this.sel;
                                                this.commit_edit(window, cx);
                                                let nc = this.widths.len();
                                                if c + 1 < nc {
                                                    this.select(r, c + 1, cx);
                                                    this.start_edit(r, c + 1, window, cx);
                                                }
                                                cx.stop_propagation();
                                            }
                                            "escape" => {
                                                this.cancel_edit(window, cx);
                                                cx.stop_propagation();
                                            }
                                            _ => {}
                                        }))
                                        .child(ui_kit::editor_field(f, "", true, false, ROW_H, cx).w_full());
                                }
                                if let Some(texts) = &mut texts {
                                    let right = this.file.as_ref().is_some_and(|f| f.numeric[c]);
                                    let changed = !selected && mark.as_ref().is_some_and(|m| m.changed.binary_search(&(c as u16)).is_ok());
                                    let text = texts.next().flatten().unwrap_or_default();
                                    return cell.when(right, |d| d.justify_end()).when(changed, |d| d.bg(Theme::diff_modified_bg())).child(one_line(&text, max));
                                }
                                let Some(out) = &out else { return cell };
                                match this.cell(out, r, c) {
                                    Cell::Value(Some(s), edited) => cell.when(edited, |d| d.bg(Theme::diff_modified_bg())).child(one_line(&s, max)),
                                    Cell::Value(None, edited) => {
                                        cell.when(edited, |d| d.bg(Theme::diff_modified_bg())).text_color(Theme::text_dim()).italic().child("<null>")
                                    }
                                    Cell::Default => cell.text_color(Theme::text_dim()).italic().child("<default>"),
                                }
                            }))
                    })
                    .collect()
            }),
        )
        .track_scroll(self.scroll.clone())
        .flex_1();
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id("grid-hscroll")
                    .size_full()
                    .overflow_x_scroll()
                    .track_scroll(&self.hscroll)
                    // The last column can be scrolled out from under the scrollbar.
                    .child(div().w(px(total_w + BAR)).h_full().flex().flex_col().child(header).child(list)),
            )
            .child(div().absolute().top(px(ROW_H + 2.)).right_0().bottom_0().w(px(BAR)).child(scrollbar(Source::list(&self.scroll), self.bar.clone())))
    }
}

impl Focusable for GridView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for GridView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let file = self.file.is_some();
        let table = file || self.output().is_some();
        let filter = self.render_filter(window, cx);
        let export = self.render_export(cx);
        let preview = self.render_preview(cx);
        let statement = match &self.state {
            GridState::Done { out, .. } if !out.has_rows() => Some(out.statement.clone()),
            _ => None,
        };
        div()
            .id("grid")
            .key_context("DataGrid")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(Theme::editor_bg())
            .font_family(mono_font())
            .text_size(px(12.5))
            .text_color(Theme::text())
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                let Some((c, x, w)) = this.resize else { return };
                if e.dragging() {
                    this.widths[c] = (w + f32::from(e.position.x) - x).clamp(24., 2000.);
                } else {
                    this.resize = None;
                }
                cx.notify();
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.resize = None))
            .when(!file, |d| d.child(self.render_header(cx)))
            .when_some(export, |d, e| d.child(e))
            .when_some(filter, |d, f| d.child(f))
            .when(table, |d| d.child(self.render_table(cx)))
            .when_some(statement, |d, s| d.child(div().p(px(10.)).text_color(Theme::text_muted()).child(one_line(&s, 300))))
            .when_some(preview, |d, p| d.child(p))
    }
}

/// A compact button for the grid's bars.
fn small_button(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    ui_kit::button(id, label, true, false).h(px(22.)).px(px(8.)).text_size(px(12.))
}
