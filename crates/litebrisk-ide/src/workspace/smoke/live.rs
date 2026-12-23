//! `LITEBRISK_IDE_SMOKE_LIVE=1` on an empty folder: values beside the code. Alt+Shift+R in a
//! file, live results in a scratch file, and code insight in notebook cells. With
//! `LITEBRISK_IDE_SMOKE_NB_PYTHON` (an interpreter with ipykernel) also the kernel's part.
//! `=value`, `=live` and `=cells` stay open there for `scripts/ui-shot.ps1`. Exits with code 1
//! on a failed check.

use crate::editor::{Editor, LiveState};
use crate::notebook_view::{KState, NotebookView};
use crate::workspace::problems_ui::Intent;
use crate::workspace::{Tab, Target, Workspace};
use gpui::{AsyncWindowContext, Context, Entity, Focusable, WeakEntity, Window};
use keymap::Action;
use std::path::Path;
use std::time::Duration;

const FILE: &str = "import time\r\n\r\nrows = [n * n for n in range(4)]\r\nname = 'жук 🐞'\r\nlong = 'x' * 5000\r\n1 / 0\r\nif rows:\r\n\tlast = rows[-1]\r\nprint('said')\r\ntime.sleep(60)\r\n# a note\r\n";
const LIVE: &str = "total = 0\nfor i in range(3):\n    total += i\nprint('sum', total)\n";
const NOTEBOOK: &str = r##"{
 "cells": [
  {"cell_type": "markdown", "id": "m1", "metadata": {}, "source": ["# Weather"]},
  {"cell_type": "code", "execution_count": null, "id": "c1", "metadata": {}, "outputs": [], "source": [
   "%matplotlib inline\n", "import json\n", "class Table:\n", "    def head_rows(self, n: int) -> str: return ''\n",
   "    def _ipython_key_completions_(self): return ['city', 'temp max']\n", "table = Table()"]},
  {"cell_type": "code", "execution_count": null, "id": "c2", "metadata": {}, "outputs": [], "source": ["!echo hi\n", "missing_name\n", ""]}
 ],
 "metadata": {"kernelspec": {"display_name": "Python 3", "language": "python", "name": "python3"}},
 "nbformat": 4,
 "nbformat_minor": 5
}
"##;

struct Smoke {
    this: WeakEntity<Workspace>,
    failed: bool,
}

impl Smoke {
    fn check(&mut self, ok: bool, what: &str, got: impl std::fmt::Debug) {
        if ok {
            eprintln!("smoke-live: ok {what}");
        } else {
            eprintln!("smoke-live: FAIL {what}: {got:?}");
            self.failed = true;
        }
    }

    async fn until(&self, cx: &mut AsyncWindowContext, secs: u64, ok: impl Fn(&Workspace, &gpui::App) -> bool) -> bool {
        for _ in 0..secs * 20 {
            if self.this.update(cx, |t, cx| ok(t, cx)).unwrap_or(false) {
                return true;
            }
            cx.background_executor().timer(Duration::from_millis(50)).await;
        }
        false
    }

    /// Focuses `ed`, puts the caret on a line and presses keys.
    fn press(&self, ed: &Entity<Editor>, line: Option<usize>, keys: &str, cx: &mut AsyncWindowContext) {
        let _ = self.this.update_in(cx, |t, window, cx| {
            window.focus(&ed.read(cx).focus_handle(cx));
            if let Some(l) = line {
                ed.update(cx, |e, cx| e.move_to_line(l, cx));
            }
            t.smoke_press(keys, window, cx);
        });
    }

    /// Waits for a result after `line` that contains `text`.
    async fn shows(&mut self, ed: &Entity<Editor>, line: usize, text: &str, what: &str, cx: &mut AsyncWindowContext) {
        let ok = self.until(cx, 30, |_, cx| ed.read(cx).line_ends_for_smoke(line).is_some_and(|t| t.iter().any(|t| t.contains(text)))).await;
        let got = ed.update(cx, |e, _| e.line_ends_for_smoke(line)).ok();
        self.check(ok, what, got);
    }

    fn set_text(ed: &Entity<Editor>, text: &str, cx: &mut AsyncWindowContext) {
        let _ = ed.update(cx, |e, cx| {
            let all = 0..e.buffer.rope().len_chars();
            e.buffer.replace_ranges(vec![(all, text.to_string())]);
            cx.notify();
        });
    }

    fn state(ed: &Entity<Editor>, cx: &mut AsyncWindowContext) -> Option<LiveState> {
        ed.update(cx, |e, _| e.live_state().cloned()).ok().flatten()
    }
}

fn notebook_in(t: &Workspace) -> Option<Entity<NotebookView>> {
    match t.active.and_then(|i| t.tabs.get(i)) {
        Some(Tab::Notebook(v)) => Some(v.clone()),
        _ => None,
    }
}

impl Workspace {
    pub(in crate::workspace) fn live_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_LIVE").unwrap_or_default();
        cx.spawn_in(window, async move |this, cx| {
            let mut s = Smoke { this, failed: false };
            s.until(cx, 20, |t, cx| t.interpreter(cx).is_some()).await;
            if matches!(hold.as_str(), "1" | "value") && !values(&mut s, &root, hold == "value", cx).await {
                return;
            }
            if matches!(hold.as_str(), "1" | "live") && !live(&mut s, &root, hold == "live", cx).await {
                return;
            }
            if matches!(hold.as_str(), "1" | "cells") && !cells(&mut s, &root, hold == "cells", cx).await {
                return;
            }
            std::process::exit(i32::from(s.failed));
        })
        .detach();
    }
}

fn open(s: &Smoke, path: &Path, text: &str, cx: &mut AsyncWindowContext) -> Option<Entity<Editor>> {
    let _ = path.parent().map(std::fs::create_dir_all);
    let _ = std::fs::write(path, text);
    s.this
        .update_in(cx, |t, window, cx| {
            t.open_file(path, window, cx);
            t.active_editor().cloned()
        })
        .ok()
        .flatten()
}

/// Alt+Shift+R. False: stay open.
async fn values(s: &mut Smoke, root: &Path, hold: bool, cx: &mut AsyncWindowContext) -> bool {
    let Some(ed) = open(s, &root.join("мой app").join("calc 1.py"), FILE, cx) else {
        s.check(false, "a file to evaluate in", ());
        return true;
    };
    platform::trust::set_restricted(true);
    s.press(&ed, Some(2), "alt-shift-r", cx);
    s.shows(&ed, 2, "does not run", "an untrusted project starts no console", cx).await;
    let none = s.this.update(cx, |t, _| t.pyc.as_ref().is_none_or(|p| !p.running())).unwrap_or(false);
    s.check(none, "and no process", none);
    platform::trust::set_restricted(false);
    for l in [0, 2, 3, 4] {
        s.press(&ed, Some(l), "alt-shift-r", cx);
    }
    s.shows(&ed, 2, "[0, 1, 4, 9]", "Alt+Shift+R shows the value of the caret's line", cx).await;
    s.shows(&ed, 3, "жук 🐞", "a value in another script", cx).await;
    s.shows(&ed, 4, "xxx", "a long value fits the line", cx).await;
    let full = ed.update(cx, |e, _| e.full_results_for_smoke(4)).unwrap_or_default();
    s.check(full.first().is_some_and(|f| f.len() >= 5000), "the whole value is kept", full.first().map(String::len));
    let clicked = ed.update(cx, |e, cx| e.click_result_for_smoke(4, cx)).unwrap_or(false);
    let doc = ed.update(cx, |e, _| e.doc_shown_text()).ok();
    s.check(clicked && doc.as_ref().is_some_and(|d| d.0.is_some() || d.1.is_some()), "a click shows the whole value", clicked);
    let _ = ed.update(cx, |e, cx| {
        e.close_insight();
        cx.notify();
    });
    // Next to the code, or in the status bar where the line has a problem.
    s.press(&ed, Some(5), "alt-shift-r", cx);
    let ends = |cx: &gpui::App| ed.read(cx).line_ends_for_smoke(5).unwrap_or_default();
    let is_error = |t: &str| t.contains("ZeroDivisionError");
    let told = s.until(cx, 20, |t, cx| is_error(&t.status) || ends(cx).iter().any(|t| is_error(t))).await;
    let got = s.this.update(cx, |t, cx| (t.status.clone(), ends(cx))).unwrap_or_default();
    s.check(told && got.1.len() == 1, "an error is told, in one text after the line", got);
    // The same through Alt+Enter.
    let _ = ed.update(cx, |e, cx| e.move_to_line(6, cx));
    s.press(&ed, None, "alt-enter", cx);
    let picked = s.until(cx, 15, |t, _| t.popup.is_some()).await;
    let _ = s.this.update_in(cx, |t, window, cx| {
        let item = t.problems.intents.iter().find_map(|i| match &i.target {
            Target::Intention(i) if matches!(**i, Intent::ShowValue(_)) => Some((**i).clone()),
            _ => None,
        });
        t.popup = None;
        if let Some(i) = item {
            t.apply_intent(i, window, cx);
        }
    });
    s.check(picked, "Alt+Enter opens on the line", picked);
    s.shows(&ed, 6, "[0, 1, 4, 9]", "Alt+Enter offers the value of an `if` line", cx).await;
    s.press(&ed, Some(7), "alt-shift-r", cx);
    s.shows(&ed, 7, "9", "an indented statement", cx).await;
    s.press(&ed, Some(8), "alt-shift-r", cx);
    s.shows(&ed, 8, "said", "what a line prints", cx).await;
    // `n * n for n in range(4)` without the brackets is no value; `rows` in line 7 is.
    let _ = ed.update(cx, |e, cx| e.select_on_line(6, 3..7, cx));
    s.press(&ed, None, "alt-shift-r", cx);
    s.shows(&ed, 6, "[0, 1, 4, 9]", "the value of a selection", cx).await;
    let bottom = s.this.update(cx, |t, _| t.bottom.is_none()).unwrap_or(false);
    s.check(bottom, "the console window stays closed", bottom);
    if hold {
        s.press(&ed, Some(10), "end", cx);
        return false;
    }

    s.press(&ed, Some(9), "alt-shift-r", cx);
    s.shows(&ed, 9, "Running", "a line that takes long says it runs", cx).await;
    s.press(&ed, None, "escape", cx);
    let free = s.until(cx, 10, |t, _| t.pyc.as_ref().is_some_and(|p| !p.busy)).await;
    let left: Vec<usize> = ed.update(cx, |e, _| (0..11).filter(|l| !e.full_results_for_smoke(*l).is_empty()).collect()).unwrap_or_default();
    s.check(free && left.is_empty(), "Esc removes the values and interrupts the line", (free, left));
    s.press(&ed, Some(2), "alt-shift-r", cx);
    s.shows(&ed, 2, "[0, 1, 4, 9]", "the session goes on", cx).await;
    let _ = s.this.update_in(cx, |t, window, cx| t.smoke_type("  ", window, cx));
    let gone = s.until(cx, 3, |_, cx| ed.read(cx).full_results_for_smoke(2).is_empty()).await;
    s.check(gone, "an edit removes the value", gone);
    true
}

/// Live results. False: stay open.
async fn live(s: &mut Smoke, root: &Path, hold: bool, cx: &mut AsyncWindowContext) -> bool {
    let ed = s.this.update_in(cx, |t, window, cx| {
        t.create_scratch("py", window, cx);
        t.active_editor().cloned()
    });
    let Some(ed) = ed.ok().flatten() else {
        s.check(false, "a live scratch file", ());
        return true;
    };
    let _ = s.this.update_in(cx, |t, window, cx| {
        platform::trust::set_restricted(true);
        t.dispatch(Action::LiveResults, window, cx);
        platform::trust::set_restricted(false);
    });
    let offered = ed.update(cx, |e, _| e.live_switch).unwrap_or(false);
    s.check(offered, "a scratch file has the switch", offered);
    let refused = s.this.update(cx, |t, cx| ed.read(cx).live_state().is_none() && t.live_processes_for_smoke() == 0).unwrap_or(false);
    s.check(refused, "nothing runs in an untrusted project", refused);
    let _ = s.this.update_in(cx, |t, window, cx| t.dispatch(Action::LiveResults, window, cx));
    Smoke::set_text(&ed, LIVE, cx);
    s.shows(&ed, 2, "3", "a line in a loop shows its values", cx).await;
    s.shows(&ed, 3, "sum 3", "printed text is shown at its line", cx).await;
    if hold {
        Smoke::set_text(&ed, "names = ['Ada', 'Grace', 'Linus']\nfor name in names:\n    size = len(name)\ntable = {n: len(n) for n in names}\nprint('longest', max(names, key=len))\ntable['Bob']\n", cx);
        return false;
    }
    let done = matches!(Smoke::state(&ed, cx), Some(LiveState::Done(_)));
    s.check(done, "the strip says the run ended", Smoke::state(&ed, cx));
    Smoke::set_text(&ed, "total = 1\nfoo(\n", cx);
    let syntax = s.until(cx, 10, |_, cx| matches!(ed.read(cx).live_state(), Some(LiveState::Syntax(_)))).await;
    s.check(syntax, "broken syntax does not run", Smoke::state(&ed, cx));
    Smoke::set_text(&ed, "x = input()\n", cx);
    s.shows(&ed, 0, "EOFError", "input() does not wait", cx).await;
    Smoke::set_text(&ed, "import os\nos._exit(3)\n", cx);
    let stopped = |cx: &gpui::App, ed: &Entity<Editor>| matches!(ed.read(cx).live_state(), Some(LiveState::Stopped(_)));
    let crashed = s.until(cx, 10, |_, cx| stopped(cx, &ed)).await;
    s.check(crashed, "a crash is told", Smoke::state(&ed, cx));
    Smoke::set_text(&ed, "n = 0\nwhile True:\n    n += 1\n", cx);
    s.until(cx, 5, |_, cx| matches!(ed.read(cx).live_state(), Some(LiveState::Running(_)))).await;
    let limited = s.until(cx, 15, |_, cx| stopped(cx, &ed)).await;
    s.check(limited, "an endless loop is stopped", Smoke::state(&ed, cx));
    Smoke::set_text(&ed, "2 ** 10\n", cx);
    s.shows(&ed, 0, "1024", "the next edit runs again", cx).await;
    let _ = s.this.update_in(cx, |t, window, cx| t.dispatch(Action::LiveResults, window, cx));
    let off = s.until(cx, 5, |t, cx| t.live_processes_for_smoke() == 0 && ed.read(cx).live_state().is_none()).await;
    s.check(off, "Live Results again switches it off", off);
    let _ = s.this.update_in(cx, |t, window, cx| {
        t.dispatch(Action::LiveResults, window, cx);
    });
    s.until(cx, 10, |t, _| t.live_processes_for_smoke() == 1).await;
    drop(ed);
    let _ = s.this.update_in(cx, |t, window, cx| {
        t.save_all(cx);
        t.dispatch(Action::CloseTab, window, cx)
    });
    let closed = s.until(cx, 5, |t, _| t.live_processes_for_smoke() == 0).await;
    s.check(closed, "closing the tab ends the process", closed);

    // A project file: nothing runs without a yes.
    let mark = root.join("ran.txt");
    let switch = open(s, &root.join("effect.py"), "open('ran.txt', 'w').close()\n", cx).and_then(|e| e.update(cx, |e, _| e.live_switch).ok());
    s.check(switch == Some(false), "a project file has no switch", switch);
    let _ = s.this.update_in(cx, |t, window, cx| t.dispatch(Action::LiveResults, window, cx));
    cx.background_executor().timer(Duration::from_millis(1500)).await;
    let asked = s.this.update(cx, |t, _| t.popup.is_some() && t.live_processes_for_smoke() == 0).unwrap_or(false);
    s.check(asked && !mark.exists(), "a project file asks first", asked);
    let _ = s.this.update_in(cx, |t, window, cx| t.smoke_press("escape", window, cx));
    true
}

/// Notebook cells. False: stay open.
async fn cells(s: &mut Smoke, root: &Path, hold: bool, cx: &mut AsyncWindowContext) -> bool {
    let path = root.join("погода 1.ipynb");
    let _ = std::fs::write(&path, NOTEBOOK);
    let nb = s.this.update_in(cx, |t, window, cx| {
        t.open_file(&path, window, cx);
        notebook_in(t)
    });
    let cell = nb.as_ref().ok().cloned().flatten().and_then(|nb| Some((nb.clone(), nb.update(cx, |v, _| (v.cell_editor(1), v.cell_editor(2))).ok()?)));
    let Some((nb, (Some(first), Some(ed)))) = cell else {
        s.check(false, "a notebook to complete in", ());
        return true;
    };
    let problems = |cx: &gpui::App, ed: &Entity<Editor>| -> Vec<String> {
        ed.read(cx).diagnostics.iter().map(|d| format!("{}:{}", d.start.line, d.message)).collect()
    };
    let marked = s.until(cx, 40, |_, cx| problems(cx, &ed).iter().any(|p| p.starts_with("1:") && p.contains("missing_name"))).await;
    let got = s.this.update(cx, |_, cx| (problems(cx, &ed), problems(cx, &first))).ok();
    s.check(marked, "an unknown name is marked on its line of the cell", &got);
    let magic = |p: &[String]| p.iter().any(|p| p.starts_with("0:"));
    s.check(got.as_ref().is_some_and(|g| !magic(&g.0) && !magic(&g.1)), "magics and shell commands are no problems", &got);

    let has = |cx: &gpui::App, ed: &Entity<Editor>, name: &str| ed.read(cx).completion_labels_for_smoke().iter().any(|l| l == name);
    let type_in = |s: &Smoke, text: &str, cx: &mut AsyncWindowContext| {
        let _ = s.this.update_in(cx, |_, window, cx| window.focus(&ed.read(cx).focus_handle(cx)));
        let _ = ed.update(cx, |e, cx| {
            e.close_completion_for_smoke();
            e.move_to_line(2, cx);
            e.type_for_smoke(text, cx);
        });
    };
    let labels = |cx: &mut AsyncWindowContext| ed.update(cx, |e, _| e.completion_labels_for_smoke().into_iter().take(8).collect::<Vec<_>>()).ok();
    type_in(s, "table.h", cx);
    // The name may complete after the dot, before the letter.
    let ok = s.until(cx, 20, |_, cx| has(cx, &ed, "head_rows")).await;
    let got = labels(cx);
    s.check(ok, "a method of a class from the cell above", got);
    if hold {
        return false;
    }
    s.press(&ed, None, "enter", cx);
    let sig = s.until(cx, 10, |_, cx| ed.read(cx).insight_for_smoke().1.iter().any(|l| l.contains("n: int"))).await;
    let text = ed.update(cx, |e, _| e.text_string()).unwrap_or_default();
    s.check(sig && text.ends_with("table.head_rows()"), "Enter inserts it and Parameter Info shows", (sig, text));
    let _ = ed.update(cx, |e, _| e.close_insight());
    s.press(&ed, None, "left left left", cx);
    s.press(&ed, None, "ctrl-q", cx);
    let doc = s.until(cx, 10, |_, cx| {
        let d = ed.read(cx).doc_shown_text();
        d.0.or(d.1).is_some_and(|d| d.contains("head_rows"))
    });
    let doc = doc.await;
    s.check(doc, "Quick Documentation in a cell", doc);
    let _ = ed.update(cx, |e, _| e.close_insight());
    s.press(&ed, None, "ctrl-b", cx);
    let went = s.until(cx, 10, |_, cx| first.read(cx).caret_line_col().0 == 3 && nb.read(cx).selected() == 1).await;
    s.check(went, "Go to Declaration opens the cell of the method", first.update(cx, |e, _| e.caret_line_col()).ok());

    if std::env::var_os("LITEBRISK_IDE_SMOKE_NB_PYTHON").is_none() {
        eprintln!("smoke-live: the kernel's part skipped (set LITEBRISK_IDE_SMOKE_NB_PYTHON to a Python with ipykernel)");
        return true;
    }
    let reset = |cx: &mut AsyncWindowContext| Smoke::set_text(&ed, "table.extra = {'k': 41}\nextra_size = 7\n", cx);
    reset(cx);
    let idle = |cx: &gpui::App| matches!(nb.read(cx).kstate, KState::Idle(_)) && !nb.read(cx).busy();
    s.press(&ed, Some(0), "alt-shift-r", cx);
    // Next to the code, or in the status bar where ty has a problem with the line.
    let hint = "run a cell first";
    let told = s.until(cx, 10, |t, cx| t.status.contains(hint) || ed.read(cx).line_ends_for_smoke(0).is_some_and(|t| t.iter().any(|t| t.contains(hint)))).await;
    s.check(told, "without a kernel the cell says what to do", told);
    let _ = nb.update(cx, |v, cx| v.run_all(cx));
    s.until(cx, 5, |_, cx| nb.read(cx).busy()).await;
    let ran = s.until(cx, 90, |_, cx| idle(cx)).await;
    s.check(ran, "the cells ran", nb.update(cx, |v, _| v.kstate.clone()).ok());
    type_in(s, "table.ex", cx);
    let ok = s.until(cx, 20, |_, cx| has(cx, &ed, "extra")).await;
    let got = labels(cx);
    s.check(ok, "an attribute only the kernel knows", got);
    reset(cx);
    type_in(s, "table[\"", cx);
    let ok = s.until(cx, 20, |_, cx| has(cx, &ed, "temp max")).await;
    let got = labels(cx);
    s.check(ok, "keys the kernel knows", got);
    reset(cx);
    type_in(s, "table.extra['k'] + 1", cx);
    s.press(&ed, None, "escape", cx);
    s.press(&ed, None, "alt-shift-r", cx);
    s.shows(&ed, 2, "42", "a value from the kernel beside a cell's line", cx).await;
    let out = nb.update(cx, |v, _| v.output_summary(2)).unwrap_or_default();
    s.check(out.is_empty(), "the cell's output is as it was", out);
    true
}
