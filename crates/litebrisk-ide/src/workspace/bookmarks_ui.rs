//! Bookmarks (F11, Ctrl+F11 with a mnemonic, Ctrl+<digit> to jump, Shift+F11 list; the window
//! is `bookmarks_window.rs`) and the File Structure popup (Ctrl+F12). Bookmarks of open files
//! live in their editors (`editor/bookmarks.rs`); the rest are kept here, and looked for in
//! their files when the list is shown. They are saved per project in the config folder, so
//! what is written in them stays out of the project and of Git.

use super::{PopupItem, PopupKind, Target, Workspace};
use crate::editor::bookmarks::{Mark, Placed};
use crate::editor::{disk, Editor};
use gpui::{Context, Entity, Keystroke, Window};
use i18n::{tr, trf};
use keymap::Action;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use text::anchor::Anchor;

/// Files a missing one is looked for among: those with its name, or beside it with its extension.
const MOVED_TO: usize = 60;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stored {
    pub path: PathBuf,
    pub at: Placed,
}

impl Stored {
    /// The text of its line, without what is secret.
    pub fn code(&self) -> &str {
        self.at.anchor.as_ref().map(|a| a.line.as_str()).unwrap_or_default()
    }

    pub fn rel(&self, root: &Path) -> String {
        self.path.strip_prefix(root).unwrap_or(&self.path).to_string_lossy().replace('\\', "/")
    }

    fn from_json(root: &Path, b: &Value) -> Option<Stored> {
        let text = |k: &str| b.get(k).and_then(Value::as_str);
        let lines = |k: &str| b.get(k).and_then(Value::as_array).into_iter().flatten().filter_map(|l| Some(l.as_str()?.to_string())).collect();
        let anchor = text("text").map(|t| Anchor { line: t.into(), above: lines("above"), below: lines("below") });
        let mark = Mark::new(text("mnemonic").and_then(|m| m.chars().next()), text("note").unwrap_or_default().into());
        let lost = b.get("lost").and_then(Value::as_bool).unwrap_or_default();
        Some(Stored { path: root.join(text("path")?), at: Placed { mark, line: b.get("line")?.as_u64()? as usize, anchor, lost } })
    }

    fn json(&self, root: &Path) -> Value {
        let p = &self.at;
        let mut v = json!({ "path": self.rel(root), "line": p.line, "mnemonic": p.mark.mnemonic.map(|c| c.to_string()) });
        if !p.mark.note.is_empty() {
            v["note"] = p.mark.note.clone().into();
        }
        if let Some(a) = &p.anchor {
            (v["text"], v["above"], v["below"]) = (a.line.clone().into(), json!(a.above), json!(a.below));
        }
        if p.lost {
            v["lost"] = true.into();
        }
        v
    }
}

/// Looks for the bookmarks of closed files as the files are now; `files` are the project's,
/// relative to `root`.
/// Only one place a file may have gone to is believed. Blocks.
fn look(mut list: Vec<Stored>, root: &Path, files: &[String]) -> Vec<Stored> {
    let mut read: Option<(PathBuf, String)> = None;
    for b in &mut list {
        if read.as_ref().is_none_or(|r| r.0 != b.path) {
            let text = b.path.is_file().then(|| disk::load(&b.path)).filter(|(_, _, e)| e.is_none());
            // One that cannot be read is no reason to call its bookmarks lost.
            if text.is_none() && b.path.is_file() {
                continue;
            }
            read = text.map(|t| (b.path.clone(), t.0));
        }
        if let Some((_, text)) = &read {
            b.at.find(&text.split('\n').collect::<Vec<_>>(), Some(&b.path));
            continue;
        }
        let old = b.path.strip_prefix(root).unwrap_or(&b.path);
        let here = |f: &Path| {
            let f = root.join(f);
            let (text, _, err) = disk::load(&f);
            let mut at = b.at.clone();
            at.find(&text.split('\n').collect::<Vec<_>>(), Some(&f));
            // The line itself, not only its neighbours: another file is a guess already.
            let same = at.anchor.as_ref().is_some_and(|a| a.line.chars().filter(|c| c.is_alphanumeric()).count() > 3 && text.lines().nth(at.line).is_some_and(|l| l.trim() == a.line));
            (err.is_none() && !at.lost && same).then_some((f, at))
        };
        // Moved, or else renamed where it was. Two that fit equally are no answer.
        let moved = |f: &&Path| f.file_name() == old.file_name();
        let renamed = |f: &&Path| f.parent() == old.parent() && f.extension() == old.extension();
        let mut found: Vec<_> = files.iter().map(Path::new).filter(moved).take(MOVED_TO).filter_map(here).take(2).collect();
        if found.is_empty() {
            found = files.iter().map(Path::new).filter(renamed).take(MOVED_TO).filter_map(here).take(2).collect();
        }
        match found.pop() {
            Some((path, at)) if found.is_empty() => (b.path, b.at) = (path, at),
            _ => b.at.lost = true,
        }
    }
    list
}

fn store_path() -> PathBuf {
    db::config_dir().join("bookmarks.json")
}

fn root_key(root: &Path) -> String {
    root.to_string_lossy().to_lowercase()
}

/// Each project's bookmarks as last read from or written to the file: a save that leaves them
/// as they are does not rewrite it.
static WRITTEN: std::sync::Mutex<Option<std::collections::HashMap<String, Vec<Value>>>> = std::sync::Mutex::new(None);

fn written(key: &str, list: &[Value]) -> bool {
    WRITTEN.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(key)).is_some_and(|l| l.as_slice() == list)
}

fn set_written(key: String, list: Vec<Value>) {
    WRITTEN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(key, list);
}

/// Bookmarks saved for this project.
pub fn load(root: &Path) -> Vec<Stored> {
    let Ok(s) = std::fs::read_to_string(store_path()) else {
        set_written(root_key(root), Vec::new());
        return Vec::new();
    };
    let Ok(v) = serde_json::from_str::<Value>(&s) else { return Vec::new() };
    let Some(list) = v.get(root_key(root)).and_then(|l| l.as_array()) else {
        set_written(root_key(root), Vec::new());
        return Vec::new();
    };
    set_written(root_key(root), list.clone());
    list.iter().filter_map(|b| Stored::from_json(root, b)).collect()
}

fn mnemonics() -> impl Iterator<Item = char> {
    ('1'..='9').chain(std::iter::once('0')).chain('A'..='Z')
}

impl Workspace {
    /// All bookmarks, by file and line.
    pub(super) fn all_bookmarks(&self, cx: &gpui::App) -> Vec<Stored> {
        let mut v = self.bookmarks.clone();
        for e in self.editors() {
            let e = e.read(cx);
            let Some(p) = e.path.clone() else { continue };
            v.retain(|b| b.path != p);
            v.extend(e.bookmarks_snapshot().into_iter().map(|at| Stored { path: p.clone(), at }));
        }
        v.sort_by(|a, b| a.path.cmp(&b.path).then(a.at.line.cmp(&b.at.line)));
        v
    }

    pub(super) fn persist_bookmarks(&self, cx: &gpui::App) {
        let list: Vec<Value> = self.all_bookmarks(cx).iter().map(|b| b.json(&self.root)).collect();
        let key = root_key(&self.root);
        if written(&key, &list) {
            return;
        }
        let path = store_path();
        let mut all: serde_json::Map<String, Value> = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        set_written(key.clone(), list.clone());
        if list.is_empty() {
            all.remove(&key);
        } else {
            all.insert(key, Value::Array(list));
        }
        if let Some(d) = path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let text = serde_json::to_string_pretty(&Value::Object(all)).unwrap_or_default();
        // Whole or not at all: descriptions are nowhere else.
        if let Err(e) = platform::fs::write_atomic(&path, text.as_bytes()) {
            eprintln!("bookmarks: {}: {e}", path.display());
        }
    }

    /// A file was opened: its saved bookmarks move into the editor.
    pub(super) fn adopt_bookmarks(&mut self, ed: &Entity<Editor>, cx: &mut Context<Self>) {
        let Some(p) = ed.read(cx).path.clone() else { return };
        let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.bookmarks).into_iter().partition(|b| b.path == p);
        self.bookmarks = rest;
        if !mine.is_empty() {
            ed.update(cx, |e, cx| {
                e.place_bookmarks(mine.into_iter().map(|b| b.at).collect());
                cx.notify();
            });
        }
    }

    /// An editor closes: keep its bookmarks.
    pub(super) fn stash_bookmarks(&mut self, ed: &Entity<Editor>, cx: &mut Context<Self>) {
        let Some(p) = ed.read(cx).path.clone() else { return };
        let marks = ed.read(cx).bookmarks_snapshot();
        self.bookmarks.retain(|b| b.path != p);
        self.bookmarks.extend(marks.into_iter().map(|at| Stored { path: p.clone(), at }));
    }

    /// Looks through the closed files, off the UI thread: they may have changed since.
    pub(super) fn check_bookmarks(&mut self, cx: &mut Context<Self>) {
        let mut list = self.bookmarks.clone();
        let Some(files) = self.files.clone().filter(|_| !list.is_empty()) else { return };
        list.sort_by(|a, b| a.path.cmp(&b.path));
        let task = cx.background_executor().spawn(async move { look(list, &files.root, &files.files) });
        cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |this, cx| {
                // One that was opened, changed or removed meanwhile is as it is now.
                for b in &mut this.bookmarks {
                    if let Some(f) = found.iter().find(|f| f.at.mark == b.at.mark) {
                        *b = f.clone();
                    }
                }
                this.persist_bookmarks(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Files were renamed or moved in the IDE: `to` gives the new path of one that was.
    pub(super) fn move_bookmarks(&mut self, to: impl Fn(&Path) -> Option<PathBuf>, cx: &mut Context<Self>) {
        for b in &mut self.bookmarks {
            if let Some(p) = to(&b.path) {
                b.path = p;
            }
        }
        self.persist_bookmarks(cx);
    }

    /// A mnemonic is unique in the project: take it away from wherever it is.
    fn release_mnemonic(&mut self, c: char, cx: &mut Context<Self>) {
        for b in &mut self.bookmarks {
            if b.at.mark.mnemonic == Some(c) {
                b.at.mark.mnemonic = None;
            }
        }
        let eds: Vec<_> = self.editors().cloned().collect();
        for e in eds {
            e.update(cx, |e, cx| {
                e.clear_mnemonic(c);
                cx.notify();
            });
        }
    }

    fn toggle_bookmark_here(&mut self, mnemonic: Option<char>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ed) = self.focused_editor(window, cx).or_else(|| self.active_editor().cloned()) else { return };
        if ed.read(cx).path.is_none() {
            return;
        }
        if let Some(c) = mnemonic {
            self.release_mnemonic(c, cx);
        }
        let removed = ed.update(cx, |e, cx| {
            cx.notify();
            e.toggle_bookmark(mnemonic)
        });
        let line = (ed.read(cx).caret_line_col().0 + 1).to_string();
        self.status = match (&removed, mnemonic) {
            (Some(_), _) => trf("Bookmark removed from line {line}", &[("line", &line)]),
            (None, Some(c)) => trf("Bookmark {mnemonic} set on line {line}", &[("mnemonic", &c.to_string()), ("line", &line)]),
            (None, None) => trf("Bookmark set on line {line}", &[("line", &line)]),
        };
        if let Some((at, path)) = removed.zip(ed.read(cx).path.clone()) {
            self.bookmark_gone(Stored { path, at }, cx);
        }
        self.persist_bookmarks(cx);
        cx.notify();
    }

    /// Bookmark actions and File Structure. True if handled.
    pub(super) fn bookmark_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match action {
            Action::ToggleBookmark => self.toggle_bookmark_here(None, window, cx),
            Action::ToggleBookmarkWithMnemonic => {
                if self.active_editor().is_some() {
                    self.open_popup(PopupKind::BookmarkMnemonic);
                }
            }
            Action::ShowBookmarks => {
                self.structure = self.bookmark_items("", cx);
                self.open_popup(PopupKind::Bookmarks);
            }
            Action::EditBookmark => self.describe_caret_line(window, cx),
            Action::ExportBookmarks => self.export_bookmarks(cx),
            Action::RestoreBookmark => self.restore_bookmark(cx),
            Action::FileStructurePopup => self.open_file_structure(window, cx),
            _ => return false,
        }
        cx.notify();
        true
    }

    /// Ctrl+0..9: jump to the bookmark with that digit. True if there is one.
    pub(super) fn bookmark_jump_key(&mut self, k: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let m = &k.modifiers;
        if !m.control || m.alt || m.shift || m.platform || k.key.len() != 1 {
            return false;
        }
        let Some(c) = k.key.chars().next().filter(|c| c.is_ascii_digit()) else { return false };
        let Some(b) = self.all_bookmarks(cx).into_iter().find(|b| b.at.mark.mnemonic == Some(c)) else { return false };
        self.open_bookmark(b.at.mark.id, window, cx);
        true
    }

    pub(super) fn mnemonic_items(&self, q: &str) -> Vec<PopupItem> {
        let q = q.trim().to_uppercase();
        mnemonics()
            .filter(|c| q.is_empty() || q.starts_with(*c))
            .map(|c| PopupItem { label: c.to_string(), detail: String::new(), hint: String::new(), target: Target::Mnemonic(c) })
            .collect()
    }

    pub(super) fn bookmark_items(&self, q: &str, cx: &gpui::App) -> Vec<PopupItem> {
        let ql = q.trim().to_lowercase();
        self.all_bookmarks(cx)
            .into_iter()
            .filter_map(|b| {
                let mark = &b.at.mark;
                let label = format!("{}{}:{}", mark.mnemonic.map(|c| format!("{c}  ")).unwrap_or_default(), b.rel(&self.root), b.at.line + 1);
                let text = mark.note.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or(b.code());
                (ql.is_empty() || label.to_lowercase().contains(&ql) || text.to_lowercase().contains(&ql)).then(|| PopupItem {
                    label,
                    detail: text.chars().take(80).collect(),
                    hint: if b.at.lost { tr("not found any more").into() } else { String::new() },
                    target: Target::Bookmark(mark.id),
                })
            })
            .collect()
    }

    /// Goes to a bookmark. Opening the file looks for its line, which may be another one now.
    pub(super) fn open_bookmark(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(b) = self.all_bookmarks(cx).into_iter().find(|b| b.at.mark.id == id) else { return };
        if !b.path.is_file() {
            self.show_toast(trf("{file} is not there: it is on another branch, or deleted", &[("file", &b.rel(&self.root))]), false, cx);
            return;
        }
        self.open_symbol(b.path.clone(), b.at.line, 0, window, cx);
        let moved = self.editors().find(|e| e.read(cx).path.as_ref() == Some(&b.path)).cloned();
        if let Some((e, line)) = moved.and_then(|e| e.read(cx).bookmark_line(id).map(|l| (e.clone(), l))).filter(|(_, l)| *l != b.at.line) {
            e.update(cx, |e, cx| e.go_to_line(line, cx));
        }
    }

    /// Changes the description of a bookmark, wherever it is.
    pub(super) fn describe_bookmark(&mut self, id: u64, note: &str, cx: &mut Context<Self>) {
        let editors: Vec<_> = self.editors().cloned().collect();
        let here = editors.iter().any(|e| {
            e.update(cx, |e, cx| {
                cx.notify();
                e.describe_bookmark(id, note)
            })
        });
        if let Some(b) = self.bookmarks.iter_mut().find(|b| !here && b.at.mark.id == id) {
            b.at.mark.note = note.into();
        }
        self.persist_bookmarks(cx);
    }

    /// Takes a bookmark away from where it is.
    fn take_bookmark(&mut self, id: u64, cx: &mut Context<Self>) -> Option<Stored> {
        if let Some(i) = self.bookmarks.iter().position(|b| b.at.mark.id == id) {
            return Some(self.bookmarks.remove(i));
        }
        let editors: Vec<_> = self.editors().cloned().collect();
        editors.iter().find_map(|e| {
            e.update(cx, |e, cx| {
                cx.notify();
                e.remove_bookmark(id).zip(e.path.clone())
            })
        })
        .map(|(at, path)| Stored { path, at })
    }

    pub(super) fn remove_bookmark(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(b) = self.take_bookmark(id, cx) {
            self.bookmark_gone(b, cx);
        }
        self.persist_bookmarks(cx);
        cx.notify();
    }

    /// The user removed `b`. One with a description can be brought back.
    fn bookmark_gone(&mut self, b: Stored, cx: &mut Context<Self>) {
        if !b.at.mark.note.is_empty() {
            self.removed_bookmark = Some(b);
            self.show_toast(tr("Bookmark removed with its description. Navigate › Restore Removed Bookmark brings it back").into(), false, cx);
        }
    }

    fn restore_bookmark(&mut self, cx: &mut Context<Self>) {
        match self.removed_bookmark.take() {
            Some(b) => self.keep_bookmark(b, cx),
            None => self.status = tr("No bookmark was removed").into(),
        }
    }

    /// Adds `b` to its file's editor, or to the list when the file is closed.
    fn keep_bookmark(&mut self, b: Stored, cx: &mut Context<Self>) {
        let open = self.editors().find(|e| e.read(cx).path.as_ref() == Some(&b.path)).cloned();
        match open {
            Some(e) => e.update(cx, |e, cx| {
                let mut all = e.bookmarks_snapshot();
                all.push(b.at);
                e.place_bookmarks(all);
                cx.notify();
            }),
            None => self.bookmarks.push(b),
        }
        self.persist_bookmarks(cx);
        cx.notify();
    }

    /// Puts a lost bookmark at the caret of the active editor.
    pub(super) fn put_bookmark(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some((ed, path)) = self.active_editor().cloned().and_then(|e| e.read(cx).path.clone().map(|p| (e, p))) else {
            self.status = tr("Open the file and put the caret on the line first").into();
            return;
        };
        let Some(b) = self.take_bookmark(id, cx) else { return };
        let line = ed.read(cx).caret_line_col().0;
        // Without an anchor it takes the line it is put on.
        self.keep_bookmark(Stored { path, at: Placed { line, anchor: None, lost: false, ..b.at } }, cx);
    }

    /// Ctrl+F12: the current file's classes and functions, filterable; the one around the
    /// caret is selected.
    fn open_file_structure(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ed) = self.focused_editor(window, cx).or_else(|| self.active_editor().cloned()) else { return };
        let Some(path) = ed.read(cx).path.clone() else { return };
        let (items, caret) = ed.update(cx, |e, _| (e.outline(), e.caret_line_col().0));
        let current = items.iter().rposition(|o| o.line <= caret && caret <= o.end_line);
        self.structure = items
            .into_iter()
            .map(|o| PopupItem {
                label: format!("{}{}", "    ".repeat(o.depth), o.name),
                detail: format!(":{}", o.line + 1),
                hint: String::new(),
                target: Target::Symbol(path.clone(), o.line, 0, o.kind),
            })
            .collect();
        self.open_popup(PopupKind::FileStructure);
        if let (Some(p), Some(i)) = (self.popup.as_mut(), current) {
            p.selected = i;
        }
    }

    pub(super) fn structure_items(&self, q: &str) -> Vec<PopupItem> {
        let q = q.trim();
        if q.is_empty() {
            return self.structure.clone();
        }
        if matches!(self.popup.as_ref().map(|p| p.kind), Some(PopupKind::Bookmarks | PopupKind::LocalHistory | PopupKind::Tasks)) {
            let ql = q.to_lowercase();
            return self.structure.iter().filter(|i| i.label.to_lowercase().contains(&ql) || i.detail.to_lowercase().contains(&ql)).cloned().collect();
        }
        let mut scored: Vec<(i32, &PopupItem)> =
            self.structure.iter().filter_map(|i| super::project_ui::name_score(i.label.trim(), q).map(|s| (s, i))).collect();
        scored.sort_by_key(|s| std::cmp::Reverse(s.0));
        scored.into_iter().map(|(_, i)| i.clone()).collect()
    }

    pub(super) fn pick_mnemonic(&mut self, c: char, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_bookmark_here(Some(c), window, cx);
        self.focus_editor(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored(path: PathBuf, text: &str, line: usize, note: &str) -> Stored {
        let lines: Vec<&str> = text.split('\n').collect();
        let anchor = Some(Anchor::of(lines.len(), line, |l| lines[l]));
        Stored { path, at: Placed { mark: Mark::new(Some('3'), note.into()), line, anchor, lost: false } }
    }

    #[test]
    fn written_and_read_again() {
        let root = Path::new("root");
        let b = stored(root.join("a/б в.py"), "one\ntwo\nthree", 1, "Перше\n\n  друге 🎉");
        let back = Stored::from_json(root, &b.json(root)).unwrap();
        assert_eq!((&back.path, &back.at.anchor, &back.at.mark.note, back.at.mark.mnemonic), (&b.path, &b.at.anchor, &b.at.mark.note, Some('3')));
        // As versions before the descriptions wrote it.
        let old = Stored::from_json(root, &json!({ "path": "a.py", "line": 4, "mnemonic": null })).unwrap();
        assert_eq!((old.at.line, old.at.anchor, old.at.lost), (4, None, false));
        assert!(Stored::from_json(root, &json!({ "line": 4 })).is_none());
    }

    #[test]
    fn closed_files_are_looked_through() {
        let d = std::env::temp_dir().join(format!("litebrisk-marks-{}", std::process::id()));
        std::fs::create_dir_all(d.join("new place")).unwrap();
        let text = "import os\n\ndef load(path):\n    return open(path)\n";
        let (kept, moved, gone) = (d.join("kept.py"), d.join("new place/moved.py"), d.join("gone.py"));
        std::fs::write(&kept, format!("# new\r\n{}", text.replace('\n', "\r\n"))).unwrap();
        std::fs::write(&moved, text.replace("open", "read")).unwrap();
        let list = vec![stored(kept.clone(), text, 3, ""), stored(d.join("moved.py"), text, 2, "n"), stored(gone.clone(), "something_else()", 0, "keep me")];
        let found = look(list, &d, &["kept.py".into(), "new place/moved.py".into()]);
        assert_eq!((found[0].at.line, found[0].at.lost), (4, false));
        assert_eq!((&found[1].path, found[1].at.line), (&moved, 2));
        assert_eq!((&found[2].path, found[2].at.lost, found[2].at.mark.note.as_str()), (&gone, true, "keep me"));
        // It is back when the file is.
        std::fs::write(&gone, "\nsomething_else()\n").unwrap();
        assert_eq!(look(vec![found[2].clone()], &d, &[]).pop().map(|b| (b.at.line, b.at.lost)), Some((1, false)));
        let _ = std::fs::remove_dir_all(&d);
    }
}
