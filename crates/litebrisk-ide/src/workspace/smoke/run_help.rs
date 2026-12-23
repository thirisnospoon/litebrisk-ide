//! `LITEBRISK_IDE_SMOKE_RUNHELP=1` on an empty folder, with a settings folder of its own: what
//! the Run window says and offers after a run. A crash, a failing exit code and a stopped run
//! end with the right words; a missing module is offered, installed from local wheels into a
//! venv made here, and the run repeated; a server whose port another process holds names it,
//! stops it after the confirmation and starts; a passed test run gets its wave; a trace from
//! a container opens the project's file; the third click on a tool window button names its
//! shortcut. Exits with code 1 on a failed check. `=module`, `=port` and `=trace` stop there
//! and leave the window open.

use super::win_input::click;
use crate::workspace::run_help_ui::Step;
use crate::workspace::{PopupKind, Target, Workspace};
use gpui::{AsyncWindowContext, ClipboardItem, Context, WeakEntity, Window};
use keymap::Action;
use platform::port::Holder;
use run::RunConfig;
use std::time::Duration;

/// Ends itself the way a crash in native code does.
const CRASH: &str = if cfg!(windows) { "import os\nos._exit(0xC0000005 - (1 << 32))\n" } else { "import os\nos.kill(os.getpid(), 11)\n" };
const LISTEN: &str = "import socket, sys, time\ns = socket.socket()\ns.bind(('127.0.0.1', int(sys.argv[1])))\ns.listen()\nprint('listening', flush=True)\ntime.sleep(120)\n";
const TRACE: &str = "Traceback (most recent call last):\n  File \"/usr/local/lib/python3.12/site-packages/flask/app.py\", line 9, in f\n  File \"/srv/shop/src/orders.py\", line 2, in total\n    return 1 / 0\nZeroDivisionError: division by zero\n";

async fn wait(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext, until: impl Fn(&Workspace, &gpui::App) -> bool) -> bool {
    for _ in 0..600 {
        if this.update(cx, |t, cx| until(t, cx)).unwrap_or(false) {
            return true;
        }
        cx.background_executor().timer(Duration::from_millis(100)).await;
    }
    false
}

fn output(t: &Workspace, cx: &gpui::App) -> String {
    t.runs.panel.as_ref().and_then(|p| p.read(cx).active_text()).unwrap_or_default()
}

fn running(t: &Workspace, cx: &gpui::App) -> bool {
    t.runs.panel.as_ref().is_some_and(|p| p.read(cx).any_running())
}

fn step(t: &Workspace) -> Option<&Step> {
    t.run_help.offer.as_ref().map(|o| &o.step)
}

impl Workspace {
    fn run_help_smoke_start(&mut self, file: &str, parameters: &str, window: &mut Window, cx: &mut Context<Self>) {
        let mut cfg = RunConfig::for_file(&self.root, &self.root.join(file));
        cfg.parameters = parameters.into();
        self.run_config(cfg, window, cx);
    }

    pub(in crate::workspace) fn run_help_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::env::var_os("LITEBRISK_IDE_CONFIG_DIR").is_none() {
            eprintln!("smoke-runhelp: FAIL set LITEBRISK_IDE_CONFIG_DIR: this writes shortcut-hints.json");
            std::process::exit(1);
        }
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_RUNHELP").unwrap_or_default();
        for (name, text) in [
            ("crash.py", CRASH),
            ("three.py", "raise SystemExit(3)\n"),
            ("sleep.py", "import time\nprint('up', flush=True)\ntime.sleep(120)\n"),
            ("needs.py", "import litebriskdemo\nprint('demo', litebriskdemo.VERSION)\n"),
            ("ours.py", "import helpers\n"),
            ("lib/helpers.py", "X = 1\n"),
            ("listen.py", LISTEN),
            ("src/orders.py", "def total():\n    return 1 / 0\n"),
            ("test_sums.py", "import unittest\n\n\nclass TestSums(unittest.TestCase):\n    def test_one(self):\n        self.assertEqual(1 + 1, 2)\n"),
        ] {
            let path = self.root.join(name);
            let _ = path.parent().map(std::fs::create_dir_all);
            let _ = std::fs::write(path, text);
        }
        self.reindex_files(cx);
        let scale = window.scale_factor();
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-runhelp: {} {what}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            check(Self::smoke_python(&this, cx, &[]).await, "a venv with local wheels");
            let venv = |t: &Workspace, cx: &gpui::App| t.interpreter(cx).is_some_and(|i| i.path.starts_with(t.root.join(".venv"))) && t.files.is_some();
            check(wait(&this, cx, venv).await, "the project uses the venv");
            let start = |cx: &mut AsyncWindowContext, file: &'static str, parameters: String| {
                let _ = this.update_in(cx, |t, window, cx| t.run_help_smoke_start(file, &parameters, window, cx));
            };

            // Exit codes in words.
            start(cx, "crash.py", String::new());
            let crash = if cfg!(windows) { "(0xC0000005)" } else { "exit code 139" };
            check(wait(&this, cx, |t, cx| output(t, cx).contains(crash) && output(t, cx).contains("used memory that is not its own")).await, "a crash is named");
            start(cx, "three.py", String::new());
            check(wait(&this, cx, |t, cx| output(t, cx).contains("exit code 3")).await, "a program's own exit code");
            let last = this.update(cx, |t, cx| output(t, cx).lines().last().unwrap_or_default().to_string()).unwrap_or_default();
            check(last.contains("exit code 3"), &format!("nothing is said about it: {last:?}"));
            start(cx, "sleep.py", String::new());
            check(wait(&this, cx, |t, cx| output(t, cx).contains("up")).await, "a run to stop");
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::Stop, window, cx));
            check(wait(&this, cx, |t, cx| !running(t, cx)).await, "Stop ends it");
            let last = this.update(cx, |t, cx| output(t, cx).lines().last().unwrap_or_default().to_string()).unwrap_or_default();
            check(last.starts_with("Process terminated"), &format!("a stopped run is not a crash: {last:?}"));

            // A missing module.
            start(cx, "ours.py", String::new());
            check(wait(&this, cx, |t, cx| output(t, cx).contains("No module named 'helpers'") && !running(t, cx)).await, "a module of the project is missing");
            pause(1000).await;
            check(this.update(cx, |t, _| t.run_help.offer.is_none()).unwrap_or(false), "no package is offered for it");
            start(cx, "needs.py", String::new());
            let offered = |t: &Workspace, _: &gpui::App| matches!(step(t), Some(Step::Install { module, package, .. }) if module == "litebriskdemo" && package == "litebriskdemo");
            check(wait(&this, cx, offered).await, "the missing package is offered");
            check(this.update(cx, |t, _| t.packages.as_ref().is_none_or(|p| p.busy.is_none())).unwrap_or(false), "nothing is installed before the click");
            if hold == "module" {
                return;
            }
            let _ = this.update(cx, |t, cx| t.install_missing(cx));
            check(wait(&this, cx, |t, _| matches!(step(t), Some(Step::Installed { .. }))).await, "installed, Rerun is offered");
            let _ = this.update_in(cx, |t, window, cx| t.rerun_helped(window, cx));
            check(wait(&this, cx, |t, cx| output(t, cx).contains("demo 2.0")).await, "the run repeated finds the module");

            // A port in use, held by a process of this smoke.
            let python = this.update(cx, |t, cx| t.interpreter(cx).map(|i| i.path)).ok().flatten().unwrap_or_default();
            let port = std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map_or(0, |a| a.port());
            let holder = platform::process::command(&python).args(["-c", LISTEN, &port.to_string()]).stdout(std::process::Stdio::null()).spawn();
            let Ok(mut holder) = holder else {
                eprintln!("smoke-runhelp: FAIL cannot start {}", python.display());
                std::process::exit(1);
            };
            platform::process::adopt(&holder);
            for _ in 0..100 {
                if platform::port::holder(port).is_some() {
                    break;
                }
                pause(100).await;
            }
            start(cx, "listen.py", format!("{port} --port {port}"));
            let held = |t: &Workspace, _: &gpui::App| matches!(step(t), Some(Step::Port(p, Some(Holder::Process(h)))) if *p == port && h.stoppable);
            check(wait(&this, cx, held).await, "the process that holds the port is named");
            if let Ok(Some(Holder::Process(p))) = this.update(cx, |t, _| match step(t) {
                Some(Step::Port(_, h)) => h.clone(),
                _ => None,
            }) {
                eprintln!("smoke-runhelp: port {port} is held by {} (PID {})", p.name, p.pid);
            }
            if hold == "port" {
                // The window keeps the balloon; the holder ends with the app.
                return;
            }
            let _ = this.update(cx, |t, cx| t.ask_stop_port_holder(cx));
            let asked = |t: &Workspace| {
                t.popup.as_ref().is_some_and(|p| p.kind == PopupKind::Confirm && p.selected == 1 && matches!(p.items[0].target, Target::StopPortHolder(..)) && p.items[0].label.contains("PID"))
            };
            check(this.update(cx, |t, _| asked(t)).unwrap_or(false), "Stop Process asks, with Cancel chosen");
            check(holder.try_wait().is_ok_and(|s| s.is_none()), "nothing is stopped before the answer");
            let _ = this.update_in(cx, |t, window, cx| {
                t.smoke_press("up", window, cx);
                t.smoke_press("enter", window, cx);
            });
            check(wait(&this, cx, |t, cx| running(t, cx) && output(t, cx).contains("listening")).await, "the process is stopped and the server starts");
            check(holder.wait().is_ok(), "the holder has ended");
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::Stop, window, cx));
            check(wait(&this, cx, |t, cx| !running(t, cx)).await, "the server stops");

            // All tests passed.
            let _ = this.update_in(cx, |t, window, cx| {
                let file = t.root.join("test_sums.py");
                t.run_config(RunConfig::for_tests_with(&t.root, &file, &[], run::RunKind::Unittest), window, cx);
            });
            let passed = |t: &Workspace, cx: &gpui::App| t.runs.panel.as_ref().is_some_and(|p| p.read(cx).tests_passed());
            check(wait(&this, cx, passed).await, "a test run that passed is celebrated");

            // A trace from another machine, through the clipboard (put back afterwards).
            let kept = cx.update(|_, cx| cx.read_from_clipboard()).ok().flatten();
            let _ = this.update_in(cx, |t, window, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(TRACE.into()));
                t.dispatch(Action::AnalyzeStackTrace, window, cx);
            });
            check(wait(&this, cx, |t, cx| output(t, cx).contains("ZeroDivisionError: division by zero")).await, "the trace is shown");
            let _ = cx.update(|_, cx| cx.write_to_clipboard(kept.unwrap_or_else(|| ClipboardItem::new_string(String::new()))));
            pause(500).await;
            let _ = this.update_in(cx, |t, window, cx| {
                let root = t.root.clone();
                let Some(p) = t.runs.panel.clone() else { return };
                check(p.read(cx).first_link() == Some((root.join("src/orders.py"), 2)), &format!("the only link is the project's file: {:?}", p.read(cx).first_link()));
                let clicked = p.update(cx, |p, cx| p.ctrl_click_text("/srv/shop/src/orders.py", window, cx));
                check(clicked.is_some(), "the place is clicked");
            });
            let at_line = |t: &Workspace, cx: &gpui::App| t.active_editor().is_some_and(|e| e.read(cx).path.as_ref().is_some_and(|p| p.ends_with("orders.py")) && e.read(cx).caret_line_col().0 == 1);
            check(wait(&this, cx, at_line).await, "a click opens its line");
            if hold == "trace" {
                return;
            }

            // Real clicks on the Structure button: shown, hidden, shown, hidden, shown. No hint
            // comes over a toast or right after a key.
            check(wait(&this, cx, |t, _| t.toast.is_none()).await, "the toast goes");
            pause(3500).await;
            let ui = crate::theme::ui_scale();
            let (x, y) = (20. * scale, (40. * ui + 6. + 2. * (30. * ui + 4.) + 15. * ui) * scale);
            let mut said = Vec::new();
            for _ in 0..5 {
                // The offer to install ty (none in the venv) would hold the hint back.
                let _ = this.update(cx, |t, _| t.install_offer = None);
                click(x, y);
                pause(600).await;
                said.push(this.update(cx, |t, _| t.shortcut_balloon()).ok().flatten());
            }
            let shortcut = this.update(cx, |t, _| t.resolver.keymap().shortcut_label(Action::ToggleStructureWindow)).ok().flatten().unwrap_or_default();
            let hints: Vec<bool> = said.iter().map(|s| s.as_ref() == Some(&(Action::ToggleStructureWindow, shortcut.clone()))).collect();
            check(!shortcut.is_empty() && hints == [false, false, false, false, true], &format!("the third click names the shortcut: {said:?}"));
            pause(500).await;
            let state = std::fs::read_to_string(platform::dirs::config_dir().join("shortcut-hints.json")).unwrap_or_default();
            check(state.contains("\"last\":") && !state.contains("\"last\":0"), &format!("the day is remembered: {state}"));
            if hold == "balloon" {
                return;
            }
            let gone = this.update_in(cx, |t, window, cx| {
                t.smoke_press("escape", window, cx);
                t.shortcut_balloon().is_none()
            });
            check(gone.unwrap_or(false), "a key takes the balloon away");

            eprintln!("smoke-runhelp: {}", if failed { "FAILED" } else { "OK" });
            if failed {
                let _ = this.update(cx, |t, cx| eprintln!("status {:?}, toast {:?}\n{}", t.status, t.toast.as_ref().map(|t| t.0.clone()), output(t, cx)));
                std::process::exit(1);
            }
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }
}
