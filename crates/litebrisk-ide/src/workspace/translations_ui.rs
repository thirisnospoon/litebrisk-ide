//! The table of translation files (`translations_view.rs`) and the project: when a file gets
//! one, what is open in editors, the last commit, and the writing. A value of an open file is
//! an edit in its editor, one step to undo there; other files are written at once, and Undo in
//! the table takes that back.

use super::companion_ui::{Companion, ViewPrefs};
use super::{Tab, Workspace};
use crate::editor::Editor;
use crate::translations_view::{self, Input, Mode, Stamp, TranslationsEvent, TranslationsView, Write};
use gpui::{prelude::*, App, Context, Entity, KeyDownEvent, Window};
use i18n::{tr, trf};
use keymap::Action;
use std::path::{Path, PathBuf};

/// Values written that Undo can take back.
const MAX_UNDO: usize = 100;

/// A file written from the table, and its text before and after.
pub(super) enum Written {
    File { before: String, after: String },
    /// In an editor, with its buffer's version after the change.
    Editor(gpui::WeakEntity<Editor>, u64),
}

/// The editor's text with the edits, as one step.
fn edit_editor(ed: &mut Editor, text: &str, edits: translations::Edits) {
    let rope = ed.buffer.rope();
    debug_assert_eq!(rope.len_bytes(), text.len());
    let ranges = edits.into_iter().map(|(r, s)| (rope.byte_to_char(r.start)..rope.byte_to_char(r.end), s)).collect();
    ed.buffer.own_undo_step(|b| b.replace_ranges(ranges));
}

impl Workspace {
    /// Offers the table for a file of a set of translations. Its neighbours are looked for in
    /// the background; the text is there meanwhile.
    pub(super) fn offer_translations(&mut self, ed: &Entity<Editor>, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if !settings::current().translations_table || ed.read(cx).read_error.is_some() {
            return;
        }
        let (weak, path) = (ed.downgrade(), path.to_path_buf());
        let rel = self.rel(&path);
        let job = cx.background_executor().spawn(async move { translations::find(&path) });
        cx.spawn_in(window, async move |this, cx| {
            let Some(set) = job.await else { return };
            let _ = this.update_in(cx, |t, window, cx| {
                let Some(ed) = weak.upgrade() else { return };
                let file = project::state_file(&t.root, "translations-view.json");
                let prefs = t.companions.translations.get_or_insert_with(|| ViewPrefs::load(file));
                let mode = prefs.mode(&rel, Mode::from_key).unwrap_or(Mode::Text);
                let view = cx.new(|cx| TranslationsView::new(&ed, set, mode, cx));
                cx.subscribe_in(&view, window, move |t: &mut Self, v, ev: &TranslationsEvent, window, cx| t.on_translations_event(v, ev, &rel, window, cx)).detach();
                t.companions.map.insert(ed.entity_id(), Companion::Translations(view.clone()));
                if mode == Mode::Table {
                    t.load_translations(&view, true, cx);
                    // The keys go to the table that has just taken the place of the text.
                    if t.active_editor() == Some(&ed) && gpui::Focusable::focus_handle(ed.read(cx), cx).is_focused(window) {
                        view.read(cx).focus(window, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn on_translations_event(&mut self, v: &Entity<TranslationsView>, ev: &TranslationsEvent, rel: &str, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            TranslationsEvent::ModeChanged(m) => {
                if let Some(Err(e)) = self.companions.translations.as_mut().map(|p| p.choose(rel, m.key())) {
                    self.status = trf("Cannot save the preview mode: {error}", &[("error", &e.to_string())]);
                }
            }
            TranslationsEvent::Load(commit) => self.load_translations(v, *commit, cx),
            TranslationsEvent::Write(w) => self.write_from_table(v, w, cx),
            TranslationsEvent::Open(path, at) => {
                self.open_file(path, window, cx);
                if let Some(ed) = self.active_editor().cloned() {
                    if let Some(v) = self.translations_view(&ed) {
                        v.update(cx, |v, cx| v.set_mode(Mode::Text, window, cx));
                    }
                    ed.update(cx, |e, cx| e.go_to_byte(*at, cx));
                }
            }
        }
        cx.notify();
    }

    pub(super) fn editor_of(&self, path: &Path, cx: &App) -> Option<Entity<Editor>> {
        self.file_editors(cx).into_iter().find(|e| e.read(cx).path.as_deref() == Some(path) && e.read(cx).read_error.is_none())
    }

    fn load_translations(&mut self, v: &Entity<TranslationsView>, commit: bool, cx: &mut Context<Self>) {
        let paths: Vec<PathBuf> = v.read(cx).files().iter().map(|m| m.path.clone()).collect();
        let repo = self.git(cx).map(|g| g.repo.clone()).filter(|_| commit);
        let inputs = paths
            .iter()
            .map(|p| Input {
                open: self.editor_of(p, cx).map(|e| (e.read(cx).buffer.version(), e.update(cx, |e, _| e.text_snapshot()))),
                committed: repo.clone().and_then(|r| {
                    let rel = r.rel(p)?;
                    Some(Box::new(move || r.file_at("HEAD", &rel).ok().flatten()) as _)
                }),
            })
            .collect();
        v.update(cx, |v, cx| v.load(inputs, cx));
    }

    fn write_from_table(&mut self, v: &Entity<TranslationsView>, w: &Write, cx: &mut Context<Self>) {
        match self.write_translation(w, cx) {
            Ok(()) => self.load_translations(v, false, cx),
            Err(e) => {
                self.show_toast(e, true, cx);
                v.update(cx, |v, cx| v.write_failed(w, cx));
            }
        }
    }

    fn write_translation(&mut self, w: &Write, cx: &mut Context<Self>) -> Result<(), String> {
        let done = match self.editor_of(&w.path, cx) {
            Some(ed) => ed.update(cx, |e, cx| {
                let text = e.text_string();
                let edits = translations_view::edits(w, &text)?;
                edit_editor(e, &text, edits);
                cx.notify();
                Ok::<_, String>(Written::Editor(cx.entity().downgrade(), e.buffer.version()))
            })?,
            None => {
                let before = translations_view::read_text(&w.path)?;
                let after = translations::apply(&before, &translations_view::edits(w, &before)?);
                platform::fs::write_atomic(&w.path, after.as_bytes()).map_err(|e| e.to_string())?;
                self.status = trf("Saved {file}", &[("file", &self.rel(&w.path))]);
                self.disk_files_saved(std::slice::from_ref(&w.path), cx);
                self.refresh_git(cx);
                Written::File { before, after }
            }
        };
        self.companions.written.push((w.path.clone(), done));
        if self.companions.written.len() > MAX_UNDO {
            self.companions.written.remove(0);
        }
        Ok(())
    }

    /// Undo in the table: the last value written goes back.
    fn undo_translation(&mut self, v: &Entity<TranslationsView>, cx: &mut Context<Self>) {
        let last = self.companions.written.iter().rposition(|(p, _)| v.read(cx).files().iter().any(|m| m.path == *p));
        let Some(last) = last else { return self.status = tr("Nothing to undo in the table").into() };
        let (path, written) = self.companions.written.remove(last);
        let undone = match written {
            Written::Editor(ed, version) => {
                ed.upgrade().is_some_and(|e| e.update(cx, |e, cx| {
                    cx.notify();
                    e.buffer.version() == version && e.buffer.undo()
                }))
            }
            Written::File { before, after } => {
                // Open or changed since: its own undo knows better.
                let same = self.editor_of(&path, cx).is_none() && translations_view::read_text(&path).is_ok_and(|t| t == after);
                same && platform::fs::write_atomic(&path, before.as_bytes()).is_ok()
            }
        };
        if undone {
            self.load_translations(v, false, cx);
        } else {
            // What was written before this one cannot be taken back in its turn.
            self.companions.written.clear();
            self.status = tr("The file has changed since: undo it in the text").into();
        }
    }

    pub(super) fn translations_view(&self, e: &Entity<Editor>) -> Option<Entity<TranslationsView>> {
        match self.companions.map.get(&e.entity_id()) {
            Some(Companion::Translations(v)) => Some(v.clone()),
            _ => None,
        }
    }

    /// The table that the active tab has, shown or not.
    pub(super) fn active_translations(&self) -> Option<Entity<TranslationsView>> {
        self.translations_view(self.active_editor()?)
    }

    /// The active tab when it is shown as the table of translations.
    pub(super) fn shown_translations(&self, cx: &App) -> Option<Entity<TranslationsView>> {
        self.active_translations().filter(|v| v.read(cx).mode() == Mode::Table)
    }

    pub(super) fn toggle_translations(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = self.active_translations() else {
            self.status = tr("Open a translation file (gettext, JSON, YAML, ARB, .properties) to see all languages as a table").into();
            return;
        };
        v.update(cx, |v, cx| {
            let other = if v.mode() == Mode::Table { Mode::Text } else { Mode::Table };
            v.set_mode(other, window, cx);
        });
    }

    pub(super) fn translations_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.shown_translations(cx).is_some_and(|v| v.update(cx, |v, cx| v.key(&e.keystroke, window, cx)))
    }

    /// The editor's actions that mean something in the table; false: not in it.
    pub(super) fn translations_action(&mut self, a: Action, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(v) = self.shown_translations(cx) else { return false };
        match a {
            Action::Find => {
                let f = gpui::Focusable::focus_handle(v.read(cx).filter_field().read(cx), cx);
                window.focus(&f);
            }
            Action::Undo if v.read(cx).table_focused(window) => self.undo_translation(&v, cx),
            Action::Copy if v.read(cx).table_focused(window) => {
                if let Some(t) = v.read(cx).copied() {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(t));
                }
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    /// What was typed in the table and not yet written, before a save.
    pub(super) fn commit_translations(&mut self, cx: &mut Context<Self>) {
        for v in self.translation_tables() {
            if let Some(w) = v.update(cx, |v, cx| v.take_write(cx)) {
                self.write_from_table(&v, &w, cx);
            }
        }
    }

    fn translation_tables(&self) -> Vec<Entity<TranslationsView>> {
        self.all_tabs()
            .filter_map(|t| match t {
                Tab::Editor(e) => self.translations_view(e),
                _ => None,
            })
            .collect()
    }

    /// The files of the table on screen, for the disk poll.
    pub(super) fn translations_on_screen(&self, cx: &App) -> Option<(Entity<TranslationsView>, Vec<PathBuf>)> {
        let v = self.shown_translations(cx)?;
        let paths = v.read(cx).files().iter().map(|m| m.path.clone()).collect();
        Some((v, paths))
    }

    pub(super) fn translations_polled(&mut self, v: &Entity<TranslationsView>, stamps: Vec<Option<(std::time::SystemTime, u64)>>, cx: &mut Context<Self>) {
        let paths: Vec<PathBuf> = v.read(cx).files().iter().map(|m| m.path.clone()).collect();
        let now = paths.iter().zip(stamps).map(|(p, s)| match self.editor_of(p, cx) {
            Some(e) => Some(Stamp::Open(e.read(cx).buffer.version())),
            None => s.map(|(t, n)| Stamp::Disk(t, n)),
        });
        let now = now.collect();
        v.update(cx, |v, cx| v.files_seen(now, cx));
    }
}
