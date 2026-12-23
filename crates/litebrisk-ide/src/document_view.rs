//! A file that is no text, read-only in a tab: the sheets of a spreadsheet and a Parquet file
//! as the table of CSV files (`csv_view.rs`), the text of Word, OpenDocument, RTF and
//! PowerPoint files drawn like the Markdown preview. The `office` crate reads the documents;
//! Parquet is read by the project's Python. All of it happens on background threads, long
//! tables come in parts, and "Open in System App" is always there: this is for a look, not for
//! editing.

use crate::csv_view::{thousands, CsvEvent, CsvView};
use crate::helper_python::{self, Failure, Python};
use crate::markdown_view::{OnLink, Prepared};
use crate::theme::{ui_font, ui_px, Theme};
use crate::ui_kit;
use gpui::prelude::*;
use gpui::{div, list, px, App, Context, Entity, FocusHandle, Focusable, ImageFormat, KeyDownEvent, ListAlignment, ListState, Task, Window};
use i18n::{tr, trf};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

/// Rows of a table shown first; the rest on a click.
const FIRST_ROWS: usize = 100_000;
/// Rows a table has at most: what Excel's sheets have.
const ALL_ROWS: usize = 1_048_576;
const PARQUET_LIMIT: Duration = Duration::from_secs(60);
const PARQUET: &str = include_str!("parquet.py");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Sheets,
    Text,
    Parquet,
}

/// What the view shows of a file with this name; None: the file is not for it.
pub fn kind(path: &Path) -> Option<Kind> {
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("parquet")) {
        return Some(Kind::Parquet);
    }
    office::kind(path).map(|k| match k {
        office::Kind::Sheets => Kind::Sheets,
        office::Kind::Text => Kind::Text,
    })
}

pub enum DocumentEvent {
    OpenInSystem,
    /// The project's Python is needed: [`DocumentView::set_python`].
    NeedPython,
    OpenLink(String),
    Status(String),
}

impl gpui::EventEmitter<DocumentEvent> for DocumentView {}

enum Shown {
    Loading,
    /// Why there is nothing to see.
    Problem(String),
    Table,
    Text(Rc<Prepared>),
}

pub struct DocumentView {
    pub path: PathBuf,
    pub title: String,
    kind: Kind,
    shown: Shown,
    /// Made for the kinds that are tables.
    table: Option<Entity<CsvView>>,
    sheets: Vec<String>,
    sheet: usize,
    /// How many rows are read, and whether the table has more.
    limit: usize,
    more: bool,
    /// All rows of a Parquet file; a sheet does not say how many it has.
    total: Option<usize>,
    list: ListState,
    bar: crate::scrollbar::BarState,
    focus: FocusHandle,
    /// The file as it was read.
    stamp: Option<(SystemTime, u64)>,
    work: Option<Task<()>>,
    cancel: Arc<AtomicBool>,
}

impl Drop for DocumentView {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

fn problem(e: office::Error) -> String {
    match e {
        office::Error::Password => tr("This file is protected with a password, or it is an old format under a new name. Open it in the system's app.").into(),
        office::Error::TooLarge => tr("This file is too large to show here. Open it in the system's app.").into(),
        office::Error::Broken(e) => trf("This file cannot be read: {error}", &[("error", &e)]),
        office::Error::Cancelled => String::new(),
    }
}

/// A read table: tab-separated rows.
struct Rows {
    text: Arc<str>,
    more: bool,
    total: Option<usize>,
    /// Whether the first row is known to be the names of the columns.
    header: Option<bool>,
}

fn read_parquet(python: &Python, path: &Path, limit: usize, cancel: &AtomicBool) -> Result<Rows, String> {
    let input = serde_json::json!({ "path": path, "rows": limit });
    let out = helper_python::run(python, PARQUET, &input, true, PARQUET_LIMIT, cancel).map_err(|e| match e {
        Failure::TimedOut => trf("Python did not read the file in {n} seconds", &[("n", &PARQUET_LIMIT.as_secs().to_string())]),
        Failure::Cancelled => String::new(),
        Failure::Failed(e) => trf("This file cannot be read: {error}", &[("error", &e)]),
    })?;
    let out = String::from_utf8_lossy(&out);
    let (head, rows) = out.split_once('\n').unwrap_or((&out, ""));
    let head: serde_json::Value = serde_json::from_str(head).unwrap_or_default();
    let Some(total) = head.get("total").and_then(|t| t.as_u64()) else {
        return Err(tr("The project's Python has none of the packages that read Parquet: pyarrow, polars, or pandas with fastparquet. Install one of them and try again.").into());
    };
    let total = usize::try_from(total).unwrap_or(usize::MAX);
    Ok(Rows { text: rows.into(), more: total > limit, total: Some(total), header: Some(true) })
}

/// The format GPUI draws a picture in, by how it starts.
fn image_format(b: &[u8]) -> Option<ImageFormat> {
    Some(match b {
        [0x89, b'P', b'N', b'G', ..] => ImageFormat::Png,
        [0xff, 0xd8, ..] => ImageFormat::Jpeg,
        [b'G', b'I', b'F', ..] => ImageFormat::Gif,
        [b'R', b'I', b'F', b'F', ..] => ImageFormat::Webp,
        [b'B', b'M', ..] => ImageFormat::Bmp,
        [b'I', b'I', b'*', ..] | [b'M', b'M', 0, b'*', ..] => ImageFormat::Tiff,
        _ => return None,
    })
}

impl DocumentView {
    pub fn new(path: PathBuf, kind: Kind, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let title = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let table = (kind != Kind::Text).then(|| cx.new(|cx| CsvView::for_rows(window, cx)));
        if let Some(t) = &table {
            cx.subscribe(t, |_, _, ev: &CsvEvent, cx| {
                if let CsvEvent::Status(s) = ev {
                    cx.emit(DocumentEvent::Status(s.clone()));
                }
            })
            .detach();
        }
        let mut v = DocumentView {
            path,
            title,
            kind,
            shown: Shown::Loading,
            table,
            sheets: Vec::new(),
            sheet: 0,
            limit: FIRST_ROWS,
            more: false,
            total: None,
            list: ListState::new(0, ListAlignment::Top, px(600.)),
            bar: Default::default(),
            focus: cx.focus_handle(),
            stamp: None,
            work: None,
            cancel: Arc::default(),
        };
        // Parquet waits for the interpreter.
        if kind != Kind::Parquet {
            v.read(false, None, cx);
        }
        v
    }

    /// The shown table, for the keys that go to its filter and its rows.
    pub fn table(&self) -> Option<&Entity<CsvView>> {
        self.table.as_ref().filter(|_| matches!(self.shown, Shown::Table))
    }

    pub fn tab_focus(&self, cx: &App) -> FocusHandle {
        match self.table() {
            Some(t) => t.read(cx).grid().read(cx).focus_handle(cx),
            None => self.focus.clone(),
        }
    }

    /// The file on the disk is another one: read it again.
    pub fn disk_check(&mut self, now: Option<(SystemTime, u64)>, cx: &mut Context<Self>) {
        // A file being replaced is not there for a moment: what is shown stays.
        if now.is_none() || self.stamp.is_none() || self.stamp == now || self.work.is_some() {
            return;
        }
        self.reload(cx);
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        match self.kind {
            Kind::Parquet => cx.emit(DocumentEvent::NeedPython),
            _ => self.read(true, None, cx),
        }
    }

    /// The interpreter for a Parquet file, or why there is none.
    pub fn set_python(&mut self, python: Result<Python, String>, cx: &mut Context<Self>) {
        match python {
            Ok(p) => {
                let same = matches!(self.shown, Shown::Table);
                self.read(same, Some(p), cx);
            }
            Err(e) => {
                self.shown = Shown::Problem(e);
                cx.notify();
            }
        }
    }

    /// Reads the file in the background. `same`: the table shown now with other rows of it, so
    /// its sort and filter stay.
    fn read(&mut self, same: bool, python: Option<Python>, cx: &mut Context<Self>) {
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::default();
        let (path, kind, limit, sheet, cancel) = (self.path.clone(), self.kind, self.limit, self.sheet, self.cancel.clone());
        let names = office::Names {
            slide: tr("Slide {n}").into(),
            hidden_slide: tr("Slide {n} (hidden)").into(),
            notes: tr("Notes:").into(),
        };
        enum Read {
            Table(Vec<String>, Rows),
            Text(office::Text),
        }
        let job = cx.background_executor().spawn(async move {
            let stamp = std::fs::metadata(&path).ok().and_then(|m| Some((m.modified().ok()?, m.len())));
            let read = match kind {
                Kind::Sheets => office::sheets(&path, &cancel).and_then(|sheets| {
                    let r = office::rows(&path, sheet.min(sheets.len().saturating_sub(1)), limit, &cancel)?;
                    Ok(Read::Table(sheets, Rows { text: r.text.into(), more: r.more, total: None, header: None }))
                }),
                Kind::Text => office::read(&path, &names).map(Read::Text),
                Kind::Parquet => {
                    let rows = python.map(|p| read_parquet(&p, &path, limit, &cancel));
                    return (stamp, rows.unwrap_or_else(|| Err(String::new())).map(|r| Read::Table(Vec::new(), r)));
                }
            };
            (stamp, read.map_err(problem))
        });
        self.work = Some(cx.spawn(async move |this, cx| {
            let (stamp, read) = job.await;
            let _ = this.update(cx, |v, cx| {
                v.work = None;
                v.stamp = stamp;
                match read {
                    Ok(Read::Table(sheets, rows)) => {
                        v.sheet = v.sheet.min(sheets.len().saturating_sub(1));
                        (v.sheets, v.more, v.total) = (sheets, rows.more, rows.total);
                        if let Some(t) = &v.table {
                            t.update(cx, |t, cx| t.set_rows(rows.text, rows.header, same, cx));
                        }
                        v.shown = Shown::Table;
                    }
                    Ok(Read::Text(t)) => v.show_text(t),
                    Err(e) => v.shown = Shown::Problem(e),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn show_text(&mut self, text: office::Text) {
        let images = text
            .pictures
            .into_iter()
            .filter_map(|p| Some((p.key, Arc::new(gpui::Image::from_bytes(image_format(&p.bytes)?, p.bytes)).into())))
            .collect();
        let prepared = Prepared::from_document(text.document, images);
        let top = self.list.logical_scroll_top();
        let old = self.list.item_count();
        self.list.splice(0..old, prepared.blocks().len());
        if top.item_ix < prepared.blocks().len() {
            self.list.scroll_to(top);
        }
        self.shown = Shown::Text(Rc::new(prepared));
    }

    fn choose_sheet(&mut self, i: usize, cx: &mut Context<Self>) {
        if i != self.sheet {
            (self.sheet, self.limit) = (i, FIRST_ROWS);
            self.read(false, None, cx);
        }
    }

    fn load_all(&mut self, cx: &mut Context<Self>) {
        self.limit = ALL_ROWS;
        self.reload(cx);
    }

    /// Up, Down, Page Up, Page Down, Home and End scroll a document.
    fn key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Shown::Text(p) = &self.shown else { return };
        let page = self.list.viewport_bounds().size.height * 0.9;
        let by = match e.keystroke.key.as_str() {
            "down" => px(60.),
            "up" => px(-60.),
            "pagedown" | "space" => page,
            "pageup" => -page,
            "home" => {
                self.list.scroll_to(Default::default());
                px(0.)
            }
            "end" => {
                self.list.scroll_to_reveal_item(p.blocks().len().saturating_sub(1));
                px(0.)
            }
            _ => return,
        };
        self.list.scroll_by(by);
        cx.stop_propagation();
        cx.notify();
    }

    /// A line over the content: the sheets, what is read so far, the way to the system's app.
    fn render_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let sheets = self.sheets.iter().enumerate().map(|(i, name)| {
            let on = i == self.sheet;
            div()
                .id(("sheet", i))
                .flex_shrink_0()
                .max_w(px(200.))
                .overflow_hidden()
                .text_ellipsis()
                .px(px(8.))
                .py(px(2.))
                .rounded(px(4.))
                .cursor_pointer()
                .when(on, |d| d.bg(Theme::selection_row()).text_color(Theme::text()))
                .when(!on, |d| d.text_color(Theme::text_muted()).hover(|s| s.bg(Theme::hover_row())))
                .child(name.clone())
                .on_click(cx.listener(move |this, _, _, cx| this.choose_sheet(i, cx)))
        });
        let part = (self.more && matches!(self.shown, Shown::Table)).then(|| {
            let shown = thousands(self.limit);
            let note = match self.total {
                Some(t) => trf("The first {shown} of {rows} rows", &[("shown", &shown), ("rows", &thousands(t))]),
                None => trf("The first {shown} rows", &[("shown", &shown)]),
            };
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(8.))
                .text_color(Theme::text_muted())
                .child(note)
                .when(self.limit < ALL_ROWS && self.work.is_none(), |d| {
                    d.child(ui_kit::button("doc-load-all", tr("Load More"), true, false).on_click(cx.listener(|this, _, _, cx| this.load_all(cx))))
                })
        });
        let busy = self.work.is_some() && !matches!(self.shown, Shown::Loading);
        div()
            .h(ui_px(36.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(8.))
            .border_b_1()
            .border_color(Theme::divider())
            .bg(Theme::panel())
            .whitespace_nowrap()
            .child(div().id("sheets").flex_1().min_w_0().flex().gap(px(2.)).overflow_x_scroll().children(sheets))
            .when(busy, |d| d.child(div().flex_shrink_0().text_color(Theme::text_muted()).child(tr("Reading…"))))
            .children(part)
            .child(ui_kit::button("doc-system", tr("Open in System App"), true, false).on_click(cx.listener(|_, _, _, cx| cx.emit(DocumentEvent::OpenInSystem))))
    }

    fn render_text(&self, p: &Rc<Prepared>, cx: &mut Context<Self>) -> gpui::AnyElement {
        if p.blocks().is_empty() {
            return div().p(px(24.)).text_color(Theme::text_muted()).child(tr("There is no text in this document")).into_any_element();
        }
        let weak = cx.entity().downgrade();
        let on_link: OnLink = Rc::new(move |url, cx| {
            let url = url.to_string();
            let _ = weak.update(cx, |_, cx| cx.emit(DocumentEvent::OpenLink(url)));
        });
        let p = p.clone();
        let body = list(self.list.clone(), move |ix, _, _| {
            let block = p.render_block(ix, on_link.clone());
            // Lines as long as a wide window are hard to read.
            div().w_full().flex().justify_center().child(div().w_full().max_w(px(900.)).px(px(28.)).pb(px(12.)).when(ix == 0, |d| d.pt(px(18.))).children(block)).into_any_element()
        })
        .size_full();
        div()
            .relative()
            .size_full()
            .text_size(ui_px(14.))
            .line_height(gpui::relative(1.5))
            .child(body)
            .child(crate::scrollbar::scrollbar(crate::scrollbar::Source::list_state(&self.list), self.bar.clone()))
            .into_any_element()
    }

    /// What is shown, in words (smokes).
    #[cfg(feature = "smoke")]
    pub fn summary(&self) -> String {
        match &self.shown {
            Shown::Loading => "loading".into(),
            Shown::Problem(e) => format!("problem: {e}"),
            Shown::Table => format!("table {} of {:?}, more: {}", self.sheet, self.sheets, self.more),
            Shown::Text(p) => format!("text of {} blocks", p.blocks().len()),
        }
    }

    #[cfg(feature = "smoke")]
    pub fn smoke_sheet(&mut self, i: usize, cx: &mut Context<Self>) {
        self.choose_sheet(i, cx);
    }
}

impl Focusable for DocumentView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DocumentView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let note = |text: String| div().p(px(24.)).max_w(px(700.)).text_color(Theme::text_muted()).child(text);
        let content = match &self.shown {
            Shown::Loading => note(tr("Reading…").into()).into_any_element(),
            Shown::Problem(e) => note(e.clone())
                .flex()
                .flex_col()
                .items_start()
                .gap(px(12.))
                .child(ui_kit::button("doc-retry", tr("Try Again"), true, false).on_click(cx.listener(|this, _, _, cx| this.reload(cx))))
                .into_any_element(),
            Shown::Table => div().size_full().children(self.table.clone()).into_any_element(),
            Shown::Text(p) => {
                let p = p.clone();
                self.render_text(&p, cx)
            }
        };
        div()
            .id("document-view")
            .key_context("DocumentView")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .size_full()
            .flex()
            .flex_col()
            .bg(Theme::editor_bg())
            .font_family(ui_font())
            .text_size(ui_px(12.))
            .text_color(Theme::text())
            .child(self.render_bar(cx))
            .child(div().flex_1().min_h_0().child(content))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds() {
        assert_eq!(kind(Path::new("a.PARQUET")), Some(Kind::Parquet));
        assert_eq!(kind(Path::new("a.xlsx")), Some(Kind::Sheets));
        assert_eq!(kind(Path::new("a.odt")), Some(Kind::Text));
        assert_eq!(kind(Path::new("a.pdf")), None);
    }
}
