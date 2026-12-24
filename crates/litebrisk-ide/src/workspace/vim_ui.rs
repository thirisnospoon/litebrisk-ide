//! Vim mode in the window: keys go to the focused editor first, and what its commands ask of
//! the IDE (saving, tabs, splits, navigation, folds) is done by the IDE's own actions.

use super::{lsp_ui::NavPos, Tab, Workspace};
use crate::editor::{vim, Editor};
use ::vim::{Event, Notice, Request};
use gpui::{Context, Entity, KeyDownEvent, Window};
use i18n::{tr, trf};
use keymap::Action as A;

impl Workspace {
    /// A key press for Vim mode in the focused editor. False: the shortcuts and the text input
    /// have it.
    pub(super) fn vim_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // The rest of a shortcut of several strokes is the keymap's.
        if !settings::vim_mode() || self.resolver.has_pending() {
            return false;
        }
        let Some(ed) = self.focused_editor(window, cx) else { return false };
        if !ed.read(cx).vim_on() || !ed.update(cx, |ed, cx| ed.vim_key(&e.keystroke, cx)) {
            return false;
        }
        self.vim_events(window, cx);
        true
    }

    /// Do what the commands asked for, and go on with a macro that waited for it.
    pub(super) fn vim_events(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        loop {
            for ev in vim::take_events() {
                match ev {
                    Event::Tell(n) => self.status = words(&n),
                    Event::Ask(r) => self.vim_request(r, window, cx),
                }
            }
            if !vim::is_playing() {
                break;
            }
            match self.focused_editor(window, cx).filter(|ed| ed.read(cx).vim_on()) {
                Some(ed) => ed.update(cx, |ed, cx| ed.vim_play(cx)),
                None => vim::stop_macro(),
            }
        }
        cx.notify();
    }

    fn vim_request(&mut self, r: Request, window: &mut Window, cx: &mut Context<Self>) {
        let ed = self.focused_editor(window, cx).or_else(|| self.active_editor().cloned());
        let action = match r {
            // The IDE saves all files at once, with its actions on save.
            Request::Save | Request::SaveAll => A::SaveAll,
            Request::Close { force } => {
                if let Some(ed) = ed.filter(|_| force) {
                    ed.update(cx, |ed, cx| ed.discard_unsaved(cx));
                }
                A::CloseTab
            }
            Request::CloseAll { force } => {
                if force {
                    for ed in self.editors().cloned().collect::<Vec<_>>() {
                        ed.update(cx, |ed, cx| ed.discard_unsaved(cx));
                    }
                }
                A::CloseAllTabs
            }
            Request::Open(name) => return self.vim_open(&name, window, cx),
            Request::Declaration => A::GotoDeclaration,
            Request::Usages => A::FindUsages,
            Request::Documentation => A::QuickDocumentation,
            Request::NextTab => A::NextTab,
            Request::PreviousTab => A::PreviousTab,
            Request::Tab(n) => {
                if n >= 1 && n <= self.tabs.len() {
                    self.save_all(cx);
                    self.active = Some(n - 1);
                    self.focus_editor(window, cx);
                }
                return;
            }
            Request::Back(n) | Request::Forward(n) => {
                let action = if matches!(r, Request::Back(_)) { A::NavigateBack } else { A::NavigateForward };
                for _ in 0..n.min(super::lsp_ui::NAV_LIMIT) {
                    self.dispatch(action, window, cx);
                }
                return;
            }
            Request::LastEdit => A::LastEditLocation,
            Request::Jump { from } => return self.vim_jumped(ed, from, cx),
            Request::NextProblem => A::NextError,
            Request::PreviousProblem => A::PreviousError,
            Request::NextMethod => A::NextMethod,
            Request::PreviousMethod => A::PreviousMethod,
            Request::ToggleFold => match ed {
                Some(ed) if !ed.read(cx).is_folded_header(ed.read(cx).caret_line_col().0) => A::CollapseRegion,
                _ => A::ExpandRegion,
            },
            Request::OpenFold => A::ExpandRegion,
            Request::CloseFold => A::CollapseRegion,
            Request::OpenFolds => A::ExpandAll,
            Request::CloseFolds => A::CollapseAll,
            Request::Undo(_) if self.undo_replace_here(window, cx) || self.undo_refactor(window, cx) => return,
            Request::Undo(n) | Request::Redo(n) => {
                let redo = matches!(r, Request::Redo(_));
                if !ed.is_some_and(|ed| ed.update(cx, |ed, cx| ed.vim_undo(n, redo, cx))) {
                    self.status = if redo { tr("Nothing to redo") } else { tr("Nothing to undo") }.into();
                }
                return;
            }
            Request::SplitRight => A::SplitVertically,
            Request::SplitDown => A::SplitHorizontally,
            Request::NextSplit => A::NextSplitter,
            Request::OnlySplit => A::Unsplit,
            Request::LineNumbers(on) => {
                if !on {
                    self.status = tr("Line numbers are always shown in the editor").into();
                }
                return;
            }
            Request::RelativeNumbers(on) => {
                let mut s = settings::current();
                s.vim_relative_numbers = on;
                self.keep_settings(&s, window);
                return;
            }
            Request::SoftWrap(on) => match ed {
                Some(ed) if ed.read(cx).soft_wrap() != on => A::ToggleSoftWrap,
                _ => return,
            },
        };
        self.dispatch(action, window, cx);
    }

    pub(super) fn keep_settings(&mut self, s: &settings::Settings, window: &mut Window) {
        settings::apply(s);
        if let Err(e) = settings::save(s) {
            self.status = trf("Cannot save {file}: {err}", &[("file", "settings.json"), ("err", &e.to_string())]);
        }
        window.refresh();
    }

    /// The action: switch the mode on or off, in all editors.
    pub(super) fn toggle_vim_mode(&mut self, window: &mut Window) {
        let mut s = settings::current();
        s.vim_mode = !s.vim_mode;
        self.status = if s.vim_mode { tr("Vim mode is on") } else { tr("Vim mode is off") }.into();
        self.keep_settings(&s, window);
    }

    pub(super) fn toggle_focus_mode(&mut self, window: &mut Window) {
        let mut s = settings::current();
        s.focus_mode = !s.focus_mode;
        self.status = if s.focus_mode { tr("Focus mode is on") } else { tr("Focus mode is off") }.into();
        self.keep_settings(&s, window);
    }

    /// `:e name`: a file of the project, or any by its full path.
    fn vim_open(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.root.join(name);
        if path.is_file() {
            self.open_file(&path, window, cx);
        } else {
            self.status = trf("There is no file {file}", &[("file", name)]);
        }
    }

    /// A long move left `from`: Back returns there.
    fn vim_jumped(&mut self, ed: Option<Entity<Editor>>, from: usize, cx: &mut Context<Self>) {
        let Some(ed) = ed.filter(|ed| self.active_editor() == Some(ed)) else { return };
        let ed = ed.read(cx);
        let Some(path) = ed.path.clone() else { return };
        let (line, col) = ed.buffer.pos_to_line_col(from);
        self.nav.leave(NavPos { path, line, col });
        self.nav.forward.clear();
    }

    /// The mode for the status bar: `NORMAL`, with the keys of an unfinished command.
    pub(super) fn vim_status(&self, cx: &gpui::App) -> Option<String> {
        if !settings::vim_mode() {
            return None;
        }
        let ed = match self.active.and_then(|i| self.tabs.get(i)) {
            Some(Tab::Diff(d)) => d.read(cx).live_editor(),
            Some(Tab::Merge(m)) => Some(m.read(cx).editor()),
            _ => self.active_editor().cloned(),
        }?;
        ed.read(cx).vim_status()
    }
}

fn words(n: &Notice) -> String {
    let one = |text, key, value: &str| trf(text, &[(key, value)]);
    match n {
        Notice::NotFound(p) => one("Not found: {text}", "text", p),
        Notice::BadPattern(p) => one("Not a valid pattern: {text}", "text", p),
        Notice::NoPattern => tr("Nothing was searched for yet").into(),
        Notice::UnknownCommand(c) => one("Unknown command: {command}", "command", c),
        Notice::UnknownOption(o) => one("Unknown option: {option}", "option", o),
        Notice::Unsupported(c) => one("Vim mode has no {command}", "command", c),
        Notice::BadRange => tr("There are no such lines").into(),
        Notice::NoMark(c) => one("Mark {name} is not set", "name", &c.to_string()),
        Notice::EmptyRegister(c) => one("Register {name} is empty", "name", &c.to_string()),
        Notice::ReadOnly => tr("This file is read-only").into(),
        Notice::Substituted { count, lines } => trf("Replaced: {n}, on lines: {lines}", &[("n", &count.to_string()), ("lines", &lines.to_string())]),
        Notice::Lines { deleted: true, count } => one("Lines deleted: {n}", "n", &count.to_string()),
        Notice::Lines { deleted: false, count } => one("Lines yanked: {n}", "n", &count.to_string()),
        Notice::Stopped => tr("Stopped: the command ran for too long").into(),
        Notice::Option(o) => o.clone(),
        Notice::Position { line, lines } => trf("Line {line} of {lines}", &[("line", &line.to_string()), ("lines", &lines.to_string())]),
    }
}
