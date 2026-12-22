//! Web links in the text: Ctrl shows the hand and an underline over one, Ctrl+Click opens it
//! (the workspace asks for a declaration first).

use super::Editor;
use gpui::{px, Context, Pixels, Point, TextRun, UnderlineStyle};
use std::ops::Range;

/// How far around the pointer a very long line is searched, in characters.
const REACH: usize = 2048;

#[derive(Clone, Debug, PartialEq)]
pub struct WebLink {
    pub line: usize,
    /// In characters.
    pub cols: Range<usize>,
    pub url: String,
}

impl Editor {
    /// The link at the char position `pos`, unless a name of the code is there.
    pub fn web_link_at(&self, pos: usize) -> Option<WebLink> {
        let b = &self.buffer;
        let (line, col) = b.pos_to_line_col(pos);
        let (start, len) = (b.line_start(line), b.line_len(line));
        if col >= len {
            return None;
        }
        let from = col.saturating_sub(REACH);
        let text = b.slice(start + from..start + (col + REACH).min(len));
        let (cols, url) = run::find_urls(&text).into_iter().find(|(r, _)| r.contains(&(col - from)))?;
        let byte = b.rope().char_to_byte(pos);
        let named = self.syntax.as_ref().and_then(|s| s.tree()).is_some_and(|t| syntax::identifier_at_of(t, byte).is_some());
        (!named).then_some(WebLink { line, cols: cols.start + from..cols.end + from, url })
    }

    /// The pointer moved, or Ctrl was pressed or released over the text.
    pub(super) fn hover_web_link(&mut self, at: Option<Point<Pixels>>, ctrl: bool, cx: &mut Context<Self>) {
        let over_text = |p: &Point<Pixels>| self.layout.as_ref().is_some_and(|l| l.bounds.contains(p) && p.x >= l.text_left);
        let link = at.filter(|p| ctrl && !self.selecting && over_text(p)).and_then(|p| self.pos_for_point(p)).and_then(|pos| self.web_link_at(pos));
        if link != self.web_link {
            self.web_link = link;
            cx.notify();
        }
    }
}

#[cfg(feature = "smoke")]
impl Editor {
    /// Smokes: the pointer over the character at `pos` (on screen) with Ctrl held; the link's URL.
    pub fn ctrl_hover_for_smoke(&mut self, pos: usize, cx: &mut Context<Self>) -> Option<String> {
        let (line, col) = self.buffer.pos_to_line_col(pos);
        let l = self.layout.as_ref()?;
        let x = l.text_x + l.shaped(line)?.x_for_index(self.buffer.line(line).char_indices().nth(col)?.0) + px(1.);
        let y = l.bounds.top() + px((self.row_of(line) as f32 + 0.5) * super::line_height() - self.scroll_y);
        self.hover_web_link(Some(gpui::point(x, y)), true, cx);
        self.web_link.as_ref().map(|k| k.url.clone())
    }
}

/// Underlines a byte range of a line's text runs.
pub(super) fn underline(runs: Vec<TextRun>, range: Range<usize>) -> Vec<TextRun> {
    super::map_runs(runs, range, |r| TextRun { underline: Some(UnderlineStyle { thickness: px(1.), color: Some(r.color), wavy: false }), ..r })
}
