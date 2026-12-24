//! `LITEBRISK_IDE_SMOKE_RUNINSIGHT=1` on an empty folder: what plain runs tell. A test from a
//! crash, a value printed without editing the file, the code of a log line, the call graph of a
//! profile, the search for memory leaks in a running program, and what changed since a test
//! passed. Exits with code 1 on a failed check. `=crash`, `=print`, `=log`, `=calls`, `=memory`
//! and `=passed` stop there and leave the window open.

use super::debug_many::wait;
use super::failure::open_report_text;
use crate::workspace::{Tab, Workspace};
use gpui::{Context, Window};
use keymap::Action;
use run::{RunConfig, RunKind};
use std::time::Duration;

const CRASH: &str = "def share(total, people, note, password):\n    return total / len(people)\n\n\ndef main():\n    print('start')\n    share(12.5, [], {'місто': 'Київ', 'n': (1, 2)}, 'hunter-two')\n\n\nif __name__ == '__main__':\n    main()\n";
const LOOP: &str = "def add(n):\n    size = 0\n    for i in range(n):\n        size += i\n    return size\n\n\nprint('sum', add(4))\n";
const LOGS: &str = "import logging\n\nlog = logging.getLogger('shop')\n\n\ndef pay(order, sum_):\n    log.info('order %s paid: %.2f', order, sum_)\n    log.info('order %s closed', order)\n    print(f'done {order}')\n";
const CALLS: &str = "import json\n\n\ndef low(n):\n    return json.dumps(list(range(n)))\n\n\ndef middle(n):\n    return [low(i) for i in range(n)]\n\n\ndef top():\n    return middle(50)\n\n\ntop()\n";
const LEAK: &str = "import time\n\n\nclass Order:\n    def __init__(self, n):\n        self.note = 'order %d' % n\n\n\nkept = []\nprint('up', flush=True)\nwhile True:\n    kept.extend(Order(i) for i in range(20))\n    time.sleep(0.02)\n";

impl Workspace {
    pub(in crate::workspace) fn run_insight_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = std::env::var("LITEBRISK_IDE_SMOKE_RUNINSIGHT").unwrap_or_default();
        let root = self.root.clone();
        for (name, text) in [("crash.py", CRASH), ("loop.py", LOOP), ("shop.py", LOGS), ("calls.py", CALLS), ("leak.py", LEAK)] {
            let _ = std::fs::write(root.join(name), text);
        }
        self.reindex_files(cx);
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-runinsight: {} {what}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            wait(&this, cx, |t, cx| t.interpreter(cx).is_some() && t.env.read(cx).all.is_some() && t.files.as_ref().is_some_and(|f| f.files.iter().any(|f| f == "shop.py"))).await;
            let console = |t: &Workspace, cx: &gpui::App| {
                let p = t.runs.panel.as_ref().map(|p| p.read(cx));
                p.and_then(|p| p.text_of(p.active_id()?)).unwrap_or_default()
            };
            let over = |t: &Workspace, cx: &gpui::App| t.runs.panel.as_ref().is_some_and(|p| !p.read(cx).any_running());
            let file = |name: &str| root.join(name);
            let text_of = |t: &Workspace, cx: &gpui::App| t.active_editor().map(|e| e.read(cx).text_string()).unwrap_or_default();

            // A test from a crash.
            let _ = this.update_in(cx, |t, window, cx| t.run_config(RunConfig::for_file(&t.root, &file("crash.py")), window, cx));
            check(wait(&this, cx, |t, cx| t.has_failed_call(cx)).await, "the failed call is known after the crash");
            if mode == "crash" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::CreateCrashTest, window, cx));
            let made = wait(&this, cx, |t, cx| text_of(t, cx).contains("def test_share")).await;
            let test = this.update(cx, |t, cx| text_of(t, cx)).unwrap_or_default();
            check(made && test.contains("from crash import share") && test.contains("12.5") && test.contains("'Київ'"), &format!("a test with the same arguments:\n{test}"));
            check(!test.contains("hunter-two") && test.contains("TODO_1"), "a password is a marked place, not a value");
            let path = this.update(cx, |t, cx| t.active_editor().and_then(|e| e.read(cx).path.clone())).ok().flatten();

            // A value printed from a line, by a plain run.
            let _ = this.update_in(cx, |t, window, cx| {
                t.open_file(&file("loop.py"), window, cx);
                if let Some(ed) = t.active_editor().cloned() {
                    t.print_until_end(&ed, 3, "size", cx);
                }
            });
            let marks = |t: &Workspace, cx: &gpui::App| t.active_editor().map_or(0, |e| e.read(cx).breakpoint_list().len());
            check(this.update(cx, |t, cx| marks(t, cx)).unwrap_or(0) == 1, "the line is marked in the editor");
            if mode == "print" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| t.run_config(RunConfig::for_file(&t.root, &file("loop.py")), window, cx));
            wait(&this, cx, |t, cx| console(t, cx).contains("sum 6") && over(t, cx)).await;
            let out = this.update(cx, |t, cx| console(t, cx)).unwrap_or_default();
            check(out.contains("loop.py:4") && out.contains("size = 3"), &format!("the value is printed at each pass: {out}"));
            check(wait(&this, cx, |t, cx| marks(t, cx) == 0).await, "the mark is gone with the program");
            check(std::fs::read_to_string(file("loop.py")).is_ok_and(|t| t == LOOP), "the file is as it was");

            // The code of a log line.
            let _ = this.update_in(cx, |t, window, cx| t.find_log_source("2026-01-02 10:00:00 INFO shop: order A-7 paid: 12.50", window, cx));
            let at = |t: &Workspace, cx: &gpui::App| t.active_editor().map(|e| (e.read(cx).path.clone(), e.read(cx).caret_line_col().0));
            check(wait(&this, cx, |t, cx| at(t, cx) == Some((Some(file("shop.py")), 6))).await, "a log line leads to its logging call");
            let _ = this.update_in(cx, |t, window, cx| t.find_log_source("nothing wrote this", window, cx));
            pause(800).await;
            check(this.update(cx, |t, cx| at(t, cx)).ok().flatten() == Some((Some(file("shop.py")), 6)), "a line of nobody leads nowhere");
            if mode == "log" {
                let _ = std::fs::write(file("app.log"), "2026-01-02 10:00:00 INFO shop: order A-7 paid: 12.50\n");
                let _ = this.update_in(cx, |t, window, cx| t.open_file(&file("app.log"), window, cx));
                return;
            }

            // The calls of a profile.
            let _ = this.update_in(cx, |t, window, cx| t.profile_config(RunConfig::for_file(&t.root, &file("calls.py")), window, cx));
            check(wait(&this, cx, |t, cx| t.last_profile(cx).is_some()).await, "the profile has come");
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::ShowCallGraph, window, cx));
            pause(1500).await;
            let drawn = this.update(cx, |t, cx| t.active.and_then(|i| t.tabs.get(i)).and_then(|t| if let Tab::Graph(g) = t { Some(g.read(cx).drawn_for_smoke().map(|d| d.0).unwrap_or_default()) } else { None }));
            let drawn = drawn.ok().flatten().unwrap_or_default();
            check(["low", "middle", "top"].iter().all(|f| drawn.iter().any(|d| d == f)) && !drawn.iter().any(|d| d.contains("dumps")), &format!("the project's functions only: {drawn:?}"));
            if mode == "calls" {
                return;
            }

            // Memory of a running program.
            let _ = this.update_in(cx, |t, window, cx| {
                t.dispatch(Action::FindMemoryLeaks, window, cx);
                t.run_for_memory(RunConfig::for_file(&t.root, &file("leak.py")), window, cx);
            });
            check(wait(&this, cx, |t, cx| console(t, cx).contains("up")).await, "a program runs for the search");
            let _ = this.update_in(cx, |t, window, cx| t.memory_snapshot(true, window, cx));
            check(wait(&this, cx, |t, cx| t.memory_for_smoke(cx).0).await, "it answers");
            pause(1500).await;
            let _ = this.update_in(cx, |t, window, cx| {
                t.dispatch(Action::FindMemoryLeaks, window, cx);
                t.memory_snapshot(false, window, cx);
            });
            wait(&this, cx, |t, cx| !t.memory_for_smoke(cx).1.is_empty() || t.memory_for_smoke(cx).2.is_some()).await;
            let (_, rows, error) = this.update(cx, |t, cx| t.memory_for_smoke(cx)).unwrap_or_default();
            check(rows.iter().any(|r| r.starts_with("leak.py:")) && rows.iter().any(|r| r.contains("Order +")), &format!("the line and the type that grow: {:?} {error:?}", rows.iter().take(8).collect::<Vec<_>>()));
            if mode == "memory" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::Stop, window, cx));
            wait(&this, cx, over).await;
            let _ = this.update_in(cx, |t, window, cx| t.memory_snapshot(false, window, cx));
            check(wait(&this, cx, |t, cx| t.memory_for_smoke(cx).2.is_some()).await, "a program that ended does not answer, and it is said");

            // What changed since a test passed.
            let _ = std::fs::write(file("price.py"), "def price(n):\n    rate = 2\n    return n * rate\n");
            let _ = std::fs::write(file("test_price.py"), "import unittest\nfrom price import price\n\n\nclass TestPrice(unittest.TestCase):\n    def test_two(self):\n        self.assertEqual(price(2), 4)\n");
            let cfg = |t: &Workspace, value: &str| {
                let mut c = RunConfig { name: "prices".into(), kind: RunKind::Unittest, target: "test_price.py".into(), working_directory: t.root.display().to_string(), ..Default::default() };
                c.env.insert("PRICE_TOKEN".into(), value.into());
                c
            };
            let id = "test_price.py::TestPrice::test_two";
            // The files have to be older than the run.
            pause(1500).await;
            let _ = this.update_in(cx, |t, window, cx| t.run_config(cfg(t, "one-value"), window, cx));
            let state = this.update(cx, |t, _| project::state_file(&t.root, "test-runs.json")).unwrap_or_default();
            let kept = wait(&this, cx, |_, _| state.is_file()).await;
            check(kept, "the good run is kept");
            history::record(&file("price.py"), "def price(n):\n    rate = 2\n    return n * rate\n", history::Label::Saved);
            let _ = std::fs::write(file("price.py"), "def price(n):\n    rate = 3  # нова ціна\n    return n * rate\n");
            pause(1500).await;
            let _ = this.update_in(cx, |t, window, cx| t.run_config(cfg(t, "other-value"), window, cx));
            wait(&this, cx, |t, _| run::good_run::compare(&t.root, id).is_some()).await;
            let _ = this.update_in(cx, |t, window, cx| t.compare_with_good_run(id.into(), window, cx));
            wait(&this, cx, |t, cx| open_report_text(t, cx).len() > 1).await;
            let rows = this.update(cx, |t, cx| open_report_text(t, cx)).unwrap_or_default();
            check(rows.iter().any(|r| r.starts_with("2: rate = 3")), &format!("the changed line of the code the test uses: {rows:#?}"));
            check(rows.iter().any(|r| r.starts_with("PRICE_TOKEN | another value")), "the variable that changed, by its name");
            let stored = std::fs::read_to_string(&state).unwrap_or_default();
            check(!stored.contains("one-value") && !stored.contains("other-value"), "no value of a variable is kept");
            if mode == "passed" {
                return;
            }
            let _ = path.map(std::fs::remove_file);
            eprintln!("smoke-runinsight: {}", if failed { "FAILED" } else { "OK" });
            if failed {
                std::process::exit(1);
            }
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }
}
