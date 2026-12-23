//! What a run of the project's pipeline said about lines of this file, after the code like a
//! problem (`line_end.rs`). A note follows the edits and goes once its own line is changed:
//! it was about the line as it stood.

use super::Editor;
use gpui::{Context, Hsla, SharedString};
use hub::runs::Level;

pub struct RunNote {
    /// 0-based.
    pub line: usize,
    pub level: Level,
    pub text: String,
}

struct Placed {
    /// The start of the line, in chars of the text version `RunNotes::version`.
    at: usize,
    line_text: String,
    level: Level,
    text: SharedString,
}

#[derive(Default)]
pub(super) struct RunNotes {
    items: Vec<Placed>,
    version: u64,
}

impl Editor {
    pub fn set_run_notes(&mut self, notes: Vec<RunNote>, cx: &mut Context<Self>) {
        let b = &self.buffer;
        let mut items: Vec<Placed> = notes
            .into_iter()
            .filter(|n| n.line < b.len_lines())
            .map(|n| Placed {
                at: b.line_start(n.line),
                line_text: b.line(n.line),
                level: n.level,
                text: super::secrets::masked_message(n.text.lines().next().unwrap_or_default()).into(),
            })
            .collect();
        items.sort_by_key(|i| (i.at, std::cmp::Reverse(i.level.rank())));
        self.run_notes = RunNotes { items, version: b.version() };
        cx.notify();
    }

    /// Before a frame: the notes at their current places.
    pub(super) fn update_run_notes(&mut self) {
        let version = self.buffer.version();
        if self.run_notes.version == version || self.run_notes.items.is_empty() {
            return;
        }
        let Some(changes) = self.buffer.changes_since(self.run_notes.version) else {
            self.run_notes.items.clear();
            return;
        };
        let b = &self.buffer;
        self.run_notes.items.retain_mut(|i| {
            let line = b.pos_to_line_col(text::map_through(i.at, &changes).min(b.len_chars())).0;
            i.at = b.line_start(line);
            b.line(line) == i.line_text
        });
        self.run_notes.version = version;
    }

    #[cfg(feature = "smoke")]
    pub fn run_note_at(&self, line: usize) -> Option<SharedString> {
        self.run_note(line).map(|n| n.1)
    }

    /// The most important note of the line.
    pub(super) fn run_note(&self, line: usize) -> Option<(Hsla, SharedString)> {
        if self.run_notes.items.is_empty() {
            return None;
        }
        let at = self.buffer.line_start(line);
        let i = self.run_notes.items.partition_point(|n| n.at < at);
        let n = self.run_notes.items.get(i).filter(|n| n.at == at)?;
        let color = match n.level {
            Level::Error => super::Theme::line_problem(lint::Severity::Error),
            Level::Warning => super::Theme::line_problem(lint::Severity::Warning),
            Level::Notice => super::Theme::line_blame(),
        };
        Some((color, n.text.clone()))
    }
}
