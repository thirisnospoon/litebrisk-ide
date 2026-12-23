//! What the editor adds to values in the code: a swatch in the gutter by a line with a color
//! literal (a click opens the color picker) and a cron expression in words after its line, with
//! the next run as a tooltip. Found for the lines in view when their text changes.

use super::{Editor, EditorEvent};
use crate::cron_words;
use gpui::{Context, Pixels, Point};
use std::collections::HashMap;
use std::ops::Range;
use syntax::colors::{self, Literal};
use syntax::cron::{self, Found};

/// A color literal of the code: its bytes, its text and what it says.
#[derive(Clone, Debug)]
pub struct PickedColor {
    pub range: Range<usize>,
    pub literal: String,
    pub color: syntax::css::Color,
}

/// More lines than this and the cache starts over (scrolling through a huge file).
const MAX_LINES: usize = 4000;

#[derive(Default)]
struct Notes {
    /// The line they were found in: one that changed since shows none.
    text: String,
    colors: Vec<Literal>,
    cron: Option<(Found, String)>,
}

#[derive(Default)]
pub(super) struct CodeNotes {
    /// The buffer version, and whether each kind was wanted, when `lines` was begun.
    key: Option<(u64, bool, bool)>,
    lines: HashMap<usize, Notes>,
}

impl CodeNotes {
    fn on_line(&self, line: usize, text: &str) -> Option<&Notes> {
        self.lines.get(&line).filter(|n| n.text == text)
    }

    /// The colors of a line, while it is still `text`.
    pub(super) fn colors(&self, line: usize, text: &str) -> &[Literal] {
        self.on_line(line, text).map_or(&[], |n| &n.colors)
    }

    pub(super) fn cron(&self, line: usize, text: &str) -> Option<&(Found, String)> {
        self.on_line(line, text)?.cron.as_ref()
    }
}

impl Editor {
    /// Before a frame: looks at the shown lines that were not looked at since the last change.
    pub(super) fn update_code_notes(&mut self, height: f32) {
        let (swatches, cron_on) = (settings::color_swatches(), settings::cron_hints());
        let lang = self.syntax.as_ref().map(|s| s.lang());
        let stylesheet = self.is_stylesheet();
        let place = self.path.as_deref().filter(|_| cron_on).and_then(|p| cron::Place::of(p, lang));
        let colors_here = self.can_have_colors();
        if self.is_field || (!colors_here && place.is_none()) {
            self.code_notes.lines.clear();
            return;
        }
        // A long file is parsed in the background: until then the lines keep what they have.
        if self.syntax.as_ref().is_some_and(|s| s.is_stale() || s.tree().is_none()) {
            return;
        }
        let key = Some((self.buffer.version(), swatches, cron_on));
        if self.code_notes.key != key || self.code_notes.lines.len() > MAX_LINES {
            self.code_notes.key = key;
            self.code_notes.lines.clear();
        }
        let n = self.buffer.len_lines();
        let first = ((self.scroll_y / super::line_height()).floor() as usize).min(self.display_rows().saturating_sub(1));
        let visible = (height / super::line_height()).ceil() as usize + 1;
        let mut line = self.line_of_row(first);
        let mut found = Vec::new();
        for _ in 0..visible {
            if line >= n {
                break;
            }
            if !self.code_notes.lines.contains_key(&line) {
                found.push(line);
            }
            line = self.next_shown_line(line);
        }
        if found.is_empty() {
            return;
        }
        // Only a call over many lines needs the text around it.
        let whole = place.is_some().then(|| {
            self.text();
            self.text_cache.1.clone()
        });
        let tree = self.syntax.as_ref().and_then(|s| s.tree());
        let notes: Vec<(usize, Notes)> = found
            .into_iter()
            .map(|l| {
                let text = self.buffer.line(l);
                let start = self.buffer.rope().line_to_byte(l);
                let colors = if colors_here { colors::on_line(lang, stylesheet, tree, &text, start) } else { Vec::new() };
                let cron = place.and_then(|p| cron::on_line(p, tree, whole.as_deref().unwrap_or_default(), &text, start)).map(|f| {
                    let words = cron_words::describe(&f);
                    (f, words)
                });
                (l, Notes { text, colors, cron })
            })
            .collect();
        self.code_notes.lines.extend(notes);
    }

    /// A kind of file whose lines are looked at for colors.
    pub(super) fn can_have_colors(&self) -> bool {
        settings::color_swatches() && (self.is_stylesheet() || self.syntax.as_ref().is_some_and(|s| colors::can_hold(s.lang())))
    }

    /// The colors the gutter shows a swatch for, by their line. A run icon has the place first.
    fn swatch_colors(&self, line: usize) -> &[Literal] {
        if self.has_run_icon(line) {
            return &[];
        }
        self.code_notes.colors(line, &self.buffer.line(line))
    }

    /// The swatch of a line: its first color.
    pub(super) fn swatch_on(&self, line: usize) -> Option<gpui::Hsla> {
        self.swatch_colors(line).first().map(|c| gpui::Hsla::from(gpui::Rgba { r: c.color.r, g: c.color.g, b: c.color.b, a: c.color.a }))
    }

    /// The line whose swatch is under `p`.
    pub(super) fn swatch_at(&self, p: Point<Pixels>) -> Option<usize> {
        self.slot_line_at(p).filter(|&line| !self.swatch_colors(line).is_empty())
    }

    /// The tooltip of a cron expression: computed when the mouse is over it, since time goes on.
    pub(super) fn cron_tip(&self, line: usize, text: &str) -> Option<String> {
        let (found, _) = self.code_notes.cron(line, text)?;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64;
        Some(cron_words::next_run(found, now, platform::clock::local_offset_secs()))
    }

    /// A click on a swatch: the picker for the colors of its line.
    pub(super) fn swatch_click(&mut self, p: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let Some(line) = self.swatch_at(p) else { return false };
        let text = self.buffer.line(line);
        let start = self.buffer.rope().line_to_byte(line);
        let picked = |c: &Literal| PickedColor { range: start + c.range.start..start + c.range.end, literal: text[c.range.clone()].to_string(), color: c.color };
        let colors = self.swatch_colors(line).iter().map(picked).collect();
        cx.emit(EditorEvent::PickColor(colors, p));
        true
    }

    /// The first color of a line, as smokes ask for it.
    #[cfg(feature = "smoke")]
    pub fn swatch(&self, line: usize) -> Option<syntax::css::Color> {
        let text = self.buffer.line(line);
        let start = self.buffer.rope().line_to_byte(line);
        let s = self.syntax.as_ref();
        colors::on_line(s.map(|s| s.lang()), self.is_stylesheet(), s.and_then(|s| s.tree()), &text, start).first().map(|c| c.color)
    }

    /// The colors a line's swatch stands for, the window point of the swatch, and the cron words.
    #[cfg(feature = "smoke")]
    pub fn code_notes_for_smoke(&self, line: usize) -> (Vec<String>, Option<(f32, f32)>, Option<String>) {
        let text = self.buffer.line(line);
        let at = self.layout.as_ref().map(|l| {
            let y = l.bounds.top() + gpui::px((self.row_of(line) as f32 + 0.5) * super::line_height() - self.scroll_y);
            (f32::from(l.text_left - gpui::px(31.) - self.run_slot() / 2.), f32::from(y))
        });
        let colors = self.swatch_colors(line).iter().map(|c| text[c.range.clone()].to_string()).collect();
        (colors, at, self.code_notes.cron(line, &text).map(|c| c.1.clone()))
    }
}
