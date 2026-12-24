//! LITEBRISK_IDE_SMOKE_LIGHTEDIT=1, started on a file (not a folder) that lies in a project of
//! its own: the light window with that file and no tree, no index, no interpreters, no language
//! server, no Git; typing and saving; actions about a project refuse with a word why; a second
//! file handed over; nothing but the file changed in its folder. Exits with 1 on a failure.
//! `=hold` stays open.

use crate::workspace::Workspace;
use gpui::{Context, Window};
use keymap::Action;
use std::collections::BTreeSet;
use std::time::Duration;

impl Workspace {
    pub(in crate::workspace) fn lightedit_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_LIGHTEDIT").is_ok_and(|v| v == "hold");
        let started = self.started;
        cx.spawn_in(window, async move |this, cx| {
            let bg = cx.background_executor().clone();
            let mut failed = false;
            let mut check = |ok: bool, what: &str, got: String| {
                eprintln!("smoke-lightedit: {} {what} ({got})", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            macro_rules! ws {
                ($f:expr) => {
                    this.update_in(cx, $f).expect("the window")
                };
            }
            let file = ws!(|t, _, cx| t.active_path(cx).map(|p| p.to_path_buf())).expect("start this smoke on a file");
            let dir = file.parent().expect("its folder").to_path_buf();
            let listing = || -> BTreeSet<String> { std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect() };
            let before = listing();
            eprintln!("smoke-lightedit: the file is open after {:?}", started.elapsed());
            if hold {
                return;
            }
            bg.timer(Duration::from_secs(3)).await;
            let (light, left, files, all, ty, git) = ws!(|t, _, cx| {
                let ty = matches!(t.lsp.state, crate::workspace::lsp_ui::TyState::Unknown);
                (t.light, t.left.is_some(), t.files.as_ref().map(|f| f.files.len()), t.env.read(cx).all.is_some(), ty, t.git(cx).is_some())
            });
            check(light && !left && files.unwrap_or(0) == 0, "an editor without a project", format!("files {files:?}"));
            check(!all && ty && !git, "no interpreters, no language server, no Git", format!("{all} {ty} {git}"));
            ws!(|t, window, cx| {
                t.smoke_type("привіт ", window, cx);
                t.dispatch(Action::SaveAll, window, cx);
            });
            check(std::fs::read_to_string(&file).is_ok_and(|t| t.starts_with("привіт ")), "typed and saved", file.display().to_string());
            for a in [Action::Run, Action::ToggleProjectWindow, Action::GotoFile] {
                ws!(|t, window, cx| {
                    t.status = String::new();
                    t.dispatch(a, window, cx);
                });
                let (status, open) = ws!(|t, _, _| (t.status.clone(), t.left.is_some() || t.popup.is_some() || t.bottom.is_some()));
                check(status.contains("needs a project") && !open, "refused with a word", status);
            }
            let other = dir.join("другий файл.txt");
            let _ = std::fs::write(&other, "b\n");
            ws!(|t, window, cx| t.open_handed(&other, window, cx));
            check(ws!(|t, _, _| t.tabs.len()) == 2, "a second file is a tab", String::new());
            let _ = std::fs::remove_file(&other);
            let after = listing();
            check(after == before, "nothing is written beside the file", format!("{after:?}"));
            let recent = crate::workspace::project_ui::recent_projects();
            check(recent.is_empty(), "no recent project comes of it", format!("{recent:?}"));
            eprintln!("smoke-lightedit: {}", if failed { "FAILED" } else { "passed" });
            if failed {
                std::process::exit(1);
            }
            ws!(|_, _, cx| cx.quit());
        })
        .detach();
    }
}
