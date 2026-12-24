//! `LITEBRISK_IDE_SMOKE_DEBUGMANY=1` on an empty folder: several programs under the debugger,
//! a failure repeated, times at functions and the memory list. A Compound of two programs with
//! one shared breakpoint is debugged: the second stop waits for the first, a step moves only
//! its own program, and both can be stopped at once; where Chrome or Edge is installed, a
//! page's JavaScript is debugged beside them. A script and a unittest fail and are run again
//! until the exception, past a breakpoint; a script that fails once does not stop again. A profile shows at `def` lines
//! until an edit. The memory list stops a program. Exits with code 1 on a failed check.
//! `=debug`, `=repeat`, `=profile` and `=memory` stop there and leave the window open.

use crate::workspace::debug::{DebugModel, State};
use crate::workspace::Workspace;
use gpui::{AsyncWindowContext, Context, Entity, KeyDownEvent, Keystroke, WeakEntity, Window};
use keymap::Action;
use run::{RunConfig, RunKind};
use std::time::Duration;

const SHARED: &str = "def visit(name, n):\n    seen = name * 2\n    return seen, n\n";
const SCRIPT: &str = "import sys, time\nfrom shared import visit\nfor n in range(3):\n    visit(sys.argv[1], n)\ntime.sleep(60)\n";
/// The exception is the script's own class, raised below a handled one.
const FAIL: &str = "class Помилка(Exception):\n    pass\n\n\ndef work(item):\n    try:\n        int('x')\n    except ValueError:\n        pass\n    raise Помилка(item)\n\n\nwork('чай')\n";
const ONCE: &str = "import os\nif not os.path.exists('once.txt'):\n    open('once.txt', 'w').close()\n    raise RuntimeError('only once')\nprint('fine')\n";
const TESTS: &str = "import unittest\n\n\nclass TestShop(unittest.TestCase):\n    def test_good(self):\n        self.assertTrue(True)\n\n    def test_total(self):\n        total = 3\n        self.assertEqual(total, 4)\n";
/// Serves the folder; its address goes to a file.
const SERVE: &str = "import http.server\ns = http.server.ThreadingHTTPServer(('127.0.0.1', 0), http.server.SimpleHTTPRequestHandler)\nopen('port.txt', 'w').write(str(s.server_port))\ns.serve_forever()\n";
const SLOW: &str = "import time\n\n\ndef wait(s):\n    time.sleep(s)\n\n\nclass Job:\n    @staticmethod\n    def run():\n        wait(0.3)\n\n\nJob.run()\n";

pub(super) async fn wait(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext, until: impl Fn(&Workspace, &gpui::App) -> bool) -> bool {
    for _ in 0..400 {
        if this.update(cx, |t, cx| until(t, cx)).unwrap_or(false) {
            return true;
        }
        cx.background_executor().timer(Duration::from_millis(100)).await;
    }
    false
}

pub(super) fn paused(d: &Entity<DebugModel>, cx: &gpui::App) -> bool {
    let d = d.read(cx);
    matches!(d.state(), Some(State::Paused(_))) && !d.frames.is_empty()
}

/// The line (1-based) a session stands at.
fn at(d: &Entity<DebugModel>, cx: &gpui::App) -> usize {
    d.read(cx).frames.first().map_or(0, |f| f.line + 1)
}

fn running(t: &Workspace, cx: &gpui::App) -> bool {
    t.runs.panel.as_ref().is_some_and(|p| p.read(cx).any_running())
}

fn console(d: &Entity<DebugModel>, cx: &gpui::App) -> String {
    d.read(cx).console.iter().map(|(l, _)| l.as_str()).collect::<Vec<_>>().join("\n")
}

/// Where every session is, for a failed check.
fn sessions(t: &Workspace, cx: &gpui::App) -> Vec<String> {
    let one = |d: &Entity<DebugModel>| format!("{}{} {:?} line {}", if *d == t.debug { "*" } else { "" }, d.read(cx).name, d.read(cx).state(), at(d, cx));
    t.debugs.list.iter().map(one).collect()
}

fn hints(t: &Workspace, cx: &gpui::App) -> Vec<(usize, String)> {
    let Some(ed) = t.active_editor() else { return Vec::new() };
    let e = ed.read(cx);
    (0..e.buffer.len_lines()).filter_map(|l| e.profile_hint(l).map(|h| (l + 1, h.to_string()))).collect()
}

impl Workspace {
    pub(in crate::workspace) fn debug_many_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        const JS: &str = "let n = 1;\nfunction tick() {\n    n += 1;\n}\nsetInterval(tick, 300);\n";
        for (name, text) in [
            ("shared.py", SHARED),
            ("a.py", SCRIPT),
            ("b.py", SCRIPT),
            ("fail.py", FAIL),
            ("once.py", ONCE),
            ("test_shop.py", TESTS),
            ("slow.py", SLOW),
            ("c.js", JS),
            ("page.html", "<script src=\"c.js\"></script>\n"),
            ("serve.py", SERVE),
        ] {
            let _ = std::fs::write(self.root.join(name), text);
        }
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_DEBUGMANY").unwrap_or_default();
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-debugmany: {} {what}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            wait(&this, cx, |t, cx| t.interpreter(cx).is_some() && t.env.read(cx).all.is_some()).await;

            // Two programs, one breakpoint.
            let _ = this.update_in(cx, |t, window, cx| {
                let root = t.root.clone();
                for (file, arg) in [("a.py", "a"), ("b.py", "b")] {
                    let mut c = RunConfig::for_file(&root, &root.join(file));
                    (c.name, c.parameters, c.temporary) = (arg.into(), arg.into(), false);
                    t.runs.file.configurations.push(c);
                }
                let both = RunConfig { name: "both".into(), kind: RunKind::Compound, target: "a;b".into(), ..Default::default() };
                t.runs.file.configurations.push(both.clone());
                t.open_file(&root.join("shared.py"), window, cx);
                if let Some(ed) = t.active_editor().cloned() {
                    ed.update(cx, |e, cx| e.go_to_line(1, cx));
                }
                t.dispatch(Action::ToggleBreakpoint, window, cx);
                t.start_debug(both, window, cx);
            });
            let both = wait(&this, cx, |t, cx| t.debugs.list.len() == 2 && t.debugs.list.iter().all(|d| paused(d, cx))).await;
            check(both, "both programs of a Compound stop at the breakpoint");
            let front = this.update(cx, |t, _| t.debug.clone());
            let Ok(front) = front else { return };
            let other = this.update(cx, |t, _| t.debugs.list.iter().find(|d| **d != t.debug).cloned()).ok().flatten();
            let Some(other) = other else { std::process::exit(1) };
            pause(1500).await;
            check(this.update(cx, |t, _| t.debug == front).unwrap_or(false), "a second stop does not take the window from the first");
            if hold == "debug" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::StepOver, window, cx));
            let stepped = wait(&this, cx, |_, cx| paused(&front, cx) && at(&front, cx) == 3).await;
            check(stepped && this.update(cx, |_, cx| at(&other, cx) == 2).unwrap_or(false), "a step moves only its own program");
            let values = this.update(cx, |_, cx| {
                [&front, &other].map(|d| d.read(cx).vars.iter().any(|r| r.var.name == "seen")).to_vec()
            });
            pause(300).await;
            check(values.is_ok_and(|v| !v[1]), "each session has its own variables");
            // The breakpoint goes: the front program runs on, the waiting one comes.
            let _ = this.update_in(cx, |t, window, cx| {
                let shared = t.root.join("shared.py");
                t.open_file(&shared, window, cx);
                if let Some(ed) = t.active_editor().cloned() {
                    ed.update(cx, |e, cx| e.go_to_line(1, cx));
                }
                t.dispatch(Action::ToggleBreakpoint, window, cx);
            });
            // The debuggers hear of it once the editor has told the workspace.
            pause(300).await;
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::Resume, window, cx));
            let ok = wait(&this, cx, |t, cx| t.debug == other && paused(&other, cx)).await;
            let now = this.update(cx, |t, cx| sessions(t, cx)).unwrap_or_default();
            check(ok, &format!("the program that waited comes to the front {now:?}"));
            // JavaScript beside Python.
            if dap::cdp::browser::find(None).is_some() {
                let _ = this.update_in(cx, |t, window, cx| {
                    let serve = RunConfig::for_file(&t.root, &t.root.join("serve.py"));
                    t.run_config(serve, window, cx);
                });
                let port = |t: &Workspace| std::fs::read_to_string(t.root.join("port.txt")).ok().filter(|p| !p.is_empty());
                wait(&this, cx, |t, _| port(t).is_some()).await;
                let _ = this.update_in(cx, |t, window, cx| {
                    let js = t.root.join("c.js");
                    t.open_file(&js, window, cx);
                    if let Some(ed) = t.active_editor().cloned() {
                        ed.update(cx, |e, cx| e.go_to_line(2, cx));
                    }
                    t.dispatch(Action::ToggleBreakpoint, window, cx);
                    let url = format!("http://127.0.0.1:{}/page.html", port(t).unwrap_or_default());
                    let cfg = RunConfig { name: "c".into(), kind: RunKind::JsDebug, target: url, ..Default::default() };
                    t.start_debug(cfg, window, cx);
                });
                let ok = wait(&this, cx, |t, cx| t.debugs.list.len() == 3 && t.debugs.list.iter().any(|d| d.read(cx).name == "c" && paused(d, cx))).await;
                let now = this.update(cx, |t, cx| sessions(t, cx)).unwrap_or_default();
                check(ok, &format!("a JavaScript session beside the Python ones {now:?}"));
            }
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::StopAllDebugSessions, window, cx));
            check(wait(&this, cx, |t, cx| !t.any_debug_live(cx)).await, "all sessions stop at once");
            let _ = this.update(cx, |t, cx| t.runs.panel.clone().map(|p| p.update(cx, |p, _| p.stop_all())));

            // A failed script, with a breakpoint on the way that is not to stop it.
            let run = |cx: &mut AsyncWindowContext, file: &'static str| {
                let _ = this.update_in(cx, |t, window, cx| {
                    let path = t.root.join(file);
                    t.open_file(&path, window, cx);
                    let cfg = match file.starts_with("test_") {
                        true => RunConfig::for_tests_with(&t.root, &path, &[], RunKind::Unittest),
                        false => RunConfig::for_file(&t.root, &path),
                    };
                    t.run_config(cfg, window, cx);
                });
            };
            let failure = |t: &Workspace, cx: &gpui::App| t.runs.panel.as_ref().and_then(|p| p.read(cx).failure_to_repeat());
            run(cx, "fail.py");
            check(wait(&this, cx, |t, cx| failure(t, cx).is_some_and(|f| f.exception.class.ends_with("Помилка") && f.exception.message == "чай")).await, "a failed run offers to repeat it");
            pause(400).await;
            let _ = this.update_in(cx, |t, window, cx| {
                if let Some(ed) = t.active_editor().cloned() {
                    ed.update(cx, |e, cx| e.go_to_line(6, cx));
                }
                t.dispatch(Action::ToggleBreakpoint, window, cx);
                t.dispatch(Action::RepeatFailure, window, cx);
            });
            let ok = wait(&this, cx, |t, cx| paused(&t.debug, cx)).await;
            let line = this.update(cx, |t, cx| at(&t.debug, cx)).unwrap_or(0);
            check(ok && line == 10, &format!("it stops where the exception is raised (line {line})"));
            pause(500).await;
            let seen = this.update(cx, |t, cx| {
                let d = t.debug.read(cx);
                let item = d.vars.iter().any(|r| r.var.name == "item" && r.var.value.contains("чай"));
                let kept = t.active_editor().is_some_and(|e| e.read(cx).breakpoint_list().len() == 1);
                let b = t.debugs.breakpoints.read(cx);
                (item, d.exception.clone().unwrap_or_default(), kept && !b.exc_raised)
            });
            let (item, exception, kept) = seen.unwrap_or_default();
            check(item && exception.contains("чай"), &format!("with its variables and {exception:?}"));
            check(kept, "the user's breakpoints stay as they were");
            if hold == "repeat" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::StopAllDebugSessions, window, cx));

            run(cx, "once.py");
            wait(&this, cx, |t, cx| failure(t, cx).is_some_and(|f| f.exception.class == "RuntimeError")).await;
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::RepeatFailure, window, cx));
            let said = i18n::tr("The failure did not happen again");
            check(wait(&this, cx, |t, cx| console(&t.debug, cx).contains(said)).await, "a failure that does not come back is told");

            run(cx, "test_shop.py");
            wait(&this, cx, running).await;
            wait(&this, cx, |t, cx| !running(t, cx)).await;
            pause(500).await;
            let _ = this.update(cx, |t, cx| {
                if let Some(p) = t.runs.panel.clone() {
                    p.update(cx, |p, _| p.select_test("test_total"));
                }
            });
            let one = this.update(cx, |t, cx| failure(t, cx)).ok().flatten();
            check(one.as_ref().is_some_and(|f| f.test && f.exception.class == "AssertionError" && f.cfg.target.contains("test_total")), "a failed test offers it");
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::RepeatFailure, window, cx));
            let ok = wait(&this, cx, |t, cx| paused(&t.debug, cx)).await;
            let name = this.update(cx, |t, cx| t.debug.read(cx).name.clone()).unwrap_or_default();
            check(ok && name.contains("test_total"), &format!("only that test is debugged ({name})"));
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::StopAllDebugSessions, window, cx));

            // Times at the functions.
            let _ = this.update_in(cx, |t, window, cx| {
                let slow = t.root.join("slow.py");
                t.runs.file.selected = None;
                t.open_file(&slow, window, cx);
                t.dispatch(Action::Profile, window, cx);
            });
            wait(&this, cx, |t, cx| !hints(t, cx).is_empty()).await;
            let shown = this.update(cx, |t, cx| hints(t, cx)).unwrap_or_default();
            check(shown.iter().map(|h| h.0).collect::<Vec<_>>() == [4, 10], &format!("times at the functions {shown:?}"));
            if hold == "profile" {
                return;
            }
            let _ = this.update_in(cx, |t, _, cx| {
                if let Some(ed) = t.active_editor().cloned() {
                    ed.update(cx, |e, cx| e.type_for_smoke("x", cx));
                }
            });
            check(this.update(cx, |t, cx| hints(t, cx).is_empty()).unwrap_or(false), "an edit hides them");
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::Undo, window, cx));

            // Memory.
            let _ = this.update_in(cx, |t, window, cx| {
                let cfg = t.runs.file.get("a").cloned().unwrap_or_default();
                t.run_config(cfg, window, cx);
            });
            wait(&this, cx, running).await;
            pause(1500).await;
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::MemoryUse, window, cx));
            let ok = wait(&this, cx, |t, _| t.memory_rows().iter().any(|(name, mb)| name == "a" && *mb > 1)).await;
            let rows = this.update(cx, |t, _| t.memory_rows()).unwrap_or_default();
            check(ok && rows[0].1 > 20, &format!("the memory list {rows:?}"));
            if hold == "memory" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| {
                for _ in 0..rows.len() {
                    for key in ["down", "enter"] {
                        // Servers restart, the program stops.
                        let e = KeyDownEvent { keystroke: Keystroke::parse(key).unwrap_or_default(), is_held: false };
                        t.memory_list_key(&e, window, cx);
                    }
                }
            });
            check(wait(&this, cx, |t, cx| !running(t, cx)).await, "a program stops from the list");
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::MemoryUse, window, cx));
            check(this.update(cx, |t, _| !t.memory_list_open()).unwrap_or(false), "the list closes");
            eprintln!("smoke-debugmany: {}", if failed { "FAIL" } else { "ok all" });
            if failed {
                std::process::exit(1);
            }
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }
}
