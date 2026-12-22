//! Brackets coloured by nesting depth and marked comments (`# !`, `# ?`, TODO), drawn over the
//! syntax colours of the lines in view.

use super::Editor;
use crate::theme::Theme;
use gpui::{Hsla, TextRun};
use std::ops::Range;

/// Colours for byte ranges of the text, sorted and apart from each other.
pub(super) type Tints = Vec<(Range<usize>, Hsla)>;

impl Editor {
    /// The colours over the syntax colours in the bytes `range`.
    pub(super) fn tints(&self, range: Range<usize>) -> Tints {
        let (brackets, comments) = (settings::rainbow_brackets(), settings::comment_marks());
        let Some(syntax) = self.syntax.as_ref().filter(|_| brackets || comments) else { return Vec::new() };
        let _s = crate::stall::span("editor.decorations");
        let d = syntax.decorations(&self.text_cache.1, range);
        let mut out = Tints::new();
        if brackets {
            out.extend(d.brackets.into_iter().map(|(r, depth)| (r, Theme::bracket(depth))));
        }
        if comments {
            out.extend(d.comments.into_iter().map(|(r, mark)| (r, Theme::comment_mark(mark))));
        }
        out.sort_by_key(|t| t.0.start);
        out
    }
}

#[cfg(feature = "smoke")]
impl Editor {
    /// Smokes: the coloured pieces of `line` and their colours.
    pub fn tints_for_smoke(&self, line: usize) -> Vec<(String, Hsla)> {
        let rope = self.buffer.rope();
        let start = rope.char_to_byte(self.buffer.line_start(line));
        let end = rope.char_to_byte(self.buffer.line_end(line));
        self.tints(start..end).into_iter().map(|(r, c)| (rope.byte_slice(r).to_string(), c)).collect()
    }
}

/// `runs`, which start at byte `at` of the text, in the colours of `tints` where there are any.
pub(super) fn tint(runs: Vec<TextRun>, at: usize, tints: &[(Range<usize>, Hsla)]) -> Vec<TextRun> {
    let end = at + runs.iter().map(|r| r.len).sum::<usize>();
    let mut next = tints.partition_point(|t| t.0.end <= at);
    if tints.get(next).is_none_or(|t| t.0.start >= end) {
        return runs;
    }
    let mut out = Vec::with_capacity(runs.len() + 8);
    let mut pos = at;
    for r in runs {
        let run_end = pos + r.len;
        while pos < run_end {
            while tints.get(next).is_some_and(|t| t.0.end <= pos) {
                next += 1;
            }
            let (to, color) = match tints.get(next) {
                Some((t, color)) if t.start <= pos => (t.end.min(run_end), *color),
                Some((t, _)) => (t.start.min(run_end), r.color),
                None => (run_end, r.color),
            };
            out.push(TextRun { len: to - pos, color, ..r.clone() });
            pos = to;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tints_cut_the_runs() {
        let color = |h: f32| gpui::hsla(h, 1., 0.5, 1.);
        let run = |len, h| TextRun { len, font: gpui::font("x"), color: color(h), background_color: None, underline: None, strikethrough: None };
        let shown = |runs: Vec<TextRun>| runs.iter().map(|r| (r.len, r.color.h)).collect::<Vec<_>>();
        let runs = || vec![run(4, 0.1), run(6, 0.2)];
        assert_eq!(shown(tint(runs(), 100, &[])), [(4, 0.1), (6, 0.2)]);
        // Before the line, after it, and touching its ends.
        assert_eq!(shown(tint(runs(), 100, &[(90..100, color(0.9)), (110..111, color(0.9))])), [(4, 0.1), (6, 0.2)]);
        // Over a run's end, and one byte at the very end.
        let t = [(102..105, color(0.7)), (109..110, color(0.8))];
        assert_eq!(shown(tint(runs(), 100, &t)), [(2, 0.1), (2, 0.7), (1, 0.7), (4, 0.2), (1, 0.8)]);
        // A tint that starts on an earlier line and ends on a later one (a block comment).
        assert_eq!(shown(tint(runs(), 100, &[(0..500, color(0.7))])), [(4, 0.7), (6, 0.7)]);
    }
}
