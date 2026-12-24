//! `LITEBRISK_IDE_SMOKE_TESTTIMES=1` on an empty scratch folder: Slow Tests of a pytest run
//! (a costly fixture, a slow import), coverage by folders with a file no test loads, and the
//! same tests on the Pythons of this computer. Exits with code 1 on a failed check; `=times`,
//! `=coverage` and `=pythons` stop there with the window open.

use crate::workspace::{BottomTool, Workspace};
use gpui::{AsyncWindowContext, Context, WeakEntity, Window};
use keymap::Action;
use run::{RunConfig, RunKind};
use std::time::Duration;

const FILES: &[(&str, &str)] = &[
    (
        "conftest.py",
        "import time\nimport pytest\n\n\n@pytest.fixture\ndef database():\n    time.sleep(0.06)\n    yield {}\n    time.sleep(0.03)\n\n\n@pytest.fixture\ndef user(database):\n    return 'олена'\n",
    ),
    ("tests é/test_orders.py", "import time\n\nfrom shop import core\n\ntime.sleep(0.15)\n\n\ndef test_total(database):\n    assert core.total([1, 2]) == 3\n\n\ndef test_empty(database):\n    assert core.total([]) == 0\n\n\ndef test_user(user):\n    time.sleep(0.05)\n    assert user\n"),
    ("tests é/test_versions.py", "import sys\n\n\ndef test_same():\n    assert True\n\n\ndef test_bad():\n    assert 1 == 2\n\n\ndef test_only_old():\n    assert sys.version_info < (3, 13), 'needs an older Python'\n"),
    ("shop/__init__.py", ""),
    ("shop/core.py", "def total(prices):\n    if not prices:\n        return 0\n    return sum(prices)\n\n\ndef never(prices):\n    return max(prices)\n"),
    ("shop/billing/__init__.py", ""),
    ("shop/billing/invoice.py", "def make(order):\n    lines = []\n    for x in order:\n        lines.append(x)\n    return lines\n"),
    ("shop/broken.py", "def half(:\n"),
];

async fn wait(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext, until: impl Fn(&Workspace, &gpui::App) -> bool) -> bool {
    for _ in 0..600 {
        if this.update(cx, |t, cx| until(t, cx)).unwrap_or(false) {
            return true;
        }
        cx.background_executor().timer(Duration::from_millis(100)).await;
    }
    false
}

impl Workspace {
    pub(in crate::workspace) fn test_costs_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        for (path, text) in FILES {
            let path = root.join(path);
            let made = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(&path, text));
            if let Err(e) = made {
                eprintln!("smoke-testtimes: cannot write {}: {e}", path.display());
            }
        }
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_TESTTIMES").unwrap_or_default();
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-testtimes: {} {what}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            wait(&this, cx, |t, cx| t.interpreter(cx).is_some()).await;
            let all = RunConfig { name: "all tests".into(), kind: RunKind::Pytest, ..Default::default() };

            // Before any run there is nothing to show, and that is said.
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::SlowTests, window, cx));
            check(this.update(cx, |t, cx| t.slow_tests_lines(cx).is_empty()).unwrap_or(false), "no run yet: an empty window");

            let cfg = all.clone();
            let _ = this.update_in(cx, |t, window, cx| t.run_config(cfg, window, cx));
            let ended = wait(&this, cx, |t, cx| t.runs.panel.as_ref().and_then(|p| p.read(cx).active_text()).unwrap_or_default().contains("Process finished")).await;
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::SlowTests, window, cx));
            let rows = this.update(cx, |t, cx| t.slow_tests_lines(cx)).unwrap_or_default();
            let has = |parts: &[&str]| rows.iter().any(|r| parts.iter().all(|p| r.contains(p)));
            check(ended && has(&["database", "set up 3×"]), &format!("the fixture and how often it was made: {:?}", rows.iter().take(6).collect::<Vec<_>>()));
            check(has(&["scope 'session'", "1× instead of 3×"]) || has(&["scope 'module'", "1× instead of 3×"]), "a wider scope is weighed");
            check(has(&["test_user"]) && has(&["Import of test modules"]) && has(&["test_orders.py"]), "tests and the import of their modules");
            if hold == "times" {
                return;
            }

            // Coverage: by folder, with what no test loads.
            let cfg = all.clone();
            let _ = this.update_in(cx, |t, window, cx| match t.config_python(&cfg, cx) {
                Some(python) => t.start_coverage_run(cfg, python, window, cx),
                None => eprintln!("smoke-testtimes: no Python"),
            });
            let measured = wait(&this, cx, |t, cx| t.coverage.report(cx).is_some()).await;
            let rows = this.update(cx, |t, cx| t.coverage_rows(cx)).unwrap_or_default();
            check(measured && rows.iter().any(|r| r.trim_start().starts_with("invoice.py")), &format!("a file no test loads is there: {rows:?}"));
            let position = |n: &str| rows.iter().position(|r| r.trim_start().starts_with(n));
            check(position("billing") < position("core.py") && position("billing").is_some(), "what the tests never touch comes first");
            let notes = this.update(cx, |t, cx| ["shop", "shop/core.py", "shop/billing"].map(|p| t.coverage.note(&t.root.join(p), cx).unwrap_or_default().to_string())).unwrap_or_default();
            check(notes.iter().all(|n| !n.is_empty()), &format!("the Project tree has the numbers: {notes:?}"));
            if hold == "coverage" {
                let _ = this.update_in(cx, |t, window, cx| t.open_file(&t.root.join("shop/core.py"), window, cx));
                return;
            }

            // The Pythons of this computer. With one of them only the choice is looked at.
            let _ = this.update_in(cx, |t, window, cx| {
                t.bottom = Some(BottomTool::Run);
                // From the test tree it would be the failed test only.
                window.focus(&t.tree_focus);
                t.dispatch(Action::TestPythons, window, cx);
            });
            wait(&this, cx, |t, cx| t.pythons_state(cx).is_some()).await;
            let envs = this.update(cx, |t, cx| t.pythons_state(cx)).ok().flatten().map(|s| s.0).unwrap_or_default();
            let ready = envs.iter().filter(|e| e.1).count();
            check(ready > 0, &format!("interpreters with pytest: {envs:?}"));
            let _ = this.update_in(cx, |t, window, cx| t.smoke_press("enter", window, cx));
            let done = wait(&this, cx, |t, cx| t.pythons_state(cx).is_some_and(|s| s.1)).await;
            let rows = this.update(cx, |t, cx| t.pythons_state(cx)).ok().flatten().map(|s| s.2).unwrap_or_default();
            check(done && rows.iter().any(|r| r.contains("test_bad")), &format!("the table: {rows:?}"));
            let old = envs.iter().any(|(v, r)| *r && ["3.10", "3.11", "3.12"].iter().any(|o| v.starts_with(o)));
            let new = envs.iter().any(|(v, r)| *r && ["3.13", "3.14"].iter().any(|o| v.starts_with(o)));
            if old && new {
                check(rows.get(1).is_some_and(|r| r.contains("test_only_old") && r.contains('✓') && r.contains('✗')), "the test that differs comes first");
            } else {
                eprintln!("smoke-testtimes: SKIP the differences: one side of Python 3.13 is missing here");
            }
            if hold == "pythons" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| t.smoke_press("escape", window, cx));
            if failed {
                std::process::exit(1);
            }
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }
}
