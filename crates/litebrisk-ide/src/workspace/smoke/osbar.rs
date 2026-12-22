//! `LITEBRISK_IDE_SMOKE_OSBAR=1` on an empty folder: the taskbar button and the project colors.
//! Runs unittest files that pass, fail and are stopped, and a script of eleven seconds, also in
//! the debugger, as if
//! another window was active, and checks what the button was told and that the shell took it;
//! writes and deletes a jump list; picks, resets and reads back the color of the badge.
//! `=badge` and `=popup` stop with the badge's menu or the Projects popup open. Exits with
//! code 1 on a failed check.
//!
//! The process has a taskbar button of its own (see `main`), so the lists of a copy in use are
//! not touched. What the button looks like only a person can see.

use super::win_input::right_click;
use crate::project_color::{self, Picked, COLORS};
use crate::workspace::debug::State;
use crate::workspace::project_ui::{recent_projects, remember_project, same_path};
use crate::workspace::taskbar_ui::publish_recent;
use crate::workspace::{PopupKind, Workspace};
use gpui::{AsyncWindowContext, Context, WeakEntity, Window};
use platform::taskbar::{self, Progress};
use run::{RunConfig, RunKind};
use std::time::Duration;

const PASSING: &str = "import time\nimport unittest\n\n\nclass T(unittest.TestCase):\n    def setUp(self):\n        time.sleep(0.4)\n\n    def test_a(self): pass\n    def test_b(self): pass\n    def test_c(self): pass\n    def test_d(self): pass\n";
const FAILING: &str = "import time\nimport unittest\n\n\nclass T(unittest.TestCase):\n    def setUp(self):\n        time.sleep(0.4)\n\n    def test_a(self): self.fail()\n    def test_b(self): pass\n    def test_c(self): pass\n";

async fn wait(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext, until: impl Fn(&Workspace, &gpui::App) -> bool) -> bool {
    for _ in 0..300 {
        if this.update(cx, |t, cx| until(t, cx)).unwrap_or(false) {
            return true;
        }
        cx.background_executor().timer(Duration::from_millis(100)).await;
    }
    false
}

fn running(t: &Workspace, cx: &gpui::App) -> bool {
    t.runs.panel.as_ref().is_some_and(|p| p.read(cx).run_tabs().iter().any(|(_, running)| *running))
}

impl Workspace {
    fn osbar_tests(&mut self, file: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.taskbar.drawn.clear();
        let cfg = RunConfig::for_tests_with(&self.root, &self.root.join(file), &[], RunKind::Unittest);
        self.run_config(cfg, window, cx);
    }

    fn osbar_script(&mut self, file: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.run_config(RunConfig { name: file.into(), target: file.into(), ..Default::default() }, window, cx);
    }

    pub(in crate::workspace) fn osbar_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = std::env::var("LITEBRISK_IDE_SMOKE_OSBAR").unwrap_or_default();
        let write = |name: &str, text: &str| std::fs::write(self.root.join(name), text).expect("the smoke's folder is writable");
        write("test_pass.py", PASSING);
        write("test_fail.py", FAILING);
        write("long.py", "import time\ntime.sleep(11)\n");
        // The recent projects: this one and three more folders next to it.
        let near = self.root.parent().expect("a folder").to_path_buf();
        let others = ["shop-api", "notes", "website"].map(|n| near.join(n));
        for p in &others {
            std::fs::create_dir_all(p).expect("the smoke's folder is writable");
            remember_project(p);
        }
        remember_project(&self.root);

        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-osbar: {} {what}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            wait(&this, cx, |t, cx| t.interpreter(cx).is_some()).await;
            pause(800).await;

            // --- Colors. The badge is 24 px wide, after the menu button.
            let badge = |cx: &mut AsyncWindowContext| {
                let s = cx.update(|w, _| w.scale_factor() * crate::theme::ui_scale()).unwrap_or(1.);
                right_click(58. * s, 20. * s);
            };
            if mode == "popup" {
                let _ = this.update(cx, |t, cx| {
                    t.open_popup(PopupKind::Projects);
                    cx.notify();
                });
                return;
            }
            badge(cx);
            let opened = wait(&this, cx, |t, _| t.menu.is_some()).await;
            if mode == "badge" {
                return;
            }
            let labels: Vec<String> = this.update(cx, |t, _| t.menu.iter().flat_map(|m| m.entries.iter().flat_map(|e| e.labels())).collect()).unwrap_or_default();
            check(opened && labels.len() == COLORS.len() + 1, &format!("a right click on the badge lists the colors: {labels:?}"));
            let root = this.update(cx, |t, _| t.root.clone()).unwrap_or_default();
            let own = Picked::default().color(&root);
            let other = (own + 1) % COLORS.len();
            let _ = this.update_in(cx, |t, window, cx| {
                check(t.own_project_color() == own, "the badge has the project's own color");
                let down = vec!["down"; other + 1].join(" ");
                t.smoke_press(&format!("{down} enter"), window, cx);
                check(t.own_project_color() == other && t.menu.is_none(), "the menu picks another color");
            });
            pause(500).await;
            check(Picked::load(&project_color::file()).is_ok_and(|p| p.get(&root) == Some(other)), "the color is saved");
            // As if another window had picked one.
            check(project_color::save(&project_color::file(), &root, Some(own)).is_ok(), "another window saves a color");
            let _ = this.update(cx, |t, cx| t.reload_project_colors(cx));
            check(wait(&this, cx, |t, _| t.own_project_color() == own).await, "it shows here when the window is activated");
            badge(cx);
            wait(&this, cx, |t, _| t.menu.is_some()).await;
            let _ = this.update_in(cx, |t, window, cx| t.smoke_press("up enter", window, cx));
            pause(500).await;
            check(Picked::load(&project_color::file()).is_ok_and(|p| p.get(&root).is_none()), "Reset Color forgets it");

            // --- Recent projects: Remove from Recent Projects, then the jump list.
            let gone = others[1].clone();
            let _ = this.update_in(cx, |t, window, cx| {
                t.recent_project_menu(&gone, gpui::point(gpui::px(300.), gpui::px(200.)), cx);
                t.smoke_press("up enter", window, cx);
                let rows: Vec<&str> = t.popup.iter().flat_map(|p| p.items.iter().map(|i| i.label.as_str())).collect();
                check(rows.contains(&"shop-api") && !rows.contains(&"notes"), &format!("a removed project leaves the popup: {rows:?}"));
                t.popup = None;
            });
            check(!recent_projects().iter().any(|p| same_path(p, &gone)), "and the list");
            let list = bg.spawn(async { (publish_recent("Recent Projects"), publish_recent("Recent Projects"), taskbar::clear_recent()) }).await;
            check(list == (Ok(()), Ok(()), Ok(())), &format!("the shell takes and deletes the jump list: {list:?}"));

            // --- Progress and flashing, as if another window was active.
            let _ = this.update_in(cx, |t, window, cx| {
                t.window_active = false;
                t.osbar_tests("test_pass.py", window, cx);
            });
            let full = Progress::Normal { done: 4, total: 4 };
            check(wait(&this, cx, |t, cx| !running(t, cx) && t.taskbar.drawn.last() == Some(&full)).await, "passing tests end with a full green bar");
            let _ = this.update(cx, |t, cx| {
                let d = &t.taskbar.drawn;
                let done: Vec<u64> = d.iter().filter_map(|p| if let Progress::Normal { done, total: 4 } = p { Some(*done) } else { None }).collect();
                check(done.len() >= 3 && done.is_sorted(), &format!("it grows: {d:?}"));
                check(!t.taskbar.failing(), "the shell takes the progress");
                check(t.taskbar.flashes == 0, "a short run does not flash");
                t.release_progress(cx);
            });
            check(wait(&this, cx, |t, _| t.taskbar.drawn.last() == Some(&Progress::None)).await, "it clears when the window is activated");

            let _ = this.update_in(cx, |t, window, cx| t.osbar_tests("test_fail.py", window, cx));
            let red = Progress::Failed { done: 3, total: 3 };
            check(wait(&this, cx, |t, cx| !running(t, cx) && t.taskbar.drawn.last() == Some(&red)).await, "a failed test turns it red");
            let _ = this.update(cx, |t, cx| {
                check(t.taskbar.drawn.contains(&Progress::Failed { done: 1, total: 3 }), &format!("at once: {:?}", t.taskbar.drawn));
                t.release_progress(cx);
            });

            // In the active window the result goes by itself.
            let _ = this.update_in(cx, |t, window, cx| {
                t.window_active = true;
                t.osbar_tests("test_pass.py", window, cx);
            });
            wait(&this, cx, |t, _| t.taskbar.drawn.last() == Some(&full)).await;
            check(wait(&this, cx, |t, _| t.taskbar.drawn.last() == Some(&Progress::None)).await, "the active window clears it after a moment");

            let _ = this.update_in(cx, |t, window, cx| {
                t.window_active = false;
                t.osbar_tests("test_pass.py", window, cx);
            });
            wait(&this, cx, |t, _| t.taskbar.drawn.iter().any(|p| matches!(p, Progress::Normal { .. }))).await;
            let _ = this.update(cx, |t, cx| t.runs.panel.clone().map(|p| p.update(cx, |p, _| p.stop())));
            check(wait(&this, cx, |t, cx| !running(t, cx) && t.taskbar.drawn.last() == Some(&Progress::None)).await, "a stopped run leaves nothing");

            let mut off = settings::current();
            (off.taskbar_progress, off.taskbar_flash) = (false, false);
            let on = settings::current();
            settings::apply(&off);
            let _ = this.update_in(cx, |t, window, cx| t.osbar_tests("test_pass.py", window, cx));
            wait(&this, cx, running).await;
            wait(&this, cx, |t, cx| !running(t, cx)).await;
            let _ = this.update(cx, |t, _| {
                check(t.taskbar.drawn.is_empty(), "the setting switches the progress off");
                t.long_task_ended(Duration::from_secs(60));
                check(t.taskbar.flashes == 0, "and the flashing");
            });
            settings::apply(&on);

            for (stop, flashes, what) in [(false, 1, "a long run that ends flashes"), (true, 1, "a stopped one does not")] {
                let _ = this.update_in(cx, |t, window, cx| t.osbar_script("long.py", window, cx));
                wait(&this, cx, running).await;
                if stop {
                    pause(10_300).await;
                    let _ = this.update(cx, |t, cx| t.runs.panel.clone().map(|p| p.update(cx, |p, _| p.stop())));
                }
                let ended = wait(&this, cx, |t, cx| !running(t, cx)).await;
                pause(200).await;
                check(ended && this.update(cx, |t, _| t.taskbar.flashes).ok() == Some(flashes), what);
            }

            for (stop, flashes, what) in [(false, 2, "a debugged program that ends flashes"), (true, 2, "a stopped session does not")] {
                let _ = this.update_in(cx, |t, window, cx| {
                    t.start_debug(RunConfig { name: "long.py".into(), target: "long.py".into(), ..Default::default() }, window, cx);
                });
                let state = |t: &Workspace, cx: &gpui::App| t.debug.read(cx).state();
                wait(&this, cx, |t, cx| state(t, cx).is_some_and(|s| s != State::Ended)).await;
                if stop {
                    pause(10_300).await;
                    let _ = this.update_in(cx, |t, window, cx| t.dispatch(keymap::Action::Stop, window, cx));
                }
                let ended = wait(&this, cx, |t, cx| state(t, cx) == Some(State::Ended)).await;
                pause(200).await;
                check(ended && this.update(cx, |t, _| t.taskbar.flashes).ok() == Some(flashes), what);
            }

            eprintln!("smoke-osbar: {}", if failed { "FAILED" } else { "OK" });
            if failed {
                std::process::exit(1);
            }
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }
}
