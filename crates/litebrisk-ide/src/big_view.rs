//! The view of a file too large for the editor's whole-text features (docs/features.md, Large
//! files), and of any log file in its Log view. The text itself, its rows and the jobs over
//! it are in the `bigfile` crate; everything here that looks at the whole text runs in the
//! background and shows how far it is.

mod find;
mod input;
mod lines;
mod log_bar;
mod paint;
pub(crate) mod secrets;

use crate::editor::Editor;
use crate::theme::{ui_px, Theme};
use crate::tree_view::{TreeEvent, TreeView};
use bigfile::doc::Selection;
use bigfile::load::Stamp;
use bigfile::{reformat, Doc, Job, Paged, Rows, Source};
use gpui::prelude::*;
use gpui::{div, px, App, Context, Entity, EventEmitter, FocusHandle, Focusable, SharedString, Window};
use i18n::{tr, trf};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use text::encoding::TextEncoding;
use text::TextRope;

/// Files from this size on are not loaded: read-only, straight from the disk.
pub const LOAD_LIMIT: u64 = 1 << 30;
/// The clipboard takes its text on the UI thread, as UTF-16.
const COPY_LIMIT: usize = 16 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Text,
    Log,
    /// JSON and XML as a tree or a table, over the loaded text.
    Tree,
}

impl Mode {
    pub fn key(self) -> &'static str {
        match self {
            Mode::Text => "text",
            Mode::Log => "log",
            Mode::Tree => "tree",
        }
    }
    pub fn from_key(k: &str) -> Option<Mode> {
        [Mode::Text, Mode::Log].into_iter().find(|m| m.key() == k)
    }
}

pub enum BigEvent {
    /// The view switch in the corner was used: [`BigView::set_mode`], or another tab.
    Mode(Mode),
    /// A right click.
    Menu(gpui::Point<gpui::Pixels>),
    /// Show a CSV file as a table.
    Table,
    /// A message for the status bar; `true`: an error, shown as a balloon too.
    Status(String, bool),
    Saved(PathBuf),
    /// Saving was asked for and did not work out: whoever waits for it should not go on.
    NotSaved,
    /// The tree of the file was made.
    Tree(Entity<TreeView>),
}

/// A background job in progress, shown with its share done and Cancel.
struct Busy {
    what: SharedString,
    job: Job,
    /// Bytes the job goes through.
    total: usize,
    cancel: bool,
}

/// Something the user should decide or know, in the line above the text.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Notice {
    /// The file changed on disk under unsaved edits.
    Changed,
    /// The text could not be written, and why.
    NotSaved(String),
    OneLineJson,
    Message(String),
}

/// Whether log levels are worth looking for in this file.
pub fn is_log_path(p: &Path) -> bool {
    let name = p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    // `app.log`, and what rotation makes of it: `app.log.1`, `app.log-20261223`, `app.log.2026-12-23`.
    let rotated = name.find(".log").is_some_and(|i| {
        let rest = &name[i + 4..];
        rest.is_empty() || (rest.starts_with(['.', '-', '_']) && rest[1..].chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '_')))
    });
    rotated || matches!(name.as_str(), "syslog" | "messages" | "dmesg")
}

pub struct BigView {
    pub path: PathBuf,
    pub title: String,
    focus: FocusHandle,
    mode: Mode,
    /// The text when it is loaded (Text mode, up to [`LOAD_LIMIT`]).
    doc: Option<Doc>,
    /// The file when it is read as needed.
    file: Option<Arc<Paged>>,
    encoding: TextEncoding,
    lossy: bool,
    stamp: Stamp,
    loading: Option<Job>,
    error: Option<String>,
    busy: Option<Busy>,
    notice: Option<Notice>,
    /// Jobs of an older text or question are ignored when they end.
    generation: u64,

    /// The selection while there is no `doc`.
    selected: Selection,
    /// Preferred column for Up / Down, in shown characters.
    goal: Option<usize>,
    /// Line and column to go to once the text is there.
    wanted: Option<(usize, usize)>,
    /// UTF-16 length and start of the text an input method is composing.
    marked: Option<std::ops::Range<usize>>,

    /// The first row on screen, and how much of it is scrolled away.
    top: usize,
    offset: f32,
    scroll_x: f32,
    /// The caret moved: the next frame scrolls sideways to it.
    reveal_x: bool,
    wrap: bool,
    laid: Option<paint::Laid>,
    dragging: bool,
    bar: crate::scrollbar::BarState,

    find: Option<find::FindBar>,
    last_find: search::Options,
    log: Option<log_bar::LogState>,
    tree: Option<Entity<TreeView>>,
    /// The text that the tree shows.
    tree_of: Option<(u64, u64, usize)>,
}

impl EventEmitter<BigEvent> for BigView {}

impl Focusable for BigView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        // Keys typed at the tree are not for the text behind it.
        self.tree.as_ref().filter(|_| self.mode == Mode::Tree).map_or_else(|| self.focus.clone(), |t| t.focus_handle(cx))
    }
}

impl BigView {
    pub fn open(path: PathBuf, mode: Mode, cx: &mut Context<Self>) -> Self {
        let title = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let mut v = BigView {
            path,
            title,
            focus: cx.focus_handle(),
            mode,
            doc: None,
            file: None,
            encoding: TextEncoding::default(),
            lossy: false,
            stamp: Stamp::default(),
            loading: None,
            error: None,
            busy: None,
            notice: None,
            generation: 0,
            selected: Selection::default(),
            goal: None,
            wanted: None,
            marked: None,
            top: 0,
            offset: 0.,
            scroll_x: 0.,
            reveal_x: false,
            wrap: false,
            laid: None,
            dragging: false,
            bar: Default::default(),
            find: None,
            last_find: search::Options::default(),
            log: None,
            tree: None,
            tree_of: None,
        };
        v.start(cx);
        v
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }
    pub fn dirty(&self) -> bool {
        self.doc.as_ref().is_some_and(Doc::dirty)
    }
    /// The file has another name now.
    pub fn set_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.title = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        self.path = path;
        cx.notify();
    }
    /// The file was deleted on purpose: there is nothing to save.
    pub fn discard(&mut self) {
        if let Some(d) = &mut self.doc {
            d.mark_saved(d.state());
        }
    }
    /// Saving now.
    pub fn saving(&self) -> bool {
        self.busy.as_ref().is_some_and(|b| !b.cancel)
    }
    pub fn encoding_label(&self) -> String {
        self.encoding.label()
    }
    pub fn line_break_label(&self) -> Option<&'static str> {
        self.doc.as_ref().map(|d| if d.line_break == "\n" { "LF" } else { "CRLF" })
    }

    /// For the status bar: the place of the caret, the line break, the encoding.
    pub fn status_labels(&self) -> Vec<String> {
        let Some((line, column)) = self.position() else { return Vec::new() };
        let line = line.map_or_else(|| "…".into(), |l| l.to_string());
        std::iter::once(format!("{line}:{column}")).chain(self.line_break_label().map(String::from)).chain([self.encoding_label()]).collect()
    }

    /// Reads the file for the present mode, from its start.
    fn start(&mut self, cx: &mut Context<Self>) {
        self.stop_jobs();
        self.error = None;
        self.notice = None;
        self.stamp = bigfile::load::stamp(&self.path).unwrap_or_default();
        self.drop_doc(cx);
        self.file = None;
        self.laid = None;
        if self.mode == Mode::Log && self.log.is_none() {
            self.log = Some(log_bar::LogState::new(cx));
        }
        if self.mode == Mode::Log || self.stamp.len >= LOAD_LIMIT {
            self.open_paged(None, cx);
        } else {
            self.load(cx);
        }
        cx.notify();
    }

    fn stop_jobs(&mut self) {
        self.generation += 1;
        for j in [self.loading.take(), self.busy.take().map(|b| b.job)].into_iter().flatten() {
            j.cancel();
        }
        if let Some(l) = &mut self.log {
            l.forget();
        }
        self.stop_find();
    }

    /// Frees a loaded text on another thread: hundreds of megabytes take a while.
    fn drop_doc(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = self.doc.take() {
            cx.background_executor().spawn(async move { drop(d) }).detach();
        }
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let job = Job::default();
        self.loading = Some(job.clone());
        let generation = self.generation;
        let path = self.path.clone();
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<TextRope>();
        let work = cx.background_executor().spawn(async move { bigfile::load::load(&path, &job, |rope| drop(tx.unbounded_send(rope))) });
        cx.spawn(async move |this, cx| {
            use futures::StreamExt as _;
            while let Some(rope) = rx.next().await {
                let going = this.update(cx, |v, cx| {
                    if v.generation != generation {
                        return false;
                    }
                    v.show_loaded(rope, cx);
                    true
                });
                if !going.unwrap_or(false) {
                    return;
                }
            }
            let result = work.await;
            let _ = this.update(cx, |v, cx| {
                if v.generation != generation {
                    return;
                }
                v.loading = None;
                match result {
                    Ok(l) => {
                        v.show_loaded(l.rope, cx);
                        (v.encoding, v.lossy, v.stamp) = (l.encoding, l.lossy, l.stamp);
                        if let Some(d) = &mut v.doc {
                            d.line_break = if l.crlf { "\r\n" } else { "\n" };
                            d.indent = settings_indent(&v.path);
                        }
                        v.text_changed(cx);
                        v.offer_format();
                    }
                    Err(e) => v.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn show_loaded(&mut self, rope: TextRope, cx: &mut Context<Self>) {
        match &mut self.doc {
            Some(d) => d.set_loading(rope),
            None => self.doc = Some(Doc::new(rope, "\n")),
        }
        cx.notify();
    }

    /// Reads the file as it is shown. `encoding`: known from having read it all.
    fn open_paged(&mut self, encoding: Option<TextEncoding>, cx: &mut Context<Self>) {
        /// The first text waits for this much: the rest may show another encoding later.
        const HEAD: usize = 4 << 20;
        let job = Job::default();
        self.loading = Some(job.clone());
        let generation = self.generation;
        let path = self.path.clone();
        cx.spawn(async move |this, cx| {
            let bg = cx.background_executor().clone();
            let j = job.clone();
            let opened = bg
                .spawn(async move {
                    let e = encoding.map_or_else(|| bigfile::load::sniff(&path, HEAD, &j), Ok)?;
                    Paged::open(&path, e)
                })
                .await;
            let file = match opened {
                Ok(f) => Arc::new(f),
                Err(e) => {
                    let _ = this.update(cx, |v, cx| {
                        if v.generation == generation {
                            (v.loading, v.error) = (None, Some(e.to_string()));
                            cx.notify();
                        }
                    });
                    return;
                }
            };
            let f = file.clone();
            let shown = this.update(cx, |v, cx| {
                if v.generation != generation {
                    return false;
                }
                v.encoding = f.encoding;
                (v.top, v.offset) = (v.top.max(f.start), 0.);
                v.selected = Selection::caret(v.selected.head.clamp(f.start, f.len().max(f.start)));
                v.file = Some(f);
                cx.notify();
                true
            });
            if !shown.unwrap_or(false) {
                return;
            }
            let path = this.update(cx, |v, _| v.path.clone()).unwrap_or_default();
            let real = bg
                .spawn(async move {
                    file.index(&job);
                    let known = encoding.is_some() || file.encoding != TextEncoding::default() || file.len() <= HEAD;
                    // A file that cannot be read anymore: the disk check finds out.
                    (!known).then(|| bigfile::load::sniff(&path, usize::MAX, &job).ok()).flatten().filter(|e| *e != file.encoding)
                })
                .await;
            let _ = this.update(cx, |v, cx| {
                if v.generation == generation {
                    if real.is_some() {
                        return v.open_paged(real, cx);
                    }
                    v.loading = None;
                    v.text_changed(cx);
                    v.follow_end(cx);
                }
            });
        })
        .detach();
    }

    /// The text behind the rows on screen.
    fn source(&self) -> Option<Source> {
        match (&self.doc, &self.file) {
            (Some(d), _) => Some(Source::Text(d.rope().clone())),
            (None, Some(f)) => Some(Source::File(f.clone())),
            _ => None,
        }
    }

    /// Changes whenever the rows on screen may have.
    fn version(&self) -> (u64, u64, usize) {
        (self.generation, self.doc.as_ref().map_or(0, Doc::version), self.file.as_ref().map_or(0, |f| f.len()))
    }

    fn selection(&self) -> Selection {
        self.doc.as_ref().map_or(self.selected, |d| d.selection)
    }

    fn select(&mut self, s: Selection) {
        match &mut self.doc {
            Some(d) => d.select(s),
            None => self.selected = s,
        }
    }

    /// Typing is possible: the text is loaded whole, in an encoding that can be written back.
    fn editable(&self) -> bool {
        self.doc.is_some() && self.loading.is_none() && !self.lossy && self.busy.is_none()
    }

    /// Runs `f` with how the source is cut into rows now. `None` before anything is loaded.
    fn with_rows<T>(&self, f: impl FnOnce(Rows) -> Option<T>) -> Option<T> {
        let source = self.source()?;
        let columns = self.laid.as_ref().map_or(120, |l| l.columns);
        let only = self.log.as_ref().filter(|_| self.mode == Mode::Log).and_then(|l| l.shown());
        f(Rows { source: &source, columns, wrap: self.wrap, only })
    }

    /// The text changed: matches found in the old one are looked for again.
    fn text_changed(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = &mut self.doc {
            let trash = std::mem::take(&mut d.trash);
            if !trash.is_empty() {
                cx.background_executor().spawn(async move { drop(trash) }).detach();
            }
        }
        if self.notice == Some(Notice::OneLineJson) {
            self.notice = None;
        }
        self.show_tree(cx);
        self.recount(cx);
        self.refilter(cx);
        if let Some((line, column)) = self.wanted.take() {
            self.go_to_line(Some(line), column, cx);
        }
        cx.notify();
    }

    // --- Background jobs ----------------------------------------------------------------

    /// Runs `work` off the UI thread, with the share done and Cancel in the line above the
    /// text, then `done` with its result. One at a time; the text cannot be edited meanwhile.
    fn run_job<T: Send + 'static>(
        &mut self,
        what: SharedString,
        total: usize,
        cancel: bool,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Job) -> T + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        if self.busy.is_some() {
            return cx.emit(BigEvent::Status(tr("Wait for the running operation, or cancel it").into(), false));
        }
        let job = Job::default();
        self.busy = Some(Busy { what, job: job.clone(), total, cancel });
        let generation = self.generation;
        let task = cx.background_executor().spawn(async move { work(&job) });
        self.repaint_while_busy(cx);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |v, cx| {
                if v.generation == generation {
                    v.busy = None;
                    done(v, result, cx);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// The share done is read by the frames, which this asks for; it ends with the job.
    fn repaint_while_busy(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(100)).await;
            let on = this.update(cx, |v, cx| {
                cx.notify();
                v.busy.is_some()
            });
            if !on.unwrap_or(false) {
                break;
            }
        })
        .detach();
    }

    fn status(&self, text: String, error: bool, cx: &mut Context<Self>) {
        cx.emit(BigEvent::Status(text, error));
    }

    // --- Saving and the disk --------------------------------------------------------------

    /// Writes the text to its file in the background; [`BigEvent::Saved`] or
    /// [`BigEvent::NotSaved`] tells how it went.
    pub fn save(&mut self, cx: &mut Context<Self>) {
        self.save_as(self.encoding, false, cx);
    }

    fn save_as(&mut self, encoding: TextEncoding, overwrite: bool, cx: &mut Context<Self>) {
        let Some(d) = self.doc.as_ref().filter(|d| d.dirty()) else { return };
        if self.busy.is_some() {
            cx.emit(BigEvent::NotSaved);
            return self.status(tr("Wait for the running operation, or cancel it").into(), false, cx);
        }
        let (rope, state, path, known) = (d.rope().clone(), d.state(), self.path.clone(), self.stamp);
        let total = rope.len_bytes();
        enum Outcome {
            Saved(Stamp),
            Changed,
            Failed(bigfile::save::Failed),
        }
        self.run_job(
            tr("Saving").into(),
            total,
            false,
            cx,
            move |job| {
                // Somebody else's changes are not overwritten without asking.
                if !overwrite && bigfile::load::stamp(&path).is_some_and(|now| now != known) {
                    return Outcome::Changed;
                }
                match bigfile::save::save(&path, &rope, encoding, job) {
                    Ok(()) => Outcome::Saved(bigfile::load::stamp(&path).unwrap_or_default()),
                    Err(e) => Outcome::Failed(e),
                }
            },
            move |v, outcome, cx| match outcome {
                Outcome::Saved(stamp) => {
                    (v.stamp, v.encoding) = (stamp, encoding);
                    v.notice = None;
                    if let Some(d) = &mut v.doc {
                        d.mark_saved(state);
                    }
                    cx.emit(BigEvent::Saved(v.path.clone()));
                }
                Outcome::Changed => {
                    v.notice = Some(Notice::Changed);
                    cx.emit(BigEvent::NotSaved);
                }
                // As in the editor: UTF-8 has every character.
                Outcome::Failed(bigfile::save::Failed::Encoding(e)) if encoding.encoding != text::encoding::encoding_rs::UTF_8 => {
                    v.status(trf("{file}: {reason}. Saved in UTF-8 instead.", &[("file", &v.title), ("reason", &e)]), false, cx);
                    v.save_as(TextEncoding::default(), overwrite, cx);
                }
                Outcome::Failed(e) => {
                    let e = match e {
                        bigfile::save::Failed::Encoding(e) => e,
                        bigfile::save::Failed::Io(e) => e.to_string(),
                    };
                    let message = trf("Cannot save {file}: {err}", &[("file", &v.title), ("err", &e)]);
                    v.notice = Some(Notice::NotSaved(message.clone()));
                    cx.emit(BigEvent::NotSaved);
                    v.status(message, true, cx);
                }
            },
        );
    }

    /// Compares the file with what was read, off the UI thread: new lines at its end are read
    /// on, any other change is loaded again. Unsaved edits stay, with a question.
    pub fn check_disk(&mut self, cx: &mut Context<Self>) {
        if self.loading.is_some() || self.busy.is_some() || self.error.is_some() {
            return;
        }
        let (path, known, generation) = (self.path.clone(), self.stamp, self.generation);
        let source = self.source();
        let task = cx.background_executor().spawn(async move {
            let now = bigfile::load::stamp(&path).filter(|now| *now != known)?;
            Some((now, source.and_then(|s| bigfile::load::grew(&path, &s, known, now))))
        });
        cx.spawn(async move |this, cx| {
            let Some((now, tail)) = task.await else { return };
            let _ = this.update(cx, |v, cx| {
                if v.generation != generation || v.stamp != known || v.busy.is_some() {
                    return;
                }
                if v.dirty() {
                    v.notice = Some(Notice::Changed);
                    return cx.notify();
                }
                match tail {
                    Some(tail) => v.grow(now, tail, cx),
                    None => v.start(cx),
                }
            });
        })
        .detach();
    }

    fn grow(&mut self, now: Stamp, tail: String, cx: &mut Context<Self>) {
        self.stamp = now;
        if let Some(d) = &mut self.doc {
            d.append_saved(&tail);
            return self.text_changed(cx);
        }
        let Some(f) = self.file.clone() else { return };
        let job = Job::default();
        self.loading = Some(job.clone());
        let generation = self.generation;
        let task = cx.background_executor().spawn(async move { f.index(&job) });
        cx.spawn(async move |this, cx| {
            task.await;
            let _ = this.update(cx, |v, cx| {
                if v.generation == generation {
                    v.loading = None;
                    v.log_grew(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    // --- Formatting -----------------------------------------------------------------------

    fn offer_format(&mut self) {
        if self.lossy || !settings::format_offer() || format::Kind::of(&self.path) != Some(format::Kind::Json) {
            return;
        }
        if let Some(d) = &self.doc {
            let r = d.rope();
            let head = r.char_to_byte(r.byte_to_char(r.len_bytes().min(4096)));
            if reformat::one_line_json(&d.text(0..head)) {
                self.notice = Some(Notice::OneLineJson);
            }
        }
    }

    /// Reformat Code, Minify or Sort Keys of the whole text: one undo step, the caret and the
    /// top row on the same tokens.
    pub fn reformat(&mut self, what: reformat::What, cx: &mut Context<Self>) {
        if !self.editable() {
            return self.status(tr("This view is read-only").into(), false, cx);
        }
        let Some(d) = &self.doc else { return };
        let (rope, version, line_break) = (d.rope().clone(), d.version(), d.line_break);
        let follow = [d.selection.head, self.top];
        let total = rope.len_bytes();
        let old = rope.clone();
        self.run_job(
            tr("Formatting").into(),
            total,
            true,
            cx,
            move |job| reformat::run(&rope, &what, line_break, &follow, job).map(|(new, places)| (new != rope).then_some((new, places))),
            move |v, result, cx| {
                let Some(d) = v.doc.as_mut().filter(|d| d.version() == version) else { return };
                let message = match result {
                    Ok(None) => tr("No changes: the file is already formatted").into(),
                    Ok(Some((new, places))) => {
                        d.set_rope(new, Selection::caret(places[0]));
                        v.top = places[1];
                        v.offset = 0.;
                        v.scroll_x = 0.;
                        v.notice = None;
                        v.snap_top();
                        v.text_changed(cx);
                        tr("Reformatted the file").into()
                    }
                    Err(reformat::Failed::Cancelled) => tr("Formatting cancelled; the file was not changed").into(),
                    Err(reformat::Failed::At(at, why)) => {
                        // Show the place: a one-line file has no useful line number.
                        let at = old.char_to_byte(old.byte_to_char(at.min(old.len_bytes())));
                        let line = old.byte_to_line(at);
                        let column = old.byte_to_char(at) - old.line_to_char(line);
                        v.go_to(at, cx);
                        let e = trf(
                            "Not formatted: line {line}, column {column}: {error}",
                            &[("line", &(line + 1).to_string()), ("column", &(column + 1).to_string()), ("error", &why)],
                        );
                        v.notice = Some(Notice::Message(e.clone()));
                        e
                    }
                    Err(reformat::Failed::TooLarge) => {
                        let limit = crate::file_open::size_label(reformat::MAX_WHOLE as u64);
                        trf("Only JSON is formatted in files over {limit}", &[("limit", &limit)])
                    }
                    Err(reformat::Failed::Message(e)) => {
                        let e = trf("Not formatted: {error}", &[("error", &e)]);
                        v.notice = Some(Notice::Message(e.clone()));
                        e
                    }
                };
                v.status(message, false, cx);
            },
        );
    }

    /// What Reformat Code does here; none for a language without a formatter.
    pub fn formatter(&self) -> Option<reformat::What> {
        let indent = self.doc.as_ref().map_or_else(|| "  ".into(), |d| d.indent.clone());
        Some(match format::Kind::of(&self.path)? {
            format::Kind::Json => reformat::What::Json(format::json::Style::Pretty(indent)),
            format::Kind::JsonLines => reformat::What::Json(format::json::Style::Lines),
            kind => reformat::What::Other(kind, indent),
        })
    }

    // --- The mode ---------------------------------------------------------------------------

    /// Shows the file in the other view, at the same place. False: there are unsaved edits.
    pub fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) -> bool {
        if mode == self.mode {
            return true;
        }
        if mode == Mode::Tree || self.mode == Mode::Tree {
            self.mode = mode;
            self.show_tree(cx);
            return true;
        }
        if self.dirty() {
            self.status(tr("Save the file first: the Log view reads it from the disk").into(), true, cx);
            return false;
        }
        self.mode = mode;
        if let Some(l) = &mut self.log {
            l.unfollow();
        }
        self.start(cx);
        true
    }

    pub fn has_tree(&self) -> bool {
        datatree::Format::of(&self.path).is_some_and(datatree::Format::any_size)
    }

    pub fn tree(&self) -> Option<&Entity<TreeView>> {
        self.tree.as_ref().filter(|_| self.mode == Mode::Tree)
    }

    /// Gives the tree the text as it is now, once it is loaded.
    fn show_tree(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(format) = datatree::Format::of(&self.path).filter(|_| self.mode == Mode::Tree) else { return };
        let tree = match &self.tree {
            Some(t) => t.clone(),
            None => {
                let t = cx.new(|cx| TreeView::for_source(None, format, true, cx));
                cx.subscribe(&t, |v: &mut Self, _, e: &TreeEvent, cx| match e {
                    TreeEvent::Edit(edits) => v.edit_from_tree(edits, cx),
                    TreeEvent::Show(at) => {
                        v.show_at(*at, cx);
                        cx.emit(BigEvent::Mode(Mode::Text));
                    }
                    _ => {}
                })
                .detach();
                cx.emit(BigEvent::Tree(t.clone()));
                self.tree = Some(t.clone());
                t
            }
        };
        tree.update(cx, |t, _| t.back());
        let version = self.version();
        if self.loading.is_none() && self.tree_of != Some(version) {
            if let Some(s) = self.source() {
                self.tree_of = Some(version);
                let writable = self.editable();
                tree.update(cx, |t, cx| t.set_source(s, writable, cx));
            }
        }
    }

    /// The caret to a place in the text, which is shown there.
    fn show_at(&mut self, at: usize, cx: &mut Context<Self>) {
        self.select(Selection::caret(at));
        self.reveal();
        cx.notify();
    }

    /// Changes of values made in the tree, as one step.
    fn edit_from_tree(&mut self, edits: &[datatree::edit::Edit], cx: &mut Context<Self>) {
        if !self.editable() || self.tree_of != Some(self.version()) {
            return self.status(tr("The text has changed: try again").into(), false, cx);
        }
        let Some(d) = &mut self.doc else { return };
        let mut rope = d.rope().clone();
        let mut edits: Vec<_> = edits.iter().collect();
        edits.sort_by_key(|e| std::cmp::Reverse(e.0.start));
        let replaced = edits.iter().map(|(r, t)| r.len() + t.len()).sum();
        let mut caret = 0;
        for (range, text) in edits {
            let (a, b) = (rope.byte_to_char(range.start), rope.byte_to_char(range.end));
            rope.remove(a..b);
            rope.insert(a, text);
            caret = range.start;
        }
        d.set_part(rope, replaced, Selection::caret(caret));
        self.text_changed(cx);
    }

    /// Undo and Redo while the tree is shown.
    pub fn undo_in_tree(&mut self, undo: bool, cx: &mut Context<Self>) {
        if !self.editable() {
            return;
        }
        if self.doc.as_mut().is_some_and(|d| if undo { d.undo() } else { d.redo() }) {
            self.text_changed(cx);
        }
    }

    // --- The line above the text --------------------------------------------------------------

    fn note(&self) -> String {
        let size = crate::file_open::size_label(self.stamp.len);
        if let Some(e) = &self.error {
            return trf("Cannot read the file: {error}", &[("error", e)]);
        }
        if self.loading.is_some() && self.doc.is_some() {
            return trf("Loading {size}…", &[("size", &size)]);
        }
        match (self.mode, &self.doc) {
            (Mode::Log, _) => String::new(),
            (_, Some(_)) if self.lossy => {
                trf("{size}, read-only: some bytes are not text in {encoding}", &[("size", &size), ("encoding", &self.encoding.label())])
            }
            (_, Some(_)) => trf("Large file ({size}): code insight, folding, several carets, change marks, autosave and Local History are off", &[("size", &size)]),
            (_, None) => trf("Very large file ({size}): read-only, read from the disk as you scroll", &[("size", &size)]),
        }
    }

    fn render_note(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let link = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .flex_none()
                .px(px(6.))
                .rounded(px(4.))
                .cursor_pointer()
                .text_color(Theme::accent_label())
                .hover(|s| s.bg(Theme::hover_row()))
                .child(label)
        };
        let mut row = div()
            .flex_none()
            .h(ui_px(26.))
            .flex()
            .items_center()
            .gap(px(6.))
            .pl(px(10.))
            .pr(px(18.))
            .border_b_1()
            .border_color(Theme::divider())
            .bg(Theme::editor_bg())
            .font_family(crate::theme::ui_font())
            .text_size(ui_px(12.))
            .text_color(Theme::text_muted());
        let words = |t: String| div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(t);
        if let Some(b) = &self.busy {
            let percent = (b.job.done() * 100).checked_div(b.total).unwrap_or(0).min(100);
            row = row.child(words(format!("{}… {percent}%", b.what))).when(b.cancel, |d| {
                d.child(link("big-cancel", tr("Cancel")).on_click(cx.listener(|v, _, _, _| {
                    if let Some(b) = &v.busy {
                        b.job.cancel();
                    }
                })))
            });
        } else {
            row = match &self.notice {
                Some(Notice::Changed) => row
                    .text_color(Theme::warning())
                    .child(words(tr("The file changed on disk while you have unsaved edits").into()))
                    .child(link("big-reload", tr("Reload and lose my edits")).on_click(cx.listener(|v, _, _, cx| v.start(cx))))
                    .child(link("big-mine", tr("Overwrite with mine")).on_click(cx.listener(|v, _, _, cx| {
                        v.notice = None;
                        v.save_as(v.encoding, true, cx);
                    }))),
                Some(Notice::NotSaved(m)) => row
                    .text_color(Theme::error())
                    .child(words(m.clone()))
                    .child(link("big-again", tr("Save Again")).on_click(cx.listener(|v, _, _, cx| {
                        v.notice = None;
                        v.save(cx);
                    })))
                    .child(link("big-discard", tr("Reload and lose my edits")).on_click(cx.listener(|v, _, _, cx| v.start(cx)))),
                Some(Notice::OneLineJson) => row
                    .child(words(tr("This JSON is on one line").into()))
                    .child(link("big-format", tr("Format")).on_click(cx.listener(|v, _, _, cx| {
                        if let Some(what) = v.formatter() {
                            v.reformat(what, cx);
                        }
                    })))
                    .child(link("big-no-format", tr("Dismiss")).on_click(cx.listener(|v, _, _, cx| {
                        v.notice = None;
                        cx.notify();
                    }))),
                Some(Notice::Message(m)) => row.text_color(Theme::warning()).child(words(m.clone())).child(link("big-ok", tr("Dismiss")).on_click(
                    cx.listener(|v, _, _, cx| {
                        v.notice = None;
                        cx.notify();
                    }),
                )),
                None => row.when(self.error.is_some(), |d| d.text_color(Theme::error())).child(words(self.note())),
            };
        }
        row.child(div().flex_1()).children(self.switch(cx))
    }

    fn switch(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        if tabular::is_table_path(&self.path) {
            let table = crate::ui_kit::icon_button("big-table", "table", true)
                .tooltip(|_, cx| cx.new(|_| crate::workspace::Tip(tr("Table").into())).into())
                .on_click(cx.listener(|_, _, _, cx| cx.emit(BigEvent::Table)));
            return Some(div().flex_none().child(table));
        }
        if self.has_tree() {
            let on = self.mode == Mode::Tree;
            let button = |id: &'static str, icon: &'static str, tip: &'static str, on: bool, mode: Mode, cx: &mut Context<Self>| {
                crate::ui_kit::view_button(id, icon, tip, on).on_click(cx.listener(move |_, _, _, cx| cx.emit(BigEvent::Mode(mode))))
            };
            let text = button("big-text", "align-justify", tr("Text"), !on, Mode::Text, cx);
            return Some(crate::ui_kit::view_buttons().child(text).child(button("big-tree", "data-tree", tr("Tree"), on, Mode::Tree, cx)));
        }
        let set = cx.listener(|_, m: &Mode, _, cx| cx.emit(BigEvent::Mode(*m)));
        (is_log_path(&self.path) && settings::log_view()).then(|| mode_buttons(self.mode, set))
    }
}

/// The Text / Log switch in the corner of a tab.
pub fn mode_buttons(now: Mode, set: impl Fn(&Mode, &mut Window, &mut App) + 'static) -> gpui::Div {
    let set = std::rc::Rc::new(set);
    div()
        .flex()
        .flex_none()
        .gap(px(2.))
        .p(px(1.))
        .rounded(px(6.))
        .bg(Theme::panel())
        .border_1()
        .border_color(Theme::divider())
        .children([(Mode::Text, "align-justify", tr("Text")), (Mode::Log, "list-todo", tr("Log"))].map(|(mode, icon, tip)| {
            let (on, set) = (mode == now, set.clone());
            div()
                .id(SharedString::from(format!("big-mode-{}", mode.key())))
                .size(ui_px(20.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .cursor_pointer()
                .when(on, |d| d.bg(Theme::selection_row()))
                .when(!on, |d| d.hover(|s| s.bg(Theme::hover_row())))
                .tooltip(move |_, cx| cx.new(|_| crate::workspace::Tip(tip.into())).into())
                .child(crate::icons::ui_icon(icon, 13., if on { Theme::text() } else { Theme::text_muted() }))
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| set(&mode, window, cx))
        }))
}

/// The indentation Tab and Reformat Code use for a file of this name.
fn settings_indent(path: &Path) -> String {
    match format::Kind::of(path) {
        Some(format::Kind::Json | format::Kind::Yaml) => "  ".into(),
        _ => "    ".into(),
    }
}

/// A one-line field.
fn field(text: &str, cx: &mut Context<BigView>) -> Entity<Editor> {
    cx.new(|cx| {
        let mut e = Editor::scratch(text, cx);
        e.buffer.auto_pairs = false;
        e.is_field = true;
        e
    })
}

impl Drop for BigView {
    fn drop(&mut self) {
        // A closed tab's jobs end; a save goes on, it is the only one that must.
        if !self.saving() {
            self.stop_jobs();
        }
    }
}

impl Render for BigView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The Log view has a bar of its own, with the switch.
        if let Some(tree) = self.tree().cloned() {
            let note = self.error.is_some() || self.loading.is_some() || self.busy.is_some() || self.notice.as_ref().is_some_and(|n| *n != Notice::OneLineJson);
            let note = note.then(|| self.render_note(cx).into_any_element());
            return div().id("big-view").size_full().flex().flex_col().bg(Theme::editor_bg()).children(note).child(div().flex_1().min_h_0().child(tree));
        }
        let note = (self.mode == Mode::Text || self.error.is_some()).then(|| self.render_note(cx).into_any_element());
        div()
            .id("big-view")
            .key_context("Editor")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(Theme::editor_bg())
            .children(note)
            .children(self.render_log_bar(window, cx))
            .children(self.render_find_bar(window, cx))
            .child(self.render_text(cx))
    }
}

#[cfg(feature = "smoke")]
impl BigView {
    /// Everything is read, counted and filtered, and no job runs.
    pub fn smoke_idle(&self) -> bool {
        let found = self.find.is_none() || self.smoke_found().1;
        self.loading.is_none() && self.busy.is_none() && self.error.is_none() && found && self.source().is_some()
    }
    pub fn smoke_source(&self) -> Option<Source> {
        self.source()
    }
    pub fn smoke_selection(&self) -> std::ops::Range<usize> {
        self.selection().range()
    }
    pub fn smoke_select(&mut self, anchor: usize, head: usize, cx: &mut Context<Self>) {
        self.select(Selection { anchor, head });
        cx.notify();
    }
    /// The Cancel of the line above the text.
    pub fn smoke_cancel(&self) {
        if let Some(b) = &self.busy {
            b.job.cancel();
        }
    }
    /// Rows drawn by the last frame.
    pub fn smoke_rows(&self) -> usize {
        self.laid.as_ref().map_or(0, |l| l.rows.len())
    }
    pub fn smoke_version(&self) -> u64 {
        self.version().1
    }
    pub fn smoke_notice(&self) -> String {
        format!("{:?}", self.notice)
    }
    pub fn smoke_start(&mut self, cx: &mut Context<Self>) {
        self.start(cx);
    }
    /// Text as typed.
    pub fn smoke_type(&mut self, t: &str, window: &mut Window, cx: &mut Context<Self>) {
        gpui::EntityInputHandler::replace_text_in_range(self, None, t, window, cx);
    }
}
