//! LITEBRISK_IDE_SMOKE_REPLACEFILES=1 on an empty folder: Replace in Files with a regex over an
//! open file, a closed one with CRLF in a folder with a space and Cyrillic, one that is not
//! UTF-8 (named, not touched) and one changed after the search (left alone): the preview of
//! each change, one unticked, a whole file unticked, Replace All, one Ctrl+Z for all files, and
//! Undo Replace in Files from the menu when a file was changed since. Exits with 1 on a failure.
//! `=hold` stays at the preview.

use crate::workspace::Workspace;
use gpui::{Context, Window};
use std::time::Duration;

impl Workspace {
    /// Typed key by key: the fields of Find in Files are no editors.
    fn smoke_keys(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        for c in text.chars() {
            let keystroke = gpui::Keystroke { modifiers: gpui::Modifiers::default(), key: c.to_string(), key_char: Some(c.to_string()) };
            self.on_key_down(&gpui::KeyDownEvent { keystroke, is_held: false }, window, cx);
        }
    }

    pub(in crate::workspace) fn replace_files_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_REPLACEFILES").is_ok_and(|v| v == "hold");
        let root = self.root.clone();
        let files: [(&str, &[u8]); 5] = [
            ("a_open.py", b"load_user(1)\nload_user(2)\nload_team(3)\n"),
            ("дві теки/b.py", b"x = load_user(4)\r\ny = load_user(5)\r\n"),
            ("c.py", b"load_user(6)\nload_user(7)\n"),
            ("d_changed.py", b"load_user(8)\n"),
            ("latin.txt", b"load_user(9) caf\xe9\n"),
        ];
        for (name, bytes) in files {
            let p = root.join(name);
            let _ = p.parent().map(std::fs::create_dir_all);
            std::fs::write(&p, bytes).expect("a file of the smoke");
        }
        // The list of files may have been read just before they were written.
        self.dispatch(keymap::Action::ReloadFromDisk, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let bg = cx.background_executor().clone();
            let mut failed = false;
            let mut check = |ok: bool, what: &str, got: String| {
                eprintln!("smoke-replacefiles: {} {what} ({got})", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            macro_rules! ws {
                ($f:expr) => {
                    this.update_in(cx, $f).expect("the window")
                };
            }
            macro_rules! until {
                ($f:expr) => {
                    for _ in 0..200 {
                        bg.timer(Duration::from_millis(50)).await;
                        if ws!($f) {
                            break;
                        }
                    }
                };
            }
            let read = |name: &str| std::fs::read(root.join(name)).unwrap_or_default();
            let as_before = |names: &[&str]| files.iter().filter(|(n, _)| names.contains(n)).all(|(n, b)| read(n) == *b);
            until!(|t, _, _| t.files.as_ref().is_some_and(|f| f.files.len() >= 5));
            ws!(|t, window, cx| {
                t.open_file(&t.root.join("a_open.py"), window, cx);
                t.dispatch(keymap::Action::ReplaceInFiles, window, cx);
                t.smoke_press("alt-x", window, cx);
                t.smoke_press("ctrl-a", window, cx);
                t.smoke_keys(r"load_user\((\d)\)", window, cx);
                t.smoke_press("tab", window, cx);
                t.smoke_keys("get_user(id=$1)", window, cx);
            });
            until!(|t, _, _| !t.find.unsearched.is_empty());
            let (rows, left) = ws!(|t, _, _| (t.smoke_replace_rows(), t.find.unsearched.clone()));
            check(
                rows.len() == 7 && rows.iter().all(|r| r.0) && rows[0].1 == "load_user(1)" && rows[0].2.as_deref() == Some("get_user(id=1)"),
                "each match with what it becomes",
                format!("{rows:?}"),
            );
            check(left == ["latin.txt (not UTF-8)"], "the file left out is named", format!("{left:?}"));
            ws!(|t, window, cx| {
                // The second match, then every match of c.py.
                t.smoke_press("down", window, cx);
                t.smoke_press("alt-e", window, cx);
                let c = t.smoke_find_hits().iter().position(|h| h.starts_with("c.py")).expect("a match in c.py");
                for _ in 1..c {
                    t.smoke_press("down", window, cx);
                }
                t.smoke_press("alt-shift-e", window, cx);
            });
            let ticks: Vec<bool> = ws!(|t, _, _| t.smoke_replace_rows()).iter().map(|r| r.0).collect();
            check(ticks.iter().filter(|t| !**t).count() == 3 && !ticks[1], "one match and one file unticked", format!("{ticks:?}"));
            if hold {
                return;
            }
            let _ = std::fs::write(root.join("d_changed.py"), "# new\nload_user(8)\n");
            ws!(|t, window, cx| {
                t.smoke_press("alt-a", window, cx);
                t.smoke_press("alt-a", window, cx);
            });
            until!(|t, _, _| t.can_undo_replace());
            let status = ws!(|t, _, _| t.status.clone());
            check(status.contains("Replaced 3 occurrences in 2 files") && status.contains("d_changed.py"), "what was done is told", status);
            check(read("a_open.py") == b"get_user(id=1)\nload_user(2)\nload_team(3)\n", "the open file", String::from_utf8_lossy(&read("a_open.py")).into_owned());
            check(read("дві теки/b.py") == b"x = get_user(id=4)\r\ny = get_user(id=5)\r\n", "the closed file keeps its line ends", String::new());
            check(as_before(&["c.py", "latin.txt"]) && read("d_changed.py") == b"# new\nload_user(8)\n", "the others are untouched", String::new());

            ws!(|t, window, cx| t.smoke_press("ctrl-z", window, cx));
            until!(|t, _, _| t.status.contains("undone"));
            let status = ws!(|t, _, _| t.status.clone());
            check(as_before(&["a_open.py", "дві теки/b.py", "c.py"]) && status.contains("2 files"), "one Ctrl+Z takes all back", status);

            // Again; one file is changed since: it stays and is named.
            ws!(|t, window, cx| {
                t.dispatch(keymap::Action::ReplaceInFiles, window, cx);
                t.schedule_search(cx);
            });
            until!(|t, _, _| !t.find.unsearched.is_empty());
            ws!(|t, window, cx| {
                t.smoke_press("alt-a", window, cx);
                t.smoke_press("alt-a", window, cx);
            });
            until!(|t, _, _| t.can_undo_replace());
            let _ = std::fs::write(root.join("c.py"), "mine\n");
            ws!(|t, window, cx| {
                t.status = String::new();
                t.dispatch(keymap::Action::UndoReplaceInFiles, window, cx);
            });
            until!(|t, _, _| t.status.contains("undone"));
            let status = ws!(|t, _, _| t.status.clone());
            check(as_before(&["a_open.py", "дві теки/b.py"]) && read("c.py") == b"mine\n" && status.contains("left alone: c.py"), "a file changed since stays", status);
            eprintln!("smoke-replacefiles: {}", if failed { "FAILED" } else { "passed" });
            if failed {
                std::process::exit(1);
            }
            ws!(|_, _, cx| cx.quit());
        })
        .detach();
    }
}
