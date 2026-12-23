//! Untitled files: File › Untitled File opens an empty tab at once, without a name or a
//! place. Each is a real file from the start, in `untitled/<project>` of the scratches
//! folder, so it is saved with the others without a question, comes back at the next start of
//! this project, and after a crash (`recovery_ui`). Save gives it a name and a place. Closed
//! with text in it, it stays among the scratch files; closed empty, it goes.

use super::scratch_ui::scratch_dir;
use super::{Tab, Workspace};
use gpui::{Context, Entity, Window};
use i18n::{tr, trf};
use std::path::{Path, PathBuf};

/// The notes of all projects.
fn notes_root() -> PathBuf {
    scratch_dir().join("untitled")
}

/// The notes of the project `root`.
fn notes_dir(root: &Path) -> PathBuf {
    let state = platform::dirs::project_state_dir(root);
    notes_root().join(state.file_name().unwrap_or(state.as_os_str()))
}

/// Whether `p` is an untitled file, of any project.
pub(super) fn is_note(p: &Path) -> bool {
    p.parent().and_then(Path::parent).is_some_and(|d| platform::fs::same_path(d, &notes_root()))
}

/// The number in `Untitled 3`.
fn number(p: &Path) -> Option<u32> {
    p.file_name()?.to_str()?.strip_prefix("Untitled ")?.parse().ok()
}

/// Makes the first free `Untitled N` in `dir`; two windows never get the same one.
fn create(dir: &Path) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let mut n = 1;
    loop {
        let p = dir.join(format!("Untitled {n}"));
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&p) {
            Ok(_) => return Ok(p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(e),
        }
    }
}

/// The notes in `dir` in the order they were made: those with text, and the empty ones.
fn list(dir: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut found: Vec<(u32, u64, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some((number(&e.path())?, e.metadata().ok().filter(|m| m.is_file())?.len(), e.path())))
        .collect();
    found.sort();
    let (text, empty): (Vec<_>, Vec<_>) = found.into_iter().partition(|(_, len, _)| *len > 0);
    let paths = |v: Vec<(u32, u64, PathBuf)>| v.into_iter().map(|(_, _, p)| p).collect();
    (paths(text), paths(empty))
}

/// Moves a closed note among the scratch files, under a name that is free there.
fn keep(note: &Path, dir: &Path) -> std::io::Result<PathBuf> {
    let name = note.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut n = 0;
    loop {
        let to = dir.join(if n == 0 { format!("{name}.txt") } else { format!("{name} ({n}).txt") });
        // Not `rename` onto a name found free: that would replace a file made since.
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&to) {
            Ok(_) => return std::fs::rename(note, &to).map(|()| to),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(e),
        }
    }
}

/// A name to offer for `text`: its first words, without what file names cannot have.
fn suggested(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|l| l.chars().any(char::is_alphanumeric)).unwrap_or_default();
    let clean: String = line.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { ' ' }).take(40).collect();
    let words: Vec<&str> = clean.split_whitespace().take(5).collect();
    let name = if words.is_empty() { "untitled".to_string() } else { words.join(" ") };
    format!("{name}.txt")
}

impl Workspace {
    pub(super) fn new_untitled(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match create(&notes_dir(&self.root)) {
            Ok(p) => self.open_file(&p, window, cx),
            Err(e) => self.show_toast(trf("Cannot create a file: {error}", &[("error", &e.to_string())]), true, cx),
        }
    }

    /// The active editor when it has an untitled file.
    pub(super) fn active_note(&self, cx: &gpui::App) -> Option<Entity<crate::editor::Editor>> {
        self.active_editor().filter(|e| e.read(cx).path.as_deref().is_some_and(is_note)).cloned()
    }

    /// The notes of the last time come back as tabs, behind the one in front. After
    /// `recover_on_start`: an empty note not open by now was left empty, and goes.
    pub(super) fn restore_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dir = notes_dir(&self.root);
        let task = cx.background_executor().spawn(async move { list(&dir) });
        cx.spawn_in(window, async move |this, cx| {
            let (text, empty) = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let front = this.active_path(cx).map(|p| p.to_path_buf());
                for p in &text {
                    if !this.editors().any(|e| e.read(cx).path.as_ref() == Some(p)) {
                        this.open_file(p, window, cx);
                    }
                }
                if let Some(p) = front.filter(|_| !text.is_empty()) {
                    this.open_file(&p, window, cx);
                }
                let open: Vec<PathBuf> = this.editors().filter_map(|e| e.read(cx).path.clone()).collect();
                let gone = empty.into_iter().filter(|p| !open.contains(p)).collect::<Vec<_>>();
                cx.background_executor()
                    .spawn(async move {
                        for p in gone {
                            // Only while it is empty: another window may write into it.
                            if std::fs::metadata(&p).is_ok_and(|m| m.len() == 0) {
                                let _ = std::fs::remove_file(p);
                            }
                        }
                    })
                    .detach();
            });
        })
        .detach();
    }

    /// The tab of the note `p` closes, its text is saved: where the text is from now on.
    /// None when it had none.
    pub(super) fn note_closed(&mut self, p: PathBuf) -> Option<PathBuf> {
        if std::fs::metadata(&p).is_ok_and(|m| m.len() == 0) {
            let _ = std::fs::remove_file(&p);
            return None;
        }
        match keep(&p, &scratch_dir()) {
            Ok(to) => {
                let name = to.file_name().unwrap_or_default().to_string_lossy().into_owned();
                self.status = trf("The text is kept as {name} in Scratches and Consoles", &[("name", &name)]);
                Some(to)
            }
            // It stays a note and comes back at the next start.
            Err(_) => Some(p),
        }
    }

    /// Save As…: asks where, writes the text there and goes on with that file.
    pub(super) fn save_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ed) = self.active_editor().filter(|e| e.read(cx).path.is_some() && e.read(cx).read_error.is_none()).cloned() else {
            self.status = tr("Open a text file to save it under another name").into();
            return;
        };
        self.save_all(cx);
        let e = ed.read(cx);
        let own = e.path.clone().filter(|p| !is_note(p));
        let name = match &own {
            Some(p) => p.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            None => suggested(&e.buffer.text()),
        };
        let dir = own.and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_else(|| self.save_dir(cx));
        let rx = cx.prompt_for_new_path(&dir, Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(to))) = rx.await {
                let _ = this.update_in(cx, |this, window, cx| this.save_as_to(&ed, &to, window, cx));
            }
        })
        .detach();
    }

    /// Where a new file is likely to go: the project, or, without one, beside another file.
    fn save_dir(&self, cx: &gpui::App) -> PathBuf {
        if !self.light {
            return self.root.clone();
        }
        let beside = self.editors().filter_map(|e| e.read(cx).path.clone()).find(|p| !is_note(p));
        beside.and_then(|p| p.parent().map(Path::to_path_buf)).or_else(platform::dirs::home).unwrap_or_else(|| self.root.clone())
    }

    pub(super) fn save_as_to(&mut self, ed: &Entity<crate::editor::Editor>, to: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let Some(from) = ed.read(cx).path.clone() else { return };
        if self.file_editors(cx).iter().any(|e| e.read(cx).path.as_deref().is_some_and(|p| platform::fs::same_path(p, to))) {
            return self.show_toast(tr("That file is open in a tab: close it first").into(), true, cx);
        }
        let e = ed.read(cx);
        let caret = e.buffer.primary().head;
        let written = text::encoding::encode(&e.buffer.text_for_save(), e.encoding()).and_then(|b| crate::editor::write_atomic(to, &b).map_err(|e| e.to_string()));
        if let Err(e) = written {
            return self.show_toast(trf("Cannot save {file}: {err}", &[("file", &to.display().to_string()), ("err", &e)]), true, cx);
        }
        // The text is safe in the new file: the note has done its work.
        if is_note(&from) {
            ed.update(cx, |e, _| e.buffer.mark_saved());
            crate::recovery::forget(&from);
            let _ = std::fs::remove_file(&from);
            if let Some(i) = self.tabs.iter().position(|t| matches!(t, Tab::Editor(e) if e == ed)) {
                self.tabs.remove(i);
                self.active = self.tabs.len().checked_sub(1).map(|last| i.saturating_sub(1).min(last));
            }
        }
        self.open_file(to, window, cx);
        if let Some(new) = self.active_editor().cloned() {
            new.update(cx, |e, cx| {
                e.buffer.set_caret(caret.min(e.buffer.len_chars()), false);
                cx.notify();
            });
        }
        self.status = trf("Saved as {file}", &[("file", &to.display().to_string())]);
        self.refresh_git(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_are_made_listed_and_kept() {
        let d = std::env::temp_dir().join(format!("litebrisk-notes \u{444} {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (one, two, three) = (create(&d).unwrap(), create(&d).unwrap(), create(&d).unwrap());
        assert_eq!((number(&one), number(&three)), (Some(1), Some(3)));
        std::fs::write(&one, "a").unwrap();
        std::fs::write(&three, "c").unwrap();
        std::fs::write(d.join("Untitled x"), "not one").unwrap();
        assert_eq!(list(&d), (vec![one.clone(), three.clone()], vec![two.clone()]));
        // The number of one that is gone is free again.
        std::fs::remove_file(&two).unwrap();
        assert_eq!(create(&d).unwrap(), two);
        std::fs::write(d.join("Untitled 1.txt"), "mine").unwrap();
        assert_eq!(keep(&one, &d).unwrap(), d.join("Untitled 1 (1).txt"));
        assert_eq!(std::fs::read_to_string(d.join("Untitled 1.txt")).unwrap(), "mine");
        assert_eq!(std::fs::read_to_string(d.join("Untitled 1 (1).txt")).unwrap(), "a");
        assert_eq!(list(&d.join("none")), (vec![], vec![]));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_name_from_the_text() {
        assert_eq!(suggested("\n  # Список: справ/покупок?\nмолоко"), "Список справ покупок.txt");
        assert_eq!(suggested("..\\..\\evil"), "evil.txt");
        assert_eq!(suggested(""), "untitled.txt");
        assert_eq!(suggested(&"ж".repeat(500)).chars().count(), 44);
    }

    #[test]
    fn only_files_of_the_notes_folder_are_notes() {
        assert!(is_note(&notes_dir(Path::new("p")).join("Untitled 1")));
        assert!(!is_note(&scratch_dir().join("scratch.py")));
        assert!(!is_note(Path::new("Untitled 1")));
    }
}
