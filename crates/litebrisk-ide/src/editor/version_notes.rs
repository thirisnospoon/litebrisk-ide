//! Newer package versions in requirements files and `pyproject.toml` (workspace/versions_ui.rs):
//! dimmed text after a dependency, drawn as an inlay hint. A click writes the new version.

use super::Editor;
use gpui::{Context, Pixels, Point};
use std::collections::HashMap;
use std::ops::Range;

/// A note on one dependency.
#[derive(Clone, Debug, PartialEq)]
pub struct VersionNote {
    /// The byte of the text it stands at.
    pub at: usize,
    /// "2.32.5 available".
    pub label: String,
    /// What the click does, as its tooltip and in Alt+Enter; empty when there is nothing to do.
    pub action: String,
    /// The change to the text (bytes); `None`: the note only tells.
    pub edit: Option<(Range<usize>, String)>,
    /// The package and the version it can be updated to.
    pub newer: Option<(String, String)>,
}

#[derive(Default)]
pub(super) struct VersionNotes {
    /// Per line: its text when the notes were made, and the notes by their byte in it. A line
    /// that changed since shows none.
    lines: HashMap<usize, (String, Vec<(usize, VersionNote)>)>,
    /// The pointer is on a note that can be clicked.
    pub(super) hover: bool,
}

impl VersionNotes {
    pub(super) fn on_line(&self, line: usize, text: &str) -> &[(usize, VersionNote)] {
        match self.lines.get(&line) {
            Some((t, notes)) if t == text && settings::package_versions() => notes,
            _ => &[],
        }
    }
}

impl Editor {
    /// Notes made for buffer `version`; dropped when the text changed since.
    pub fn set_version_notes(&mut self, version: u64, notes: Vec<VersionNote>, cx: &mut Context<Self>) {
        if version != self.buffer.version() || (notes.is_empty() && self.version_notes.lines.is_empty()) {
            return;
        }
        let rope = self.buffer.rope();
        let mut lines: HashMap<usize, (String, Vec<(usize, VersionNote)>)> = HashMap::new();
        for n in notes {
            let line = rope.byte_to_line(n.at);
            let byte = n.at - rope.line_to_byte(line);
            lines.entry(line).or_insert_with(|| (self.buffer.line(line), Vec::new())).1.push((byte, n));
        }
        self.version_notes.lines = lines;
        cx.notify();
    }

    /// The updates offered for the caret's line, and those for the whole file.
    pub fn version_updates(&self) -> (Vec<VersionNote>, Vec<VersionNote>) {
        let caret = self.caret_line_col().0;
        let mut here = Vec::new();
        let mut all = Vec::new();
        for &line in self.version_notes.lines.keys().filter(|l| **l < self.buffer.len_lines()) {
            let start = self.buffer.rope().line_to_byte(line);
            for (byte, n) in self.version_notes.on_line(line, &self.buffer.line(line)) {
                let Some((r, new)) = &n.edit else { continue };
                // Lines above may have come or gone since the note was made.
                let moved = |b: usize| start + byte + b - n.at;
                let n = VersionNote { at: start + byte, edit: Some((moved(r.start)..moved(r.end), new.clone())), ..n.clone() };
                if line == caret {
                    here.push(n.clone());
                }
                all.push(n);
            }
        }
        (here, all)
    }

    /// The window point in the middle of the note on `line`, for smokes to click.
    #[cfg(feature = "smoke")]
    pub fn version_point(&self, line: usize) -> Option<(f32, f32)> {
        let l = self.layout.as_ref()?;
        let text = self.buffer.line(line);
        let (byte, note) = self.version_notes.on_line(line, &text).first()?;
        let x = l.text_x + l.shaped(line)?.x_for_index(self.display_byte(line, &text, *byte) + 2 + note.label.len() / 2);
        let y = l.bounds.top() + gpui::px((self.row_of(line) as f32 + 0.5) * super::line_height() - self.scroll_y);
        Some((f32::from(x), f32::from(y)))
    }

    /// A click on a note writes the new version.
    pub(super) fn version_click(&mut self, p: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let Some((line, byte)) = self.hint_under(p).map(|(line, h)| (line, h.byte)) else { return false };
        let at = self.buffer.rope().line_to_byte(line) + byte;
        let Some(edit) = self.version_updates().1.into_iter().find(|n| n.at == at).and_then(|n| n.edit) else { return false };
        if self.buffer.read_only {
            return false;
        }
        self.version_notes.hover = false;
        self.inlays.tip = None;
        self.apply_byte_edits(vec![edit], cx);
        true
    }
}
