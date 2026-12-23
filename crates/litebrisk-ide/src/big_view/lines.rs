//! Edit › Lines in a large file: in the background with its share done and Cancel, one undo
//! step (`bigfile::lines`).

use super::BigView;
use crate::editor::lines::{matcher, summary};
use bigfile::doc::Selection;
use bigfile::lines::{self, Changed, Failed, MAX_MEMORY};
use gpui::Context;
use i18n::{tr, trf};
use keymap::Action;
use text::lines::LineOp;

impl BigView {
    pub(super) fn run_lines(&mut self, action: Action, op: LineOp, cx: &mut Context<Self>) {
        if !self.may_edit(cx) {
            return;
        }
        let matcher = match matcher(op, &self.last_find) {
            Ok(m) => m,
            Err(why) => return self.status(why, false, cx),
        };
        let Some(d) = &self.doc else { return };
        let (rope, version, scope) = (d.rope().clone(), d.version(), d.line_scope());
        let title = tr(action.info().title);
        let total = scope.len();
        self.run_job(
            title.into(),
            total,
            true,
            cx,
            move |job| lines::run(&rope, scope, op, matcher.as_deref(), job),
            move |v, result, cx| {
                let Some(d) = v.doc.as_mut().filter(|d| d.version() == version) else { return };
                let message = match result {
                    Ok(None) => tr("Lines: nothing to change").into(),
                    Ok(Some(Changed { rope, range, before, after })) => {
                        let selection = if total == d.rope().len_bytes() {
                            Selection::caret(rope.char_to_byte(rope.byte_to_char(d.selection.head.min(rope.len_bytes()))))
                        } else {
                            Selection { anchor: range.start, head: range.end }
                        };
                        d.set_part(rope, total, selection);
                        v.scroll_x = 0.;
                        v.snap_top();
                        v.edited(cx);
                        summary(op, before, after)
                    }
                    Err(Failed::Cancelled) => trf("{action} cancelled; the file was not changed", &[("action", title)]),
                    Err(Failed::TooLarge(needs)) => {
                        let [needs, limit] = [needs, MAX_MEMORY].map(|n| crate::file_open::size_label(n as u64));
                        let args = [("action", title), ("needs", &needs), ("limit", &limit)];
                        let why = trf("{action} would take {needs} of memory here, over the limit of {limit}. Select fewer lines.", &args);
                        return v.status(why, true, cx);
                    }
                };
                v.status(message, false, cx);
            },
        );
    }
}
