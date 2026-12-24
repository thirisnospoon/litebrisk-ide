//! What stands after a line's code, one text a line: the value it prints until the program ends
//! (`breakpoints.rs`), else its most severe problem, else why a test
//! failed there (`test_failures.rs`), else the offer to update the calls after its signature was
//! edited (`signature_offer.rs`), else what a run of the project's pipeline said about it
//! (`run_notes.rs`), else what the code gave (`results.rs`), else the description of its
//! bookmark, else the time of a function after Profile, else on the caret's line who changed
//! it last ("Andrii, 3 days ago: Fix the login"). Below a value in this order stand the notes
//! that are part of the line as drawn (`inlay.rs`: versions, cron in words).
//!
//! None of them moves while the user types. Problems follow the text through the edits, and new
//! ones are taken in once typing has paused; the blame is that of HEAD, looked up through the
//! change marks, and only after the caret has rested.

use super::{line_height, squiggle, Editor, EditorEvent, Found};
use crate::theme::Theme;
use gpui::{font, point, px, size, Bounds, Context, Hsla, Pixels, Point, ShapedLine, SharedString, TextRun, UnderlineStyle, Window};
use i18n::{tr, trf};
use lint::{Diagnostic, Severity};
use settings::LineProblems;
use std::cell::{OnceCell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long typing pauses before new problems replace the ones shown.
const TYPING_REST: Duration = Duration::from_millis(700);
/// How long the caret rests on a line before its author shows.
const CARET_REST: Duration = Duration::from_millis(400);
/// Between the code and the text after it, in columns.
const GAP: f32 = 3.;
/// A text with less room than this many columns is not shown.
const MIN_COLS: f32 = 10.;
/// Characters of a message that are kept: more than fits on a line.
const MAX_TEXT: usize = 400;
/// Ruff's codes for a comparison and an expression whose value nothing uses.
const UNUSED_VALUE: [&str; 2] = ["B015", "B018"];

struct LineProblem {
    /// Where the problem starts (a char position of the text version `Problems::version`).
    at: usize,
    severity: Severity,
    /// The checker and the problem's place in its results (`Problems::found`).
    found: (usize, usize),
    /// Its text without hidden secrets, made when it is first shown.
    shown: OnceCell<SharedString>,
}

/// One checker's results and what leads from their text to the current one.
struct Results {
    source: usize,
    found: Arc<[Diagnostic]>,
    rope: text::TextRope,
    changes: Vec<(usize, usize, usize)>,
}

/// The errors and warnings of all checkers by position. A long file can have tens of thousands.
fn by_position(results: Vec<Results>) -> Vec<LineProblem> {
    let mut items = Vec::new();
    for Results { source, found, rope, changes } in results {
        let shown = found.iter().enumerate().filter(|(_, d)| d.severity <= Severity::Warning && !squiggle::is_deprecated(d));
        items.extend(shown.map(|(i, d)| LineProblem {
            at: text::map_through(text::rope_pos(&rope, d.start.line, d.start.col), &changes),
            severity: d.severity,
            found: (source, i),
            shown: OnceCell::new(),
        }));
    }
    items.sort_by_key(|i| i.at);
    items
}

#[derive(Default)]
pub(super) struct Problems {
    /// Errors and warnings, by position.
    items: Vec<LineProblem>,
    /// The results `items` point into.
    found: Found,
    /// The text version `items` are at.
    version: u64,
    /// Counts the checkers' results; `taken` of them are in `items` or on their way there.
    results: u64,
    taken: u64,
    edited: Option<Instant>,
    waiting: bool,
}

impl Problems {
    /// A checker reported.
    pub(super) fn reported(&mut self) {
        self.results += 1;
    }
}

/// The blame of a file at HEAD; a commit is stored once.
pub struct FileBlame {
    commits: Vec<git::BlameLine>,
    /// The commit of each line.
    lines: Vec<u32>,
}

impl FileBlame {
    pub fn new(blame: Vec<git::BlameLine>) -> Self {
        let mut index = std::collections::HashMap::new();
        let mut commits: Vec<git::BlameLine> = Vec::new();
        let lines = blame
            .into_iter()
            .map(|b| {
                *index.entry(b.hash.clone()).or_insert_with(|| {
                    commits.push(b);
                    commits.len() as u32 - 1
                })
            })
            .collect();
        FileBlame { commits, lines }
    }

    fn at(&self, line: usize) -> Option<&git::BlameLine> {
        self.commits.get(*self.lines.get(line)? as usize)
    }
}

struct Author {
    text: SharedString,
    /// None for a line that is not committed yet.
    commit: Option<String>,
}

#[derive(Default)]
pub(super) struct CaretBlame {
    /// The caret's line and the text version.
    key: Option<(usize, u64)>,
    rested: bool,
    /// Asked of the workspace, which answers once per HEAD.
    asked: bool,
    file: Option<FileBlame>,
    author: Option<Author>,
    pub(super) hover: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    /// Why a test failed here (editor/test_failures.rs).
    Failure,
    /// `true`: a live one.
    Result(bool),
    Problem,
    Note,
    /// What the line sent to the database.
    Sql,
    /// Update calls (editor/signature_offer.rs).
    Update,
    /// How long a function took, after Profile.
    Time,
    Blame,
}

/// A text as it was painted.
#[cfg_attr(not(feature = "smoke"), allow(dead_code))]
pub(super) struct Painted {
    pub(super) line: usize,
    text: SharedString,
    pub(super) bounds: Bounds<Pixels>,
    pub(super) kind: Kind,
}

pub(super) type PaintedTexts = Rc<RefCell<Vec<Painted>>>;

/// Where the texts of a line may go.
pub(super) struct Place {
    pub line: usize,
    /// The end of what the line shows already, and the top of its last row.
    pub end: Point<Pixels>,
    /// The texts end before this.
    pub right: Pixels,
}

impl Editor {
    /// Before a frame: the problems at the current positions, with the latest results unless
    /// the user is typing.
    pub(super) fn update_line_problems(&mut self, cx: &mut Context<Self>) {
        let version = self.buffer.version();
        let p = &mut self.line_problems;
        if settings::line_problems() == LineProblems::Off || self.is_field {
            // Taken in again when switched on.
            *p = Problems { version, results: p.results, ..Default::default() };
            return;
        }
        if p.version != version {
            match self.buffer.changes_since(p.version) {
                Some(changes) => p.items.iter_mut().for_each(|i| i.at = text::map_through(i.at, &changes)),
                None => p.items.clear(),
            }
            p.version = version;
            if p.taken > 0 {
                p.edited = Some(Instant::now());
            }
        }
        if p.taken == p.results {
            return;
        }
        let wait = p.edited.map_or(Duration::ZERO, |t| TYPING_REST.saturating_sub(t.elapsed()));
        if wait.is_zero() {
            self.take_problems(cx);
        } else if !p.waiting {
            p.waiting = true;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |e, cx| {
                    e.line_problems.waiting = false;
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// Puts the checkers' latest results in the place of the ones shown, in the background.
    fn take_problems(&mut self, cx: &mut Context<Self>) {
        let (version, found) = (self.buffer.version(), self.by_source.clone());
        let results = found.iter().zip(&self.source_base).enumerate().filter_map(|(source, (found, (version, rope)))| {
            let changes = self.buffer.changes_since(*version)?;
            Some(Results { source, found: found.clone(), rope: rope.clone(), changes })
        });
        let results: Vec<_> = results.collect();
        self.line_problems.taken = self.line_problems.results;
        let taken = self.line_problems.taken;
        let task = cx.background_executor().spawn(async move { by_position(results) });
        cx.spawn(async move |this, cx| {
            let items = task.await;
            let _ = this.update(cx, |e, cx| {
                // Newer results are on their way, or it was switched off.
                if e.line_problems.taken == taken {
                    // Edits made meanwhile are applied before the next frame.
                    (e.line_problems.items, e.line_problems.found, e.line_problems.version) = (items, found, version);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The most severe problem that starts on `line`.
    /// The problem after `line`, as the setting has it. `valued`: the line has a result, so an
    /// expression that is there only for its value is no problem.
    pub(super) fn shown_problem(&self, line: usize, valued: bool) -> Option<(Severity, SharedString)> {
        match settings::line_problems() {
            LineProblems::Off => None,
            LineProblems::Caret if line != self.caret_line_col().0 => None,
            _ => self.line_problem(line, valued),
        }
    }

    fn line_problem(&self, line: usize, valued: bool) -> Option<(Severity, SharedString)> {
        let items = &self.line_problems.items;
        let found = |i: &LineProblem| &self.line_problems.found[i.found.0][i.found.1];
        let counts = |i: &&LineProblem| !(valued && UNUSED_VALUE.contains(&found(i).code.as_str()));
        let (start, end) = (self.buffer.line_start(line), self.buffer.line_end(line));
        let from = items.partition_point(|i| i.at < start);
        let worst = items[from..].iter().take_while(|i| i.at <= end).filter(counts).min_by_key(|i| i.severity)?;
        let text = worst.shown.get_or_init(|| {
            let headline = found(worst).headline();
            super::secrets::masked_message(&headline.chars().take(MAX_TEXT).collect::<String>()).into()
        });
        Some((worst.severity, text.clone()))
    }

    /// Before a frame: who changed the caret's line last, once the caret has rested on it.
    /// While the line is typed on, what it shows stays.
    pub(super) fn update_caret_blame(&mut self, cx: &mut Context<Self>) {
        let b = &self.buffer;
        let wanted = settings::line_blame()
            && self.vcs_base.is_some()
            && self.path.is_some()
            && !self.is_field
            && !self.fit_height
            && self.annotation.is_none()
            && b.selections.len() == 1
            && b.primary().is_empty()
            && b.len_lines() <= super::VCS_MAX_LINES;
        if !wanted {
            (self.caret_blame.key, self.caret_blame.author) = (None, None);
            return;
        }
        let line = self.caret_line_col().0;
        let key = Some((line, b.version()));
        if self.caret_blame.key != key {
            if self.caret_blame.key.is_none_or(|k| k.0 != line) {
                self.caret_blame.author = None;
            }
            (self.caret_blame.key, self.caret_blame.rested) = (key, false);
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(CARET_REST).await;
                let _ = this.update(cx, |e, cx| {
                    if e.caret_blame.key == key {
                        e.caret_blame.rested = true;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        // The change marks of a long file come a little after the text.
        if !self.caret_blame.rested || self.vcs_version != self.buffer.version() {
            return;
        }
        self.caret_blame.author = match (git::base_line(&self.vcs_changes, line), &self.caret_blame.file) {
            (None, _) => Some(Author { text: tr("You, not committed yet").into(), commit: None }),
            (Some(l), Some(file)) => file.at(l).map(|c| {
                let when = crate::ago::ago(c.time);
                let text = trf("{author}, {when}: {message}", &[("author", &c.author), ("when", &when), ("message", &super::secrets::masked_message(&c.summary))]);
                Author { text: text.into(), commit: Some(c.hash.clone()) }
            }),
            (Some(_), None) => {
                if !self.caret_blame.asked {
                    self.caret_blame.asked = true;
                    cx.emit(EditorEvent::BlameWanted);
                }
                None
            }
        };
    }

    /// The workspace's answer to [`EditorEvent::BlameWanted`].
    pub fn set_line_blame(&mut self, blame: Vec<git::BlameLine>, cx: &mut Context<Self>) {
        // A blame of another version of the file (HEAD just moved) would name the wrong authors.
        if self.vcs_base.as_ref().is_some_and(|b| b.lines().count() == blame.len()) {
            self.caret_blame.file = Some(FileBlame::new(blame));
            cx.notify();
        }
    }

    /// HEAD moved, or the derived data goes: the blame is asked for again when it is needed.
    pub fn forget_line_blame(&mut self) {
        self.caret_blame = CaretBlame::default();
    }

    fn blame_at_point(&self, p: Point<Pixels>) -> bool {
        self.caret_blame.author.as_ref().is_some_and(|a| a.commit.is_some()) && self.line_end_texts.borrow().iter().any(|t| t.kind == Kind::Blame && t.bounds.contains(&p))
    }

    /// The result under `p`: its line, and whether it is a live one.
    pub(super) fn result_at_point(&self, p: Point<Pixels>) -> Option<(usize, bool)> {
        self.line_end_texts.borrow().iter().find_map(|t| match t.kind {
            Kind::Result(live) if t.bounds.contains(&p) => Some((t.line, live)),
            _ => None,
        })
    }

    /// The line whose time after Profile is under `p`.
    pub(super) fn time_at_point(&self, p: Point<Pixels>) -> Option<usize> {
        self.line_end_texts.borrow().iter().find(|t| t.kind == Kind::Time && t.bounds.contains(&p)).map(|t| t.line)
    }

    /// The line whose queries are under `p`.
    pub(super) fn sql_at_point(&self, p: Point<Pixels>) -> Option<usize> {
        self.line_end_texts.borrow().iter().find(|t| t.kind == Kind::Sql && t.bounds.contains(&p)).map(|t| t.line)
    }

    /// The pointer moved; true over the author of the caret's line.
    pub(super) fn blame_hover(&mut self, p: Option<Point<Pixels>>, cx: &mut Context<Self>) -> bool {
        let hover = p.is_some_and(|p| self.blame_at_point(p));
        if hover != self.caret_blame.hover {
            self.caret_blame.hover = hover;
            cx.notify();
        }
        hover
    }

    /// A click on the author shows the commit.
    pub(super) fn blame_click(&mut self, p: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        if !self.blame_at_point(p) {
            return false;
        }
        let commit = self.caret_blame.author.as_ref().and_then(|a| a.commit.clone());
        cx.emit(EditorEvent::ShowCommit(commit.unwrap_or_default()));
        true
    }

    /// The texts of the lines in `places`, ready to paint; remembers where they go.
    pub(super) fn shape_line_ends(&self, places: Vec<Place>, char_w: Pixels, window: &Window) -> Vec<(Point<Pixels>, ShapedLine)> {
        let caret_line = self.caret_line_col().0;
        let (mut painted, mut shaped) = (Vec::new(), Vec::new());
        for Place { line, end, right } in places {
            // One text a line, the most important one: a problem, a failed
            // test, the pipeline, a value, a bookmark, its queries, a time, the author.
            let result = self.line_result(line);
            let (text, color, hover, kind) = if let Some(text) = self.temporary_note(line) {
                (text, Theme::warning(), false, Kind::Note)
            } else if let Some((severity, text)) = self.shown_problem(line, result.is_some()) {
                (text, Theme::line_problem(severity), false, Kind::Problem)
            } else if let Some(text) = self.failure_text(line) {
                (text, Theme::line_problem(Severity::Error), false, Kind::Failure)
            } else if self.offers_update(line) {
                (tr("Update calls").into(), Theme::accent(), self.signature_offer.hover, Kind::Update)
            } else if let Some((color, text)) = self.run_note(line) {
                (text, color, false, Kind::Note)
            } else if let Some((live, kind, text)) = result {
                (text, kind.color(), self.results.hover == Some((line, live)), Kind::Result(live))
            } else if self.has_end_note(line) {
                // The line tells about its own code already.
                continue;
            } else if let Some(text) = self.bookmark_note(line) {
                (text, Theme::line_blame(), false, Kind::Note)
            } else if let Some((color, text)) = self.sql_hint(line).filter(|_| self.inline_value(line).is_none()) {
                (text, color, false, Kind::Sql)
            } else if let Some(time) = self.profile_hint(line).filter(|_| self.inline_value(line).is_none()) {
                (time.clone(), Theme::line_blame(), false, Kind::Time)
            } else if let Some(author) = self.caret_blame.author.as_ref().filter(|_| line == caret_line) {
                (author.text.clone(), Theme::line_blame(), self.caret_blame.hover, Kind::Blame)
            } else {
                continue;
            };
            let x = end.x + char_w * GAP;
            let Some(label) = fit(&text, if hover { Theme::accent() } else { color }, hover, right - x, char_w, window) else { continue };
            let bounds = Bounds::new(point(x, end.y), size(label.width, px(line_height())));
            painted.push(Painted { line, text: label.text.clone(), bounds, kind });
            shaped.push((bounds.origin, label));
        }
        *self.line_end_texts.borrow_mut() = painted;
        shaped
    }

    /// Smokes: the texts after `line` as painted last, None when one leaves
    /// the editor or starts on the code.
    #[cfg(feature = "smoke")]
    pub fn line_ends_for_smoke(&self, line: usize) -> Option<Vec<String>> {
        let l = self.layout.as_ref()?;
        let code = l.text_x + l.shaped(line)?.width;
        let texts = self.line_end_texts.borrow();
        let on_line: Vec<&Painted> = texts.iter().filter(|t| t.line == line).collect();
        let apart = on_line.windows(2).all(|w| w[0].bounds.right() < w[1].bounds.left());
        let inside = on_line.iter().all(|t| t.bounds.left() > code && t.bounds.right() <= l.bounds.right());
        (apart && inside).then(|| on_line.iter().map(|t| t.text.to_string()).collect())
    }

    /// Smokes: a click on the result after `line`.
    #[cfg(feature = "smoke")]
    pub fn click_result_for_smoke(&mut self, line: usize, cx: &mut Context<Self>) -> bool {
        let at = self.line_end_texts.borrow().iter().find(|t| t.line == line && matches!(t.kind, Kind::Result(_))).map(|t| t.bounds.center());
        at.is_some_and(|p| self.result_hover(Some(p), cx) && self.result_click(p, cx))
    }

    /// Smokes: a click on the author of the caret's line.
    #[cfg(feature = "smoke")]
    pub fn click_blame_for_smoke(&mut self, cx: &mut Context<Self>) -> bool {
        let at = self.line_end_texts.borrow().iter().find(|t| t.kind == Kind::Blame).map(|t| t.bounds.center());
        at.is_some_and(|p| self.blame_hover(Some(p), cx) && self.blame_click(p, cx))
    }
}

/// `text` shaped to at most `room`, cut with an ellipsis; None when there is too little room.
fn fit(text: &SharedString, color: Hsla, underlined: bool, room: Pixels, char_w: Pixels, window: &Window) -> Option<ShapedLine> {
    if text.is_empty() || room < char_w * MIN_COLS {
        return None;
    }
    let shape = |s: String| {
        let underline = underlined.then(|| UnderlineStyle { thickness: px(1.), color: Some(color), wavy: false });
        let run = TextRun { len: s.len(), font: font(crate::theme::ui_font()), color, background_color: None, underline, strikethrough: None };
        window.text_system().shape_line(s.into(), px(settings::font_size() * 0.92), &[run], None)
    };
    let all = shape(text.to_string());
    if all.width <= room {
        return Some(all);
    }
    let cut = all.closest_index_for_x(room - shape("\u{2026}".into()).width - px(2.));
    Some(shape(format!("{}\u{2026}", text[..cut].trim_end())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn problems_follow_the_edits_made_since_they_were_found() {
        let diag = |line, col, code: &str, severity| Diagnostic {
            file: Default::default(),
            code: code.into(),
            message: String::new(),
            severity,
            start: lint::Pos { line, col },
            end: lint::Pos { line, col: col + 1 },
            fix: None,
            noqa_line: None,
        };
        let rope = text::TextRope::from("ab\ncd\n");
        let ruff = vec![diag(1, 1, "E1", Severity::Warning), diag(0, 1, "T1", Severity::Typo), diag(0, 0, "deprecated", Severity::Warning)];
        let ty = vec![diag(0, 1, "x", Severity::Error)];
        let items = by_position(vec![
            // Three characters typed at the start since ruff's check.
            Results { source: 0, found: ruff.into(), rope: rope.clone(), changes: vec![(0, 0, 3)] },
            Results { source: 1, found: ty.into(), rope, changes: Vec::new() },
        ]);
        assert_eq!(items.iter().map(|i| (i.at, i.found)).collect::<Vec<_>>(), [(1, (1, 0)), (7, (0, 0))]);
    }

    #[test]
    fn a_blame_names_the_commit_of_each_line() {
        let line = |hash: &str| git::BlameLine { hash: hash.into(), author: "A".into(), email: String::new(), time: 0, summary: hash.into() };
        let f = FileBlame::new(vec![line("a"), line("b"), line("a")]);
        assert_eq!(f.commits.len(), 2);
        assert_eq!([0, 1, 2, 3].map(|l| f.at(l).map(|c| c.hash.as_str())), [Some("a"), Some("b"), Some("a"), None]);
    }
}
