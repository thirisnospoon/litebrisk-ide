//! `LITEBRISK_IDE_SMOKE_CODEWORK=1` on an empty scratch folder: Search and Replace Structurally,
//! import cycles, types from a run, Explain This Code, Pin Fragment and Focus Mode, on a small
//! project with CRLF, broken, empty and non-ASCII files made here. Exits with code 1 on a failed
//! check. `=dialog`, `=hits`, `=cycles`, `=types`, `=explain`, `=pin` and `=focus` stop there with
//! the window open.

use crate::editor::Editor;
use crate::workspace::quality_ui::Report;
use crate::workspace::{BottomTool, Workspace};
use gpui::{AsyncWindowContext, Context, Entity, Focusable, WeakEntity, Window};
use keymap::Action;
use std::path::Path;
use std::time::Duration;

const FILES: &str = "import os\n\n\ndef read(path):\n    # as it is\n    data = open(path)\n    return data.read()\n\n\ndef safe(path):\n    with open(path) as f:\n        return f.read()\n\n\ndef check(value, найменування):\n    if value == None:  # nothing\n        return найменування == None\n    text = 'value == None'\n    return text\n";
const MODELS: &str = "from __future__ import annotations\n\nfrom shop.orders import Order\n\n\nclass User:\n    def last(self) -> Order:\n        return self.orders[-1]\n";
const ORDERS: &str = "from shop.models import User\n\n\nclass Order(object):\n    owner = User\n";
const CALLS: &str = "def total(prices, vat=None):\n    return sum(prices) * (1 + (vat or 0))\n\n\ndef once(name):\n    return name.upper()\n\n\nif __name__ == '__main__':\n    for i in range(5):\n        total([1.5, 2.5], i)\n    once('таємниця-4711')\n";
const DENSE: &str = "import os\n\n\ndef pick(rows, limit):\n    best = [r.name for r in rows if r.score > limit]\n    head, *rest = best\n    return rest[::-1]\n\n\nclass Box:\n    size = 1\n\n    @property\n    def area(self):\n        def inner():\n            return self.size\n        return inner()\n";

fn write(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    let _ = path.parent().map(std::fs::create_dir_all);
    if let Err(e) = std::fs::write(&path, text) {
        eprintln!("smoke-codework: cannot write {rel}: {e}");
    }
}

fn read(root: &Path, rel: &str) -> String {
    std::fs::read_to_string(root.join(rel)).unwrap_or_default()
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

/// The rows of the open report.
fn shown(t: &Workspace, cx: &gpui::App) -> Vec<String> {
    t.report_lines(cx).iter().map(|l| format!("{} | {}", l.text, l.note)).collect()
}

fn text(t: &Workspace, cx: &gpui::App) -> String {
    t.active_editor().map(|e| e.read(cx).text_string().replace("\r\n", "\n")).unwrap_or_default()
}

/// Puts the caret (or a selection up to `to`) where `from` is, with the editor focused.
fn select(t: &Workspace, from: &str, to: &str, window: &mut Window, cx: &mut Context<Workspace>) -> Option<Entity<Editor>> {
    let ed = t.active_editor().cloned()?;
    let whole = ed.read(cx).text_string();
    let chars = |b: usize| whole[..b].chars().count();
    let a = whole.find(from)?;
    let z = if to.is_empty() { a } else { a + whole[a..].find(to)? + to.len() };
    window.focus(&ed.read(cx).focus_handle(cx));
    ed.update(cx, |e, cx| e.select_for_smoke(chars(a), chars(z), window, cx));
    Some(ed)
}

impl Workspace {
    pub(in crate::workspace) fn codework_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        write(&root, "pyproject.toml", "[project]\nname = \"shop\"\nversion = \"1\"\nrequires-python = \">=3.10\"\n");
        write(&root, "shop/__init__.py", "");
        write(&root, "shop/файли і.py", &FILES.replace('\n', "\r\n"));
        write(&root, "shop/broken.py", "def f(:\n    x == None\n");
        write(&root, "shop/models.py", &MODELS.replace('\n', "\r\n"));
        write(&root, "shop/orders.py", ORDERS);
        write(&root, "виклики.py", CALLS);
        write(&root, "dense.py", DENSE);
        let list = std::sync::Arc::new(project::FileList::scan(&root));
        self.files = Some(list);
        self.open_file(&root.join("shop/файли і.py"), window, cx);
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_CODEWORK").unwrap_or_default();
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-codework: {} {what}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            wait(&this, cx, 20, |t, cx| t.interpreter(cx).is_some()).await;

            // --- Structure ---
            if hold == "dialog" {
                let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::ReplaceStructurally, window, cx));
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| {
                t.structural_set(false, ["f($x$", "", ""], window, cx);
                check(t.structural_message().is_some_and(|m| m.contains("not Python")), "a pattern that is no code says so");
                t.structural_set(false, ["$x$", "", ""], window, cx);
                check(t.structural_message().is_some(), "a pattern for everything is refused");
                t.structural_set(false, ["nowhere_at_all($x$)", "", ""], window, cx);
            });
            check(wait(&this, cx, 20, |t, _| t.structural_message().is_some_and(|m| m.starts_with("Nothing found"))).await, "nothing found keeps the dialog");
            let _ = this.update_in(cx, |t, window, cx| {
                // The scan at the start may have ended before the files were there.
                t.files = Some(std::sync::Arc::new(project::FileList::scan(&root)));
                t.structural_set(false, ["open($path$)", "not inside with header", ""], window, cx);
            });
            let found = wait(&this, cx, 20, |t, _| !t.structural_busy() && t.structural_hits().is_some()).await;
            let hits = this.update(cx, |t, _| t.structural_hits()).ok().flatten();
            check(found && hits.as_deref() == Some(&["shop/файли і.py:6".to_string()]), &format!("open() that is not in a with: {hits:?} {:?}", this.update(cx, |t, _| t.structural_message()).ok().flatten()));

            // Replacing: in the open editor in one undo step, in closed files on disk.
            write(&root, "closed.py", "a = b == None  # тут\r\nc = d == None\r\n");
            let _ = this.update_in(cx, |t, window, cx| {
                t.files = Some(std::sync::Arc::new(project::FileList::scan(&root)));
                t.structural_set(true, ["$x$ == None", "", "$x$ is None"], window, cx);
            });
            wait(&this, cx, 20, |t, _| !t.structural_busy() && t.structural_hits().is_some_and(|h| h.len() > 1)).await;
            let hits = this.update(cx, |t, _| t.structural_hits()).ok().flatten().unwrap_or_default();
            check(hits.iter().filter(|h| !h.starts_with("shop/broken")).count() == 4, &format!("comparisons with None, not the one in a string: {hits:?}"));
            if hold == "hits" {
                return;
            }
            // The file changes after the search: its places are no longer known.
            write(&root, "closed.py", "# new\r\na = b == None  # тут\r\nc = d == None\r\n");
            let _ = this.update_in(cx, |t, window, cx| t.replace_structural(true, window, cx));
            wait(&this, cx, 20, |t, cx| !t.structural_busy() && text(t, cx).contains("if value is None:  # nothing")).await;
            check(read(&root, "closed.py").contains("d == None"), "a file that changed since the search is left alone");
            let again = wait(&this, cx, 20, |t, _| t.structural_hits().is_some_and(|h| h.iter().any(|h| h == "closed.py:2") && !h.iter().any(|h| h.contains("файли")))).await;
            check(again, "the list shows what is left, at its new place");
            let _ = this.update_in(cx, |t, window, cx| t.replace_structural(true, window, cx));
            wait(&this, cx, 20, |t, _| !t.structural_busy() && read(&root, "closed.py").contains("d is None")).await;
            check(read(&root, "closed.py") == "# new\r\na = b is None  # тут\r\nc = d is None\r\n", "a closed file keeps its line ends and comments");
            check(read(&root, "shop/broken.py") == "def f(:\n    x == None\n", "a file with errors is not touched");
            let _ = this.update_in(cx, |t, window, cx| {
                check(text(t, cx).contains("text = 'value == None'") && text(t, cx).contains("найменування is None"), "the open file is replaced in the editor");
                select(t, "import os", "", window, cx);
                t.dispatch(Action::Undo, window, cx);
                check(text(t, cx) == FILES, "one Undo takes all of it back");
            });

            // --- Import cycles ---
            let _ = this.update_in(cx, |t, window, cx| t.open_report(Report::Cycles, window, cx));
            wait(&this, cx, 30, |t, _| !t.report_running(Report::Cycles)).await;
            let rows = this.update(cx, |t, cx| shown(t, cx)).unwrap_or_default();
            check(
                rows.iter().any(|r| r.contains("shop/models.py:3  from shop.orders import Order") && r.contains("cheapest to move")) && rows.iter().any(|r| r.contains("shop/orders.py:1")),
                &format!("the circle with its imports: {rows:?}"),
            );
            if hold == "cycles" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| {
                t.move_first_import("shop/models.py", window, cx);
            });
            let moved = wait(&this, cx, 20, |t, cx| !t.report_running(Report::Cycles) && shown(t, cx).is_empty() && read(&root, "shop/models.py").contains("TYPE_CHECKING")).await;
            let now = read(&root, "shop/models.py");
            check(moved && now.contains("if TYPE_CHECKING:\r\n    from shop.orders import Order\r\n\r\n\r\nclass User"), &format!("Move Import takes the circle apart: {now:?}"));

            // --- Types from a run ---
            let _ = this.update_in(cx, |t, window, cx| {
                t.open_file(&root.join("виклики.py"), window, cx);
                t.runs.file.selected = None;
                t.dispatch(Action::CollectTypes, window, cx);
            });
            let got = wait(&this, cx, 60, |t, _| !t.report_running(Report::Typed) && t.seen_shown().len() == 2).await;
            let offers = this.update(cx, |t, _| t.seen_shown()).unwrap_or_default();
            let has = |name: &str, calls: u64, on: bool| offers.iter().any(|o| o.0.starts_with(name) && o.1 == calls && o.2 == on);
            check(got && has("total(prices: list[float], vat: int", 5, true) && has("once(name: str) -> str", 1, false), &format!("types of a run, one call is not chosen: {offers:?}"));
            let state = run::seen_types::out_file(&root);
            let files: Vec<_> = state.parent().and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten().filter(|f| f.file_name().to_string_lossy().starts_with("seen-types")).collect();
            let kept = files.iter().any(|f| std::fs::read_to_string(f.path()).is_ok_and(|t| t.contains("4711")));
            check(!files.is_empty() && !kept, "the types are kept, no value is");
            if hold == "types" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| t.add_seen(window, cx));
            let added = wait(&this, cx, 20, |t, cx| text(t, cx).contains("def total(prices: list[float], vat: int")).await;
            let now = this.update(cx, |t, cx| text(t, cx)).unwrap_or_default();
            check(added && now.contains("def once(name):"), &format!("Add Annotations writes the chosen ones: {:?}", now.lines().next()));

            // --- Explain ---
            let _ = this.update_in(cx, |t, window, cx| {
                t.open_file(&root.join("dense.py"), window, cx);
                let Some(ed) = select(t, "for r in", "", window, cx) else { return check(false, "dense.py is open") };
                check(t.explain_item(&ed, cx).is_some_and(|i| i.label.contains("List comprehension")), "Alt+Enter offers to explain a comprehension");
                t.dispatch(Action::ExplainCode, window, cx);
                let doc = ed.read(cx).doc_shown_text().0.unwrap_or_default();
                check(doc.contains("`r` from `rows`") || doc.contains("r from rows"), &format!("the steps with the names of the code: {doc:?}"));
            });
            if hold == "explain" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| {
                let Some(ed) = select(t, "import os", "", window, cx) else { return };
                check(t.explain_item(&ed, cx).is_none(), "nothing is said about a plain line");
            });

            // --- Pin Fragment ---
            let _ = this.update_in(cx, |t, window, cx| {
                select(t, "import os", "", window, cx);
                t.dispatch(Action::PinFragment, window, cx);
                check(t.pinned_shown().is_none(), "outside a function and with no selection nothing is pinned");
                let ed = select(t, "    best = ", "limit]", window, cx);
                check(ed.is_some_and(|e| t.pin_item(&e, cx).is_some()), "Alt+Enter offers to pin a selection");
                t.dispatch(Action::PinFragment, window, cx);
                check(t.pinned_shown().is_some_and(|p| p.0 == "dense.py:5-5" && p.1 == ["best = [r.name for r in rows if r.score > limit]"]), &format!("the line is pinned: {:?}", t.pinned_shown()));
                select(t, "for r in", "", window, cx);
                t.dispatch(Action::PinFragment, window, cx);
                check(t.pinned_shown().is_some_and(|p| p.0 == "dense.py:4-7"), &format!("without a selection the function: {:?}", t.pinned_shown().map(|p| p.0)));
                if let Some(ed) = t.active_editor().cloned() {
                    let now = ed.read(cx).text_string().replace("import os", "import os\nimport ім_я").replace("limit]", "ліміт]");
                    ed.update(cx, |e, cx| e.replace_all_text(&now, cx));
                }
            });
            let followed = wait(&this, cx, 5, |t, _| t.pinned_shown().is_some_and(|p| p.0 == "dense.py:5-8" && p.1[1].contains("ліміт"))).await;
            let now = this.update(cx, |t, _| t.pinned_shown()).ok().flatten();
            check(followed, &format!("it follows the edits: {now:?}"));
            let _ = this.update_in(cx, |t, window, cx| {
                t.save_all(cx);
                t.open_file(&root.join("shop/orders.py"), window, cx);
                check(t.pinned_shown().is_some(), "it stays with another file");
            });
            if hold == "pin" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| {
                let dense = t.editors().find(|e| e.read(cx).path.as_deref().is_some_and(|p| p.ends_with("dense.py"))).cloned();
                if let Some(e) = dense {
                    t.close_editor(&e, window, cx);
                }
            });
            // Closed, changed on disk, opened again; then cut out.
            write(&root, "dense.py", &format!("# one\n# two\n{DENSE}"));
            cx.background_executor().timer(Duration::from_millis(300)).await;
            let _ = this.update_in(cx, |t, window, cx| t.open_file(&root.join("dense.py"), window, cx));
            let found = wait(&this, cx, 5, |t, _| t.pinned_shown().is_some_and(|p| p.0 == "dense.py:6-9" && !p.2)).await;
            let now = this.update(cx, |t, _| t.pinned_shown()).ok().flatten();
            check(found, &format!("found again in a file changed meanwhile: {now:?}"));
            let _ = this.update_in(cx, |t, window, cx| {
                if let Some(ed) = select(t, "def pick", "::-1]", window, cx) {
                    ed.update(cx, |e, cx| e.replace_all_text("x = 1\n", cx));
                }
            });
            check(wait(&this, cx, 5, |t, _| t.pinned_shown().is_some_and(|p| p.2 && p.1.len() == 4)).await, "cut out, it is shown as it was and says so");
            let _ = this.update_in(cx, |t, window, cx| {
                if let Some(ed) = t.active_editor().cloned() {
                    window.focus(&ed.read(cx).focus_handle(cx));
                }
                t.dispatch(Action::Undo, window, cx);
            });
            check(wait(&this, cx, 5, |t, _| t.pinned_shown().is_some_and(|p| !p.2)).await, "Undo brings it back");
            let _ = this.update_in(cx, |t, _, cx| {
                t.fold_pinned(true, cx);
                t.unpin(cx);
                check(t.pinned_shown().is_none(), "the cross takes it away");
            });

            // --- Focus Mode ---
            let bright = |t: &Workspace, cx: &gpui::App| t.active_editor().and_then(|e| e.read(cx).bright_lines());
            let _ = this.update_in(cx, |t, window, cx| {
                t.bottom = None;
                check(bright(t, cx).is_none(), "Focus Mode is off");
                select(t, "return self.size", "", window, cx);
                t.dispatch(Action::ToggleFocusMode, window, cx);
            });
            check(wait(&this, cx, 5, |t, cx| bright(t, cx) == Some((14, 18))).await, &format!("the method with its decorator stays bright: {:?}", this.update(cx, |t, cx| bright(t, cx)).ok()));
            if hold == "focus" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| select(t, "size = 1", "", window, cx).is_some());
            check(wait(&this, cx, 5, |t, cx| bright(t, cx) == Some((11, 18))).await, "in a class the class");
            let _ = this.update_in(cx, |t, window, cx| select(t, "import os", "", window, cx).is_some());
            check(wait(&this, cx, 5, |t, cx| bright(t, cx).is_none()).await, "outside of both everything");
            let _ = this.update_in(cx, |t, window, cx| {
                t.dispatch(Action::ToggleFocusMode, window, cx);
                check(!settings::focus_mode(), "the switch turns it off");
                t.bottom = Some(BottomTool::Problems);
            });
            eprintln!("smoke-codework: {}", if failed { "FAILED" } else { "OK" });
            if failed {
                std::process::exit(1);
            }
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }
}
