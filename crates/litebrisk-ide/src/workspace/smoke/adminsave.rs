//! LITEBRISK_IDE_SMOKE_ADMINSAVE=1 on an empty folder: a file this user may not write (its access
//! list or mode refuses), typed into and saved: the banner with Save as Administrator, the
//! second process (with this process's own rights: a smoke asks nobody) refused by the system
//! too, the text kept; then, the rights given back, the same button saves it. A file changed
//! meanwhile is not overwritten. Exits with 1 on a failure. `=hold` stays at the banner.

use crate::workspace::Workspace;
use gpui::{Context, Window};
use std::path::Path;
use std::time::Duration;

/// Takes the right to write `p` away, or gives it back.
fn deny(p: &Path, on: bool) {
    #[cfg(windows)]
    {
        let user = std::env::var("USERNAME").unwrap_or_default();
        // In the folder too: a save puts a new file in the place of the old one.
        for (p, rights) in [(p, "(WD,AD,DE)"), (p.parent().expect("a folder"), "(WD,AD,DC)")] {
            let args = if on { vec!["/deny".to_string(), format!("{user}:{rights}")] } else { vec!["/remove:d".to_string(), user.clone()] };
            let out = platform::process::command("icacls").arg(p).args(args).output();
            assert!(out.is_ok_and(|o| o.status.success()), "icacls");
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Not the owner's bits only: a file nobody may write counts as marked read-only.
        let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(if on { 0o464 } else { 0o644 }));
        let _ = std::fs::set_permissions(p.parent().expect("a folder"), std::fs::Permissions::from_mode(if on { 0o555 } else { 0o755 }));
    }
}

impl Workspace {
    pub(in crate::workspace) fn adminsave_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_ADMINSAVE").is_ok_and(|v| v == "hold");
        let dir = self.root.join("системні files");
        let _ = std::fs::create_dir_all(&dir);
        let file = platform::fs::canonicalize(&dir).join("hosts");
        let _ = std::fs::write(&file, "127.0.0.1 localhost\n");
        deny(&file, true);
        self.open_file(&file, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let bg = cx.background_executor().clone();
            let mut failed = false;
            let mut check = |ok: bool, what: &str, got: String| {
                eprintln!("smoke-adminsave: {} {what} ({got})", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            macro_rules! ws {
                ($f:expr) => {
                    this.update_in(cx, $f).expect("the window")
                };
            }
            macro_rules! press {
                () => {
                    ws!(|t, _, cx| {
                        let ed = t.active_editor().expect("an editor").clone();
                        t.status = String::new();
                        t.save_as_administrator(ed, cx);
                    });
                    for _ in 0..200 {
                        bg.timer(Duration::from_millis(50)).await;
                        if !ws!(|t, _, _| t.status.starts_with("Waiting")) {
                            break;
                        }
                    }
                };
            }
            let read = || std::fs::read_to_string(&file).unwrap_or_default();
            ws!(|t, window, cx| {
                t.dispatch(keymap::Action::MoveDocEnd, window, cx);
                t.smoke_type("10.0.0.1 db", window, cx);
                t.smoke_press("enter", window, cx);
                t.save_all(cx);
            });
            let denied = ws!(|t, _, cx| t.active_editor().expect("an editor").read(cx).denied_save().is_some());
            check(denied && read() == "127.0.0.1 localhost\n", "the refused save offers Save as Administrator", ws!(|t, _, _| t.status.clone()));
            if hold {
                return;
            }
            press!();
            let (status, dirty) = ws!(|t, _, cx| (t.status.clone(), t.active_editor().expect("an editor").read(cx).buffer.is_dirty()));
            check(status.contains("cannot be written even") && dirty && read() == "127.0.0.1 localhost\n", "refused again, the text stays", status);
            deny(&file, false);
            press!();
            let (status, dirty) = ws!(|t, _, cx| (t.status.clone(), t.active_editor().expect("an editor").read(cx).buffer.is_dirty()));
            check(!dirty && read() == "127.0.0.1 localhost\n10.0.0.1 db\n", "with the rights the second process saves it", status);
            let left: Vec<_> = std::fs::read_dir(platform::elevate::scratch_dir()).into_iter().flatten().flatten().map(|e| e.file_name()).collect();
            check(left.is_empty(), "no temporary file stays", format!("{left:?}"));

            // Changed by somebody else between the banner and the button.
            deny(&file, true);
            ws!(|t, window, cx| {
                t.smoke_type("mine", window, cx);
                t.save_all(cx);
            });
            deny(&file, false);
            let _ = std::fs::write(&file, "theirs\n");
            press!();
            let status = ws!(|t, _, _| t.status.clone());
            check(read() == "theirs\n" && status.contains("changed on disk"), "a file changed meanwhile is not overwritten", status);
            ws!(|t, _, cx| t.active_editor().expect("an editor").clone().update(cx, |e, cx| e.discard_unsaved(cx)));
            eprintln!("smoke-adminsave: {}", if failed { "FAILED" } else { "passed" });
            if failed {
                std::process::exit(1);
            }
            ws!(|_, _, cx| cx.quit());
        })
        .detach();
    }
}
