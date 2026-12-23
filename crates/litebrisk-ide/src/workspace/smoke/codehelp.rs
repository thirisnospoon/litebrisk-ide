//! `LITEBRISK_IDE_SMOKE_CODEHELP=1` on an empty folder: a curl command pasted into an `.http`
//! file and a request copied as one; JSON pasted as classes; names from `.env` files (the
//! warning, completion, Ctrl+B); newer versions in `requirements.txt` and `pyproject.toml` from
//! a local index (`smoke_python`, never PyPI). Exits with code 1 on a failed check.
//! `=hold` stops on the requirements, `=hold-json` on the dialog, `=hold-env` on the completion.

use crate::editor::Editor;
use crate::workspace::Workspace;
use gpui::{AsyncWindowContext, ClipboardItem, Context, WeakEntity, Window};
use keymap::Action;
use scaffold::json_classes::Style;
use std::time::Duration;

const CURL: &str = "curl 'https://api.example.org/items' \\\n  -H 'X-Token: abc' \\\n  --compressed -k \\\n  -d '{\"a\": 1}'";
const REQUEST: &str = "# Not converted from the curl command: -k\nPOST https://api.example.org/items\nX-Token: abc\nContent-Type: application/x-www-form-urlencoded\n\n{\"a\": 1}\n";
const APP: &str = "import os\n\nurl = os.getenv(\"DB_URL\")\nkey = os.environ[\"API_KEY\"]\nold = os.environ[\"GONE\"]\nhome = os.environ[\"HOME\"]\nport = os.getenv(\"PORT_X\", \"80\")\n";
const JSON: &str = "{\"id\": 1, \"owner\": {\"name\": \"x\", \"class\": null}, \"items\": [{\"sku\": \"a\"}, {\"sku\": \"b\", \"price\": 1.5}]}";
/// Files of the local index, beside `simple.json` of `smoke_python`.
const INDEX: [(&str, &str); 2] = [
    (
        "litebriskdemo",
        r#"{"files": [{"filename": "litebriskdemo-1.0-py3-none-any.whl"}, {"filename": "litebriskdemo-2.0-py3-none-any.whl"},
            {"filename": "litebriskdemo-2.1-py3-none-any.whl", "yanked": true}, {"filename": "litebriskdemo-3.0rc1-py3-none-any.whl"},
            {"filename": "litebriskdemo-4.0-py3-none-any.whl", "requires-python": ">=4"}]}"#,
    ),
    ("litebrisktwo", r#"{"files": [{"filename": "litebrisktwo-1.0-py3-none-any.whl"}, {"filename": "litebrisktwo-1.4.2.tar.gz"}]}"#),
];

async fn wait(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext, until: impl Fn(&Editor) -> bool) -> bool {
    for _ in 0..150 {
        if this.update(cx, |t, cx| t.active_editor().is_some_and(|e| until(e.read(cx)))).unwrap_or(false) {
            return true;
        }
        cx.background_executor().timer(Duration::from_millis(100)).await;
    }
    false
}

fn text(t: &Workspace, cx: &gpui::App) -> String {
    t.active_editor().map(|e| e.read(cx).text_string()).unwrap_or_default()
}

fn notes(e: &Editor) -> Vec<String> {
    (0..e.buffer.len_lines()).map(|l| e.inlay_labels(l).join(" | ")).collect()
}

fn env_warnings(e: &Editor) -> Vec<String> {
    e.diagnostics.iter().filter(|d| d.code == "ENV").map(|d| d.message.clone()).collect()
}

impl Workspace {
    pub(in crate::workspace) fn codehelp_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_CODEHELP").unwrap_or_default();
        let root = self.root.clone();
        for (name, text) in [
            ("api.http", "GET http://127.0.0.1/a\n"),
            (".env", "# settings\nDB_URL=postgres://u:hunter2@h/db\nexport API_KEY=hunter2\n"),
            (".env.local", "API_KEY=hunter3\n"),
            ("app.py", APP),
            ("models.py", "import os\n\nprint(os.name)\n"),
            ("pyproject.toml", "[project]\nname = \"demo\"\ndependencies = [\n    \"litebrisktwo~=1.0\",\n]\n"),
            ("private.txt", "--extra-index-url https://example.invalid/simple\nlitebriskdemo==1.0\n"),
        ] {
            let _ = std::fs::write(root.join(name), text);
        }
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-codehelp: {} {what}", if ok { "ok" } else { "FAIL" });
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
            let clip = |cx: &mut AsyncWindowContext, text: &str| {
                let _ = this.update(cx, |_, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.into())));
            };

            // curl in an .http file, and back.
            open(cx, "api.http");
            clip(cx, CURL);
            let _ = this.update_in(cx, |t, window, cx| {
                if let Some(ed) = t.active_editor().cloned() {
                    ed.update(cx, |e, _| e.buffer.set_caret(e.buffer.len_chars(), false));
                }
                t.dispatch(Action::Paste, window, cx);
                let got = text(t, cx);
                check(got == format!("GET http://127.0.0.1/a\n\n###\n{REQUEST}"), &format!("a pasted curl command is a request: {got:?}"));
                t.dispatch(Action::CopyRequestAsCurl, window, cx);
            });
            pause(800).await;
            let _ = this.update_in(cx, |t, window, cx| {
                let copied = cx.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default();
                check(copied.starts_with("curl 'https://api.example.org/items' \\\n  -H 'X-Token: abc'"), &format!("a request copied as curl: {copied:?}"));
                t.dispatch(Action::Undo, window, cx);
                check(text(t, cx) == format!("GET http://127.0.0.1/a\n{CURL}"), "one undo gives the command back");
                t.dispatch(Action::Undo, window, cx);
                check(text(t, cx) == "GET http://127.0.0.1/a\n", "the next one takes the paste back");
            });

            // Names of environment variables.
            open(cx, "app.py");
            check(wait(&this, cx, |e| !env_warnings(e).is_empty()).await, "a name in no .env file is reported");
            let _ = this.update_in(cx, |t, window, cx| {
                let Some(ed) = t.active_editor().cloned() else { return };
                let got = env_warnings(ed.read(cx));
                check(got.len() == 1 && got[0].contains("'GONE'"), &format!("only that one: {got:?}"));
                ed.update(cx, |e, _| e.buffer.set_caret(APP.find("DB_URL").unwrap_or(0) + 2, false));
                t.dispatch(Action::GotoDeclaration, window, cx);
            });
            pause(800).await;
            let _ = this.update(cx, |t, cx| {
                let at = t.active_editor().map(|e| (e.read(cx).title(), e.read(cx).caret_line_col()));
                check(at.as_ref().is_some_and(|(f, p)| f == ".env" && *p == (1, 0)), &format!("Ctrl+B goes to the line in .env: {at:?}"));
            });
            open(cx, "app.py");
            let _ = this.update_in(cx, |t, window, cx| {
                let Some(ed) = t.active_editor().cloned() else { return };
                ed.update(cx, |e, _| e.buffer.set_caret(e.buffer.len_chars(), false));
                for c in "x = os.getenv(\"".chars() {
                    t.smoke_type(&c.to_string(), window, cx);
                }
            });
            let shown = wait(&this, cx, |e| e.completion_labels_for_smoke().iter().any(|l| l == "DB_URL")).await;
            let _ = this.update_in(cx, |t, window, cx| {
                let Some(ed) = t.active_editor().cloned() else { return };
                let got = ed.read(cx).completion_labels_for_smoke();
                check(shown && got == ["API_KEY", "DB_URL"], &format!("completion lists the names of the files: {got:?}"));
                if hold != "hold-env" {
                    t.smoke_type("D", window, cx);
                    t.smoke_press("enter", window, cx);
                    let got = text(t, cx);
                    check(got.ends_with("x = os.getenv(\"DB_URL\")"), &format!("Enter takes one: {:?}", got.lines().last()));
                }
            });
            if hold == "hold-env" {
                return;
            }

            // JSON as classes.
            open(cx, "models.py");
            clip(cx, JSON);
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::PasteJsonAsClasses, window, cx));
            let mut dialog = false;
            for _ in 0..50 {
                pause(100).await;
                dialog = this.update(cx, |t, _| t.json_classes.is_some()).unwrap_or(false);
                if dialog {
                    break;
                }
            }
            check(dialog, "the dialog opens");
            if hold == "hold-json" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| {
                // It starts at Pydantic or at the dataclass, by what the Python found here has.
                let steps = if t.json_classes.as_ref().is_some_and(|d| d.style == Style::Pydantic) { "down" } else { "down down down" };
                t.smoke_press(steps, window, cx);
                t.smoke_type("Orderx", window, cx);
                t.smoke_press("backspace", window, cx);
            });
            pause(300).await;
            let _ = this.update_in(cx, |t, window, cx| {
                let shown = t.json_classes.as_ref().map(|d| d.fields()[1].read(cx).text_string()).unwrap_or_default();
                check(shown.contains("@dataclass\nclass Order"), &format!("the preview follows the name and the kind: {shown:?}"));
                t.smoke_press("enter", window, cx);
                let got = text(t, cx);
                let want = "import os\nfrom dataclasses import dataclass\nfrom typing import Any\n\n\n@dataclass\nclass Owner:\n    name: str\n    class_: Any  # \"class\" in the JSON\n\n\n@dataclass\nclass Item:\n    sku: str\n";
                check(got.starts_with(want) && got.contains("class Order:\n    id: int\n    owner: Owner\n    items: list[Item]\n"), &format!("the classes are in the file: {got:?}"));
                t.dispatch(Action::Undo, window, cx);
                check(text(t, cx) == "import os\n\nprint(os.name)\n", "one undo takes them out");
            });

            // Newer versions of packages.
            check(Self::smoke_python(&this, cx, &["litebriskdemo==1.0"]).await, "a Python with a local index");
            for (name, page) in INDEX {
                let _ = std::fs::create_dir_all(root.join("wheels").join(name));
                let _ = std::fs::write(root.join("wheels").join(name).join("index.json"), page);
            }
            let _ = std::fs::write(root.join("requirements.txt"), "litebriskdemo==1.0  # pinned\nlitebrisktwo >= 1.0 ; python_version > '3'\nlitebriskdemo\nlitebriskdemo==3.0\n");
            open(cx, "requirements.txt");
            pause(1500).await;
            let _ = this.update_in(cx, |t, _, cx| {
                let ed = t.active_editor().cloned().expect("requirements.txt is open");
                let offered: Vec<String> = t.version_items(&ed, cx).into_iter().map(|i| i.label).collect();
                check(notes(ed.read(cx)).iter().all(|n| n.is_empty()) && offered == ["Show newer versions of dependencies"], "the index is not asked before that is wanted");
                t.show_versions(cx);
            });
            let found = wait(&this, cx, |e| notes(e).iter().any(|n| n.contains("2.0 available"))).await;
            let got = this.update(cx, |t, cx| t.active_editor().map(|e| notes(e.read(cx)))).ok().flatten().unwrap_or_default();
            check(found && got[..4] == ["2.0 available", "1.4.2 available", "", "1.0 installed"], &format!("notes after the requirements: {got:?}"));
            if hold.starts_with("hold") {
                return;
            }
            pause(300).await;
            let _ = this.update_in(cx, |t, window, cx| {
                let at = t.active_editor().and_then(|e| e.read(cx).version_point(0));
                check(at.is_some(), "the note has a place in the window");
                if let Some((x, y)) = at {
                    let s = window.scale_factor();
                    super::win_input::click(x * s, y * s);
                }
            });
            pause(800).await;
            let _ = this.update_in(cx, |t, window, cx| {
                let got = text(t, cx);
                check(got.starts_with("litebriskdemo==2.0  # pinned\n"), &format!("a click updates the version: {:?}", got.lines().next()));
                t.dispatch(Action::Undo, window, cx);
                check(text(t, cx).starts_with("litebriskdemo==1.0  # pinned\n"), "one undo takes it back");
            });
            open(cx, "pyproject.toml");
            check(wait(&this, cx, |e| notes(e).iter().any(|n| n == "1.4.2 available")).await, "pyproject.toml has notes too");
            let _ = this.update_in(cx, |t, window, cx| {
                if let Some(ed) = t.active_editor().cloned() {
                    ed.update(cx, |e, cx| e.move_to_line(3, cx));
                }
                t.dispatch(Action::ShowIntentionActions, window, cx);
                let first = t.problems.intents.first().map(|i| i.label.clone());
                check(first.as_deref() == Some("Update 'litebrisktwo' to 1.4.2"), &format!("Alt+Enter offers the update: {first:?}"));
                t.smoke_press("enter", window, cx);
                check(text(t, cx).contains("\"litebrisktwo~=1.4\""), "it keeps the count of numbers of ~=");
            });
            // A file with an index of its own: nothing is asked, only what is installed differs.
            let _ = std::fs::rename(root.join("private.txt"), root.join("requirements-private.txt"));
            open(cx, "requirements-private.txt");
            pause(2500).await;
            let got = this.update(cx, |t, cx| t.active_editor().map(|e| notes(e.read(cx)))).ok().flatten().unwrap_or_default();
            check(got.iter().all(|n| !n.contains("available")), &format!("no versions next to another index: {got:?}"));

            eprintln!("smoke-codehelp: {}", if failed { "FAILED" } else { "OK" });
            if failed {
                std::process::exit(1);
            }
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }
}
