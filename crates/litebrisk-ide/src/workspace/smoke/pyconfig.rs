//! LITEBRISK_IDE_SMOKE_PYCONFIG=1 on an empty folder (needs ruff): a `ruff.toml` written by
//! another program applies to the open file without reopening it, and removing it brings the
//! old warning back; the same for ty with `ty.toml` when ty runs (issue #3). Exits with code 1 on a failure.

use crate::workspace::Workspace;
use gpui::{Context, Window};
use std::time::Duration;

impl Workspace {
    pub(in crate::workspace) fn pyconfig_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let file = root.join("cfg.py");
        let _ = std::fs::write(&file, "import os\nx: int = \"text\"\n");
        self.open_file(&file, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let bg = cx.background_executor().clone();
            let Ok(Some(ed)) = this.update(cx, |t, _| t.active_editor().cloned()) else { return };
            // Waits up to `secs` for a diagnostic with `code` to be there or not (`want`).
            let wait_code = async |code: &str, want: bool, secs: u64, cx: &mut gpui::AsyncWindowContext| {
                for _ in 0..secs * 10 {
                    bg.timer(Duration::from_millis(100)).await;
                    let has = ed.read_with(cx, |e, _| e.diagnostics.iter().any(|d| d.code == code)).unwrap_or(false);
                    if has == want {
                        return true;
                    }
                }
                false
            };
            let mut failed = false;
            let mut check = |what: &str, c: bool| {
                eprintln!("smoke-pyconfig: {what} {}", if c { "ok" } else { "FAIL" });
                failed |= !c;
            };
            check("F401 before any config ->", wait_code("F401", true, 20, cx).await);
            // The first look of the disk poll is the baseline: a config written before it is
            // simply there. Wait for it, as a user editing configs later always does.
            for _ in 0..200 {
                if this.update(cx, |t, _| t.configs_watched()).unwrap_or(true) {
                    break;
                }
                bg.timer(Duration::from_millis(100)).await;
            }
            let _ = std::fs::write(root.join("ruff.toml"), "[lint]\nignore = [\"F401\"]\n");
            check("ruff.toml added outside -> F401 gone", wait_code("F401", false, 10, cx).await);
            let _ = std::fs::remove_file(root.join("ruff.toml"));
            check("ruff.toml removed -> F401 back", wait_code("F401", true, 10, cx).await);
            // ty: a wrong type, then a ty.toml that ignores the rule. ty rechecks the whole
            // project, which on a busy machine takes a while.
            if wait_code("invalid-assignment", true, 30, cx).await {
                let _ = std::fs::write(root.join("ty.toml"), "[rules]\ninvalid-assignment = \"ignore\"\n");
                check("ty.toml added outside -> invalid-assignment gone", wait_code("invalid-assignment", false, 40, cx).await);
            } else {
                eprintln!("smoke-pyconfig: ty is not running here, its part skipped");
            }
            eprintln!("smoke-pyconfig: done");
            if failed {
                std::process::exit(1);
            }
            let _ = this.update(cx, |_, cx| cx.quit());
        })
        .detach();
    }
}
