//! A CSV or TSV file in its tab: the editor, or the same text as a table. The table is the
//! database grid (`grid_view.rs`) over rows read from the text as they come into view; the
//! index of the rows, the sort and the filter are made on a background thread. It is for
//! viewing: Enter or a double click in a cell goes to its place in the text. A file that is too
//! large for the editor has only the table, which reads it from the disk. The sheets of a
//! spreadsheet (`document_view.rs`) are shown by the same view, from rows given to it.

use crate::editor::{disk, Editor};
use crate::grid_view::{fit_width, FileRows, GridEvent, GridView};
use crate::theme::{ui_font, ui_px, Theme};
use crate::ui_kit;
use gpui::prelude::*;
use gpui::{div, px, Context, Entity, Focusable, Keystroke, SharedString, Task, WeakEntity, Window};
use i18n::{tr, trf};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tabular::compare::Mark;
use tabular::{Arrange, Sort, Table};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Text,
    Table,
}

impl Mode {
    pub fn key(self) -> &'static str {
        match self {
            Mode::Text => "text",
            Mode::Table => "table",
        }
    }

    pub fn from_key(k: &str) -> Option<Mode> {
        [Mode::Text, Mode::Table].into_iter().find(|m| m.key() == k)
    }
}

pub enum CsvEvent {
    /// The mode was changed by hand: remember it.
    ModeChanged(Mode),
    Status(String),
    /// Enter or a double click in a cell of rows made from a tree: the row among them, the column.
    Cell(usize, usize),
}

/// Typing in the text or in the filter pauses this long before the table follows.
const DEBOUNCE: Duration = Duration::from_millis(200);
/// Larger files have no table: all of the text is kept in memory.
const MAX_FILE_BYTES: u64 = 1024 * 1024 * 1024;
/// Rows read for the widths and the kinds of the columns.
const SAMPLE: usize = 300;

/// Where the rows come from.
enum Source {
    /// The text of an editor, which is the other mode of the view.
    Editor(WeakEntity<Editor>),
    /// Tab-separated rows read from a file that is no text, and a number that changes with them.
    Rows(u64, Arc<str>),
}

pub struct CsvView {
    source: Source,
    /// The rows are a list of a tree (`tree_view.rs`): their first one always holds names.
    pub of_tree: bool,
    /// The rows are those of two compared tables.
    marks: Option<Arc<Vec<Mark>>>,
    mode: Mode,
    grid: Entity<GridView>,
    filter: Entity<Editor>,
    /// The text's index and the version it was made from.
    table: Option<(u64, Arc<Table>)>,
    /// Whether the first row holds names; None until the text was looked at.
    header: Option<bool>,
    arrange: Arrange,
    /// The work on the shown rows; a newer one replaces (and so stops) it.
    work: Option<Task<()>>,
    /// Why there is no table.
    error: Option<String>,
    _subs: Vec<gpui::Subscription>,
}

impl gpui::EventEmitter<CsvEvent> for CsvView {}

/// What a background pass over the text found.
struct Loaded {
    table: Arc<Table>,
    header: bool,
    order: Option<Vec<u32>>,
    names: Vec<String>,
    numeric: Vec<bool>,
    widths: Vec<f32>,
}

fn load(table: Arc<Table>, header: Option<bool>, mut arrange: Arrange) -> Loaded {
    let header = header.unwrap_or_else(|| table.has_header());
    arrange.header = header;
    let n = table.columns();
    let mut chars = vec![0; n];
    let mut names = vec![String::new(); n];
    if header {
        for (c, f) in table.fields(0).enumerate() {
            names[c] = table.preview(f, 200);
        }
    }
    for (c, name) in names.iter_mut().enumerate() {
        if name.trim().is_empty() {
            *name = trf("Column {n}", &[("n", &(c + 1).to_string())]);
        }
        // Room for the arrow of the sort.
        chars[c] = name.chars().count() + 3;
    }
    let mut numbers = vec![(0, 0); n];
    for r in (header as usize..table.len()).take(SAMPLE) {
        for (c, f) in table.fields(r).enumerate() {
            let text = table.preview(f, 60);
            chars[c] = chars[c].max(text.chars().count());
            if !text.trim().is_empty() {
                numbers[c].0 += 1;
                numbers[c].1 += tabular::number(&text).is_some() as usize;
            }
        }
    }
    let order = table.arrange(&arrange);
    Loaded {
        header,
        order,
        names,
        numeric: numbers.into_iter().map(|(all, numbers)| all > 0 && all == numbers).collect(),
        widths: chars.into_iter().map(fit_width).collect(),
        table,
    }
}

/// The file when the editor could not read it as text (it is too large, or binary).
fn unread_file(ed: &Editor) -> Option<PathBuf> {
    ed.path.clone().filter(|_| ed.read_error.is_some() && ed.buffer.len_chars() == 0)
}

impl CsvView {
    pub fn new(editor: &Entity<Editor>, mode: Mode, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mode = if unread_file(editor.read(cx)).is_some() { Mode::Table } else { mode };
        let follow = cx.observe(editor, |this: &mut Self, ed, cx| this.editor_changed(&ed, cx));
        let mut v = Self::build(Source::Editor(editor.downgrade()), mode, window, cx);
        v._subs.push(follow);
        if mode == Mode::Table {
            v.refresh(false, cx);
        }
        v
    }

    /// A table without an editor: [`Self::set_rows`] gives it what to show.
    pub fn for_rows(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::build(Source::Rows(0, "".into()), Mode::Table, window, cx)
    }

    /// Shows other rows, tab-separated; the sort, the filter and the header are kept when they
    /// are more rows of the `same` sheet.
    pub fn set_rows(&mut self, text: Arc<str>, header: Option<bool>, same: bool, cx: &mut Context<Self>) {
        let Source::Rows(version, old) = &mut self.source else { return };
        (*version, *old) = (*version + 1, text);
        if !same {
            self.header = header;
            self.arrange = Arrange::default();
            self.filter.update(cx, |f, cx| {
                f.buffer.set_text("");
                cx.notify();
            });
        }
        self.table = None;
        self.refresh(false, cx);
    }

    /// For the rows that [`Self::set_rows`] gives next.
    pub fn set_marks(&mut self, marks: Option<Arc<Vec<Mark>>>) {
        self.marks = marks;
    }

    fn build(source: Source, mode: Mode, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let grid = cx.new(|cx| GridView::new("", cx));
        let filter = cx.new(|cx| {
            let mut e = Editor::scratch("", cx);
            e.buffer.auto_pairs = false;
            e.is_field = true;
            e
        });
        let subs = vec![
            cx.observe(&filter, |this: &mut Self, _, cx| this.filter_changed(true, cx)),
            cx.subscribe_in(&grid, window, |this: &mut Self, _, ev: &GridEvent, window, cx| match ev {
                GridEvent::SortFile(c) => this.sort_by(*c, cx),
                GridEvent::Open(r, c) => this.open_cell(*r, *c, window, cx),
                _ => {}
            }),
        ];
        CsvView {
            source,
            of_tree: false,
            marks: None,
            mode,
            grid,
            filter,
            table: None,
            header: None,
            arrange: Arrange::default(),
            work: None,
            error: None,
            _subs: subs,
        }
    }

    pub fn editor(&self) -> Option<Entity<Editor>> {
        match &self.source {
            Source::Editor(e) => e.upgrade(),
            Source::Rows(..) => None,
        }
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn grid(&self) -> &Entity<GridView> {
        &self.grid
    }

    pub fn filter_field(&self) -> &Entity<Editor> {
        &self.filter
    }

    /// Whether the shown rows are those of the current text, sort and filter.
    #[cfg(feature = "smoke")]
    pub fn is_ready(&self) -> bool {
        self.work.is_none() && self.table.is_some()
    }

    pub fn set_mode(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        if mode == Mode::Table {
            self.refresh(false, cx);
        }
        self.focus(window, cx);
        cx.emit(CsvEvent::ModeChanged(mode));
        cx.notify();
    }

    /// The keys go to what is shown.
    pub fn focus(&self, window: &mut Window, cx: &gpui::App) {
        match (self.mode, self.editor()) {
            (Mode::Table, _) => window.focus(&self.grid.read(cx).focus_handle(cx)),
            (Mode::Text, Some(ed)) => window.focus(&ed.read(cx).focus_handle(cx)),
            (Mode::Text, None) => {}
        }
    }

    fn editor_changed(&mut self, ed: &Entity<Editor>, cx: &mut Context<Self>) {
        let version = ed.read(cx).buffer.version();
        if self.table.as_ref().is_none_or(|t| t.0 == version) {
            return;
        }
        // The old text is not kept alive for a table that nobody looks at.
        self.table = None;
        if self.mode == Mode::Table {
            self.refresh(true, cx);
        } else {
            self.work = None;
            self.grid.update(cx, |g, _| g.clear_file());
        }
    }

    fn filter_changed(&mut self, wait: bool, cx: &mut Context<Self>) {
        let text = self.filter.read(cx).text_string().trim().to_string();
        if text != self.arrange.filter {
            self.arrange.filter = text;
            self.refresh(wait, cx);
        }
    }

    /// The keys of the filter field: Enter, Down and Tab go to the rows, Esc shows all of them.
    pub fn filter_key(&mut self, k: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if k.modifiers.modified() || !self.filter.read(cx).focus_handle(cx).is_focused(window) {
            return false;
        }
        match k.key.as_str() {
            "enter" | "down" | "tab" => {}
            "escape" => self.filter.update(cx, |f, cx| {
                f.buffer.set_text("");
                cx.notify();
            }),
            _ => return false,
        }
        self.filter_changed(false, cx);
        self.focus(window, cx);
        true
    }

    /// A header click: ascending, descending, as in the file.
    fn sort_by(&mut self, column: usize, cx: &mut Context<Self>) {
        self.arrange.sort = match self.arrange.sort {
            Some(s) if s.column == column && s.ascending => Some(Sort { column, ascending: false }),
            Some(s) if s.column == column => None,
            _ => Some(Sort { column, ascending: true }),
        };
        self.refresh(false, cx);
    }

    fn toggle_header(&mut self, cx: &mut Context<Self>) {
        self.header = self.header.map(|h| !h);
        self.refresh(false, cx);
    }

    /// Reads the text again if it changed, and arranges its rows, in the background.
    fn refresh(&mut self, wait: bool, cx: &mut Context<Self>) {
        let (header, arrange) = (self.header, self.arrange.clone());
        self.work = Some(cx.spawn(async move |this, cx| {
            if wait {
                cx.background_executor().timer(DEBOUNCE).await;
            }
            let Ok(Some((version, text, file, known, delimiter))) = this.update(cx, |v, cx| {
                let known = |version: u64| v.table.as_ref().filter(|t| t.0 == version).map(|t| t.1.clone());
                if let Source::Rows(version, text) = &v.source {
                    return Some((*version, text.clone(), None, known(*version), Some(b'\t')));
                }
                let ed = v.editor()?;
                let version = ed.read(cx).buffer.version();
                let known = known(version);
                let file = unread_file(ed.read(cx));
                Some((version, ed.update(cx, |e, _| e.text_snapshot()), file, known, None))
            }) else {
                return;
            };
            let sort = arrange.sort;
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    let table = match known {
                        Some(t) => t,
                        None => {
                            let text = match file.map(|f| disk::load_up_to(&f, MAX_FILE_BYTES)) {
                                Some((text, _, Some(e))) if text.is_empty() => return Err(e),
                                Some((text, ..)) => text.into(),
                                None => text,
                            };
                            let delimiter = delimiter.unwrap_or_else(|| tabular::detect_delimiter(&text));
                            Arc::new(Table::parse(text, delimiter).map_err(|_| tr("The file is too large for a table").to_string())?)
                        }
                    };
                    Ok(load(table, header, arrange))
                })
                .await;
            let _ = this.update(cx, |v, cx| {
                v.work = None;
                match loaded {
                    Ok(l) => {
                        v.error = None;
                        v.table = Some((version, l.table.clone()));
                        v.header = Some(l.header);
                        let rows = FileRows { table: l.table, order: l.order.map(Arc::new), header: l.header, names: l.names, numeric: l.numeric, sort, marks: v.marks.clone() };
                        v.grid.update(cx, |g, cx| g.set_file(rows, l.widths, cx));
                    }
                    Err(e) => {
                        v.error = Some(e);
                        v.grid.update(cx, |g, _| g.clear_file());
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Goes to a cell in the text.
    fn open_cell(&mut self, row: usize, column: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.of_tree {
            if let Some(f) = self.grid.read(cx).file().filter(|f| row < f.len()) {
                cx.emit(CsvEvent::Cell(f.row(row) - f.header as usize, column));
            }
            return;
        }
        let Some(ed) = self.editor() else { return };
        if unread_file(ed.read(cx)).is_some() {
            cx.emit(CsvEvent::Status(tr("The file is too large for the editor: it has only the table").into()));
            return;
        }
        let at = match (&self.table, self.grid.read(cx).file()) {
            // The rows of an older text (it changed a moment ago) lead nowhere.
            (Some((version, table)), Some(f)) if *version == ed.read(cx).buffer.version() && row < f.len() => {
                let fields = table.fields(f.row(row));
                fields.take(column + 1).last().map(|f| f.range().start)
            }
            _ => None,
        };
        let Some(at) = at else { return };
        self.set_mode(Mode::Text, window, cx);
        ed.update(cx, |e, cx| e.go_to_byte(at, cx));
    }

    fn mode_button(&self, mode: Mode, icon: &'static str, tip: &'static str, cx: &mut Context<Self>) -> impl IntoElement {
        let on = self.mode == mode;
        div()
            .id(SharedString::from(format!("csv-mode-{}", mode.key())))
            .size(ui_px(22.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .cursor_pointer()
            .when(on, |d| d.bg(Theme::selection_row()))
            .when(!on, |d| d.hover(|s| s.bg(Theme::hover_row())))
            .tooltip(move |_, cx| cx.new(|_| crate::workspace::Tip(tip.into())).into())
            .child(crate::icons::ui_icon(icon, 14., if on { Theme::text() } else { Theme::text_muted() }))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| this.set_mode(mode, window, cx)))
    }

    fn mode_buttons(&self, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .flex()
            .flex_shrink_0()
            .gap(px(2.))
            .p(px(2.))
            .rounded(px(6.))
            .bg(Theme::panel())
            .border_1()
            .border_color(Theme::divider())
            .child(self.mode_button(Mode::Text, "align-justify", tr("Text"), cx))
            .child(self.mode_button(Mode::Table, "table", tr("Table"), cx))
    }

    /// "12 of 1,000 rows, 5 columns, separated by commas".
    fn summary(&self, cx: &gpui::App) -> String {
        if let Some(e) = &self.error {
            return e.clone();
        }
        let grid = self.grid.read(cx);
        let Some(f) = grid.file() else { return tr("Reading the table…").into() };
        let all = f.table.len().saturating_sub(f.header as usize);
        let (shown, all, columns) = (thousands(f.len()), thousands(all), thousands(f.names.len()));
        if matches!(self.source, Source::Rows(..)) {
            let args = [("shown", shown.as_str()), ("rows", all.as_str()), ("columns", columns.as_str())];
            return if self.arrange.filter.is_empty() {
                trf("{rows} rows, {columns} columns", &args)
            } else {
                trf("{shown} of {rows} rows, {columns} columns", &args)
            };
        }
        let separator = match f.table.delimiter() {
            b';' => tr("semicolons"),
            b'\t' => tr("tabs"),
            b'|' => tr("vertical bars"),
            _ => tr("commas"),
        };
        if self.arrange.filter.is_empty() {
            trf("{rows} rows, {columns} columns, separated by {separator}", &[("rows", &all), ("columns", &columns), ("separator", separator)])
        } else {
            trf("{shown} of {rows} rows, {columns} columns, separated by {separator}", &[("shown", &shown), ("rows", &all), ("columns", &columns), ("separator", separator)])
        }
    }

    fn render_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.filter.read(cx).focus_handle(cx).is_focused(window);
        let header = self.header == Some(true);
        div()
            .h(ui_px(36.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(10.))
            .pl(px(8.))
            .pr(px(18.))
            .border_b_1()
            .border_color(Theme::divider())
            .bg(Theme::editor_bg())
            .font_family(ui_font())
            .text_size(ui_px(12.))
            .child(
                div()
                    .flex_1()
                    .min_w(px(120.))
                    .max_w(px(300.))
                    .child(ui_kit::editor_field(&self.filter, tr("Filter rows"), focused, false, ui_kit::COMPACT_H, cx).w_full()),
            )
            .children((!self.of_tree).then(|| {
                div()
                    .id("csv-header")
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(6.))
                    .px(px(6.))
                    .h(ui_px(22.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.bg(Theme::hover_row()))
                    .child(crate::workspace::checkbox(Some(header)))
                    .child(tr("First row is a header"))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_header(cx)))
            }))
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(Theme::text_muted()).child(self.summary(cx)))
            .when(matches!(self.source, Source::Editor(_)), |d| d.child(self.mode_buttons(cx)))
    }
}

/// `1234567` as `1,234,567`.
pub fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

impl Render for CsvView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match self.mode {
            Mode::Text => div().relative().size_full().children(self.editor()).child(self.mode_buttons(cx).absolute().top(px(6.)).right(px(18.))).into_any_element(),
            Mode::Table => div()
                .size_full()
                .flex()
                .flex_col()
                .child(self.render_bar(window, cx))
                .child(div().flex_1().min_h_0().child(self.grid.clone()))
                .into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_grouped() {
        assert_eq!([0, 999, 1000, 1234567].map(thousands), ["0", "999", "1,000", "1,234,567"]);
    }

    #[test]
    fn columns_are_named_and_measured() {
        let table = |s: &str| Arc::new(Table::parse(s.into(), b',').unwrap());
        let l = load(table("id,,city\n1,2,Rome\n10,x,Oslo,extra"), None, Arrange::default());
        assert!(l.header);
        assert_eq!(l.names, ["id", "Column 2", "city", "Column 4"]);
        assert_eq!(l.numeric, [true, false, false, false]);
        assert_eq!(l.widths.len(), 4);
        let l = load(table("1,2\n3,4"), None, Arrange::default());
        assert!(!l.header && l.names == ["Column 1", "Column 2"]);
    }
}
