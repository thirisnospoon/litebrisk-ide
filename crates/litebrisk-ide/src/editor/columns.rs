//! CSV and TSV files: every column in a color of its own (Settings › Editor › Appearance), and
//! the name of the column at the caret for the status bar. The reading of the text, with
//! quoted fields over several lines, is the `tabular` crate's.

use super::Editor;
use crate::theme::Theme;
use gpui::{Context, Hsla};
use i18n::trf;
use std::ops::Range;
use syntax::{Highlight, Span};

/// The syntax colors that tell columns apart, in every theme.
const KINDS: [Highlight; 6] = [Highlight::Function, Highlight::Constant, Highlight::String, Highlight::Keyword, Highlight::Decorator, Highlight::Number];
/// The delimiter is guessed from the start of the file: an edit there guesses again.
const HEAD: usize = 64 * 1024;
/// A column's name in the status bar.
const NAME_CHARS: usize = 40;

/// The color of a column, in the text and in the table's header.
pub fn column_color(column: usize) -> Hsla {
    Theme::syntax(KINDS[column % KINDS.len()])
}

#[derive(Default)]
pub(super) struct Columns {
    sync: tabular::ColumnSync,
    delimiter: Option<u8>,
    /// The whole text is being read in the background, to know the columns far down in it.
    scanning: bool,
    /// The label for (text version, caret).
    label: Option<((u64, usize), Option<String>)>,
}

impl Columns {
    /// The text changed from byte `at` on.
    pub(super) fn changed_from(&mut self, at: usize) {
        self.sync.changed_from(at);
        if at < HEAD {
            // Another delimiter would make every known column wrong.
            self.delimiter = None;
            self.sync = Default::default();
        }
    }

    fn delimiter(&mut self, text: &str) -> u8 {
        *self.delimiter.get_or_insert_with(|| tabular::detect_delimiter(text))
    }

    pub(super) fn highlight(&mut self, text: &str, bytes: Range<usize>) -> Vec<Span> {
        let d = self.delimiter(text);
        self.sync.spans(text, d, bytes).into_iter().map(|(range, c)| Span { range, kind: KINDS[c % KINDS.len()] }).collect()
    }
}

impl Editor {
    pub fn is_table(&self) -> bool {
        self.path.as_deref().is_some_and(tabular::is_table_path)
    }

    /// Reads the whole text in the background when the lines in view are far from any place
    /// whose column is known.
    pub(super) fn scan_columns(&mut self, cx: &mut Context<Self>) {
        if !self.is_table() || self.text_cache.0 != self.buffer.version() {
            return;
        }
        let row = (self.scroll_y / super::line_height()).max(0.) as usize;
        let top = self.buffer.rope().line_to_byte(self.line_of_row(row).min(self.buffer.len_lines().saturating_sub(1)));
        let text = self.text_cache.1.clone();
        let columns = self.columns.get_mut();
        if columns.scanning || !columns.sync.is_far(&(top..top)) {
            return;
        }
        columns.scanning = true;
        let delimiter = columns.delimiter(&text);
        let version = self.text_cache.0;
        cx.spawn(async move |this, cx| {
            let points = cx.background_executor().spawn(async move { tabular::scan(&text, delimiter) }).await;
            let _ = this.update(cx, |e, cx| {
                let current = e.text_cache.0 == version;
                let columns = e.columns.get_mut();
                columns.scanning = false;
                // Typed meanwhile: the next frame starts again with the new text.
                if current {
                    columns.sync.adopt(points);
                    columns.label = None;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// "Column 3: price", for the caret in a CSV or TSV file.
    pub fn caret_column(&self) -> Option<String> {
        if !self.is_table() || self.text_cache.0 != self.buffer.version() {
            return None;
        }
        let caret = self.buffer.primary().head;
        let key = (self.text_cache.0, caret);
        let mut columns = self.columns.borrow_mut();
        if let Some((k, label)) = &columns.label {
            if *k == key {
                return label.clone();
            }
        }
        let text = &self.text_cache.1;
        let delimiter = columns.delimiter(text);
        let label = columns.sync.column_at(text, delimiter, self.buffer.rope().char_to_byte(caret)).map(|c| {
            let n = (c + 1).to_string();
            match tabular::column_name(text, delimiter, c, NAME_CHARS) {
                Some(name) => {
                    let name = if settings::hide_secrets() { super::masked_value("", &name) } else { name };
                    trf("Column {n}: {name}", &[("n", &n), ("name", &name)])
                }
                None => trf("Column {n}", &[("n", &n)]),
            }
        });
        columns.label = Some((key, label.clone()));
        label
    }

    /// The text as the last frame or edit read it, for work on another thread.
    pub fn text_snapshot(&mut self) -> std::sync::Arc<str> {
        self.text();
        self.text_cache.1.clone()
    }

    /// The caret to byte `at`, in the middle of the view.
    pub fn go_to_byte(&mut self, at: usize, cx: &mut Context<Self>) {
        let rope = self.buffer.rope();
        let pos = rope.byte_to_char(at.min(rope.len_bytes()));
        self.buffer.set_caret(pos, false);
        self.center_caret();
        self.ensure_caret_visible_x();
        cx.notify();
    }
}
