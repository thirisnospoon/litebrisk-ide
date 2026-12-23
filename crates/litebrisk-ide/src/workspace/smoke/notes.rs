//! LITEBRISK_IDE_SMOKE_NOTES=1|hold on an empty project: descriptions of bookmarks. They are
//! written in the Bookmarks window, shown after the code, follow edits, a file changed by
//! another program (a branch switch) while open and while closed, and a rename; one whose line
//! is gone is listed as lost and is back with its line; a removed one is restored. Prints
//! `smoke-notes: ok ...` or `FAIL ...`; `hold` leaves the window open for a screenshot.

use crate::workspace::Workspace;
use gpui::{Context, Window};
use keymap::Action;
use std::cell::Cell;
use std::time::Duration;

const CODE: &str = "import json\n\n\ndef load(path):\n    with open(path) as f:\n        return json.load(f)\n\n\ndef total(items):\n    return sum(i.price for i in items)\n";
const OTHER: &str = "VERSION = 3\n\n\ndef save(path, data):\n    path.write_text(data)\n";

impl Workspace {
    fn list_for_smoke(&self, cx: &gpui::App) -> Vec<(String, usize, String, bool)> {
        self.all_bookmarks(cx).iter().map(|b| (b.rel(&self.root), b.at.line, b.at.mark.note.clone(), b.at.lost)).collect()
    }

    pub(in crate::workspace) fn notes_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_NOTES").is_ok_and(|v| v == "hold");
        let root = self.root.clone();
        let (code, other) = (root.join("склад 1.py"), root.join("save.py"));
        let written = std::fs::write(&code, CODE).and(std::fs::write(&other, OTHER.replace('\n', "\r\n"))).is_ok();
        self.reindex_files(cx);
        cx.spawn_in(window, async move |this, cx| {
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            let failed = Cell::new(!written);
            let check = |ok: bool, what: String| {
                eprintln!("smoke-notes: {} {what}", if ok { "ok" } else { "FAIL" });
                failed.set(failed.get() || !ok);
            };
            pause(900).await;
            let describe = |this: &mut Workspace, file: &std::path::Path, line: usize, text: &str, window: &mut Window, cx: &mut Context<Workspace>| {
                this.open_file(file, window, cx);
                if let Some(e) = this.active_editor().cloned() {
                    e.update(cx, |e, cx| e.go_to_line(line, cx));
                }
                this.dispatch(Action::EditBookmark, window, cx);
                let field = this.marks_window.edited();
                if let Some(f) = &field {
                    f.update(cx, |f, _| f.buffer.set_text(text));
                }
                let key = gpui::Keystroke::parse("ctrl-enter").unwrap_or_default();
                field.is_some() && this.bookmarks_key(&gpui::KeyDownEvent { keystroke: key, is_held: false }, window, cx)
            };
            let saved = this.update_in(cx, |this, window, cx| {
                describe(this, &code, 5, "Reads the whole file: slow for big ones\n\nПеревірити з 2 ГБ 🎉", window, cx) && describe(this, &other, 3, "Not atomic yet", window, cx)
            });
            check(matches!(saved, Ok(true)), format!("two descriptions written: {:?}", this.update(cx, |t, cx| t.list_for_smoke(cx))));
            pause(400).await;
            let shown = this.update(cx, |t, _| t.active_editor().cloned()).ok().flatten().and_then(|e| e.update(cx, |e, _| e.line_ends_for_smoke(3)).ok().flatten());
            check(shown.as_ref().is_some_and(|s| s.iter().any(|t| t.contains("Not atomic"))), format!("after the code: {shown:?}"));

            // Another program changes both; one is a closed tab by then.
            let _ = this.update_in(cx, |t, window, cx| {
                if let Some(i) = t.active {
                    t.close_tab(i, window, cx);
                }
                t.open_file(&code, window, cx);
            });
            let _ = std::fs::write(&code, format!("# a header\n# of two lines\n{CODE}"));
            let _ = std::fs::write(&other, format!("# one more\n{OTHER}"));
            let _ = this.update(cx, |t, cx| {
                t.reload_editors(cx);
                t.check_bookmarks(cx);
            });
            pause(600).await;
            let at = |list: &[(String, usize, String, bool)], file: &str| list.iter().find(|b| b.0 == file).map(|b| (b.1, b.3));
            let list = this.update(cx, |t, cx| t.list_for_smoke(cx)).unwrap_or_default();
            check(at(&list, "склад 1.py") == Some((7, false)) && at(&list, "save.py") == Some((4, false)), format!("found after changes on the disk: {list:?}"));

            // The line goes away with a branch and comes back.
            let _ = std::fs::write(&code, "print('another branch')\n");
            let _ = this.update(cx, |t, cx| t.reload_editors(cx));
            let list = this.update(cx, |t, cx| t.list_for_smoke(cx)).unwrap_or_default();
            check(at(&list, "склад 1.py").is_some_and(|b| b.1) && list.iter().any(|b| b.2.contains("2 ГБ")), format!("lost, not deleted: {list:?}"));
            let _ = std::fs::write(&code, CODE);
            let _ = this.update(cx, |t, cx| t.reload_editors(cx));
            let list = this.update(cx, |t, cx| t.list_for_smoke(cx)).unwrap_or_default();
            check(at(&list, "склад 1.py") == Some((5, false)), format!("back with its line: {list:?}"));

            // Moved outside the IDE, while closed.
            let _ = std::fs::create_dir_all(root.join("lib")).and_then(|()| std::fs::rename(&other, root.join("lib/save.py")));
            let _ = this.update(cx, |t, cx| t.reindex_files(cx));
            pause(700).await;
            let _ = this.update(cx, |t, cx| t.check_bookmarks(cx));
            pause(500).await;
            let list = this.update(cx, |t, cx| t.list_for_smoke(cx)).unwrap_or_default();
            check(at(&list, "lib/save.py") == Some((4, false)), format!("followed a moved file: {list:?}"));

            let back = this.update_in(cx, |t, window, cx| {
                let id = t.all_bookmarks(cx).iter().find(|b| b.at.mark.note.starts_with("Not atomic")).map(|b| b.at.mark.id);
                let n = t.all_bookmarks(cx).len();
                if let Some(id) = id {
                    t.remove_bookmark(id, cx);
                }
                let gone = t.all_bookmarks(cx).len() + 1 == n;
                t.dispatch(Action::RestoreBookmark, window, cx);
                gone && t.all_bookmarks(cx).len() == n
            });
            check(matches!(back, Ok(true)), "removed and restored".into());
            let file = std::fs::read_to_string(db::config_dir().join("bookmarks.json")).unwrap_or_default();
            check(file.contains("2 ГБ") && file.contains("Not atomic"), "kept in the settings folder".into());
            let inside = std::fs::read_dir(&root).into_iter().flatten().flatten().any(|e| e.file_name().to_string_lossy().contains("bookmark"));
            check(!inside, "nothing written into the project".into());
            if hold {
                let _ = this.update_in(cx, |t, window, cx| {
                    let _ = std::fs::write(t.root.join("lib/save.py"), "nothing = 0\n");
                    describe(t, &code, 9, "Prices are in cents", window, cx);
                    describe(t, &code, 5, "Reads the whole file: slow for big ones\n\nTry it with 2 GB, then stream it", window, cx);
                    t.check_bookmarks(cx);
                });
                return;
            }
            std::process::exit(i32::from(failed.get()));
        })
        .detach();
    }
}
