//! `LITEBRISK_IDE_SMOKE_QUALITY=1` on an empty scratch folder: the reports of Inspect Code
//! (unused, typed, complex code, a newer Python), Slow Imports, Compare Speed, the tests for
//! the changes and unreliable tests, on a small project with CRLF and non-ASCII names in a Git
//! repository made here. Never run it on a real project: it commits there. Exits with code 1
//! on a failed check. `=unused`, `=typed`, `=complexity`, `=upgrade`, `=imports`, `=speed`,
//! `=tests` and `=unreliable` stop there with the window open.

use super::git::sh;

use crate::workspace::quality_ui::Report;
use crate::workspace::{BottomTool, PopupKind, Workspace};
use gpui::{AsyncWindowContext, Context, WeakEntity, Window};
use keymap::Action;
use quality::speed::Verdict;
use std::path::Path;
use std::time::Duration;

const CORE: &str = "\"\"\"Prices.\"\"\"\nfrom typing import List, Optional\n\n\ndef total(prices: List[float], vat: Optional[float] = None) -> float:\n    return sum(prices) * (1 + (vat or 0))\n\n\ndef забутий():\n    return 'зайве'\n\n\ndef tangled(a, b):\n    for x in a:\n        if x:\n            for y in b:\n                if y and x > y:\n                    while y:\n                        y -= 1\n    return a\n";
const MAIN: &str = "import json\nimport slow_used\nimport slow_unused\nfrom shop.core import tangled, total\n\n\ndef report(rows):\n    return slow_used.dump(rows)\n\n\nif __name__ == '__main__':\n    print(json.dumps(total([1.0])), report([1]), tangled([1], [2]))\n";
const SLOW: &str = "import time\ntime.sleep(0.05)\n\n\ndef dump(rows):\n    return str(rows)\n";
const TESTS: &str = "from pathlib import Path\n\nfrom shop.core import total\n\n\ndef test_total():\n    assert total([1.0, 2.0]) == 3.0\n\n\ndef test_flaky():\n    count = Path(__file__).with_name('count.txt')\n    n = int(count.read_text()) if count.exists() else 0\n    count.write_text(str(n + 1))\n    assert n % 3 != 2, 'every third run'\n";
const SPEED: &str = "import time\n\n\ndef quick():\n    return 1\n\n\ndef slow():\n    time.sleep(0.002)\n    return 1\n";

fn write(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    let _ = path.parent().map(std::fs::create_dir_all);
    if let Err(e) = std::fs::write(&path, text) {
        eprintln!("smoke-quality: cannot write {rel}: {e}");
    }
}

async fn wait(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext, seconds: usize, until: impl Fn(&Workspace, &gpui::App) -> bool) -> bool {
    for _ in 0..seconds * 10 {
        if this.update(cx, |t, cx| until(t, cx)).unwrap_or(false) {
            return true;
        }
        cx.background_executor().timer(Duration::from_millis(100)).await;
    }
    false
}

/// The rows of the open report, indented.
fn shown(t: &Workspace, cx: &gpui::App) -> Vec<String> {
    t.report_lines(cx).iter().map(|l| format!("{}{} | {}", " ".repeat(l.depth), l.text, l.note)).collect()
}

fn popup(t: &Workspace) -> Vec<(String, String)> {
    t.problems.intents.iter().map(|i| (i.label.clone(), i.detail.clone())).collect()
}

impl Workspace {
    pub(in crate::workspace) fn quality_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        write(&root, ".gitignore", "__pycache__/\n.pytest_cache/\ntests/count.txt\n");
        write(&root, "pyproject.toml", "[project]\nname = \"shop\"\nversion = \"1\"\nrequires-python = \">=3.9\"\n");
        write(&root, "shop/__init__.py", "");
        write(&root, "shop/core.py", &CORE.replace('\n', "\r\n"));
        write(&root, "shop/старе.py", "import telnetlib\n");
        write(&root, "main.py", MAIN);
        write(&root, "slow_used.py", SLOW);
        write(&root, "slow_unused.py", "import time\ntime.sleep(0.05)\n");
        write(&root, "speed.py", SPEED);
        write(&root, "tests/test_core.py", TESTS);
        write(&root, "tests/test_other.py", "def test_other():\n    assert True\n");
        sh(&root, &["init", "-q", "-b", "main"]);
        sh(&root, &["config", "user.name", "Smoke"]);
        sh(&root, &["config", "user.email", "smoke@example.com"]);
        sh(&root, &["config", "core.autocrlf", "false"]);
        sh(&root, &["add", "-A"]);
        sh(&root, &["commit", "-q", "-m", "start"]);
        if let Some(repo) = git::Repo::discover(&root) {
            self.set_git(Some(crate::workspace::git_ui::Git::new(repo, cx)), cx);
            self.refresh_git(cx);
        }
        self.open_file(&root.join("main.py"), window, cx);
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_QUALITY").unwrap_or_default();
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-quality: {} {what}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            wait(&this, cx, 20, |t, cx| t.interpreter(cx).is_some()).await;

            // Inspect Code: the reports.
            for report in Report::ALL {
                let _ = this.update_in(cx, |t, window, cx| t.open_report(report, window, cx));
                let started = std::time::Instant::now();
                let done = wait(&this, cx, 30, |t, _| !t.report_running(report)).await;
                let took = started.elapsed().as_millis();
                let rows = this.update(cx, |t, cx| shown(t, cx)).unwrap_or_default();
                let has = |s: &str| rows.iter().any(|r| r.contains(s));
                let good = match report {
                    Report::Unused => has("function забутий | shop/core.py:9") && !has("function total") && !has("tangled") && !has("test_total"),
                    Report::Typed => has("Project") && has("core.py"),
                    Report::Complexity => rows.get(1).is_some_and(|r| r.starts_with("tangled")),
                    Report::HotSpots => has("core.py") && has("a guess"),
                    // Asked for, not in ALL.
                    Report::Update => true,
                    Report::Upgrade => has("telnetlib") && has("UP045") && has("UP035") && has("shop/core.py"),
                    // smoke-codework makes some.
                    Report::Cycles => rows.is_empty(),
                    // Its own smoke is WEBAPI.
                    Report::Deploy => rows.is_empty(),
                };
                check(done && good, &format!("{report:?} finds what is there in {took} ms: {:?}", &rows[..rows.len().min(12)]));
                if hold == report.id().trim_start_matches("pr-") {
                    return;
                }
            }

            // The upgrade is one undo step in an open file, and keeps its line ends.
            let core = root.join("shop/core.py");
            let _ = this.update_in(cx, |t, window, cx| {
                t.open_file(&core, window, cx);
                t.open_report(Report::Upgrade, window, cx);
                t.apply_upgrade(window, cx);
            });
            let text = |t: &Workspace, cx: &gpui::App| t.active_editor().map(|e| e.read(cx).text_string()).unwrap_or_default();
            check(wait(&this, cx, 30, |t, cx| text(t, cx).contains("prices: list[float], vat: float | None")).await, "Apply rewrites an open file");
            let _ = this.update_in(cx, |t, window, cx| {
                check(!text(t, cx).contains("from typing"), "and removes the import it left unused");
                if let Some(e) = t.active_editor().cloned() {
                    window.focus(&gpui::Focusable::focus_handle(e.read(cx), cx));
                }
                t.dispatch(Action::Undo, window, cx);
                check(text(t, cx).replace("\r\n", "\n") == CORE, "one Undo takes all of it back");
            });
            wait(&this, cx, 30, |t, _| !t.report_running(Report::Upgrade)).await;

            // Slow imports.
            let _ = this.update_in(cx, |t, window, cx| {
                t.open_file(&root.join("main.py"), window, cx);
                t.dispatch(Action::SlowImports, window, cx);
            });
            let measured = wait(&this, cx, 70, |t, _| t.measured_imports().is_some()).await;
            let found = this.update(cx, |t, _| t.measured_imports()).ok().flatten();
            let advice = |name: &str| found.as_ref()?.as_ref().ok()?.iter().find(|m| m.name == name)?.advice;
            check(measured && advice("slow_unused").is_some() && advice("slow_used").is_some(), &format!("Slow Imports: {:?} {:?}", advice("slow_unused"), advice("slow_used")));
            if let Some(Err(e)) = &found {
                eprintln!("smoke-quality: {e}");
            }
            if hold == "imports" {
                return;
            }

            // Two functions selected: the fast one wins, and nothing runs before Compare.
            let _ = this.update_in(cx, |t, window, cx| {
                t.open_file(&root.join("speed.py"), window, cx);
                if let Some(e) = t.active_editor().cloned() {
                    let at = SPEED.find("def quick").unwrap_or(0);
                    e.update(cx, |e, cx| e.select_for_smoke(at, SPEED.chars().count(), window, cx));
                    check(t.speed_item(&e, cx).is_some(), "Alt+Enter offers to compare two functions");
                }
                t.compare_speed(window, cx);
                check(t.speed_result().is_none(), "the dialog waits for Compare");
                t.smoke_press("ctrl-enter", window, cx);
            });
            let compared = wait(&this, cx, 60, |t, _| t.speed_result().is_some()).await;
            let result = this.update(cx, |t, _| t.speed_result()).ok().flatten();
            let faster = matches!(&result, Some(Ok(c)) if matches!(c.verdict, Verdict::Faster { b: false, times, .. } if times > 5.0));
            check(compared && faster, &format!("Compare Speed: {result:?}"));
            if hold == "speed" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| {
                t.smoke_press("escape", window, cx);
                check(t.speed.is_none(), "Esc closes the dialog");
            });

            // Tests for the changes: only what uses the changed function.
            write(&root, "shop/core.py", &CORE.replace("vat or 0", "vat or 0.0").replace('\n', "\r\n"));
            let _ = this.update_in(cx, |t, window, cx| {
                t.reload_all_from_disk(window, cx);
                t.dispatch(Action::TestChanges, window, cx);
            });
            let listed = wait(&this, cx, 30, |t, _| t.popup.as_ref().is_some_and(|p| p.kind == PopupKind::Intentions) && !t.problems.intents.is_empty()).await;
            let items = this.update(cx, |t, _| popup(t)).unwrap_or_default();
            check(listed && items.first().is_some_and(|i| i.0 == "Run 1 of 3 tests"), &format!("the tests for the changes: {items:?}"));
            check(items.iter().any(|i| i.0 == "tests/test_core.py::test_total") && !items.iter().any(|i| i.0.contains("test_other")), "each with its reason");
            if hold == "tests" {
                return;
            }

            // Before Commit chooses by the committed files.
            let target = std::rc::Rc::new(std::cell::RefCell::new(None));
            let (got, other) = (target.clone(), target.clone());
            let _ = this.update_in(cx, |t, window, cx| {
                t.popup = None;
                let keep = move |_: &mut Workspace, cfg: Result<Option<run::RunConfig>, String>, _: &mut Window, _: &mut Context<Workspace>| {
                    got.replace(Some(cfg.map(|c| c.map(|c| c.target))));
                };
                t.commit_tests(vec!["shop/core.py".into()], keep, window, cx);
            });
            wait(&this, cx, 30, move |_, _| other.borrow().is_some()).await;
            let target = target.take();
            check(target == Some(Ok(Some("\"tests/test_core.py::test_total\"".into()))), &format!("Before Commit runs only the tests of the committed file: {target:?}"));

            // A test that fails every third time, repeated: the tree groups its runs and marks it.
            let _ = this.update_in(cx, |t, window, cx| {
                t.popup = None;
                let cfg = t.smoke_repeat_config("tests/test_core.py::test_flaky", 6);
                t.run_config(cfg, window, cx);
            });
            let marked = wait(&this, cx, 60, |t, cx| t.runs.panel.as_ref().is_some_and(|p| p.read(cx).unreliable.contains_key("tests/test_core.py::test_flaky"))).await;
            let mark = this.update(cx, |t, cx| t.runs.panel.as_ref().map(|p| p.read(cx).unreliable.clone())).ok().flatten();
            check(marked, &format!("a repeated test that failed at times is marked: {mark:?}"));
            if hold == "unreliable" {
                return;
            }

            // Nothing to measure, and an untrusted project.
            let _ = this.update_in(cx, |t, window, cx| {
                t.bottom = Some(BottomTool::Problems);
                t.compare_speed_of("", " \n", window, cx);
                t.smoke_press("ctrl-enter", window, cx);
                let empty = matches!(t.speed_result(), Some(Err(_)));
                check(empty, "two empty variants are not measured");
                t.smoke_press("escape", window, cx);
                platform::trust::set_restricted(true);
                t.compare_speed_of("1 + 1", "2 + 2", window, cx);
                t.smoke_press("ctrl-enter", window, cx);
                check(t.speed.as_ref().is_some_and(|d| !d.busy()) && t.speed_result().is_none(), "an untrusted project runs nothing");
                platform::trust::set_restricted(false);
            });
            eprintln!("smoke-quality: {}", if failed { "FAILED" } else { "OK" });
            if failed {
                std::process::exit(1);
            }
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }
}
