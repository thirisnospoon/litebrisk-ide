//! LITEBRISK_IDE_SMOKE_UNTITLED, three starts on one folder with one settings folder:
//! `=write` makes untitled files (one stays empty, one is closed with text, one is saved under
//! a Cyrillic name with a space), closes as the window does, without a question; `=crash` finds
//! the one left, types more and ends the process at once, as a crash would, after the copy for
//! crashes had its time; `=after` finds that text again. Exits with 1 on a failure.

use crate::workspace::notes_ui::is_note;
use crate::workspace::Workspace;
use gpui::{Context, Window};
use keymap::Action;
use std::time::Duration;

const FIRST: &str = "Список справ: молоко, хліб";
const MORE: &str = "; і ще рядок";

impl Workspace {
    pub(in crate::workspace) fn untitled_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let stage = std::env::var("LITEBRISK_IDE_SMOKE_UNTITLED").unwrap_or_default();
        cx.spawn_in(window, async move |this, cx| {
            let bg = cx.background_executor().clone();
            let mut failed = false;
            let mut check = |ok: bool, what: &str, got: String| {
                eprintln!("smoke-untitled: {} {what} ({got})", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            macro_rules! ws {
                ($f:expr) => {
                    this.update_in(cx, $f).expect("the window")
                };
            }
            // The notes and the crash copies are read in the background.
            bg.timer(Duration::from_millis(1500)).await;
            let notes = |t: &Workspace, cx: &gpui::App| -> Vec<(String, String)> {
                let open = t.editors().filter(|e| e.read(cx).path.as_deref().is_some_and(is_note));
                open.map(|e| (e.read(cx).title(), e.read(cx).buffer.text())).collect()
            };
            match stage.as_str() {
                "write" => {
                    ws!(|t, window, cx| {
                        t.dispatch(Action::NewUntitled, window, cx);
                        t.smoke_type(FIRST, window, cx);
                        t.dispatch(Action::NewUntitled, window, cx);
                        t.smoke_type("закрито", window, cx);
                    });
                    let open = ws!(|t, _, cx| notes(t, cx));
                    check(open.len() == 2 && open[0] == ("Untitled 1".into(), FIRST.into()), "two untitled files", format!("{open:?}"));
                    ws!(|t, window, cx| t.close_tab(t.active.expect("a tab"), window, cx));
                    let status = ws!(|t, _, _| t.status.clone());
                    let kept = crate::workspace::scratch_ui::scratch_dir().join("Untitled 2.txt");
                    check(std::fs::read_to_string(&kept).is_ok_and(|t| t == "закрито"), "closed with text, it is a scratch file", status);
                    let to = ws!(|t, window, cx| {
                        t.dispatch(Action::NewUntitled, window, cx);
                        t.smoke_type("x = 1", window, cx);
                        let to = t.root.join("мої нотатки.py");
                        let ed = t.active_editor().expect("an editor").clone();
                        t.save_as_to(&ed, &to, window, cx);
                        to
                    });
                    let (python, open) = ws!(|t, _, cx| (t.active_editor().is_some_and(|e| e.read(cx).is_python()), notes(t, cx).len()));
                    check(python && open == 1 && std::fs::read_to_string(&to).is_ok_and(|t| t == "x = 1"), "saved under a name", to.display().to_string());
                    // A place that cannot be written: the note and its text stay.
                    ws!(|t, window, cx| {
                        t.dispatch(Action::NewUntitled, window, cx);
                        t.smoke_type("не загубити", window, cx);
                        let ed = t.active_editor().expect("an editor").clone();
                        t.save_as_to(&ed, &t.root.join("no such folder").join("a.txt"), window, cx);
                    });
                    let open = ws!(|t, _, cx| notes(t, cx));
                    check(open.last().is_some_and(|n| n.1 == "не загубити"), "a save that fails loses nothing", format!("{open:?}"));
                    ws!(|t, window, cx| {
                        t.close_tab(t.active.expect("a tab"), window, cx);
                        t.dispatch(Action::NewUntitled, window, cx);
                    });
                    let closes = ws!(|t, _, cx| t.save_all_for_quit(cx));
                    check(closes, "the window closes without a question", String::new());
                }
                "crash" => {
                    let open = ws!(|t, _, cx| notes(t, cx));
                    check(open == [("Untitled 1".into(), FIRST.into())], "the note is back, the empty one gone", format!("{open:?}"));
                    ws!(|t, window, cx| {
                        let ed = t.editors().find(|e| e.read(cx).title() == "Untitled 1").expect("the note").clone();
                        let p = ed.read(cx).path.clone().expect("its file");
                        t.open_file(&p, window, cx);
                        t.dispatch(Action::MoveDocEnd, window, cx);
                        t.smoke_type(MORE, window, cx);
                    });
                    bg.timer(Duration::from_secs(4)).await;
                    if !failed {
                        eprintln!("smoke-untitled: passed");
                    }
                    // No saving, no farewell.
                    std::process::exit(i32::from(failed));
                }
                "after" => {
                    let open = ws!(|t, _, cx| notes(t, cx));
                    check(open == [("Untitled 1".into(), format!("{FIRST}{MORE}"))], "what a crash cut off is back", format!("{open:?}"));
                }
                other => check(false, "an unknown stage", other.into()),
            }
            eprintln!("smoke-untitled: {}", if failed { "FAILED" } else { "passed" });
            if failed {
                std::process::exit(1);
            }
            ws!(|_, _, cx| cx.quit());
        })
        .detach();
    }
}
