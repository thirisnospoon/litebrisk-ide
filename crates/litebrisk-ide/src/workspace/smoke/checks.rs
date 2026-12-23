//! `LITEBRISK_IDE_SMOKE_CHECKS=1` on an empty folder: the own inspections and the additional
//! rules of ruff and ty in the editor and in the project check, their fixes, weak warnings
//! that count for nothing, comments and settings that silence, a project with a ruff
//! configuration, and the list in Settings. `=hold` leaves the list open, `=code` the file.
//! Exits with code 1 on a failed check.

use super::refine::Smoke;
use crate::workspace::Workspace;
use gpui::{AsyncWindowContext, Context, Entity, Window};
use lint::Severity;
use std::path::Path;

const SHOP: &str = "import re\r\n\r\nWORD = re.compile(\"\\\\w+\")\r\n\r\n\r\nclass Крамниця:\r\n    def __init__(self):\r\n        self.items = [3, 1]\r\n\r\n    def open():\r\n        pass\r\n\r\n    def close():\r\n        pass\r\n\r\n    def fill(self):\r\n        self.extra = 1\r\n\r\n    def count(self, id):\r\n        if id == None:\r\n            return len(items)\r\n        return self.extra\r\n\r\n\r\nnames = [\"я\", \"а\"]\r\nordered = names.sort()\r\nfound = WORD.search(\"Ab\", re.I)\r\nprices = {[1, 2]: 3}\r\n";

impl Workspace {
    pub(in crate::workspace) fn checks_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_CHECKS").unwrap_or_default();
        cx.spawn_in(window, async move |this, cx| {
            let mut s = Smoke { name: "checks", this, failed: false };
            s.until(cx, |t, cx| t.interpreter(cx).is_some()).await;
            match hold.as_str() {
                "hold" => {
                    let _ = s.this.update_in(cx, |t, window, cx| t.open_inspections(window, cx));
                }
                "code" => {
                    let _ = s.open(&root.join("крамниця 1.py"), SHOP, cx);
                }
                _ => {
                    run(&mut s, &root, cx).await;
                    std::process::exit(i32::from(s.failed));
                }
            }
        })
        .detach();
    }
}

fn codes(ed: &Entity<crate::editor::Editor>, cx: &gpui::App) -> Vec<String> {
    ed.read(cx).diagnostics.iter().map(|d| d.code.clone()).collect()
}

async fn has(s: &mut Smoke, ed: &Entity<crate::editor::Editor>, wanted: &[&str], what: &str, cx: &mut AsyncWindowContext) {
    let ok = s.until(cx, |_, cx| wanted.iter().all(|w| codes(ed, cx).iter().any(|c| c == w))).await;
    let got = s.this.update(cx, |_, cx| codes(ed, cx)).unwrap_or_default();
    s.check(ok, what, got);
}

async fn gone(s: &mut Smoke, ed: &Entity<crate::editor::Editor>, code: &str, what: &str, cx: &mut AsyncWindowContext) {
    let ok = s.until(cx, |_, cx| !codes(ed, cx).iter().any(|c| c == code)).await;
    let got = s.this.update(cx, |_, cx| codes(ed, cx)).unwrap_or_default();
    s.check(ok, what, got);
}

/// Alt+Enter at the caret; runs the choice that begins with `label`. ty is asked for its
/// actions first, so the list comes later.
async fn pick(s: &mut Smoke, label: &str, cx: &mut AsyncWindowContext) -> bool {
    let _ = s.this.update_in(cx, |t, window, cx| {
        t.popup = None;
        t.problems.intents.clear();
        t.show_intentions(window, cx);
    });
    let listed = s.until(cx, |t, _| t.problems.intents.iter().any(|i| i.label.starts_with(label))).await;
    let labels = s.this.update(cx, |t, _| t.problems.intents.iter().map(|i| i.label.clone()).collect::<Vec<_>>()).unwrap_or_default();
    s.check(listed, &format!("Alt+Enter has '{label}'"), labels);
    listed && s.choose(label, cx)
}

async fn run(s: &mut Smoke, root: &Path, cx: &mut AsyncWindowContext) {
    let file = root.join("крамниця 1.py");
    let Some(ed) = s.open(&file, SHOP, cx) else { return s.check(false, "a file", ()) };
    let own = ["no-self-parameter", "none-result", "attribute-outside-init", "misplaced-regex-flag", "unhashable-item"];
    has(s, &ed, &own, "the own inspections find their mistakes", cx).await;
    has(s, &ed, &["E711", "A002"], "and ruff the additional ones", cx).await;
    let (weak, counts) = ed
        .update(cx, |e, _| {
            let of = |s: Severity| e.diagnostics.iter().filter(|d| d.severity == s).count();
            (of(Severity::Weak), (of(Severity::Error), of(Severity::Warning) + of(Severity::Unused)) == e.problem_counts())
        })
        .unwrap_or_default();
    s.check(weak >= 2 && counts, "weak warnings are neither errors nor warnings", (weak, counts));

    s.caret(&ed, "ordered = names.so", cx);
    if pick(s, "Put the call on a line", cx).await {
        s.text_has(&ed, "names.sort()\nordered = names\n", "the call gets a line of its own", cx).await;
    }
    gone(s, &ed, "none-result", "and the finding goes", cx).await;
    s.caret(&ed, "def op", cx);
    if pick(s, "Fix all 'no-self-parameter'", cx).await {
        let t = Smoke::text(&ed, cx);
        s.check(t.contains("open(self)") && t.contains("close(self)"), "all in the file are fixed", &t);
        s.press("ctrl-z", cx);
        let t = Smoke::text(&ed, cx);
        s.check(t.contains("open()") && t.contains("close()"), "in one undo step", &t);
        s.press("ctrl-shift-z", cx);
    }
    s.caret(&ed, "len(it", cx);
    has(s, &ed, &["F821"], "an unknown name", cx).await;
    if pick(s, "Replace with 'self.items'", cx).await {
        s.text_has(&ed, "len(self.items)", "gets its object", cx).await;
    }

    has(s, &ed, &["unhashable-item"], "the text is checked again", cx).await;
    s.caret(&ed, "{[1", cx);
    if pick(s, "Suppress 'unhashable-item' for line", cx).await {
        s.text_has(&ed, "# litebrisk: ignore[unhashable-item]", "a comment silences one line", cx).await;
    }
    gone(s, &ed, "unhashable-item", "and the finding goes", cx).await;
    has(s, &ed, &["A002"], "the others stay", cx).await;
    s.caret(&ed, "count(self, i", cx);
    if pick(s, "Suppress 'A002' for file", cx).await {
        s.text_has(&ed, "# ruff: noqa: A002\n", "another the file", cx).await;
    }
    gone(s, &ed, "A002", "and the finding goes", cx).await;
    has(s, &ed, &["misplaced-regex-flag"], "a finding to switch off", cx).await;
    s.caret(&ed, "\"Ab\", re", cx);
    pick(s, "Disable inspection 'misplaced-regex-flag'", cx).await;
    gone(s, &ed, "misplaced-regex-flag", "a disabled inspection finds nothing", cx).await;

    // The list in Settings.
    let _ = s.this.update_in(cx, |t, window, cx| {
        t.open_inspections(window, cx);
        if let Some(f) = t.inspections_field() {
            f.update(cx, |e, cx| e.replace_all_text("flag", cx));
        }
    });
    let ok = s.until(cx, |t, _| t.inspections_shown().iter().any(|c| c == "misplaced-regex-flag") && t.inspections_shown().len() < 5).await;
    let got = s.this.update(cx, |t, _| t.inspections_shown()).unwrap_or_default();
    s.check(ok, "the list is filtered", got);
    let _ = s.this.update_in(cx, |t, window, cx| {
        t.toggle_shown_inspection("misplaced-regex-flag");
        t.close_inspections(true, window, cx);
    });
    let kept = settings::current().inspections;
    s.check(kept.is_empty(), "a level that is the default again is not saved", kept);
    has(s, &ed, &["misplaced-regex-flag"], "and the inspection finds it again", cx).await;

    // The project check says the same of the saved file.
    let _ = s.this.update_in(cx, |t, window, cx| {
        t.save_all(cx);
        t.inspect_code_in(None, window, cx);
    });
    let has_code = |t: &Workspace, code: &str| matches!(&t.problems.project, Some(Ok(all)) if all.iter().any(|d| d.code == code));
    let ok = s.until(cx, |t, _| has_code(t, "misplaced-regex-flag") && has_code(t, "E711")).await;
    let got = s.this.update(cx, |t, _| t.problems.project.clone()).ok().flatten();
    s.check(ok && s.this.update(cx, |t, _| !has_code(t, "unhashable-item")).unwrap_or(false), "Inspect Code finds the same", got);

    // The project chooses its own rules.
    let _ = std::fs::write(root.join("ruff.toml"), "[lint]\nselect = ['F']\n");
    let _ = s.this.update(cx, |t, cx| t.relint_all(cx));
    gone(s, &ed, "E711", "a ruff configuration ends the additional rules", cx).await;
    has(s, &ed, &["misplaced-regex-flag"], "but not the own inspections", cx).await;
}
