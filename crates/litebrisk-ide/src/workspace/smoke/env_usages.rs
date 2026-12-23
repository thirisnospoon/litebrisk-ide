//! `LITEBRISK_IDE_SMOKE_ENVUSAGES=1` (on an empty scratch folder): usages of the variables of
//! `.env`. Find Usages and Ctrl+B in `.env`, the grey name nothing reads, and Rename in every
//! place. Prints `smoke-envusages:` lines; exits 1 on a failure.

use crate::workspace::Workspace;
use gpui::{Context, Window};
use keymap::Action;
use std::time::Duration;

fn check(ok: bool, what: &str, got: impl std::fmt::Debug) {
    if ok {
        eprintln!("smoke-envusages: ok {what}");
    } else {
        eprintln!("smoke-envusages: FAIL {what}: {got:?}");
        std::process::exit(1);
    }
}

const FILES: [(&str, &str); 4] = [
    (".env", "DB_URL=postgres://u:hunter2@h/db\nUNREAD=1\n"),
    ("app.py", "import os\n\nurl = os.environ[\"DB_URL\"]\nagain = os.getenv(\"DB_URL\", \"\")\n"),
    ("web.js", "const u = process.env.DB_URL;\n"),
    ("compose.yaml", "services:\n  web:\n    image: x\n    environment:\n      URL: ${DB_URL}\n"),
];

impl Workspace {
    pub(in crate::workspace) fn env_usages_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        for (name, text) in FILES {
            check(std::fs::write(root.join(name), text).is_ok(), name, ());
        }
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_ENVUSAGES").as_deref() == Ok("hold");
        cx.spawn_in(window, async move |this, cx| {
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            pause(1500).await;
            let _ = this.update_in(cx, |t, w, cx| t.open_file(&root.join(".env"), w, cx));
            pause(500).await;
            // The new files get into the project's list, and the open `.env` file is looked at again.
            let _ = this.update(cx, |t, cx| t.reindex_files(cx));
            let mut grey = Vec::new();
            for _ in 0..80 {
                pause(100).await;
                grey = this
                    .update(cx, |t, cx| t.active_editor().map(|e| e.read(cx).diagnostics.iter().map(|d| d.message.clone()).collect::<Vec<_>>()).unwrap_or_default())
                    .unwrap_or_default();
                // More of them only until the list of the new files is there.
                if grey.len() == 1 {
                    break;
                }
            }
            check(grey.len() == 1 && grey[0].contains("UNREAD"), "only the name nothing reads is grey", &grey);

            let caret = |t: &mut Workspace, cx: &mut Context<Workspace>| {
                if let Some(e) = t.active_editor().cloned() {
                    e.update(cx, |e, cx| e.go_to_line(0, cx));
                }
            };
            let _ = this.update_in(cx, |t, w, cx| {
                caret(t, cx);
                t.dispatch(Action::FindUsages, w, cx);
            });
            let mut found = Vec::new();
            for _ in 0..50 {
                pause(100).await;
                found = this.update(cx, |t, _| t.smoke_find_texts()).unwrap_or_default();
                if found.len() >= 5 {
                    break;
                }
            }
            let places = found.iter().filter(|(p, _)| ["app.py", "web.js", "compose.yaml", ".env"].iter().any(|n| p.ends_with(n))).count();
            check(places == 5, "usages in Python, JavaScript, compose and .env", &found);
            check(!found.iter().any(|(_, l)| l.contains("hunter2")), "the value stays hidden", &found);
            if hold {
                return;
            }
            let _ = this.update_in(cx, |t, w, cx| t.env_rename("DB_URL".into(), "DATABASE_URL".into(), false, w, cx));
            pause(2500).await;
            let _ = this.update_in(cx, |t, w, cx| t.dispatch(Action::SaveAll, w, cx));
            pause(500).await;
            let left: Vec<&str> = FILES
                .iter()
                .filter(|(n, _)| std::fs::read_to_string(root.join(n)).is_ok_and(|t| t.contains("DB_URL") || !t.contains("DATABASE_URL")))
                .map(|(n, _)| *n)
                .collect();
            check(left.is_empty(), "Rename changed every file", left);
            eprintln!("smoke-envusages: OK");
            let _ = this.update(cx, |_, cx| cx.quit());
        })
        .detach();
    }
}
