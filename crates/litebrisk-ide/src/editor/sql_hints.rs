//! What a line sent to the database when a request last ran it ("7 queries · 12 ms"), after
//! the code (`line_end.rs`). A hint follows the edits and goes once its own line is changed.

use super::{Editor, EditorEvent};
use gpui::{Context, Hsla, Pixels, Point, SharedString};
use i18n::{tr, trf};
use run::requests::LineSql;

pub struct SqlHint {
    /// 0-based.
    pub line: usize,
    pub sql: LineSql,
    /// Where the click leads: the row of the server in Services and its request.
    pub at: (u64, u64),
}

struct Placed {
    /// The start of the line, in chars of the text version `SqlHints::version`.
    start: usize,
    line_text: String,
    text: SharedString,
    n_plus_one: bool,
    at: (u64, u64),
}

#[derive(Default)]
pub(super) struct SqlHints {
    items: Vec<Placed>,
    version: u64,
}

fn text(sql: &LineSql) -> String {
    let ms = http_client::body::took(sql.ms.round() as u64);
    if sql.is_n_plus_one() {
        return trf("{n} queries · {time} · the same one {same} times (N+1)", &[("n", &sql.queries.to_string()), ("time", &ms), ("same", &sql.same.to_string())]);
    }
    if sql.queries == 1 {
        trf("1 query · {time}", &[("time", &ms)])
    } else {
        trf("{n} queries · {time}", &[("n", &sql.queries.to_string()), ("time", &ms)])
    }
}

impl Editor {
    /// `hints` in the order of their lines.
    pub fn set_sql_hints(&mut self, hints: &[SqlHint], cx: &mut Context<Self>) {
        if hints.is_empty() && self.sql_hints.items.is_empty() {
            return;
        }
        let b = &self.buffer;
        let placed = hints.iter().filter(|h| h.line < b.len_lines()).map(|h| Placed {
            start: b.line_start(h.line),
            line_text: b.line(h.line),
            text: text(&h.sql).into(),
            n_plus_one: h.sql.is_n_plus_one(),
            at: h.at,
        });
        self.sql_hints = SqlHints { items: placed.collect(), version: b.version() };
        cx.notify();
    }

    /// Before a frame: the hints at their current places.
    pub(super) fn update_sql_hints(&mut self) {
        let version = self.buffer.version();
        if self.sql_hints.version == version || self.sql_hints.items.is_empty() {
            return;
        }
        let Some(changes) = self.buffer.changes_since(self.sql_hints.version) else {
            self.sql_hints.items.clear();
            return;
        };
        let b = &self.buffer;
        self.sql_hints.items.retain_mut(|i| {
            let line = b.pos_to_line_col(text::map_through(i.start, &changes).min(b.len_chars())).0;
            i.start = b.line_start(line);
            b.line(line) == i.line_text
        });
        self.sql_hints.version = version;
    }

    fn sql_on(&self, line: usize) -> Option<&Placed> {
        if self.sql_hints.items.is_empty() {
            return None;
        }
        let start = self.buffer.line_start(line);
        let i = self.sql_hints.items.partition_point(|h| h.start < start);
        self.sql_hints.items.get(i).filter(|h| h.start == start)
    }

    pub(super) fn sql_hint(&self, line: usize) -> Option<(Hsla, SharedString)> {
        let h = self.sql_on(line)?;
        let color = if h.n_plus_one { super::Theme::line_problem(lint::Severity::Warning) } else { super::Theme::line_blame() };
        Some((color, h.text.clone()))
    }

    /// What the tooltip of the hint under `p` says.
    pub(super) fn sql_details_at(&self, p: Point<Pixels>) -> Option<String> {
        let h = self.sql_on(self.sql_at_point(p)?)?;
        Some(if h.n_plus_one {
            tr("One query per item: load the related rows together, with select_related or prefetch_related in Django, joinedload or selectinload in SQLAlchemy. Click for the queries").into()
        } else {
            tr("Sent to the database by this line in its last request. Click for the queries").into()
        })
    }

    /// A click on a hint shows the request.
    pub(super) fn sql_click(&mut self, p: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let Some((row, request)) = self.sql_at_point(p).and_then(|l| self.sql_on(l)).map(|h| h.at) else { return false };
        cx.emit(EditorEvent::ShowRequest(row, request));
        true
    }
}
