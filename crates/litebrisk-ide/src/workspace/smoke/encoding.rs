//! LITEBRISK_IDE_SMOKE_ENCODING=1 on an empty folder: files in KOI8-R, Shift_JIS and the
//! system's own encoding: the banner over those read wrongly, the dialog with the likely
//! encodings first, Reload, typing and saving in the encoding, Convert to UTF-8 and one that
//! lacks a character, the choice kept for the next opening, a file changed under the dialog.
//! Exits with 1 on a failure. `=hold` stays open with the dialog.

use crate::workspace::Workspace;
use gpui::{Context, Window};
use std::path::PathBuf;
use std::time::Duration;
use text::encoding::encoding_rs::{Encoding, EUC_KR, KOI8_R, SHIFT_JIS, UTF_8};

const RU: &str = "# Настройки программы\nname = \"Привет, мир\"  # комментарий к строке\n";
const JA: &str = "これは日本語のテキストです。設定ファイルを開いてください。\n";

impl Workspace {
    pub(in crate::workspace) fn encoding_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_ENCODING").is_ok_and(|v| v == "hold");
        let dir = self.root.join("тексти файлів");
        let put = |name: &str, text: &str, e: &'static Encoding| -> PathBuf {
            let p = dir.join(name);
            let _ = std::fs::create_dir_all(&dir);
            std::fs::write(&p, e.encode(text).0).expect("a file of the smoke");
            p
        };
        let (koi, sjis, utf, plain) = (put("koi.txt", RU, KOI8_R), put("japan.txt", JA, SHIFT_JIS), put("utf.txt", RU, UTF_8), put("ascii.txt", "x = 1\n", UTF_8));
        cx.spawn_in(window, async move |this, cx| {
            let bg = cx.background_executor().clone();
            let mut failed = false;
            let mut check = |ok: bool, what: &str, got: String| {
                eprintln!("smoke-encoding: {} {what} ({got})", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            macro_rules! ws {
                ($f:expr) => {
                    this.update_in(cx, $f).expect("the window")
                };
            }
            macro_rules! state {
                () => {
                    ws!(|t, _, cx| {
                        let e = t.active_editor().expect("an editor").read(cx);
                        (e.buffer.text(), e.encoding_label(), e.better_encoding_for_smoke())
                    })
                };
            }
            macro_rules! dialog {
                () => {
                    ws!(|t, window, cx| t.dispatch(keymap::Action::FileEncoding, window, cx));
                    for _ in 0..50 {
                        bg.timer(Duration::from_millis(50)).await;
                        if !ws!(|t, _, _| t.encoding_rows()).is_empty() {
                            break;
                        }
                    }
                };
            }
            ws!(|t, window, cx| t.open_file(&utf, window, cx));
            check(state!().2.is_none() && state!().1 == "UTF-8", "a UTF-8 file has no banner", format!("{:?}", state!()));

            ws!(|t, window, cx| t.open_file(&koi, window, cx));
            let s = state!();
            check(s.2 == Some("KOI8-R") && s.0 != RU, "a KOI8-R file is noticed", format!("read as {}, suggests {:?}", s.1, s.2));
            dialog!();
            let rows = ws!(|t, _, _| t.encoding_rows());
            check(
                rows.first().is_some_and(|r| r.0 == "KOI8-R" && r.1 && r.2 == "# Настройки программы") && rows.len() > 20,
                "the dialog has the right one first, with its text",
                format!("{} rows, first {:?}", rows.len(), rows.first()),
            );
            if hold {
                return;
            }
            ws!(|t, window, cx| t.smoke_press("enter", window, cx));
            let s = state!();
            check(s.0 == RU && s.1 == "KOI8-R" && s.2.is_none(), "Reload reads it right", format!("{s:?}"));
            ws!(|t, window, cx| {
                t.dispatch(keymap::Action::Undo, window, cx);
            });
            check(state!().0 == RU, "Undo does not bring the wrong reading back", state!().0);
            ws!(|t, window, cx| {
                t.dispatch(keymap::Action::MoveDocStart, window, cx);
                t.smoke_type("Ещё ", window, cx);
                t.save_all(cx);
            });
            let want = format!("Ещё {RU}");
            check(std::fs::read(&koi).ok() == Some(KOI8_R.encode(&want).0.into_owned()), "saved in KOI8-R", String::new());
            ws!(|t, window, cx| {
                let i = t.active.expect("a tab");
                t.close_tab(i, window, cx);
                t.open_file(&koi, window, cx);
            });
            check(state!().0 == want && state!().1 == "KOI8-R", "opened again it is read right", format!("{:?}", state!().1));

            // A character the encoding lacks: refused, nothing written.
            dialog!();
            ws!(|t, window, cx| {
                t.encoding_pick_named("windows-1252", cx);
                t.encoding_apply(true, window, cx);
            });
            let error = ws!(|t, _, _| t.encoding_error()).unwrap_or_default();
            check(error.contains("windows-1252") && std::fs::read(&koi).ok() == Some(KOI8_R.encode(&want).0.into_owned()), "Convert refuses what it cannot write", error);
            ws!(|t, window, cx| {
                t.encoding_pick_named("UTF-8", cx);
                t.encoding_apply(true, window, cx);
            });
            check(std::fs::read_to_string(&koi).ok().as_deref() == Some(want.as_str()) && state!().1 == "UTF-8", "Convert to UTF-8", state!().1);
            let kept = std::fs::read_to_string(db::config_dir().join("encodings.json")).unwrap_or_default();
            check(!kept.contains("koi.txt"), "no choice is kept for a file that needs none", kept);

            ws!(|t, window, cx| t.open_file(&sjis, window, cx));
            check(state!().2 == Some("Shift_JIS"), "a Shift_JIS file is noticed", format!("read as {}, suggests {:?}", state!().1, state!().2));
            dialog!();
            // The file is written by another program while the dialog is open: read as it is now.
            let _ = std::fs::write(&sjis, SHIFT_JIS.encode(&JA.repeat(2)).0);
            ws!(|t, window, cx| t.smoke_press("enter", window, cx));
            check(state!().0 == JA.repeat(2), "changed under the dialog, the new contents are read", state!().1);

            ws!(|t, window, cx| t.open_file(&plain, window, cx));
            check(state!().2.is_none(), "an ASCII file has no banner", state!().1);
            dialog!();
            ws!(|t, window, cx| {
                t.encoding_pick_named(EUC_KR.name(), cx);
                t.encoding_apply(false, window, cx);
                t.dispatch(keymap::Action::MoveDocStart, window, cx);
                t.smoke_type("한", window, cx);
                t.save_all(cx);
            });
            check(std::fs::read(&plain).ok() == Some(EUC_KR.encode("한x = 1\n").0.into_owned()), "what is typed into it goes to the chosen encoding", state!().1);
            eprintln!("smoke-encoding: {}", if failed { "FAILED" } else { "passed" });
            if failed {
                std::process::exit(1);
            }
            ws!(|_, _, cx| cx.quit());
        })
        .detach();
    }
}
