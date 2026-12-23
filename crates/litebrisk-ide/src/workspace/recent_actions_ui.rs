//! The last actions, newest first: Find Action lists them before the others, and Repeat Last
//! Action does the newest again. Only what the user started counts (a key, a menu, Find
//! Action), without typing, the caret and the popups that lead to other things.

use super::Workspace;
use gpui::{Context, Window};
use i18n::tr;
use keymap::Action;

const KEPT: usize = 10;

#[derive(Default)]
pub(super) struct RecentActions {
    list: Vec<Action>,
}

/// Whether `a` is worth offering again.
fn counts(a: Action) -> bool {
    use Action as A;
    let info = a.info();
    // Enter, Backspace and the like; the caret has a group of its own.
    let key = info.group == "Caret" || info.id.starts_with("Editor") || matches!(a, A::StartNewLine | A::StartNewLineBefore);
    let leads_on = matches!(
        a,
        A::RepeatLastAction | A::FindAction | A::SearchEverywhere | A::GotoClass | A::GotoFile | A::GotoSymbol | A::RunAnything | A::MainMenu | A::RecentFiles | A::RecentProjects
    );
    let everyday = matches!(a, A::Undo | A::Redo | A::Cut | A::Copy | A::Paste | A::SaveAll | A::CodeCompletion | A::ExtendSelection | A::ShrinkSelection | A::NextTab | A::PreviousTab);
    !(key || leads_on || everyday)
}

impl RecentActions {
    pub(super) fn note(&mut self, a: Action) {
        if counts(a) {
            self.list.retain(|b| *b != a);
            self.list.insert(0, a);
            self.list.truncate(KEPT);
        }
    }

    pub(super) fn list(&self) -> &[Action] {
        &self.list
    }

    /// How recent `a` is: the newest has the largest rank, one that is not in the list 0.
    pub(super) fn rank(&self, a: Action) -> usize {
        self.list.iter().position(|b| *b == a).map_or(0, |i| KEPT - i)
    }
}

impl Workspace {
    pub(super) fn repeat_last_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.recent_actions.list().first() {
            Some(&a) => self.dispatch(a, window, cx),
            None => self.status = tr("No action to repeat yet").into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Action as A;

    #[test]
    fn newest_first_once_each_and_no_typing() {
        let mut r = RecentActions::default();
        for a in [A::ReformatCode, A::MoveLeft, A::EditorNewline, A::SortLinesAscending, A::Copy, A::FindAction, A::ReformatCode, A::RepeatLastAction] {
            r.note(a);
        }
        assert_eq!(r.list(), [A::ReformatCode, A::SortLinesAscending]);
        assert!(r.rank(A::ReformatCode) > r.rank(A::SortLinesAscending) && r.rank(A::MoveLeft) == 0);
        for a in keymap::ALL_ACTIONS {
            r.note(*a);
        }
        assert_eq!(r.list().len(), KEPT);
    }
}
