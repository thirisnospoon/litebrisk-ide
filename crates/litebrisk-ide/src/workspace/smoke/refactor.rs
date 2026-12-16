//! `LITEBRISK_IDE_SMOKE_REFACTOR=1` (on an empty folder: writes `refactor.py`): the
//! refactorings through the UI. Extract Method on a block with an early `return` through the
//! end of the function; Inline Function on a function of several statements (all calls,
//! the `def` removed); Change Signature renaming a parameter (`value as amount`) in the body
//! and in a keyword argument of a call; the class refactorings: Pull Members Up, Push Members
//! Down, Extract Superclass and Copy Class (F5) on classes in the same file. Change Signature
//! needs ty; without it the status says so. Exits with code 1 when a check fails.

use crate::workspace::Workspace;
use gpui::{AsyncWindowContext, Context, WeakEntity, Window};
use keymap::Action;
use std::time::{Duration, Instant};

const SRC: &str = "def size(a):
    b = a * 2
    if b > 10:
        return 'big'
    print(b)
    return 'small'


def area(w, h):
    s = w * h
    print(s)
    return s


def scale(value, k=2):
    return value * k


def main(n):
    x = area(n, 2)
    print(size(x), scale(value=n), scale(3))


class Shape:
    def name(self):
        return 'shape'


class Square(Shape):
    side = 1

    def perimeter(self):
        return 4 * self.side
";

impl Workspace {
    pub(in crate::workspace) fn refactorings_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let t0 = Instant::now();
        let file = self.root.join("refactor.py");
        if let Err(e) = std::fs::write(&file, SRC) {
            eprintln!("smoke-refactor: cannot write {}: {e}", file.display());
            return;
        }
        self.open_file(&file, window, cx);
        let Some(ed) = self.active_editor().cloned() else { return };
        let bg = cx.background_executor().clone();
        cx.spawn_in(window, async move |this, cx| {
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            let wait = async |this: &WeakEntity<Self>, cx: &mut AsyncWindowContext, f: &dyn Fn(&Self, &gpui::App) -> bool| {
                for _ in 0..200 {
                    if this.update(cx, |this, cx| f(this, cx)).unwrap_or(true) {
                        return true;
                    }
                    pause(50).await;
                }
                false
            };
            use crate::workspace::lsp_ui::TyState;
            wait(&this, cx, &|this, _| this.lsp.state != TyState::Unknown && this.lsp.state != TyState::Starting).await;
            let ty = this.update(cx, |this, _| this.lsp.ty().is_some()).unwrap_or(false);
            eprintln!("smoke-refactor: ty {ty}");
            let text = |this: &WeakEntity<Self>, cx: &mut AsyncWindowContext| this.update(cx, |_, cx| ed.read(cx).text_string()).unwrap_or_default();
            let mut ok = true;

            // Extract Method: from `if b > 10:` through the final return.
            let _ = this.update_in(cx, |this, window, cx| {
                let t = ed.read(cx).text_string();
                let (a, z) = (t.find("    if b > 10").unwrap_or(0), t.find("'small'").map_or(0, |i| i + 7));
                ed.update(cx, |e, cx| e.select_for_smoke(a, z, window, cx));
                this.dispatch(Action::ExtractMethod, window, cx);
                eprintln!("smoke-refactor: Extract Method -> {:?}", this.status);
            });
            let t = text(&this, cx);
            let extracted = t.contains("    return extracted(b)\n")
                && t.contains("def extracted(b):\n    if b > 10:\n        return 'big'\n    print(b)\n    return 'small'\n");
            eprintln!("smoke-refactor: extract early return {}", if extracted { "ok" } else { "FAIL" });
            ok &= extracted;

            // Inline Function `area` (three statements) at its `def`: all calls, def removed.
            let _ = this.update_in(cx, |this, window, cx| {
                let t = ed.read(cx).text_string();
                let at = t.find("def area").map_or(0, |i| i + 5);
                ed.update(cx, |e, cx| e.select_for_smoke(at, at, window, cx));
                this.dispatch(Action::Inline, window, cx);
                let items: Vec<String> = this.popup.as_ref().map(|p| p.items.iter().map(|i| i.label.clone()).collect()).unwrap_or_default();
                eprintln!("smoke-refactor: Inline -> {:?}, {items:?}", this.status);
                this.smoke_press("enter", window, cx);
            });
            pause(200).await;
            let t = text(&this, cx);
            let inlined = !t.contains("def area") && t.contains("def main(n):\n    s = n * 2\n    print(s)\n    x = s\n");
            eprintln!("smoke-refactor: inline function {}", if inlined { "ok" } else { "FAIL" });
            ok &= inlined;

            // Change Signature of `scale`: `value as amount`.
            let _ = this.update_in(cx, |this, window, cx| {
                let t = ed.read(cx).text_string();
                let at = t.find("def scale").map_or(0, |i| i + 5);
                ed.update(cx, |e, cx| e.select_for_smoke(at, at, window, cx));
                this.dispatch(Action::ChangeSignature, window, cx);
                if let Some(p) = this.popup.as_mut() {
                    p.query = "value as amount, k=2".into();
                }
                this.refresh_popup();
                let items: Vec<String> =
                    this.popup.as_ref().map(|p| p.items.iter().map(|i| format!("{} | {}", i.label, i.detail)).collect()).unwrap_or_default();
                eprintln!("smoke-refactor: Change Signature popup {items:?}");
                this.smoke_press("enter", window, cx);
            });
            wait(&this, cx, &|this, _| this.status.contains("signature") || this.status.contains("ty")).await;
            pause(200).await;
            let status = this.update(cx, |this, _| this.status.clone()).unwrap_or_default();
            let t = text(&this, cx);
            eprintln!("smoke-refactor: Change Signature -> {status:?}");
            if ty {
                let renamed = t.contains("def scale(amount, k=2):\n    return amount * k\n") && t.contains("scale(amount=n), scale(3)");
                eprintln!("smoke-refactor: rename parameter {}", if renamed { "ok" } else { "FAIL" });
                ok &= renamed;
            }

            // The class refactorings: caret at `at` in the text, the action, the popup's query
            // (None keeps the prefilled one), Enter on the first item.
            let class_step = async |this: &WeakEntity<Self>, cx: &mut AsyncWindowContext, at: &str, action: Action, query: Option<&str>| {
                let _ = this.update_in(cx, |this, window, cx| {
                    let t = ed.read(cx).text_string();
                    let b = t.find(at).map_or(0, |i| i + 1);
                    ed.update(cx, |e, cx| e.select_for_smoke(b, b, window, cx));
                    this.dispatch(action, window, cx);
                });
                // Push Members Down asks ty for subclasses in other files first.
                wait(this, cx, &|this, _| this.popup.is_some() || !this.status.starts_with("Looking")).await;
                let _ = this.update_in(cx, |this, window, cx| {
                    if let (Some(q), Some(p)) = (query, this.popup.as_mut()) {
                        p.query = q.into();
                    }
                    this.refresh_popup();
                    let items: Vec<String> =
                        this.popup.as_ref().map(|p| p.items.iter().map(|i| format!("{} | {}", i.label, i.detail)).collect()).unwrap_or_default();
                    eprintln!("smoke-refactor: {action:?} popup {items:?}");
                    this.smoke_press("enter", window, cx);
                    eprintln!("smoke-refactor: {action:?} -> {:?}", this.status);
                });
                pause(200).await;
            };
            class_step(&this, cx, "def perimeter", Action::PullMembersUp, None).await;
            let t = text(&this, cx);
            let pulled =
                t.contains("        return 'shape'\n\n    def perimeter(self):\n        return 4 * self.side\n\n\nclass Square(Shape):\n    side = 1\n");
            eprintln!("smoke-refactor: pull members up {}", if pulled { "ok" } else { "FAIL" });
            ok &= pulled;

            class_step(&this, cx, "def name", Action::PushMembersDown, Some("name")).await;
            let t = text(&this, cx);
            let pushed = t.contains("class Shape:\n    def perimeter(self):") && t.contains("    side = 1\n\n    def name(self):\n        return 'shape'\n");
            eprintln!("smoke-refactor: push members down {}", if pushed { "ok" } else { "FAIL" });
            ok &= pushed;

            class_step(&this, cx, "class Square", Action::ExtractSuperclass, Some("Sided: side")).await;
            let t = text(&this, cx);
            let extracted = t.contains("class Sided(Shape):\n    side = 1\n\n\nclass Square(Sided):\n    def name(self):");
            eprintln!("smoke-refactor: extract superclass {}", if extracted { "ok" } else { "FAIL" });
            ok &= extracted;

            // F5 in the editor on a class: Copy Class with the prefilled name.
            class_step(&this, cx, "class Square", Action::CopyElement, None).await;
            let t = text(&this, cx);
            let copied = t.ends_with("class SquareCopy(Sided):\n    def name(self):\n        return 'shape'\n");
            eprintln!("smoke-refactor: copy class {}", if copied { "ok" } else { "FAIL" });
            ok &= copied;

            eprintln!("smoke-refactor: text {:?}", t.lines().collect::<Vec<_>>());
            eprintln!("smoke-refactor: {} in {:.1?}", if ok { "PASS" } else { "FAIL" }, t0.elapsed());
            if !ok {
                std::process::exit(1);
            }
            if std::env::var_os("LITEBRISK_IDE_SMOKE_REFACTOR_HOLD").is_none() {
                let _ = this.update(cx, |_, cx| cx.quit());
            }
        })
        .detach();
    }
}
