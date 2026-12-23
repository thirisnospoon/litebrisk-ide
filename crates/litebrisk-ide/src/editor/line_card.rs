//! A card under a line of code: a view of someone else's (the step of a code tour) that stays
//! at its line through edits and scrolling, and leaves the code above it free.

use super::{line_height, Editor};
use gpui::prelude::*;
use gpui::{div, px, AnyElement, AnyView, Context, MouseButton};

pub(super) struct LineCard {
    /// The start of the line, in chars of the text version `version`.
    at: usize,
    version: u64,
    view: AnyView,
}

impl Editor {
    /// Shows `view` under the 0-based `line`; there is one card at a time.
    pub fn set_line_card(&mut self, line: usize, view: AnyView, cx: &mut Context<Self>) {
        let line = line.min(self.buffer.len_lines().saturating_sub(1));
        self.line_card = Some(LineCard { at: self.buffer.line_start(line), version: self.buffer.version(), view });
        cx.notify();
    }

    pub fn clear_line_card(&mut self, cx: &mut Context<Self>) {
        if self.line_card.take().is_some() {
            cx.notify();
        }
    }

    /// The line the card is at now.
    pub fn line_card_line(&self) -> Option<usize> {
        let c = self.line_card.as_ref()?;
        let at = match self.buffer.changes_since(c.version) {
            Some(changes) => text::map_through(c.at, &changes),
            None => c.at,
        };
        Some(self.buffer.pos_to_line_col(at.min(self.buffer.len_chars())).0)
    }

    pub(super) fn render_line_card(&self) -> Option<AnyElement> {
        let line = self.line_card_line()?;
        let (card, l) = (self.line_card.as_ref()?, self.layout.as_ref()?);
        let top = (self.row_of(line) + 1) as f32 * line_height() - self.scroll_y + 4.;
        // Scrolled away with its line.
        if top < 0. || top > f32::from(l.bounds.size.height) {
            return None;
        }
        let left = f32::from(l.text_left - l.bounds.left());
        let room = f32::from(l.bounds.size.width) - left - 16.;
        Some(
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(room.min(600. * crate::theme::ui_scale()).max(200.)))
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .child(card.view.clone())
                .into_any_element(),
        )
    }
}
