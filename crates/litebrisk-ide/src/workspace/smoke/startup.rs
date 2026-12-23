//! `LITEBRISK_IDE_SMOKE_STARTUP=1|ask|line|settings` (empty folder): startup tasks that came
//! with the project ask first, then start without a window, one with a Before launch step, and
//! again at the next opening; a missing configuration is named; Stop; a restart of the IDE's
//! own goes on only with what ran; nothing in a restricted project. Exits with code 1 on a
//! failed check.

use crate::workspace::Workspace;
use gpui::{Context, Window};
use run::{RunConfig, RunFile};
use std::time::Duration;

impl Workspace {
    fn startup_reopen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.startup = Default::default();
        self.startup_tasks(window, cx);
    }

    pub(in crate::workspace) fn startup_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = std::env::var("LITEBRISK_IDE_SMOKE_STARTUP").unwrap_or_default();
        let root = self.root.clone();
        let _ = std::fs::write(root.join("server.py"), "import time\nprint('up', flush=True)\ntime.sleep(120)\n");
        let _ = std::fs::write(root.join("prep.py"), "import time\ntime.sleep(0.3)\n");
        let c = |name: &str, target: &str| RunConfig { name: name.into(), target: target.into(), ..Default::default() };
        let worker = RunConfig { before_run: "prep".into(), ..c("worker ї", "server.py") };
        let file = RunFile { configurations: vec![c("server", "server.py"), worker, c("prep", "prep.py")], ..Default::default() };
        if let Err(e) = run::save(&root, &file) {
            eprintln!("smoke-startup: FAIL the configurations were not saved: {e}");
            std::process::exit(1);
        }
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-startup: {}{what}", if ok { "ok " } else { "FAIL " });
                failed |= !ok;
            };
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            let shared = root.join(project::FOLDER).join("startup.json");
            let _ = std::fs::create_dir_all(root.join(project::FOLDER));
            let _ = std::fs::write(&shared, r#"{"configurations": ["server", "worker ї", "gone"]}"#);
            let running = |t: &Workspace, cx: &gpui::App| {
                let tabs = t.runs.panel.as_ref().map(|p| p.read(cx).run_tabs()).unwrap_or_default();
                tabs.into_iter().filter(|t| t.1).map(|t| t.0).collect::<Vec<_>>().join(" ")
            };
            // Until the interpreters are known nothing Python starts.
            for _ in 0..200 {
                if this.update(cx, |t, cx| t.env.read(cx).all.is_some()).unwrap_or(false) {
                    break;
                }
                pause(100).await;
            }
            let _ = this.update_in(cx, |t, window, cx| t.startup_reopen(window, cx));
            pause(1200).await;
            let (ask, up) = this.update(cx, |t, cx| (t.startup_state().0, running(t, cx))).unwrap_or_default();
            check(ask == ["server", "worker ї", "gone"] && up.is_empty(), &format!("a list from the project asks first: {ask:?} {up:?}"));
            if mode == "ask" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| t.startup_press("start", window, cx));
            let both = "server worker ї";
            let wait = async |cx: &mut gpui::AsyncWindowContext, want: &str| {
                for _ in 0..100 {
                    if this.update(cx, |t, cx| running(t, cx) == want).unwrap_or(false) {
                        return true;
                    }
                    pause(100).await;
                }
                false
            };
            check(wait(cx, both).await, "both start, one after its Before launch step");
            let (state, bottom) = this.update(cx, |t, _| (t.startup_state(), t.bottom)).unwrap_or_default();
            check(state.1 == ["server", "worker ї"] && state.2 == ["gone"] && state.3, &format!("the line names them and what is missing: {state:?}"));
            check(bottom.is_none(), "no window opens");
            if mode == "line" {
                return;
            }
            if mode == "settings" {
                let _ = this.update_in(cx, |t, window, _| t.open_settings_page("tools.startup", window));
                return;
            }

            // The IDE restarts itself: the one stopped before does not come back.
            let _ = this.update_in(cx, |t, _, cx| {
                if let Some(p) = &t.runs.panel {
                    p.update(cx, |p, _| p.stop_named("worker ї"));
                }
            });
            check(wait(cx, "server").await, "one is stopped");
            let _ = this.update_in(cx, |t, _, cx| {
                t.startup_before_restart(cx);
                if let Some(p) = &t.runs.panel {
                    p.update(cx, |p, _| p.stop_named("server"));
                }
            });
            check(wait(cx, "").await, "all are stopped");
            let _ = this.update_in(cx, |t, window, cx| t.startup_reopen(window, cx));
            check(wait(cx, "server").await, "after a restart the running one goes on");
            pause(800).await;
            check(this.update(cx, |t, cx| running(t, cx) == "server").unwrap_or(false), "and only that one");

            let _ = this.update_in(cx, |t, window, cx| t.startup_press("stop", window, cx));
            check(wait(cx, "").await, "Stop ends it");
            platform::trust::set_restricted(true);
            let _ = this.update_in(cx, |t, window, cx| t.startup_reopen(window, cx));
            pause(800).await;
            check(this.update(cx, |t, cx| running(t, cx).is_empty() && !t.startup.busy()).unwrap_or(false), "nothing in a restricted project");
            platform::trust::set_restricted(false);
            let _ = this.update_in(cx, |t, window, cx| t.startup_tasks(window, cx));
            check(wait(cx, both).await, "once trusted they start, without a question");
            let _ = this.update_in(cx, |t, window, cx| t.startup_press("stop", window, cx));
            check(wait(cx, "").await, "Stop ends both");

            eprintln!("smoke-startup: {}", if failed { "FAILED" } else { "OK" });
            if failed {
                std::process::exit(1);
            }
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }
}
