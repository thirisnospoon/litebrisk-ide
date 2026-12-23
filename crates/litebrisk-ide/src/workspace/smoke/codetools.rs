//! `LITEBRISK_IDE_SMOKE_CODETOOLS=1` on an empty folder: color swatches and the picker, cron
//! expressions in words, the regular expression panel (with the Python of `smoke_python`),
//! Create Test, a data file dropped into the code, debugging code in a commit, duplicates.
//! Exits with code 1 on a failed check. `=hold-color`, `-cron`, `-regex`, `-drop`, `-debug` and
//! `-dup` stop at that place.

use crate::editor::Editor;
use crate::workspace::regex_ui::Answer;
use crate::workspace::{LeftTool, Tab, Target, Workspace};
use gpui::{px, AsyncWindowContext, Context, ExternalPaths, FileDropEvent, PlatformInput, WeakEntity, Window};
use keymap::Action;
use run::regex_try::Failure;
use std::path::Path;
use std::time::Duration;

const STYLE: &str = "ACCENT = \"#ff8800\"\nISSUE = \"see #123 and #456\"  # not colors: #789\nSOFT = \"rgba(0, 0, 255, 0.5)\"\n";
const RX: &str = "import re\n\nDATE = re.compile(r\"(\\d+)-(?P<month>\\d+)\")\n";
const CALC: &str = "class Cart:\n    def __init__(self, owner: str):\n        self.owner = owner\n\n    def total(self, tax: float, currency=\"EUR\") -> float:\n        return tax\n\n\ndef add(a: int, b: int) -> int:\n    return a + b\n\n\nasync def fetch(url: str) -> str:\n    return url\n";

/// The same function under other names.
fn repeated(name: &str, x: &str) -> String {
    format!(
        "def {name}({x}s, limit):\n    result = {{}}\n    for {x} in {x}s:\n        key = {x}.name.strip().lower()\n        if not key:\n            continue\n        found = result.get(key)\n        if found is None or found.price > {x}.price:\n            result[key] = {x}\n        elif len(result) >= limit:\n            raise ValueError(f\"too many: {{len(result)}}\")\n    return sorted(result.values(), key=lambda v: v.price * v.count)\n"
    )
}

fn git(root: &Path, args: &[&str]) -> bool {
    platform::process::command("git").args(args).current_dir(root).output().is_ok_and(|o| o.status.success())
}

fn text(t: &Workspace, cx: &gpui::App) -> String {
    t.active_editor().map(|e| e.read(cx).text_string()).unwrap_or_default()
}

fn caret_at(t: &mut Workspace, what: &str, cx: &mut Context<Workspace>) {
    let Some(ed) = t.active_editor().cloned() else { return };
    let text = ed.read(cx).text_string();
    let at = text.find(what).map_or(0, |b| text[..b].chars().count());
    ed.update(cx, |e, _| e.buffer.set_caret(at, false));
}

async fn wait(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext, until: impl Fn(&Workspace, &gpui::App) -> bool) -> bool {
    for _ in 0..200 {
        if this.update(cx, |t, cx| until(t, cx)).unwrap_or(false) {
            return true;
        }
        cx.background_executor().timer(Duration::from_millis(100)).await;
    }
    false
}

fn colors(e: &Editor, line: usize) -> Vec<String> {
    e.code_notes_for_smoke(line).0
}

fn cron(e: &Editor, line: usize) -> Option<String> {
    e.code_notes_for_smoke(line).2
}

/// A mouse click on the swatch of a line.
fn click_swatch(t: &Workspace, line: usize, window: &Window, cx: &gpui::App) {
    if let Some((x, y)) = t.active_editor().and_then(|e| e.read(cx).code_notes_for_smoke(line).1) {
        let s = window.scale_factor();
        super::win_input::click(x * s, y * s);
    }
}

impl Workspace {
    pub(in crate::workspace) fn codetools_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_CODETOOLS").unwrap_or_default();
        let root = self.root.clone();
        for d in ["tests", ".github/workflows", "data set"] {
            let _ = std::fs::create_dir_all(root.join(d));
        }
        for (name, text) in [
            ("style.py", STYLE.to_string()),
            ("site.css", "a { color: #f00; background: navy }\n#add { margin: 0 }\n".into()),
            (".github/workflows/ci.yml", "on:\n  schedule:\n    - cron: '0 9 * * 1-5'\njobs: {}\n".into()),
            ("rx.py", RX.into()),
            ("calc.py", CALC.into()),
            ("use.py", "import os\n\n\ndef load():\n    here = os.getcwd()\n    return here\n".into()),
            ("data set/точки.csv", "x,y\n1,2\n".into()),
            (".gitignore", ".venv/\nwheels/\n".into()),
            ("shop.py", repeated("cheapest", "item")),
            ("depot.py", format!("import os\n\n\n{}", repeated("best_offers", "offer"))),
        ] {
            let _ = std::fs::write(root.join(name), text);
        }
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-codetools: {} {what}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            let open = |cx: &mut AsyncWindowContext, name: &str| {
                let _ = this.update_in(cx, |t, window, cx| {
                    t.open_file(&t.root.join(name), window, cx);
                    t.focus_editor(window, cx);
                });
            };

            // Colors.
            open(cx, "style.py");
            let drawn = wait(&this, cx, |t, cx| t.active_editor().is_some_and(|e| !colors(e.read(cx), 0).is_empty())).await;
            let got = this.update(cx, |t, cx| t.active_editor().map(|e| [0, 1, 2].map(|l| colors(e.read(cx), l))).unwrap_or_default()).unwrap_or_default();
            check(drawn && got == [vec!["#ff8800".to_string()], vec![], vec!["rgba(0, 0, 255, 0.5)".to_string()]], &format!("swatches in Python strings: {got:?}"));
            let _ = this.update_in(cx, |t, window, cx| click_swatch(t, 0, window, cx));
            check(wait(&this, cx, |t, _| t.color_picker.is_some()).await, "a click on a swatch opens the picker");
            if hold == "hold-color" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| {
                t.smoke_type("rgb(0, 128, 0)", window, cx);
            });
            pause(300).await;
            let _ = this.update_in(cx, |t, window, cx| {
                t.smoke_press("enter", window, cx);
                check(text(t, cx).starts_with("ACCENT = \"#008000\"\n"), &format!("the color is written the way it was: {:?}", text(t, cx).lines().next()));
                t.dispatch(Action::Undo, window, cx);
                check(text(t, cx) == STYLE, "one undo takes it back");
            });
            open(cx, "site.css");
            let drawn = wait(&this, cx, |t, cx| t.active_editor().is_some_and(|e| colors(e.read(cx), 0).len() == 2)).await;
            let id = this.update(cx, |t, cx| t.active_editor().map(|e| colors(e.read(cx), 1))).ok().flatten().unwrap_or_default();
            check(drawn && id.is_empty(), &format!("both colors of a CSS line, none in an id: {id:?}"));
            let _ = this.update_in(cx, |t, window, cx| click_swatch(t, 0, window, cx));
            check(wait(&this, cx, |t, _| t.menu.is_some()).await, "a line with two colors asks which");
            let _ = this.update_in(cx, |t, window, cx| {
                t.smoke_press("escape", window, cx);
            });

            // Cron.
            open(cx, ".github/workflows/ci.yml");
            check(wait(&this, cx, |t, cx| t.active_editor().is_some_and(|e| cron(e.read(cx), 2).is_some())).await, "a schedule has words");
            let got = this.update(cx, |t, cx| t.active_editor().and_then(|e| cron(e.read(cx), 2))).ok().flatten();
            check(got.as_deref() == Some("at 09:00, Monday to Friday (UTC)"), &format!("the right ones: {got:?}"));
            if hold == "hold-cron" {
                return;
            }

            // The regular expression panel.
            check(Self::smoke_python(&this, cx, &[]).await, "a Python");
            check(wait(&this, cx, |t, cx| t.interpreter(cx).is_some()).await, "it is the project's");
            open(cx, "rx.py");
            let _ = this.update_in(cx, |t, window, cx| {
                caret_at(t, "month", cx);
                t.problems.intents.clear();
                t.dispatch(Action::ShowIntentionActions, window, cx);
            });
            // With ty the list opens once it has told the type.
            let offered = wait(&this, cx, |t, _| t.problems.intents.iter().any(|i| i.label == "Check RegExp")).await;
            check(offered, "Alt+Enter offers the panel");
            let _ = this.update_in(cx, |t, window, cx| {
                t.smoke_press("escape", window, cx);
                t.dispatch(Action::CheckRegex, window, cx);
            });
            pause(300).await;
            let _ = this.update_in(cx, |t, window, cx| {
                t.smoke_type("from 2026-12 to", window, cx);
                t.smoke_press("enter", window, cx);
                t.smoke_type("2027-01", window, cx);
            });
            let found = |n: usize| move |t: &Workspace, _: &gpui::App| matches!(t.regex.as_ref().map(|p| &p.answer), Some(Answer::Given(Ok(m))) if m.matches.len() == n);
            check(wait(&this, cx, found(2)).await, "two matches in the sample");
            let marks = this.update(cx, |t, cx| t.regex.as_ref().map(|p| p.sample.read(cx).shown_matches.len())).ok().flatten();
            check(marks == Some(6), &format!("they and their groups are marked: {marks:?}"));
            if hold == "hold-regex" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| {
                t.smoke_press("tab ctrl-a", window, cx);
                t.smoke_type("(x+x+)+y", window, cx);
                t.smoke_press("tab ctrl-a", window, cx);
                t.smoke_type(&"x".repeat(60), window, cx);
            });
            let slow = wait(&this, cx, |t, _| matches!(t.regex.as_ref().map(|p| &p.answer), Some(Answer::Given(Err(Failure::TooSlow))))).await;
            check(slow, "a pattern without end is stopped");
            let _ = this.update_in(cx, |t, window, cx| {
                t.smoke_press("tab ctrl-a", window, cx);
                t.smoke_type("(\\d+)\"\\s", window, cx);
                t.smoke_press("enter", window, cx);
                check(text(t, cx) == RX.replace("r\"(\\d+)-(?P<month>\\d+)\"", "r'(\\d+)\"\\s'"), &format!("the pattern goes back with quotes that fit: {:?}", text(t, cx)));
                t.dispatch(Action::Undo, window, cx);
            });

            // Create Test.
            for (at, want) in [
                ("add(", "from calc import add\n\n\ndef test_add():\n"),
                ("total(", "class TestCart:\n    def test_total(self, cart):\n"),
                ("fetch(", "asyncio.run(fetch("),
            ] {
                open(cx, "calc.py");
                let _ = this.update_in(cx, |t, window, cx| {
                    caret_at(t, at, cx);
                    t.dispatch(Action::GotoTest, window, cx);
                    // Create New Test… comes first.
                    t.smoke_press("enter", window, cx);
                });
                let there = wait(&this, cx, |t, cx| t.active_editor().is_some_and(|e| e.read(cx).title() == "test_calc.py" && e.read(cx).text_string().contains(want))).await;
                let got = this.update(cx, |t, cx| text(t, cx)).unwrap_or_default();
                check(there, &format!("a test for {at}: {got:?}"));
            }
            let before = this.update(cx, |t, cx| text(t, cx)).unwrap_or_default();
            open(cx, "calc.py");
            let _ = this.update_in(cx, |t, window, cx| {
                caret_at(t, "add(", cx);
                t.dispatch(Action::CreateTest, window, cx);
            });
            wait(&this, cx, |t, cx| t.active_editor().is_some_and(|e| e.read(cx).title() == "test_calc.py")).await;
            pause(300).await;
            let _ = this.update(cx, |t, cx| {
                let selected = t.active_editor().map(|e| e.read(cx).buffer.selected_text());
                check(text(t, cx) == before && selected.as_deref() == Some("test_add"), &format!("one that is there is only shown: {selected:?}"));
                check(t.root.join("tests/test_calc.py").is_file(), "it is in the tests folder");
            });

            // A data file dropped into the code.
            open(cx, "use.py");
            pause(500).await;
            let _ = cx.update(|window, cx| {
                let size = window.viewport_size();
                let at = gpui::point(size.width * 0.6, size.height * 0.6);
                let paths = ExternalPaths::new(vec![root.join("data set/точки.csv")]);
                window.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Entered { position: at, paths }), cx);
                window.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Pending { position: at + gpui::point(px(4.), px(4.)) }), cx);
                window.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Submit { position: at + gpui::point(px(4.), px(4.)) }), cx);
            });
            let asked = wait(&this, cx, |t, _| t.popup.as_ref().is_some_and(|p| matches!(p.items.first().map(|i| &i.target), Some(Target::ReadCode(false))))).await;
            check(asked, "the drop offers code first");
            if hold == "hold-drop" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| {
                let old = text(t, cx);
                t.smoke_press("enter", window, cx);
                let got = text(t, cx);
                let ok = got.starts_with("import csv\nimport os\n") && got.contains("with open(\"data set/точки.csv\", newline=\"\", encoding=\"utf-8\") as f:\n");
                check(ok, &format!("it reads the file with the standard library: {got:?}"));
                t.dispatch(Action::Undo, window, cx);
                check(text(t, cx) == old, "one undo takes it out");
            });

            // Debugging code in a commit.
            let repo = git(&root, &["init", "-q", "-b", "main"])
                && git(&root, &["config", "user.name", "Smoke"])
                && git(&root, &["config", "user.email", "smoke@example.com"])
                && git(&root, &["add", "-A"])
                && git(&root, &["commit", "-q", "-m", "Start"]);
            check(repo, "a repository");
            let _ = std::fs::write(root.join("use.py"), "import os\n\n\ndef load():\n    breakpoint()\n    here = os.getcwd()\n    if here:\n        print('got', here)\n    return here\n");
            let _ = this.update_in(cx, |t, _, cx| {
                if let Some(repo) = git::Repo::discover(&t.root) {
                    t.set_git(Some(crate::workspace::git_ui::Git::new(repo, cx)), cx);
                    t.refresh_git(cx);
                }
                t.left = Some(LeftTool::Commit);
                cx.notify();
            });
            check(wait(&this, cx, |t, cx| t.git(cx).is_some_and(|g| g.debug_code.count_for_smoke() == 2)).await, "the Commit window counts two statements");
            // Until the open editor has read the file again, its older text is left alone.
            check(wait(&this, cx, |t, cx| text(t, cx).contains("breakpoint()")).await, "the editor has the new text");
            if hold == "hold-debug" {
                let _ = this.update_in(cx, |t, window, cx| t.open_debug_code(window, cx));
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| {
                t.open_debug_code(window, cx);
                t.smoke_press("enter", window, cx);
                t.save_all(cx);
            });
            let gone = wait(&this, cx, |t, cx| t.git(cx).is_some_and(|g| g.debug_code.count_for_smoke() == 0)).await;
            let got = std::fs::read_to_string(root.join("use.py")).unwrap_or_default().replace("\r\n", "\n");
            check(gone && got == "import os\n\n\ndef load():\n    here = os.getcwd()\n    if here:\n        pass\n    return here\n", &format!("they are removed, the code stays valid: {got:?}"));

            // Duplicates.
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::LocateDuplicates, window, cx));
            wait(&this, cx, |t, cx| t.duplicates_for_smoke(cx).is_some()).await;
            let got = this.update(cx, |t, cx| t.duplicates_for_smoke(cx)).ok().flatten().unwrap_or_default();
            check(got == [["depot.py:4–15", "shop.py:1–12"]], &format!("the function under two names is found: {got:?}"));
            let _ = this.update_in(cx, |t, window, cx| {
                t.smoke_press("enter", window, cx);
            });
            pause(400).await;
            let diff = this.update(cx, |t, _| matches!(t.active.and_then(|i| t.tabs.get(i)), Some(Tab::Diff(_)))).unwrap_or(false);
            check(diff, "Enter shows them side by side");
            if hold == "hold-dup" {
                return;
            }

            eprintln!("smoke-codetools: {}", if failed { "FAILED" } else { "OK" });
            if failed {
                std::process::exit(1);
            }
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }
}
