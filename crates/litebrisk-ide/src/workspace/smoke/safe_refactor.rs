//! `LITEBRISK_IDE_SMOKE_SAFE_REFACTOR=1` (on an empty folder: writes the package `zoo`): the
//! refactorings that must not break code silently. Rename of an override with the question
//! about its base, the preview with unticked places, one Undo over an editor with unsaved text
//! and files on the disk (one with CRLF, one in a folder with a space and another alphabet);
//! Find Usages with "Possible usages"; Change Signature over overrides; Update calls after a
//! signature was edited by hand; Extract Method with its repeats; Move into a new module and
//! its Undo; a module into a package and back; a file that changes under a preview. Works with
//! and without ty. `LITEBRISK_IDE_SMOKE_SAFE_REFACTOR_HOLD=question|preview|usages|offer`
//! leaves the window open at that place. Exits with code 1 when a check fails.

use crate::workspace::{PopupKind, Workspace};
use gpui::{AsyncWindowContext, Context, WeakEntity, Window};
use keymap::Action;
use std::time::{Duration, Instant};

const FILES: &[(&str, &str)] = &[
    ("zoo/__init__.py", "from .base import Animal, helper\n\n__all__ = ['Animal', 'helper']\n"),
    ("zoo/base.py", "class Animal:\n    def speak(self, loud=False):\n        return 'speak'\n\n\ndef helper(a, b):\n    return a + b\n"),
    (
        "zoo/dog.py",
        "from .base import Animal, helper\n\n\nclass Dog(Animal):\n    def speak(self, loud=False):\n        \"\"\"Barks.\n\n        :param loud: much\n        \"\"\"\n        return super().speak(loud) + str(helper(1, 2))\n",
    ),
    ("zoo/my zoo \u{457}/use.py", "from zoo.dog import Dog\r\n\r\nDog().speak(True)\r\n\r\n\r\ndef any_of(it):\r\n    return it.speak()\r\n"),
    ("main.py", "import zoo.base\nfrom zoo import helper\nfrom zoo.dog import Dog\n\nd = Dog()\nd.speak(loud=True)\nprint(helper(1, b=2), zoo.base.helper(3, 4))\n"),
    ("twice.py", "def f(a, b):\n    x = a * b\n    print(x)\n    return x\n\n\ndef g(p, q):\n    y = p * q\n    print(y)\n    return y\n"),
];

impl Workspace {
    pub(in crate::workspace) fn safe_refactor_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let t0 = Instant::now();
        let root = self.root.clone();
        for (f, text) in FILES {
            let path = root.join(f);
            let made = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(&path, text));
            if let Err(e) = made {
                eprintln!("smoke-safe-refactor: cannot write {}: {e}", path.display());
                std::process::exit(1);
            }
        }
        self.reindex_files(cx);
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_SAFE_REFACTOR_HOLD").unwrap_or_default();
        let bg = cx.background_executor().clone();
        cx.spawn_in(window, async move |this, cx| {
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            let wait = async |this: &WeakEntity<Self>, cx: &mut AsyncWindowContext, f: &dyn Fn(&Self, &gpui::App) -> bool| {
                for _ in 0..400 {
                    if this.update(cx, |this, cx| f(this, cx)).unwrap_or(true) {
                        return true;
                    }
                    pause(50).await;
                }
                false
            };
            let mut failed = 0;
            let mut check = |ok: bool, what: &str, more: String| {
                eprintln!("smoke-safe-refactor: {} {what}{}", if ok { "ok" } else { "FAIL" }, if ok { String::new() } else { format!(": {more}") });
                failed += !ok as usize;
            };
            // The text of a file as the user sees it.
            let text = |this: &WeakEntity<Self>, cx: &mut AsyncWindowContext, f: &str| {
                let path = root.join(f);
                this.update(cx, |this, cx| {
                    let open = this.editors().find(|e| e.read(cx).path.as_deref() == Some(path.as_path())).map(|e| e.read(cx).text_string());
                    open.or_else(|| std::fs::read_to_string(&path).ok()).unwrap_or_default()
                })
                .unwrap_or_default()
            };
            let status = |this: &WeakEntity<Self>, cx: &mut AsyncWindowContext| this.update(cx, |t, _| t.status.clone()).unwrap_or_default();
            // The caret in a file on `mark`, `off` characters in, then the action.
            let act = |this: &WeakEntity<Self>, cx: &mut AsyncWindowContext, f: &str, mark: &str, off: usize, to: usize, action: Option<Action>| {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.popup = None;
                    this.status.clear();
                    this.open_file(&root.join(f), window, cx);
                    let Some(ed) = this.active_editor().cloned() else { return };
                    ed.update(cx, |e, cx| {
                        let t = e.text_string();
                        let at = t.find(mark).map_or(0, |b| t[..b].chars().count());
                        e.select_for_smoke(at + off, at + to, window, cx);
                    });
                    if let Some(a) = action {
                        this.dispatch(a, window, cx);
                    }
                });
            };
            let popup = |k: PopupKind| move |t: &Self, _: &gpui::App| t.popup.as_ref().is_some_and(|p| p.kind == k);
            let idle = |t: &Self, _: &gpui::App| !t.refactor_running();
            let labels = |this: &WeakEntity<Self>, cx: &mut AsyncWindowContext| {
                this.update(cx, |t, _| t.popup.as_ref().map(|p| p.items.iter().map(|i| i.label.clone()).collect::<Vec<_>>()).unwrap_or_default()).unwrap_or_default()
            };
            let enter = |this: &WeakEntity<Self>, cx: &mut AsyncWindowContext, query: Option<&str>, keys: &str| {
                let _ = this.update_in(cx, |this, window, cx| {
                    if let (Some(q), Some(p)) = (query, this.popup.as_mut()) {
                        p.query = q.into();
                        this.refresh_popup();
                    }
                    this.smoke_press(keys, window, cx);
                });
            };
            let rows = |this: &WeakEntity<Self>, cx: &mut AsyncWindowContext| this.update(cx, |t, _| t.find_window_rows()).unwrap_or_default();
            let original = |f: &str| FILES.iter().find(|x| x.0 == f).map_or("", |x| x.1);

            use crate::workspace::lsp_ui::TyState;
            wait(&this, cx, &|t, _| t.files.as_ref().is_some_and(|f| f.files.iter().any(|f| f == "twice.py"))).await;
            // ty starts with the first Python file.
            act(&this, cx, "main.py", "d = Dog()", 0, 0, None);
            wait(&this, cx, &|t, _| t.lsp.state != TyState::Unknown && t.lsp.state != TyState::Starting).await;
            let ty = this.update(cx, |t, _| t.lsp.ty().is_some()).unwrap_or(false);
            eprintln!("smoke-safe-refactor: ty {ty}");

            // --- Rename of an override, with an unsaved line in main.py.
            act(&this, cx, "main.py", "d = Dog()", 0, 0, None);
            let _ = this.update_in(cx, |t, _, cx| {
                if let Some(ed) = t.active_editor().cloned() {
                    ed.update(cx, |e, cx| e.type_for_smoke("extra = 1\n", cx));
                }
            });
            let before_main = text(&this, cx, "main.py");
            act(&this, cx, "zoo/dog.py", "def speak", 5, 5, Some(Action::Rename));
            check(wait(&this, cx, &popup(PopupKind::Rename)).await, "the Rename popup opens", status(&this, cx));
            enter(&this, cx, Some("say"), "enter");
            check(wait(&this, cx, &popup(PopupKind::Intentions)).await, "it asks about the base", status(&this, cx));
            let l = labels(&this, cx);
            check(l.len() == 2 && l[0].contains("Animal"), "the question names the base", format!("{l:?}"));
            if hold == "question" {
                return;
            }
            enter(&this, cx, None, "enter");
            wait(&this, cx, &idle).await;
            check(wait(&this, cx, &|t, _| t.refactor.safe.plan.is_some()).await, "an uncertain place opens the preview", status(&this, cx));
            let r = rows(&this, cx);
            let ticked = |what: &str| r.iter().find(|r| r.contains(what)).map(|r| r.contains("[x]"));
            // Without ty nothing knows the type of `d`.
            check(ticked("it.speak") == Some(false) && ticked("Dog().speak") == Some(true) && ticked("d.speak(loud=True)") == Some(ty), "only the certain places are ticked", format!("{r:#?}"));
            if hold == "preview" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| t.do_pending_refactor(window, cx));
            check(wait(&this, cx, &|t, _| t.status.starts_with("Renamed")).await, "Do Refactor renames", status(&this, cx));
            let use_file = "zoo/my zoo \u{457}/use.py";
            let crlf = std::fs::read_to_string(root.join(use_file)).unwrap_or_default();
            check(crlf.contains("Dog().say(True)\r\n") && crlf.contains("it.speak()\r\n") && !crlf.replace("\r\n", "").contains('\n'), "a CRLF file keeps its line ends", format!("{crlf:?}"));
            let (dog, base, main) = (text(&this, cx, "zoo/dog.py"), text(&this, cx, "zoo/base.py"), text(&this, cx, "main.py"));
            check(dog.contains("def say(self") && dog.contains("super().say(loud)") && base.contains("def say(self") && base.contains("return 'speak'"), "overrides, super() and the base", format!("{dog}{base}"));
            check(main.contains(if ty { "d.say(loud=True)" } else { "d.speak(loud=True)" }) && main.contains("extra = 1\nd = Dog()\n"), "unsaved text is kept", main);
            let _ = this.update_in(cx, |t, window, cx| {
                t.focus_editor(window, cx);
                t.dispatch(Action::Undo, window, cx);
            });
            let all_back = ["zoo/dog.py", "zoo/base.py", use_file].iter().all(|f| text(&this, cx, f) == original(f)) && text(&this, cx, "main.py") == before_main;
            check(all_back, "one Undo takes everything back", status(&this, cx));

            // --- Find Usages.
            act(&this, cx, "zoo/dog.py", "def speak", 5, 5, Some(Action::FindUsages));
            wait(&this, cx, &idle).await;
            let r = rows(&this, cx);
            let possible = r.iter().position(|r| r.contains("Possible usages"));
            check(possible.is_some_and(|i| r[i..].iter().any(|r| r.contains("it.speak"))), "possible usages are a group of their own", format!("{r:#?}"));
            if hold == "usages" {
                return;
            }

            // --- Change Signature from the override, the base with it.
            act(&this, cx, "zoo/dog.py", "def speak", 5, 5, Some(Action::ChangeSignature));
            wait(&this, cx, &popup(PopupKind::Signature)).await;
            enter(&this, cx, Some("self, times=1, loud as noisy=False"), "enter");
            check(wait(&this, cx, &popup(PopupKind::Intentions)).await, "Change Signature asks about the base", status(&this, cx));
            enter(&this, cx, None, "enter");
            wait(&this, cx, &idle).await;
            wait(&this, cx, &|t, _| t.refactor.safe.plan.is_some()).await;
            let _ = this.update_in(cx, |t, window, cx| t.do_pending_refactor(window, cx));
            wait(&this, cx, &|t, _| t.status.starts_with("Changed the signature")).await;
            let (dog, base, main) = (text(&this, cx, "zoo/dog.py"), text(&this, cx, "zoo/base.py"), text(&this, cx, "main.py"));
            check(base.contains("def speak(self, times=1, noisy=False):") && dog.contains("def speak(self, times=1, noisy=False):") && dog.contains(":param noisy: much"), "both definitions and the documentation", format!("{base}{dog}"));
            check(main.contains(if ty { "d.speak(noisy=True)" } else { "d.speak(loud=True)" }) && dog.contains("super().speak(noisy=noisy)"), "the calls go by keyword past the new parameter", format!("{main}{dog}"));
            let _ = this.update_in(cx, |t, window, cx| {
                t.focus_editor(window, cx);
                t.dispatch(Action::Undo, window, cx);
            });
            check(text(&this, cx, "zoo/base.py") == original("zoo/base.py"), "Undo of Change Signature", status(&this, cx));

            // --- A signature edited by hand.
            act(&this, cx, "zoo/base.py", "a, b):", 0, 4, None);
            pause(300).await;
            let _ = this.update_in(cx, |t, _, cx| {
                if let Some(ed) = t.active_editor().cloned() {
                    ed.update(cx, |e, cx| {
                        e.type_for_smoke("b, a", cx);
                        e.close_completion_for_smoke();
                        cx.notify();
                    });
                }
            });
            let offered = wait(&this, cx, &|t, cx| t.active_editor().is_some_and(|e| e.read(cx).edited_signature().is_some())).await;
            check(offered, "an edited signature offers to update the calls", text(&this, cx, "zoo/base.py"));
            pause(200).await;
            let line = this.update(cx, |t, cx| t.active_editor().and_then(|e| e.read(cx).line_ends_for_smoke(5))).ok().flatten().unwrap_or_default();
            check(line == ["Update calls"], "the offer stands behind the line", format!("{line:?}"));
            if hold == "offer" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::ShowIntentionActions, window, cx));
            wait(&this, cx, &popup(PopupKind::Intentions)).await;
            let l = labels(&this, cx);
            check(l.first().is_some_and(|l| l.starts_with("Update calls of 'helper'")), "Alt+Enter has it first", format!("{l:?}"));
            enter(&this, cx, None, "enter");
            wait(&this, cx, &idle).await;
            check(wait(&this, cx, &|t, _| t.status.starts_with("Changed the signature")).await, "Update calls is done at once", status(&this, cx));
            let (main, dog) = (text(&this, cx, "main.py"), text(&this, cx, "zoo/dog.py"));
            check(main.contains("print(helper(b=2, a=1), zoo.base.helper(4, 3))") && dog.contains("helper(2, 1)"), "the calls follow", format!("{main}{dog}"));
            let gone = this.update(cx, |t, cx| t.editors().all(|e| e.read(cx).edited_signature().is_none())).unwrap_or(false);
            check(gone, "the offer is gone afterwards", String::new());
            for f in ["zoo/base.py", "zoo/dog.py", "main.py"] {
                let path = root.join(f);
                let _ = this.update_in(cx, |t, _, cx| {
                    if let Some(ed) = t.editors().find(|e| e.read(cx).path.as_deref() == Some(path.as_path())).cloned() {
                        ed.update(cx, |e, cx| {
                            e.replace_all_text(original(f), cx);
                            let _ = e.save();
                        });
                    }
                });
            }

            // --- Extract Method with the same code elsewhere.
            act(&this, cx, "twice.py", "    x = a * b", 0, 27, Some(Action::ExtractMethod));
            let l = labels(&this, cx);
            check(l.len() == 2 && l[1].contains('2'), "Extract Method finds the repeat", format!("{l:?} {}", status(&this, cx)));
            enter(&this, cx, None, "down enter");
            let t = text(&this, cx, "twice.py");
            check(t.contains("x = extracted(a, b)\n    return x") && t.contains("y = extracted(p, q)\n    return y"), "both places call it", t);

            // --- Move into a new module, and back.
            act(&this, cx, "zoo/base.py", "def helper", 5, 5, Some(Action::Move));
            wait(&this, cx, &popup(PopupKind::MoveTo)).await;
            enter(&this, cx, Some("zoo/math/adding.py"), "enter");
            wait(&this, cx, &idle).await;
            wait(&this, cx, &|t, _| t.status.starts_with("Moved")).await;
            let (new, dog, init, main) = (text(&this, cx, "zoo/math/adding.py"), text(&this, cx, "zoo/dog.py"), text(&this, cx, "zoo/__init__.py"), text(&this, cx, "main.py"));
            check(new.starts_with("def helper(a, b):") && !text(&this, cx, "zoo/base.py").contains("helper"), "the function is in the new module", format!("{new:?} {}", status(&this, cx)));
            check(dog.contains("from .math.adding import helper") && init.contains("from .math.adding import helper"), "relative imports follow", format!("{dog}{init}"));
            check(main.contains("zoo.math.adding.helper(3, 4)") && main.contains("import zoo.math.adding"), "module.name follows", main);
            let _ = this.update_in(cx, |t, window, cx| {
                t.focus_editor(window, cx);
                t.dispatch(Action::Undo, window, cx);
            });
            let back = ["zoo/base.py", "zoo/dog.py", "zoo/__init__.py", "main.py"].iter().all(|f| text(&this, cx, f) == original(f));
            check(back && !root.join("zoo/math/adding.py").exists(), "Undo of Move, the new file is gone", status(&this, cx));

            // --- A module into a package and back.
            act(&this, cx, "zoo/dog.py", "class Dog", 0, 0, Some(Action::ConvertToPackage));
            wait(&this, cx, &|t, cx| root.join("zoo/dog/__init__.py").exists() && t.active_editor().is_some_and(|e| e.read(cx).text_string().contains("from ..base"))).await;
            let there = this.update(cx, |t, cx| t.active_editor().is_some_and(|e| e.read(cx).path.as_deref().is_some_and(|p| p.ends_with("__init__.py")))).unwrap_or(false);
            check(there && !root.join("zoo/dog.py").exists(), "the module is a package, its tab follows", status(&this, cx));
            check(text(&this, cx, "zoo/dog/__init__.py").starts_with("from ..base import"), "its relative imports go one up", text(&this, cx, "zoo/dog/__init__.py"));
            let _ = this.update_in(cx, |t, window, cx| {
                t.save_all(cx);
                t.focus_editor(window, cx);
                t.dispatch(Action::ConvertToModule, window, cx);
            });
            wait(&this, cx, &|_, _| root.join("zoo/dog.py").exists()).await;
            pause(500).await;
            check(text(&this, cx, "zoo/dog.py") == original("zoo/dog.py") && !root.join("zoo/dog").exists(), "and a module again", format!("{} {:?}", status(&this, cx), text(&this, cx, "zoo/dog.py")));
            let _ = this.update(cx, |t, cx| t.save_all(cx));

            // --- A file that changes under the preview: nothing is written.
            act(&this, cx, "zoo/dog.py", "def speak", 5, 5, Some(Action::Rename));
            wait(&this, cx, &popup(PopupKind::Rename)).await;
            enter(&this, cx, Some("say"), "enter");
            wait(&this, cx, &popup(PopupKind::Intentions)).await;
            enter(&this, cx, None, "enter");
            wait(&this, cx, &|t, _| t.refactor.safe.plan.is_some()).await;
            let _ = std::fs::write(root.join(use_file), "from zoo.dog import Dog\r\n");
            let _ = this.update_in(cx, |t, window, cx| t.do_pending_refactor(window, cx));
            pause(1000).await;
            check(text(&this, cx, "zoo/dog.py") == original("zoo/dog.py") && !std::fs::read_to_string(root.join("zoo/base.py")).unwrap_or_default().contains("say"), "a file changed meanwhile stops all of it", status(&this, cx));

            // --- A name that Python does not take.
            act(&this, cx, "zoo/dog.py", "def speak", 5, 5, Some(Action::Rename));
            wait(&this, cx, &popup(PopupKind::Rename)).await;
            let bad = this.update(cx, |t, _| t.rename_items("class").iter().any(|i| matches!(i.target, crate::workspace::Target::Rename(_)))).unwrap_or(true);
            check(!bad, "a keyword is refused", String::new());

            eprintln!("smoke-safe-refactor: {} in {:.1?}", if failed == 0 { "PASS" } else { "FAIL" }, t0.elapsed());
            if failed > 0 {
                std::process::exit(1);
            }
            let _ = this.update(cx, |_, cx| cx.quit());
        })
        .detach();
    }
}
