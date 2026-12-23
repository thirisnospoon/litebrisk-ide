//! The files of one set of translations as a table (`translations`): a row for each key, a
//! column for each language, what is missing, doubtful or changed marked. The value of the
//! chosen cell is edited in the pane under the table and written into its file alone, where
//! nothing else changes. Text or table is chosen like in a CSV file; the workspace
//! (`workspace/translations_ui.rs`) reads what is open in editors and does the writing.

use crate::editor::Editor;
use crate::theme::{ui_font, ui_px, Theme};
use crate::ui_kit::{self, OneLine as _};
use gpui::prelude::*;
use gpui::{
    div, px, uniform_list, AnyElement, App, Context, Entity, FocusHandle, Keystroke, MouseButton, MouseDownEvent, ScrollStrategy, ScrollWheelEvent, Task, UniformListScrollHandle,
    WeakEntity, Window,
};
use i18n::{tr, trf};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;
use translations::{Cell, Column, Entry, Format, Key, Row, Set};

const ROW_H: f32 = 26.;
const COLUMN_W: f32 = 190.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

/// A value to write.
pub struct Write {
    pub path: PathBuf,
    pub format: Format,
    pub language: String,
    pub key: Key,
    /// What the table shows now: the file must still have it.
    pub before: Option<String>,
    pub value: String,
    /// The keys of the language the others are translated from: a new one goes in as there.
    pub order: Vec<Key>,
}

pub enum TranslationsEvent {
    ModeChanged(Mode),
    /// The files are to be read ([`TranslationsView::load`]), the last commit too if `true`.
    Load(bool),
    Write(Write),
    /// Show the text at this byte of the file.
    Open(PathBuf, usize),
}

impl gpui::EventEmitter<TranslationsEvent> for TranslationsView {}

/// What a file is known by: its time and length, or the version of the text in its editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stamp {
    Disk(SystemTime, u64),
    Open(u64),
}

/// The text of a file: from its editor if it is open, else from the disk.
pub struct Input {
    pub open: Option<(u64, Arc<str>)>,
    /// Reads the file of the last commit.
    pub committed: Option<Box<dyn FnOnce() -> Option<String> + Send>>,
}

struct Loaded {
    columns: Vec<Column>,
    errors: Vec<Option<String>>,
    stamps: Vec<Option<Stamp>>,
    rows: Vec<Row>,
}

/// The chosen cell, by what is in it, and its value in the field when it was put there.
#[derive(Clone, PartialEq)]
struct Chosen {
    key: Key,
    column: usize,
    value: Option<String>,
}

impl Chosen {
    /// The field shows the value as it is; an editor has one kind of line ends.
    fn is(&self, field: &str) -> bool {
        self.value.as_deref().unwrap_or_default().replace("\r\n", "\n") == field
    }
}

pub struct TranslationsView {
    editor: WeakEntity<Editor>,
    mode: Mode,
    set: Set,
    loaded: Option<Arc<Loaded>>,
    /// Rows that pass the filter.
    shown: Arc<Vec<usize>>,
    problems_only: bool,
    filter: Entity<Editor>,
    /// The filter that `shown` is for; None: the rows are new.
    filtered: Option<(String, bool)>,
    chosen: Option<Chosen>,
    /// What was typed could not be written over a value that is not the one shown: the user
    /// was told, and the next try is against the value of now.
    conflict: bool,
    field: Entity<Editor>,
    focus: FocusHandle,
    list: UniformListScrollHandle,
    bar: crate::scrollbar::BarState,
    /// The left edge and the width of the table, as last laid out.
    area: (f32, f32),
    scroll_x: f32,
    /// The bar under the languages is dragged.
    dragging: bool,
    loading: Option<Task<()>>,
    filtering: Option<Task<()>>,
    _subs: Vec<gpui::Subscription>,
}

/// Reads a text file as UTF-8. What is in another encoding is not guessed: a wrong guess would
/// be written back.
pub fn read_text(path: &Path) -> Result<String, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.len() > translations::MAX_FILE {
        return Err(tr("The file is too large for the table").into());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    String::from_utf8(bytes).map_err(|_| tr("The file is not in UTF-8: open it as text to see it").into())
}

fn stamp(path: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(path).ok()?;
    Some(Stamp::Disk(m.modified().ok()?, m.len()))
}

fn parse(format: Format, language: &str, text: &str) -> Result<Vec<Entry>, String> {
    let body = text.trim_start_matches('\u{feff}');
    let skip = text.len() - body.len();
    let mut entries = translations::parse(format, language, body).map_err(|e| trf("Line {line}: {error}", &[("line", &(e.line + 1).to_string()), ("error", &e.message)]))?;
    entries.iter_mut().for_each(|e| e.range = e.range.start + skip..e.range.end + skip);
    Ok(entries)
}

/// The edits that write `w` into `text`; Err says why it cannot be written.
pub fn edits(w: &Write, text: &str) -> Result<translations::Edits, String> {
    let now = parse(w.format, &w.language, text)?;
    if now.iter().find(|e| e.key == w.key).map(|e| &e.value) != w.before.as_ref() {
        return Err(tr("The file has another value now: the table was read again").into());
    }
    let body = text.trim_start_matches('\u{feff}');
    let skip = text.len() - body.len();
    let edits = translations::set(w.format, &w.language, body, &w.key, &w.value, &w.order).map_err(|e| e.message)?;
    let edits = edits.ok_or_else(|| tr("There is no place for this key in the file").to_string())?;
    let out: translations::Edits = edits.into_iter().map(|(r, s)| (r.start + skip..r.end + skip, s)).collect();
    // What is written must be read back as it was typed.
    let after = parse(w.format, &w.language, &translations::apply(text, &out))?;
    if after.iter().find(|e| e.key == w.key).map(|e| e.value.as_str()) != Some(w.value.as_str()) {
        return Err(tr("This value cannot be written to the file from here: change it in the text").into());
    }
    Ok(out)
}

fn visible(rows: &[Row], filter: &str, problems: bool) -> Vec<usize> {
    let words: Vec<String> = filter.split_whitespace().map(str::to_lowercase).collect();
    let has = |s: &str, w: &str| s.to_lowercase().contains(w);
    (0..rows.len())
        .filter(|&i| {
            let r = &rows[i];
            (!problems || r.cells.iter().any(Cell::problem)) && words.iter().all(|w| has(&r.label, w) || r.cells.iter().any(|c| c.value.as_deref().is_some_and(|v| has(v, w))))
        })
        .collect()
}

impl TranslationsView {
    pub fn new(editor: &Entity<Editor>, set: Set, mode: Mode, cx: &mut Context<Self>) -> Self {
        let scratch = |cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut e = Editor::scratch("", cx);
                e.buffer.auto_pairs = false;
                e.is_field = true;
                e
            })
        };
        let (filter, field) = (scratch(cx), scratch(cx));
        let subs = vec![cx.observe(&filter, |this: &mut Self, _, cx| this.refilter(cx)), cx.observe(&field, |_, _, cx| cx.notify())];
        TranslationsView {
            editor: editor.downgrade(),
            mode,
            set,
            loaded: None,
            shown: Arc::default(),
            problems_only: false,
            filter,
            filtered: None,
            chosen: None,
            conflict: false,
            field,
            focus: cx.focus_handle(),
            list: UniformListScrollHandle::new(),
            bar: Default::default(),
            area: (0., 0.),
            scroll_x: 0.,
            dragging: false,
            loading: None,
            filtering: None,
            _subs: subs,
        }
    }

    pub fn editor(&self) -> Option<Entity<Editor>> {
        self.editor.upgrade()
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn files(&self) -> &[translations::Member] {
        &self.set.files
    }

    pub fn filter_field(&self) -> &Entity<Editor> {
        &self.filter
    }

    /// The fields that take typed text.
    pub fn fields(&self) -> [Entity<Editor>; 2] {
        [self.filter.clone(), self.field.clone()]
    }

    pub fn set_mode(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == mode {
            return;
        }
        self.commit(cx);
        self.mode = mode;
        if mode == Mode::Table {
            cx.emit(TranslationsEvent::Load(true));
        }
        self.focus(window, cx);
        cx.emit(TranslationsEvent::ModeChanged(mode));
        cx.notify();
    }

    pub fn focus(&self, window: &mut Window, cx: &App) {
        match (self.mode, self.editor()) {
            (Mode::Text, Some(ed)) => window.focus(&gpui::Focusable::focus_handle(ed.read(cx), cx)),
            _ => window.focus(&self.focus),
        }
    }

    /// Whether the rows themselves have the keys, not a field.
    pub fn table_focused(&self, window: &Window) -> bool {
        self.mode == Mode::Table && self.focus.is_focused(window)
    }

    /// The files as they are now; read again if they are not the ones shown.
    pub fn files_seen(&mut self, now: Vec<Option<Stamp>>, cx: &mut Context<Self>) {
        if self.mode == Mode::Table && self.loading.is_none() && self.loaded.as_ref().is_some_and(|l| l.stamps != now) {
            cx.emit(TranslationsEvent::Load(false));
        }
    }

    /// Reads and compares the files in the background. Without the last commit's texts in
    /// `inputs` those read before stay.
    pub fn load(&mut self, inputs: Vec<Input>, cx: &mut Context<Self>) {
        let (set, old) = (self.set.clone(), self.loaded.clone());
        let job = cx.background_executor().spawn(async move {
            let mut l = Loaded { columns: Vec::new(), errors: Vec::new(), stamps: Vec::new(), rows: Vec::new() };
            for (i, (m, input)) in set.files.iter().zip(inputs).enumerate() {
                let (seen, text) = match input.open {
                    Some((version, text)) => (Some(Stamp::Open(version)), Ok(text)),
                    None => (stamp(&m.path), read_text(&m.path).map(Arc::from)),
                };
                let entries = text.and_then(|t| parse(set.format, &m.language, &t));
                let committed = match input.committed {
                    Some(read) => read().and_then(|t| parse(set.format, &m.language, &t).ok()),
                    None => old.as_ref().and_then(|o| o.columns.get(i)?.committed.clone()),
                };
                l.errors.push(entries.as_ref().err().cloned());
                // A file that cannot be read says so in its header; its cells are not "changed".
                let committed = committed.filter(|_| entries.is_ok());
                l.columns.push(Column { entries: entries.unwrap_or_default(), committed });
                l.stamps.push(seen);
            }
            l.rows = translations::rows(set.format, &l.columns, set.reference());
            l
        });
        self.loading = Some(cx.spawn(async move |this, cx| {
            let loaded = job.await;
            let _ = this.update(cx, |v, cx| {
                v.loading = None;
                v.loaded = Some(Arc::new(loaded));
                v.filtered = None;
                v.refilter(cx);
                v.follow_file(cx);
                cx.notify();
            });
        }));
    }

    /// The rows that pass the filter, found in the background.
    fn refilter(&mut self, cx: &mut Context<Self>) {
        let now = (self.filter.read(cx).text_string(), self.problems_only);
        let Some(l) = self.loaded.clone().filter(|_| self.filtered.as_ref() != Some(&now)) else { return };
        self.filtered = Some(now.clone());
        if now == Default::default() {
            self.filtering = None;
            self.shown = Arc::new((0..l.rows.len()).collect());
            cx.notify();
            return;
        }
        let job = cx.background_executor().spawn(async move { visible(&l.rows, &now.0, now.1) });
        self.filtering = Some(cx.spawn(async move |this, cx| {
            let shown = job.await;
            let _ = this.update(cx, |v, cx| {
                v.shown = Arc::new(shown);
                cx.notify();
            });
        }));
    }

    fn row(&self, key: &Key) -> Option<(usize, &Row)> {
        let l = self.loaded.as_ref()?;
        self.shown.iter().enumerate().find_map(|(at, &i)| l.rows.get(i).filter(|r| r.key == *key).map(|r| (at, r)))
    }

    /// The chosen cell's place among the rows shown.
    fn place(&self) -> Option<(usize, usize)> {
        let c = self.chosen.as_ref()?;
        Some((self.row(&c.key)?.0, c.column))
    }

    /// The files were read again: the field shows the new value unless something was typed.
    fn follow_file(&mut self, cx: &mut Context<Self>) {
        let conflict = std::mem::take(&mut self.conflict);
        let Some(c) = self.chosen.clone() else { return };
        let now = self.loaded.as_ref().and_then(|l| l.rows.iter().find(|r| r.key == c.key)).and_then(|r| r.cells.get(c.column)?.value.clone());
        if now == c.value {
            return;
        }
        let typed = !c.is(&self.field.read(cx).text_string());
        if typed && !conflict {
            // Writing it will find another value in the file and say so.
            return;
        }
        if !typed {
            self.fill(now.clone().unwrap_or_default(), cx);
        }
        self.chosen = Some(Chosen { value: now, ..c });
    }

    fn fill(&mut self, text: String, cx: &mut Context<Self>) {
        self.field.update(cx, |f, cx| {
            f.buffer.reset_text(&text);
            f.buffer.set_caret(text.chars().count(), false);
            cx.notify();
        });
    }

    /// Chooses a cell by its place in the table; what was typed for the one before is written.
    fn choose(&mut self, at: usize, column: usize, cx: &mut Context<Self>) {
        let cell = self.loaded.as_ref().and_then(|l| {
            let r = l.rows.get(*self.shown.get(at)?)?;
            Some(Chosen { key: r.key.clone(), column, value: r.cells.get(column)?.value.clone() })
        });
        let Some(cell) = cell else { return };
        if self.chosen.as_ref().is_some_and(|c| c.key == cell.key && c.column == cell.column) {
            return;
        }
        self.commit(cx);
        self.fill(cell.value.clone().unwrap_or_default(), cx);
        self.chosen = Some(cell);
        self.list.scroll_to_item(at, ScrollStrategy::Top);
        self.show_column(column);
        cx.notify();
    }

    fn move_by(&mut self, rows: isize, columns: isize, cx: &mut Context<Self>) {
        let (at, column) = self.place().unwrap_or((0, 0));
        if self.chosen.is_none() {
            return self.choose(0, 0, cx);
        }
        let at = at.saturating_add_signed(rows).min(self.shown.len().saturating_sub(1));
        let column = column.saturating_add_signed(columns).min(self.set.files.len().saturating_sub(1));
        self.choose(at, column, cx);
    }

    /// Writes what was typed into the chosen cell, if it is something else than was there.
    pub fn commit(&mut self, cx: &mut Context<Self>) {
        if let Some(w) = self.take_write(cx) {
            cx.emit(TranslationsEvent::Write(w));
        }
    }

    /// What was typed and is to be written.
    pub fn take_write(&mut self, cx: &App) -> Option<Write> {
        let c = self.chosen.as_mut()?;
        let value = self.field.read(cx).text_string();
        let l = self.loaded.as_ref().filter(|_| !c.is(&value))?;
        if l.errors.get(c.column).is_none_or(|e| e.is_some()) {
            return None;
        }
        let m = &self.set.files[c.column];
        let order = l.columns.get(self.set.reference()).map(|r| r.entries.iter().map(|e| e.key.clone()).collect()).unwrap_or_default();
        let before = c.value.replace(value.clone());
        Some(Write { path: m.path.clone(), format: self.set.format, language: m.language.clone(), key: c.key.clone(), before, value, order })
    }

    /// The write did not work: the field keeps what was typed, the cell what the file has.
    pub fn write_failed(&mut self, w: &Write, cx: &mut Context<Self>) {
        if let Some(c) = self.chosen.as_mut().filter(|c| c.key == w.key) {
            c.value = w.before.clone();
            self.conflict = true;
        }
        cx.emit(TranslationsEvent::Load(false));
    }

    fn editable(&self) -> bool {
        self.chosen.as_ref().is_some_and(|c| self.loaded.as_ref().is_some_and(|l| l.errors.get(c.column).is_some_and(Option::is_none)))
    }

    fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editable() {
            self.field.update(cx, |f, _| {
                let end = f.buffer.len_chars();
                f.buffer.set_selections(vec![text::Selection { anchor: 0, head: end, goal_col: None }]);
            });
            window.focus(&gpui::Focusable::focus_handle(self.field.read(cx), cx));
            cx.notify();
        }
    }

    /// The value of the chosen cell.
    pub fn copied(&self) -> Option<String> {
        self.chosen.as_ref()?.value.clone()
    }

    /// Keys of the table and its fields, before the editor's shortcuts.
    pub fn key(&mut self, k: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let m = k.modifiers;
        if self.mode != Mode::Table || m.control || m.alt || m.platform {
            return false;
        }
        let focused = |e: &Entity<Editor>| gpui::Focusable::focus_handle(e.read(cx), cx).is_focused(window);
        if focused(&self.filter) {
            match k.key.as_str() {
                "enter" | "down" | "tab" => {}
                "escape" => self.filter.update(cx, |f, cx| {
                    f.buffer.set_text("");
                    cx.notify();
                }),
                _ => return false,
            }
            self.refilter(cx);
            window.focus(&self.focus);
            return true;
        }
        if focused(&self.field) {
            match k.key.as_str() {
                "enter" if m.shift => self.field.update(cx, |f, cx| {
                    f.buffer.insert("\n");
                    cx.notify();
                }),
                "enter" => {
                    self.commit(cx);
                    self.move_by(1, 0, cx);
                    window.focus(&self.focus);
                }
                "tab" => {
                    self.move_by(0, if m.shift { -1 } else { 1 }, cx);
                    self.edit(window, cx);
                }
                "escape" => {
                    let text = self.chosen.as_ref().and_then(|c| c.value.clone()).unwrap_or_default();
                    self.fill(text, cx);
                    window.focus(&self.focus);
                }
                _ => return false,
            }
            return true;
        }
        if !self.focus.is_focused(window) {
            return false;
        }
        let page = (f32::from(self.list.0.borrow().base_handle.bounds().size.height) / (ROW_H * crate::theme::ui_scale())).max(2.) as isize - 1;
        match k.key.as_str() {
            "up" => self.move_by(-1, 0, cx),
            "down" => self.move_by(1, 0, cx),
            "left" => self.move_by(0, -1, cx),
            "right" => self.move_by(0, 1, cx),
            "tab" => self.move_by(0, if m.shift { -1 } else { 1 }, cx),
            "pageup" => self.move_by(-page, 0, cx),
            "pagedown" => self.move_by(page, 0, cx),
            "home" => self.move_by(isize::MIN / 2, 0, cx),
            "end" => self.move_by(isize::MAX / 2, 0, cx),
            "enter" | "f2" => self.edit(window, cx),
            _ => return false,
        }
        true
    }

    /// The widths of the keys' column and of each language's.
    fn widths(&self) -> (f32, f32) {
        let all = self.area.1.max(400.);
        let key = (all * 0.28).clamp(150., 340.);
        (key, ((all - key) / self.set.files.len().max(1) as f32).max(COLUMN_W * crate::theme::ui_scale()))
    }

    fn scroll_to_x(&mut self, x: f32) {
        let (key, w) = self.widths();
        let view = self.area.1 - key;
        self.scroll_x = x.clamp(0., (w * self.set.files.len() as f32 - view).max(0.));
    }

    fn show_column(&mut self, column: usize) {
        let (key, w) = self.widths();
        let (view, left) = (self.area.1 - key, w * column as f32);
        self.scroll_to_x(self.scroll_x.min(left).max(left + w - view));
    }

    fn laid_out(&mut self, area: (f32, f32), cx: &mut Context<Self>) {
        let resized = self.area.1 != area.1;
        self.area = area;
        if let Some(c) = self.chosen.as_ref().map(|c| c.column).filter(|_| resized) {
            self.show_column(c);
        }
        cx.notify();
    }

    /// The bar under the languages when not all of them fit.
    fn render_across(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (key, w) = self.widths();
        let (view, all) = (self.area.1 - key, w * self.set.files.len() as f32);
        if view <= 0. || all <= view + 0.5 {
            return None;
        }
        let color = if self.dragging { Theme::scroll_thumb_hot() } else { Theme::scroll_thumb() };
        Some(
            div()
                .id("tr-across")
                .relative()
                .flex_shrink_0()
                .ml(px(key))
                .h(px(crate::scrollbar::BAR))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, e: &MouseDownEvent, _, cx| {
                        this.dragging = true;
                        this.drag_to(e.position.x.into(), cx);
                    }),
                )
                .child(div().absolute().top(px(2.)).h(px(8.)).rounded(px(4.)).bg(color).left(px(self.scroll_x / all * view)).w(px(view / all * view))),
        )
    }

    /// The middle of the bar's thumb goes to `x` of the window.
    fn drag_to(&mut self, x: f32, cx: &mut Context<Self>) {
        let (key, w) = self.widths();
        let view = self.area.1 - key;
        self.scroll_to_x((x - self.area.0 - key) / view.max(1.) * w * self.set.files.len() as f32 - view / 2.);
        cx.notify();
    }

    /// The cells of a row next to the pinned key, those on screen.
    fn cells(&self, cell: impl Fn(usize) -> AnyElement) -> gpui::Div {
        let (_, w) = self.widths();
        let view = self.area.1;
        let on_screen = (0..self.set.files.len()).filter(|c| {
            let x = *c as f32 * w - self.scroll_x;
            x + w > 0. && (x < view || view <= 0.)
        });
        div().relative().flex_1().min_w_0().h_full().overflow_hidden().children(on_screen.map(|c| {
            div()
                .absolute()
                .top_0()
                .left(px(c as f32 * w - self.scroll_x))
                .w(px(w))
                .h_full()
                .border_l_1()
                .border_color(Theme::divider())
                .child(cell(c))
        }))
    }

    fn language(&self, c: usize) -> String {
        match self.set.files[c].language.as_str() {
            "" => tr("Default").into(),
            l => l.to_string(),
        }
    }

    fn render_header(&self, l: &Loaded) -> impl IntoElement {
        let (key_w, _) = self.widths();
        let reference = (self.set.format != Format::Po).then(|| self.set.reference());
        div()
            .h(ui_px(ROW_H))
            .flex_shrink_0()
            .flex()
            .border_b_1()
            .border_color(Theme::divider())
            .bg(Theme::panel())
            .text_color(Theme::text_muted())
            .child(div().w(px(key_w)).flex_shrink_0().h_full().px(px(8.)).flex().items_center().child(if reference.is_none() { tr("Text") } else { tr("Key") }))
            .child(self.cells(|c| {
                let error = l.errors[c].clone();
                let name = self.set.files[c].path.display().to_string();
                let tip = error.as_ref().map_or(name.clone(), |e| format!("{name}\n{e}"));
                div()
                    .id(("language", c))
                    .size_full()
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .whitespace_nowrap()
                    .child(div().text_color(if error.is_some() { Theme::error() } else { Theme::text() }).child(self.language(c)))
                    .when(reference == Some(c), |d| d.child(tr("source")))
                    .when(error.is_some(), |d| d.child(tr("cannot be read")))
                    .tooltip(move |_, cx| cx.new(|_| crate::workspace::Tip(tip.clone().into())).into())
                    .into_any_element()
            }))
    }

    fn render_row(&self, at: usize, l: &Loaded, focused: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let r = l.rows.get(*self.shown.get(at)?)?;
        let chosen = self.chosen.as_ref().filter(|c| c.key == r.key).map(|c| c.column);
        let (key_w, _) = self.widths();
        let hide = settings::hide_secrets();
        let name = r.key.last().cloned().unwrap_or_default();
        let view = cx.entity();
        let cells = self.cells(|c| {
            let cell = &r.cells[c];
            let readable = l.errors[c].is_none();
            let on = chosen == Some(c);
            // Only the start of a long text can be seen.
            let text: String = cell.value.as_deref().unwrap_or_default().chars().take(400).map(|c| if matches!(c, '\n' | '\r') { '⏎' } else { c }).collect();
            let text = if hide { crate::editor::masked_value(&name, &text) } else { text };
            let view = view.clone();
            div()
                .id(("cell", at * 1000 + c))
                .relative()
                .size_full()
                .px(px(8.))
                .flex()
                .items_center()
                .when(readable && cell.problem(), |d| d.bg(Theme::warning_bg()))
                .when(on, |d| d.border_1().border_color(if focused { Theme::accent() } else { Theme::divider() }).px(px(7.)))
                .when(readable && cell.changed, |d| d.child(div().absolute().left_0().top(px(3.)).bottom(px(3.)).w(px(3.)).bg(Theme::file_modified())))
                .child(match readable && cell.missing {
                    true => div().text_color(Theme::warning()).child(tr("missing")),
                    false => div().flex_1().min_w_0().one_line().child(text),
                })
                .on_mouse_down(MouseButton::Left, move |e: &MouseDownEvent, window, cx| {
                    let twice = e.click_count == 2;
                    view.update(cx, |v, cx| {
                        v.choose(at, c, cx);
                        window.focus(&v.focus);
                        if twice {
                            v.edit(window, cx);
                        }
                        cx.notify();
                    });
                    cx.stop_propagation();
                })
                .into_any_element()
        });
        Some(
            div()
                .h(ui_px(ROW_H))
                .w_full()
                .flex()
                .border_b_1()
                .border_color(Theme::divider())
                .when(chosen.is_some(), |d| d.bg(Theme::current_line()))
                .child(div().w(px(key_w)).flex_shrink_0().h_full().px(px(8.)).flex().items_center().child(div().flex_1().min_w_0().one_line().child(r.label.replace('\n', "⏎"))))
                .child(cells)
                .into_any_element(),
        )
    }

    fn render_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = gpui::Focusable::focus_handle(self.filter.read(cx), cx).is_focused(window);
        let l = self.loaded.as_ref();
        let summary = match l {
            None => tr("Reading the files…").to_string(),
            Some(l) => {
                let problems = l.rows.iter().map(|r| r.cells.iter().filter(|c| c.problem()).count()).sum::<usize>();
                let (rows, shown) = (l.rows.len().to_string(), self.shown.len().to_string());
                trf("{shown} of {rows} keys, {problems} to look at", &[("shown", &shown), ("rows", &rows), ("problems", &problems.to_string())])
            }
        };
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
            .child(div().flex_1().min_w(px(120.)).max_w(px(300.)).child(ui_kit::editor_field(&self.filter, tr("Filter keys and texts"), focused, false, ui_kit::COMPACT_H, cx).w_full()))
            .child(ui_kit::chip("tr-problems", tr("Only to look at").into(), self.problems_only, false).flex_shrink_0().on_click(cx.listener(|this, _, _, cx| {
                this.problems_only = !this.problems_only;
                this.refilter(cx);
                cx.notify();
            })))
            .child(div().flex_1().min_w_0().one_line().text_color(Theme::text_muted()).child(summary))
            .child(self.mode_buttons(cx))
    }

    fn mode_buttons(&self, cx: &mut Context<Self>) -> gpui::Div {
        let button = |mode: Mode, icon, tip, cx: &mut Context<Self>| {
            ui_kit::view_button(("translations-mode", mode as usize), icon, tip, self.mode == mode).on_click(cx.listener(move |this, _, window, cx| this.set_mode(mode, window, cx)))
        };
        ui_kit::view_buttons().child(button(Mode::Text, "align-justify", tr("Text"), cx)).child(button(Mode::Table, "table", tr("Table of All Languages"), cx))
    }

    /// Under the table: the chosen text, what is wrong with it, and the text it translates.
    fn render_pane(&self, l: &Loaded, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let c = self.chosen.as_ref()?;
        let r = l.rows.iter().find(|r| r.key == c.key)?;
        let cell = r.cells.get(c.column)?;
        let mut notes: Vec<String> = Vec::new();
        if let Some(e) = &l.errors[c.column] {
            notes.push(e.clone());
        } else {
            if cell.missing {
                notes.push(tr("Not translated").into());
            }
            if cell.fuzzy {
                notes.push(tr("Marked as fuzzy: to be checked").into());
            }
            if cell.outdated {
                notes.push(tr("The source text has changed since the last commit").into());
            }
            if let Some((lacks, extra)) = &cell.placeholders {
                if !lacks.is_empty() {
                    notes.push(trf("Lacks {names}", &[("names", &lacks.join(", "))]));
                }
                if !extra.is_empty() {
                    notes.push(trf("Not in the source: {names}", &[("names", &extra.join(", "))]));
                }
            }
        }
        let reference = self.set.reference();
        let source = match self.set.format {
            Format::Po => Some(translations::source(&r.key).to_string()),
            _ if c.column == reference => None,
            _ => r.cells.get(reference).and_then(|c| c.value.clone()),
        };
        let focused = gpui::Focusable::focus_handle(self.field.read(cx), cx).is_focused(window);
        let place = l.columns[c.column].entries.iter().find(|e| e.key == c.key).map_or(0, |e| e.range.start);
        let path = self.set.files[c.column].path.clone();
        let hint = if focused { tr("Enter: write, Shift+Enter: new line, Esc: cancel") } else { tr("Enter: edit") };
        Some(
            div()
                .flex_shrink_0()
                .h(ui_px(118.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .p(px(8.))
                .border_t_1()
                .border_color(Theme::divider())
                .bg(Theme::panel())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(div().flex_shrink_0().text_color(Theme::text_muted()).child(self.language(c.column)))
                        .child(div().min_w_0().one_line().child(r.label.replace('\n', "⏎")))
                        .child(div().flex_1().min_w_0().one_line().text_color(Theme::warning()).child(notes.join("  ·  ")))
                        .child(div().flex_shrink_0().text_color(Theme::text_dim()).child(hint))
                        .child(
                            div()
                                .id("tr-open")
                                .flex_shrink_0()
                                .text_color(Theme::accent())
                                .cursor_pointer()
                                .child(tr("Show in the Text"))
                                .on_click(cx.listener(move |_, _, _, cx| cx.emit(TranslationsEvent::Open(path.clone(), place)))),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .gap(px(8.))
                        .children(source.map(|s| {
                            div().id("tr-source").flex_1().min_w_0().h_full().overflow_y_scroll().px(px(8.)).py(px(4.)).rounded(px(5.)).bg(Theme::editor_bg()).child(s)
                        }))
                        .child(
                            ui_kit::input_frame(focused, false, 70.)
                                .h_full()
                                .flex_1()
                                .min_w_0()
                                .when(!self.editable(), |d| d.opacity(0.5))
                                .child(div().size_full().py(px(3.)).child(self.field.clone()))
                                .when(focused, |d| d.child(ui_kit::focus_ring(ui_kit::RADIUS, 0.))),
                        ),
                )
                .into_any_element(),
        )
    }

    /// Rows shown, and the state of each cell of a key (smokes).
    #[cfg(feature = "smoke")]
    pub fn summary(&self, key: &str) -> Option<(usize, Vec<Cell>)> {
        let l = self.loaded.as_ref().filter(|_| self.loading.is_none())?;
        Some((self.shown.len(), l.rows.iter().find(|r| r.label == key)?.cells.clone()))
    }

    /// Types a value into a cell and writes it (smokes).
    #[cfg(feature = "smoke")]
    pub fn smoke_write(&mut self, key: &str, column: usize, value: &str, cx: &mut Context<Self>) {
        let at = self.loaded.as_ref().and_then(|l| self.shown.iter().position(|&i| l.rows[i].label == key));
        if let Some(at) = at {
            self.choose(at, column, cx);
            self.fill(value.into(), cx);
            self.commit(cx);
        }
    }
}

impl Render for TranslationsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.mode == Mode::Text {
            return div().relative().size_full().children(self.editor()).child(self.mode_buttons(cx).absolute().top(px(6.)).right(px(18.))).into_any_element();
        }
        self.scroll_to_x(self.scroll_x);
        let focused = self.focus.is_focused(window);
        let bar = self.render_bar(window, cx).into_any_element();
        let body = self.loaded.clone().map(|l| {
            let rows = l.clone();
            let list = uniform_list(
                "translations",
                self.shown.len(),
                cx.processor(move |this, range: Range<usize>, _, cx| range.filter_map(|i| this.render_row(i, &rows, focused, cx)).collect::<Vec<_>>()),
            )
            .size_full()
            .track_scroll(self.list.clone());
            let (view, seen) = (cx.entity().downgrade(), self.area);
            let measure = gpui::canvas(
                move |b, _, cx| {
                    let area = (f32::from(b.origin.x), f32::from(b.size.width));
                    if area != seen {
                        cx.defer(move |cx| {
                            let _ = view.update(cx, |v, cx| v.laid_out(area, cx));
                        });
                    }
                },
                |_, _, _, _| {},
            );
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .on_mouse_move(cx.listener(|this, e: &gpui::MouseMoveEvent, _, cx| {
                    if this.dragging {
                        this.dragging = e.dragging();
                        if this.dragging {
                            this.drag_to(e.position.x.into(), cx);
                        }
                    }
                }))
                .child(measure.absolute().top_0().left_0().size_full())
                .child(self.render_header(&l))
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .child(list)
                        .on_scroll_wheel(cx.listener(|this, e: &ScrollWheelEvent, _, cx| {
                            let d = e.delta.pixel_delta(px(20.));
                            let x = if e.modifiers.shift && d.x == px(0.) { d.y } else { d.x };
                            if x != px(0.) {
                                this.scroll_to_x(this.scroll_x - f32::from(x));
                                cx.notify();
                            }
                        }))
                        .child(crate::scrollbar::scrollbar(crate::scrollbar::Source::list(&self.list), self.bar.clone())),
                )
                .children(self.render_across(cx))
                .children(self.render_pane(&l, window, cx))
        });
        div()
            .id("translations-view")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(Theme::editor_bg())
            .font_family(ui_font())
            .text_size(ui_px(12.5))
            .text_color(Theme::text())
            .child(bar)
            .children(body)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(before: Option<&str>, value: &str) -> Write {
        Write { path: "de.json".into(), format: Format::Json, language: "de".into(), key: vec!["a".into()], before: before.map(str::to_string), value: value.into(), order: Vec::new() }
    }

    #[test]
    fn a_value_is_written_only_over_the_one_shown() {
        let text = "\u{feff}{\n  \"a\": \"Ä\"\n}\n";
        let e = edits(&write(Some("Ä"), "über \"x\" 😀"), text).unwrap();
        assert_eq!(translations::apply(text, &e), "\u{feff}{\n  \"a\": \"über \\\"x\\\" 😀\"\n}\n");
        assert!(edits(&write(Some("old"), "x"), text).is_err());
        assert!(edits(&write(None, "x"), text).is_err());
        assert!(edits(&write(Some("Ä"), "x"), "{ broken").is_err());
    }

    #[test]
    fn rows_are_found_by_key_and_text() {
        let row = |label: &str, value: Option<&str>| Row { key: vec![label.into()], label: label.into(), cells: vec![Cell { value: value.map(str::to_string), missing: value.is_none(), ..Default::default() }] };
        let rows = [row("menu.file", Some("Датотека")), row("menu.edit", None)];
        assert_eq!(visible(&rows, "", false), [0, 1]);
        assert_eq!(visible(&rows, "menu датот", false), [0]);
        assert_eq!(visible(&rows, "", true), [1]);
        assert!(visible(&rows, "zzz", false).is_empty());
    }
}
