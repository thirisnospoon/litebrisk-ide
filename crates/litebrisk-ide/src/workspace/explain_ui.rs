//! Explain This Code: what a dense expression at the caret does, step by step
//! (`syntax::explain`), shown where Quick Documentation is. From Alt+Enter, and from Quick
//! Documentation where there is no documentation.

use super::problems_ui::Intent;
use super::{PopupItem, Target, Workspace};
use crate::editor::{Anchor, Editor};
use gpui::{Context, Entity, Window};
use i18n::{tr, trf};
use syntax::explain::Explanation;

impl Workspace {
    pub(super) fn explanation_at(&self, ed: &Entity<Editor>, cx: &mut Context<Self>) -> Option<Explanation> {
        ed.update(cx, |e, _| e.explanation_at_caret())
    }

    /// Alt+Enter where there is something to explain.
    pub(super) fn explain_item(&self, ed: &Entity<Editor>, cx: &mut Context<Self>) -> Option<PopupItem> {
        let what = self.explanation_at(ed, cx)?.title;
        let label = trf("Explain: {what}", &[("what", tr(what))]);
        Some(PopupItem { label, detail: String::new(), hint: String::new(), target: Target::Intention(Box::new(Intent::ExplainCode)) })
    }

    /// Shows the explanation at the caret; false when there is none.
    pub(super) fn explain_in(&mut self, ed: &Entity<Editor>, cx: &mut Context<Self>) -> bool {
        let Some(e) = self.explanation_at(ed, cx) else { return false };
        ed.update(cx, |ed, cx| ed.show_doc(&e.markdown(), Anchor::Caret, cx));
        true
    }

    pub(super) fn explain_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ed) = self.python_editor(window, cx) else {
            self.status = tr("Python code can be explained: put the caret in it").into();
            return cx.notify();
        };
        if !self.explain_in(&ed, cx) {
            self.status = tr("Nothing here needs an explanation Litebrisk IDE has").into();
        }
        cx.notify();
    }
}
