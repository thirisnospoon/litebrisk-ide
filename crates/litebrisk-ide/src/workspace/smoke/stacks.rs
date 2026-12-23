//! `LITEBRISK_IDE_SMOKE_STACKS=1|hold|menu` (empty folder): Show Threads on a program with a
//! thread stuck in a lock, for each Python on the machine: the stacks of its threads, the
//! user's first, whether they moved, a link into the code, Look Again; a program that has
//! ended. Exits with code 1 on a failed check.

use crate::workspace::Workspace;
use gpui::{Context, Window};
use keymap::Action;
use run::RunConfig;
use std::path::PathBuf;
use std::time::Duration;

const PROGRAM: &str = "import threading, time\n\n\ndef total(lock):\n    lock.acquire()\n\n\nlock = threading.Lock()\nlock.acquire()\n\
threading.Thread(target=total, args=(lock,), name='adds up ї').start()\nprint('up', flush=True)\nwhile True:\n    sum(range(1000))\n    time.sleep(0.01)\n";

impl Workspace {
    pub(in crate::workspace) fn stacks_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = std::env::var("LITEBRISK_IDE_SMOKE_STACKS").unwrap_or_default();
        let _ = std::fs::write(self.root.join("app.py"), PROGRAM);
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-stacks: {}{what}", if ok { "ok " } else { "FAIL " });
                failed |= !ok;
            };
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            let mut pythons: Vec<(String, PathBuf)> = Vec::new();
            for _ in 0..200 {
                let all = this.update(cx, |t, cx| t.env.read(cx).all.clone()).ok().flatten();
                if let Some(all) = all {
                    for i in all {
                        let version = i.short_version();
                        if !pythons.iter().any(|p| p.0 == version) {
                            pythons.push((version, i.path));
                        }
                    }
                    break;
                }
                pause(100).await;
            }
            check(!pythons.is_empty(), &format!("Pythons: {:?}", pythons.iter().map(|p| &p.0).collect::<Vec<_>>()));
            let text = |t: &Workspace, cx: &gpui::App| {
                let p = t.runs.panel.as_ref().map(|p| p.read(cx));
                p.and_then(|p| p.text_of(p.active_id()?)).unwrap_or_default()
            };
            let wait = async |cx: &mut gpui::AsyncWindowContext, want: &str| {
                for _ in 0..100 {
                    if this.update(cx, |t, cx| text(t, cx).contains(want)).unwrap_or(false) {
                        return true;
                    }
                    pause(100).await;
                }
                false
            };
            for (version, python) in pythons {
                let _ = this.update_in(cx, |t, window, cx| {
                    let cfg = RunConfig { name: format!("app {version}"), target: "app.py".into(), interpreter: Some(python.display().to_string()), ..Default::default() };
                    t.run_config(cfg, window, cx);
                });
                check(wait(cx, "up").await, &format!("{version}: the program runs"));
                let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::ShowThreads, window, cx));
                check(wait(cx, "in total").await, &format!("{version}: the stuck thread is shown"));
                let found = this.update(cx, |t, cx| text(t, cx)).unwrap_or_default();
                check(found.contains("a second later") && found.contains(&format!("app {version}")), &format!("{version}: looked at twice"));
                check(found.contains("app.py\", line 5, in total"), &format!("{version}: its line"));
                if mode == "hold" {
                    return;
                }
                if mode == "menu" {
                    let _ = this.update(cx, |t, cx| t.open_run_more_menu(gpui::point(gpui::px(60.), gpui::px(300.)), cx));
                    return;
                }
                let link = this.update(cx, |t, cx| t.runs.panel.as_ref().and_then(|p| p.read(cx).first_link())).ok().flatten();
                check(link.as_ref().is_some_and(|l| l.0.ends_with("app.py")), &format!("{version}: the first link is the user's file: {link:?}"));
                // Look Again, from the Threads tab, once the program was stopped.
                let _ = this.update_in(cx, |t, window, cx| {
                    if let Some(p) = &t.runs.panel {
                        p.update(cx, |p, _| p.stop_named(&format!("app {version}")));
                    }
                    t.status.clear();
                    t.dispatch(Action::ShowThreads, window, cx);
                });
                for _ in 0..200 {
                    pause(100).await;
                    if this.update(cx, |t, _| !t.stacks.looking).unwrap_or(true) {
                        break;
                    }
                }
                let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::ShowThreads, window, cx));
                let status = this.update(cx, |t, _| t.status.clone()).unwrap_or_default();
                check(status.contains("no program is running"), &format!("{version}: a stopped program: {status}"));
            }
            eprintln!("smoke-stacks: {}", if failed { "FAILED" } else { "OK" });
            if failed {
                let _ = this.update(cx, |t, cx| eprintln!("{}\n{}", t.status, text(t, cx)));
                std::process::exit(1);
            }
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }
}
