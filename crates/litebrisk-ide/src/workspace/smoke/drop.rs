//! LITEBRISK_IDE_SMOKE_DROP=1 on an empty folder: files dragged in from the file manager
//! (issue #4). A drop over the editor area, sent as the system sends it (enter, move, drop),
//! asks to copy into the project root; a drop on a folder with a name that is already there
//! offers Replace and Skip, and each does what it says. `=hold` stops with that question open.

use crate::workspace::{PopupKind, Target, Workspace};
use gpui::{Context, ExternalPaths, FileDropEvent, PlatformInput, Window, point, px};
use std::time::Duration;

impl Workspace {
    pub(in crate::workspace) fn drop_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let outside = std::env::temp_dir().join(format!("litebrisk-drop-{}", std::process::id()));
        let _ = std::fs::create_dir_all(outside.join("conf"));
        let _ = std::fs::write(outside.join("ruff.toml"), "line-length = 100\n");
        let _ = std::fs::write(outside.join("conf/app.ini"), "[app]\n");
        let _ = std::fs::create_dir_all(root.join("src"));
        let _ = std::fs::write(root.join("src/ruff.toml"), "old\n");
        self.reload_tree_near(&root);
        let ok = |c: bool| if c { "ok" } else { "FAIL" };
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_DROP").as_deref() == Ok("hold");
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let bg = cx.background_executor().clone();
            let settle = async || bg.timer(Duration::from_millis(400)).await;
            settle().await;
            let paths = vec![outside.join("ruff.toml"), outside.join("conf")];
            // The way Windows sends it: over the middle of the window, then dropped.
            let _ = cx.update(|window, cx| {
                let size = window.viewport_size();
                let at = point(size.width * 0.6, size.height * 0.5);
                let paths = ExternalPaths::new(paths.clone());
                window.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Entered { position: at, paths }), cx);
                window.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Pending { position: at + point(px(4.), px(4.)) }), cx);
                window.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Submit { position: at + point(px(4.), px(4.)) }), cx);
            });
            settle().await;
            let asked = this
                .update(cx, |t, _| {
                    t.popup.as_ref().is_some_and(|p| p.kind == PopupKind::Import && p.items.iter().any(|i| matches!(i.target, Target::Import(false))))
                })
                .unwrap_or(false);
            eprintln!("smoke-drop: drop over the editor asks to copy into the root -> {}", ok(asked));
            failed |= !asked;
            let _ = this.update_in(cx, |t, window, cx| {
                t.popup = None;
                t.run_import(false, window, cx)
            });
            settle().await;
            let copied = root.join("ruff.toml").is_file() && root.join("conf/app.ini").is_file();
            eprintln!("smoke-drop: copied into the root -> {}", ok(copied));
            failed |= !copied;

            // On the src folder, where ruff.toml exists: Replace and Skip are offered.
            let _ = this.update(cx, |t, cx| t.drop_files(&paths, root.join("src"), cx));
            if hold {
                return;
            }
            let offers = this
                .update(cx, |t, _| {
                    let has = |replace: bool| t.popup.as_ref().is_some_and(|p| p.items.iter().any(|i| matches!(i.target, Target::Import(r) if r == replace)));
                    has(true) && has(false)
                })
                .unwrap_or(false);
            eprintln!("smoke-drop: an existing name offers Replace and Skip -> {}", ok(offers));
            failed |= !offers;
            let _ = this.update_in(cx, |t, window, cx| {
                t.popup = None;
                t.run_import(false, window, cx)
            });
            settle().await;
            let kept = std::fs::read_to_string(root.join("src/ruff.toml")).is_ok_and(|s| s == "old\n") && root.join("src/conf/app.ini").is_file();
            eprintln!("smoke-drop: Skip keeps the old file, copies the rest -> {}", ok(kept));
            failed |= !kept;
            let _ = this.update(cx, |t, cx| t.drop_files(&paths, root.join("src"), cx));
            let _ = this.update_in(cx, |t, window, cx| {
                t.popup = None;
                t.run_import(true, window, cx)
            });
            settle().await;
            let replaced = std::fs::read_to_string(root.join("src/ruff.toml")).is_ok_and(|s| s.starts_with("line-length"));
            eprintln!("smoke-drop: Replace overwrites it -> {}", ok(replaced));
            failed |= !replaced;
            let shown = this.update(cx, |t, _| t.tree.find(&root.join("src").join("conf")).is_some()).unwrap_or(false);
            eprintln!("smoke-drop: the tree shows what came in -> {}", ok(shown));
            failed |= !shown;
            let _ = std::fs::remove_dir_all(&outside);
            eprintln!("smoke-drop: done");
            if failed {
                std::process::exit(1);
            }
            let _ = this.update(cx, |_, cx| cx.quit());
        })
        .detach();
    }
}
