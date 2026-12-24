//! `LITEBRISK_IDE_SMOKE_FAILURE=1` on an empty folder: what the debugger tells about a failure.
//! A value recorded in a loop, "Ignore library files" for exceptions, Copy as Python Code, an
//! error snapshot (its preview, its secrets, the file and the file opened again) and the search
//! for memory leaks in a paused program. Exits with code 1 on a failed check. `=history`,
//! `=snapshot`, `=file`, `=memory` and `=breakpoints` stop there and leave the window open.

use super::debug_many::{paused, wait};
use crate::workspace::page_ui::ReportPage;
use crate::workspace::{Tab, Workspace};
use gpui::{ClipboardItem, Context, Entity, Window};
use keymap::Action;
use run::RunConfig;
use std::time::Duration;

const PROGRAM: &str = "import json
from dataclasses import dataclass
from decimal import Decimal


@dataclass
class Item:
    name: str
    price: Decimal


def load(text):
    try:
        return json.loads(text)
    except ValueError:
        return None


def total(items, password):
    size = 0
    steps = range(5)
    for i in steps:
        size = size + i * i
    load('{bad')
    kept = [Item('x' * i, Decimal(i)) for i in range(2000)]
    return kept[size].missing


total([Item('чай', Decimal('1.50'))], 'hunter-two')
";

/// The report of the open tab: its first lines.
pub(super) fn open_report_text(t: &Workspace, cx: &gpui::App) -> Vec<String> {
    let Some(Tab::Page(p)) = t.active.and_then(|i| t.tabs.get(i)) else { return Vec::new() };
    let Ok(page) = p.view.clone().downcast::<ReportPage>() else { return Vec::new() };
    let page = page.read(cx);
    let rows = page.list.read(cx).lines().iter().map(|l| format!("{} | {} | {}", l.text, l.note, l.cells.join(" "))).collect::<Vec<_>>();
    [format!("{} | {}", page.head, page.note)].into_iter().chain(rows).collect()
}

fn snapshot_page(t: &Workspace) -> Option<Entity<crate::workspace::error_snapshot_ui::SnapshotPage>> {
    let Some(Tab::Page(p)) = t.active.and_then(|i| t.tabs.get(i)) else { return None };
    p.view.clone().downcast().ok()
}

impl Workspace {
    pub(in crate::workspace) fn failure_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = std::env::var("LITEBRISK_IDE_SMOKE_FAILURE").unwrap_or_default();
        let folder = self.root.join("мій код");
        let _ = std::fs::create_dir_all(&folder);
        let app = folder.join("app.py");
        let _ = std::fs::write(&app, PROGRAM);
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-failure: {} {what}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            wait(&this, cx, |t, cx| t.interpreter(cx).is_some()).await;
            let clipboard = cx.update(|_, cx| cx.read_from_clipboard()).ok().flatten();

            // A breakpoint before the loop is entered; exceptions of the project only.
            let _ = this.update_in(cx, |t, window, cx| {
                t.open_file(&app, window, cx);
                if let Some(ed) = t.active_editor().cloned() {
                    ed.update(cx, |e, cx| e.go_to_line(20, cx));
                }
                t.dispatch(Action::ToggleBreakpoint, window, cx);
                t.set_exception_breakpoints(true, true, cx);
                t.set_ignore_libraries(true, cx);
                let cfg = RunConfig::for_file(&t.root, &app);
                t.start_debug(cfg, window, cx);
            });
            if mode == "breakpoints" {
                let _ = this.update(cx, |t, cx| t.open_bp_dialog(cx));
                return;
            }
            check(wait(&this, cx, |t, cx| paused(&t.debug, cx)).await, "the program stops at the breakpoint");
            let row = |t: &Workspace, name: &str, cx: &gpui::App| t.debug.read(cx).vars.iter().position(|r| r.var.name == name);
            check(wait(&this, cx, |t, cx| row(t, "size", cx).is_some()).await, "its variables are shown");
            let _ = this.update(cx, |t, cx| {
                if let Some(i) = row(t, "size", cx) {
                    t.debug.update(cx, |d, cx| d.record_value(i, cx));
                }
            });
            check(wait(&this, cx, |t, cx| t.debug.read(cx).histories.iter().any(|h| h.live)).await, "the values of size are recorded");
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::Resume, window, cx));
            let stopped = wait(&this, cx, |t, cx| paused(&t.debug, cx) && t.debug.read(cx).exception.is_some()).await;
            let error = this.update(cx, |t, cx| t.debug.read(cx).exception.clone()).ok().flatten().unwrap_or_default();
            check(stopped && error.contains("AttributeError"), &format!("json's own exception does not stop it, the project's does: {}", error.lines().next().unwrap_or_default()));
            check(wait(&this, cx, |t, cx| t.debug.read(cx).histories.first().is_some_and(|h| h.history.total >= 4)).await, "the values have come");
            let _ = this.update_in(cx, |t, window, cx| {
                let model = t.debug.clone();
                let id = model.read(cx).histories.first().map_or(0, |h| h.id);
                t.show_value_history(&model, id, window, cx);
            });
            let rows = this.update(cx, |t, cx| open_report_text(t, cx)).unwrap_or_default().join("\n");
            check(["1", "5", "14", "30"].iter().all(|v| rows.lines().any(|l| l.split(" | ").any(|c| c.split(' ').any(|w| w == *v)))), &format!("each pass of the loop is in the list: {rows}"));
            if mode == "history" {
                return;
            }

            // Copy as Python Code.
            check(wait(&this, cx, |t, cx| row(t, "items", cx).is_some()).await, "the variables of the failed call");
            // A locked computer has no clipboard to ask.
            let has_clipboard = this.update(cx, |t, cx| {
                t.status.clear();
                cx.write_to_clipboard(ClipboardItem::new_string("nothing yet".into()));
                let kept = cx.read_from_clipboard().is_some();
                if let Some(i) = row(t, "items", cx) {
                    t.debug.update(cx, |d, cx| d.copy_as_code(i, cx));
                }
                kept
            });
            let copied = wait(&this, cx, |t, _| t.status == "Copied items as Python code").await;
            check(copied, "a list becomes Python code");
            if has_clipboard.unwrap_or(false) {
                let code = cx.update(|_, cx| cx.read_from_clipboard()).ok().flatten().and_then(|c| c.text()).unwrap_or_default();
                check(code.contains("from decimal import Decimal") && code.contains("Item(") && code.contains("'чай'"), &format!("Copy as Python Code: {code}"));
            } else {
                eprintln!("smoke-failure: skipped: the clipboard cannot be read here");
            }

            // The snapshot.
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::SaveErrorSnapshot, window, cx));
            check(wait(&this, cx, |t, _| snapshot_page(t).is_some()).await, "the preview of the snapshot opens");
            let page = this.update(cx, |t, _| snapshot_page(t)).ok().flatten();
            let Some(page) = page else { std::process::exit(1) };
            let json = page.read_with(cx, |p, _| p.snapshot.to_json().unwrap_or_default()).unwrap_or_default();
            let user = std::env::var("USERNAME").or_else(|_| std::env::var("USER")).unwrap_or_default();
            check(!json.contains("hunter-two"), "the password is not in it");
            check(user.is_empty() || !json.contains(&format!("Users\\\\{user}")) && !json.contains(&format!("/home/{user}")), "nor the name of the user in a path");
            let names = page.read_with(cx, |p, _| p.snapshot.frames.iter().map(|f| format!("{} {}:{}", f.name, f.file, f.line + 1)).collect::<Vec<_>>()).unwrap_or_default();
            check(names.first().is_some_and(|f| f.starts_with("total") && f.contains("app.py:26")), &format!("its functions: {names:?}"));
            let _ = page.update(cx, |p, cx| {
                let items = p.rows_for_smoke().iter().position(|r| r.starts_with("items"));
                p.fold(items.unwrap_or(0), cx);
            });
            let rows = page.read_with(cx, |p, _| p.rows_for_smoke()).unwrap_or_default();
            check(rows.iter().any(|r| r.starts_with("  ") && r.contains("чай")), &format!("a value unfolds: {:?}", rows.iter().take(6).collect::<Vec<_>>()));
            check(rows.iter().any(|r| r.starts_with("password") && r.contains("•••")), "the hidden value says so");
            if mode == "snapshot" {
                return;
            }
            let file = this.update(cx, |t, _| t.root.join("помилка 1.lbsnap")).unwrap_or_default();
            let _ = this.update(cx, |t, cx| t.write_snapshot(&page, file.clone(), cx));
            check(wait(&this, cx, |_, cx| !page.read(cx).unsaved).await && file.is_file(), "the file is written");
            let first = page.read_with(cx, |p, _| p.snapshot.clone()).ok();
            let _ = this.update_in(cx, |t, window, cx| t.open_file(&file, window, cx));
            check(wait(&this, cx, |t, _| snapshot_page(t).is_some_and(|p| p != page)).await, "the file opens as a snapshot");
            let again = this.update(cx, |t, cx| snapshot_page(t).map(|p| (p.read(cx).snapshot.clone(), p.read(cx).unsaved))).ok().flatten();
            check(again.is_some_and(|(s, unsaved)| Some(s) == first && !unsaved), "with all that was saved");
            if mode == "file" {
                return;
            }
            // Files that are not one.
            for (name, text) in [("broken.lbsnap", "{\"version\": 1"), ("other.lbsnap", "[1, 2]"), ("newer.lbsnap", "{\"version\": 9999}"), ("empty.lbsnap", "")] {
                let path = file.with_file_name(name);
                let _ = std::fs::write(&path, text);
                let tabs = this.update(cx, |t, _| t.tabs.len()).unwrap_or(0);
                let _ = this.update_in(cx, |t, window, cx| t.open_file(&path, window, cx));
                pause(700).await;
                check(this.update(cx, |t, _| t.tabs.len()).unwrap_or(0) == tabs, &format!("{name} is refused"));
            }

            // Memory of the paused program: the second snapshot, two steps later.
            let _ = this.update_in(cx, |t, window, cx| {
                t.dispatch(Action::FindMemoryLeaks, window, cx);
                t.memory_snapshot(true, window, cx);
            });
            check(wait(&this, cx, |t, cx| t.memory_for_smoke(cx).0).await, "the first memory snapshot");
            let _ = this.update_in(cx, |t, window, cx| {
                t.debug.update(cx, |d, cx| {
                    d.input = "setattr(__import__('builtins'), 'leak', [Item('n%d' % i, Decimal(i)) for i in range(500)])".into();
                    d.evaluate_input(cx);
                });
                window.refresh();
            });
            pause(1500).await;
            let _ = this.update_in(cx, |t, window, cx| t.memory_snapshot(false, window, cx));
            wait(&this, cx, |t, cx| !t.memory_for_smoke(cx).1.is_empty() || t.memory_for_smoke(cx).2.is_some()).await;
            let (_, rows, error) = this.update(cx, |t, cx| t.memory_for_smoke(cx)).unwrap_or_default();
            check(rows.iter().any(|r| r.contains("Item +500 ")), &format!("500 more objects of a class: {:?} {error:?}", rows.iter().take(8).collect::<Vec<_>>()));
            if mode == "memory" {
                return;
            }
            let _ = cx.update(|_, cx| cx.write_to_clipboard(clipboard.unwrap_or_else(|| ClipboardItem::new_string(String::new()))));
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::Stop, window, cx));
            wait(&this, cx, |t, cx| t.debug.read(cx).session.is_none()).await;
            eprintln!("smoke-failure: {}", if failed { "FAILED" } else { "OK" });
            if failed {
                std::process::exit(1);
            }
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }
}
