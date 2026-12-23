//! `LITEBRISK_IDE_SMOKE_REFINE=1` on an empty folder: documentation strings (Enter after the
//! quotes, Alt+Enter, Update), nested conditions and Convert to Enum with its dialog. `=hold`
//! stays open with the dialog. Exits with code 1 on a failed check.

use crate::editor::Editor;
use crate::workspace::problems_ui::Intent;
use crate::workspace::{Target, Workspace};
use gpui::{AsyncWindowContext, Context, Entity, Focusable, WeakEntity, Window};
use std::path::Path;
use std::time::Duration;

const CODE: &str = "def load(path: str, limit=10) -> list[str]:\r\n    \r\n    if limit < 0:\r\n        raise ValueError(path)\r\n    return [path]\r\n\r\n\r\ndef old(a, b):\r\n    \"\"\"Привіт 🐞.\r\n\r\n    Args:\r\n        a: written by hand\r\n        gone: no more\r\n    \"\"\"\r\n    if a:\r\n        if b:  # both\r\n            return 1\r\n";
const CONSTS: &str = "STATUS_NEW = \"new\"\nSTATUS_DONE = \"done\"\n\n\ndef f(s):\n    return s == STATUS_NEW\n";
const USER: &str = "from consts import STATUS_DONE\r\n\r\nprint(STATUS_DONE)\r\n";

pub(super) struct Smoke {
    pub name: &'static str,
    pub this: WeakEntity<Workspace>,
    pub failed: bool,
}

impl Smoke {
    pub fn check(&mut self, ok: bool, what: &str, got: impl std::fmt::Debug) {
        if ok {
            eprintln!("smoke-{}: ok {what}", self.name);
        } else {
            eprintln!("smoke-{}: FAIL {what}: {got:?}", self.name);
            self.failed = true;
        }
    }

    pub async fn until(&self, cx: &mut AsyncWindowContext, ok: impl Fn(&Workspace, &gpui::App) -> bool) -> bool {
        for _ in 0..300 {
            if self.this.update(cx, |t, cx| ok(t, cx)).unwrap_or(false) {
                return true;
            }
            cx.background_executor().timer(Duration::from_millis(50)).await;
        }
        false
    }

    pub fn open(&self, path: &Path, text: &str, cx: &mut AsyncWindowContext) -> Option<Entity<Editor>> {
        let _ = path.parent().map(std::fs::create_dir_all);
        let _ = std::fs::write(path, text);
        self.this
            .update_in(cx, |t, window, cx| {
                t.open_file(path, window, cx);
                let ed = t.active_editor().cloned()?;
                window.focus(&ed.read(cx).focus_handle(cx));
                Some(ed)
            })
            .ok()
            .flatten()
    }

    /// Puts the caret after the first `at` in the text.
    pub fn caret(&self, ed: &Entity<Editor>, at: &str, cx: &mut AsyncWindowContext) {
        let _ = ed.update(cx, |e, cx| {
            let text = e.text_string();
            let byte = text.find(at).map_or(0, |i| i + at.len());
            let p = e.buffer.rope().byte_to_char(byte);
            e.buffer.set_caret(p, false);
            cx.notify();
        });
    }

    pub fn press(&self, keys: &str, cx: &mut AsyncWindowContext) {
        let _ = self.this.update_in(cx, |t, window, cx| t.smoke_press(keys, window, cx));
    }

    /// Alt+Enter at the caret; runs the choice that begins with `label`.
    pub async fn choose(&mut self, label: &str, cx: &mut AsyncWindowContext) -> bool {
        let _ = self.this.update_in(cx, |t, window, cx| {
            t.popup = None;
            t.problems.intents.clear();
            t.show_intentions(window, cx);
        });
        // With ty the list opens once it has told the type.
        self.until(cx, |t, _| !t.problems.intents.is_empty()).await;
        let done = self.this.update_in(cx, |t, window, cx| {
            let labels: Vec<String> = t.problems.intents.iter().map(|i| i.label.clone()).collect();
            let Some(item) = t.problems.intents.iter().find(|i| i.label.starts_with(label)).cloned() else { return Err(labels) };
            t.popup = None;
            if let Target::Intention(i) = item.target {
                let i: Intent = *i;
                t.apply_intent(i, window, cx);
            }
            Ok(())
        });
        let done = done.unwrap_or_else(|e| Err(vec![e.to_string()]));
        self.check(done.is_ok(), &format!("Alt+Enter has '{label}'"), &done);
        done.is_ok()
    }

    pub fn text(ed: &Entity<Editor>, cx: &mut AsyncWindowContext) -> String {
        ed.update(cx, |e, _| e.text_string()).unwrap_or_default()
    }

    pub async fn text_has(&mut self, ed: &Entity<Editor>, want: &str, what: &str, cx: &mut AsyncWindowContext) {
        let ok = self.until(cx, |_, cx| ed.read(cx).text_string().contains(want)).await;
        let got = Self::text(ed, cx);
        self.check(ok, what, got);
    }
}

impl Workspace {
    pub(in crate::workspace) fn refine_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_REFINE").is_ok_and(|v| v == "hold");
        cx.spawn_in(window, async move |this, cx| {
            let mut s = Smoke { name: "refine", this, failed: false };
            s.until(cx, |t, cx| t.interpreter(cx).is_some()).await;
            if !hold {
                docstrings(&mut s, &root, cx).await;
            }
            enums(&mut s, &root, hold, cx).await;
            if !hold {
                std::process::exit(i32::from(s.failed));
            }
        })
        .detach();
    }
}

async fn docstrings(s: &mut Smoke, root: &Path, cx: &mut AsyncWindowContext) {
    let Some(ed) = s.open(&root.join("мій app").join("code 1.py"), CODE, cx) else {
        return s.check(false, "a file", ());
    };
    s.caret(&ed, "list[str]:\n    ", cx);
    let _ = ed.update(cx, |e, cx| e.type_for_smoke("\"\"\"", cx));
    s.press("enter", cx);
    s.text_has(&ed, "Raises:\n        ValueError", "Enter after the quotes writes the skeleton", cx).await;
    let t = Smoke::text(&ed, cx);
    s.check(t.contains("path (str): ") && t.contains("limit (int, optional): ") || t.contains("path: ") && t.contains("limit: "), "with the parameters", &t);
    let line = ed.update(cx, |e, _| e.caret_line_col().0).unwrap_or_default();
    s.check(line == 2, "and the caret stays in the summary", line);
    s.press("ctrl-z", cx);
    let t = Smoke::text(&ed, cx);
    s.check(!t.contains("Raises:"), "one undo step takes it back", &t);
    s.caret(&ed, "def ol", cx);
    if s.choose("Update documentation string", cx).await {
        s.text_has(&ed, "        b", "Update adds the new parameter", cx).await;
        let t = Smoke::text(&ed, cx);
        s.check(t.contains("a: written by hand") && t.contains("Привіт 🐞."), "and keeps what people wrote", &t);
    }
    s.caret(&ed, "    if a", cx);
    if s.choose("Merge nested", cx).await {
        s.text_has(&ed, "if a and b:", "nested conditions are merged", cx).await;
        let t = Smoke::text(&ed, cx);
        s.check(t.contains("# both"), "with their comment", &t);
    }
}

async fn enums(s: &mut Smoke, root: &Path, hold: bool, cx: &mut AsyncWindowContext) {
    let user = root.join("user 1.py");
    let _ = std::fs::write(&user, USER);
    let Some(ed) = s.open(&root.join("consts.py"), CONSTS, cx) else {
        return s.check(false, "a file of constants", ());
    };
    // The project's file list has to know the other file.
    let _ = s.this.update(cx, |t, cx| t.reindex_files(cx));
    s.until(cx, |t, _| t.files.as_ref().is_some_and(|f| f.files.iter().any(|f| f.ends_with("user 1.py")))).await;
    s.caret(&ed, "STATUS_N", cx);
    if !s.choose("Convert to Enum", cx).await {
        return;
    }
    s.until(cx, |t, cx| t.enum_dialog_for_smoke(cx).is_some()).await;
    let got = s.this.update(cx, |t, cx| t.enum_dialog_for_smoke(cx)).ok().flatten();
    s.check(got == Some(("Status".into(), 2)), "the dialog names the class and lists the uses", &got);
    if hold {
        return;
    }
    s.press("escape", cx);
    let t = Smoke::text(&ed, cx);
    s.check(t == CONSTS, "Esc changes nothing", &t);
    s.caret(&ed, "STATUS_N", cx);
    s.choose("Convert to Enum", cx).await;
    s.until(cx, |t, cx| t.enum_dialog_for_smoke(cx).is_some()).await;
    // The first use off: its constant stays.
    s.press("tab space enter", cx);
    s.text_has(&ed, "Enum):\n    NEW = \"new\"\n    DONE = \"done\"\n", "Enter writes the class", cx).await;
    let t = Smoke::text(&ed, cx);
    s.check(t.contains("STATUS_NEW = Status.NEW") && t.contains("s == STATUS_NEW") && !t.contains("STATUS_DONE"), "a use that is off keeps its constant", &t);
    let other = std::fs::read_to_string(&user).unwrap_or_default();
    s.check(other == "from consts import Status\r\n\r\nprint(Status.DONE)\r\n", "the other file is changed and keeps its line ends", &other);
    s.press("ctrl-z", cx);
    let t = Smoke::text(&ed, cx);
    s.check(t == CONSTS, "one undo step in the file", &t);
}
