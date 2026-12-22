//! `LITEBRISK_IDE_SMOKE_CELLS=1` on an empty folder: code of a script in the Python Console, and
//! paths in the Terminal. Writes `app/load.py` with `# %%` cells; runs a cell with its ▶ (a
//! real click), with Ctrl+Enter and a line with Alt+Shift+E; an error must name the file's
//! line. Then a shell prints paths and Ctrl+click opens them. Exits with code 1 on a failed
//! check. `=hold` stops after the cells.

use crate::workspace::{BottomTool, Workspace};
use gpui::{AsyncWindowContext, Context, WeakEntity, Window};
use keymap::Action;
use std::time::Duration;

const SCRIPT: &str = "import math\n\n# %% Load\nrows = [math.sqrt(n) for n in (1, 4, 9)]\nprint('rows', rows)\n\n# %% Sum\ntotal = sum(rows)\ntotal\n\n# %% Broken\nif total:\n    late = 'line ' + 'run'\n    1 / 0\n";

async fn wait(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext, until: impl Fn(&Workspace, &gpui::App) -> bool) -> bool {
    for _ in 0..200 {
        if this.update(cx, |t, cx| until(t, cx)).unwrap_or(false) {
            return true;
        }
        cx.background_executor().timer(Duration::from_millis(100)).await;
    }
    false
}

fn console_text(t: &Workspace) -> String {
    t.pyc.as_ref().filter(|p| !p.busy).map(|p| p.lines.iter().map(|(l, _)| l.as_str()).collect()).unwrap_or_default()
}

fn active(t: &Workspace, cx: &gpui::App) -> (String, usize) {
    t.active_editor()
        .map(|e| {
            let e = e.read(cx);
            (e.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), e.caret_line_col().0 + 1)
        })
        .unwrap_or_default()
}

impl Workspace {
    pub(in crate::workspace) fn script_cells_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let script = self.root.join("app").join("load.py");
        let _ = std::fs::create_dir_all(self.root.join("app"));
        let _ = std::fs::write(&script, SCRIPT);
        let _ = std::fs::write(self.root.join("notes.log"), "log\n");
        self.open_file(&script, window, cx);
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_CELLS").as_deref() == Ok("hold");
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-cells: {} {what}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            wait(&this, cx, |t, cx| t.interpreter(cx).is_some()).await;
            pause(500).await;

            // ▶ of the first marked cell: the console starts, and the code waits for it.
            let _ = this.update_in(cx, |t, window, cx| {
                let at = t.active_editor().and_then(|e| e.read(cx).run_icon_point(2));
                if let Some((x, y)) = at {
                    let s = window.scale_factor();
                    super::win_input::click(x * s, y * s);
                }
            });
            check(wait(&this, cx, |t, _| console_text(t).contains("NameError: name 'math'")).await, "▶ runs the cell in a new console");
            let _ = this.update_in(cx, |t, window, cx| {
                let text = console_text(t);
                check(text.contains("File \"app/load.py\", line 4"), "an error names the line of the file");
                check(t.bottom == Some(BottomTool::PythonConsole), "the console is shown");
                check(t.focused_editor(window, cx).is_some_and(|e| Some(&e) == t.active_editor()), "the editor keeps the focus");
                // Three cells at once: the lines before the first mark are a cell too.
                for line in [0, 3, 7] {
                    if let Some(ed) = t.active_editor().cloned() {
                        ed.update(cx, |e, cx| e.move_to_line(line, cx));
                    }
                    t.smoke_press("ctrl-enter", window, cx);
                }
            });
            let summed = wait(&this, cx, |t, _| console_text(t).contains("6.0")).await;
            let _ = this.update(cx, |t, _| {
                let text = console_text(t);
                check(summed && text.contains("rows [1.0, 2.0, 3.0]"), "Ctrl+Enter runs cells in the order they were sent");
                check(text.contains(">>> # %% Sum"), "the console shows the code");
            });
            // The line inside the `if`, without its indentation; the caret goes to the next.
            let _ = this.update_in(cx, |t, window, cx| {
                if let Some(ed) = t.active_editor().cloned() {
                    ed.update(cx, |e, cx| e.move_to_line(12, cx));
                }
                t.smoke_press("alt-shift-e", window, cx);
            });
            let ran = wait(&this, cx, |t, _| t.pyc.as_ref().is_some_and(|p| p.vars.iter().any(|v| v.name == "late" && v.value == "'line run'"))).await;
            check(ran, "Alt+Shift+E runs an indented line");
            check(this.update(cx, |t, cx| active(t, cx)).ok() == Some(("load.py".into(), 14)), "the caret is on the next line");
            if hold {
                return;
            }

            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::ToggleTerminalWindow, window, cx));
            pause(1500).await;
            let _ = this.update(cx, |t, cx| {
                if let Some(p) = &t.terminal {
                    p.read(cx).type_line("echo \"modified: app/load.py at app/load.py:5:3 in (notes.log) not gone.log\"");
                }
            });
            let printed = |t: &Workspace, cx: &gpui::App| {
                t.terminal.as_ref().and_then(|p| p.read(cx).active_text()).is_some_and(|s| s.lines().any(|l| l.trim_start().starts_with("modified:")))
            };
            check(wait(&this, cx, printed).await, "the shell printed the paths");
            pause(300).await;
            let click = |cx: &mut AsyncWindowContext, needle: &str| {
                this.update_in(cx, |t, window, cx| {
                    let p = t.terminal.clone()?;
                    p.update(cx, |p, cx| p.ctrl_click_text(needle, window, cx))
                })
                .ok()
                .flatten()
            };
            let (missing, place) = (click(cx, "gone.log"), click(cx, "load.py:5"));
            pause(500).await;
            check(missing.is_none(), "a file that is not there is not a link");
            check(place.as_deref() == Some("app/load.py:5:3"), &format!("Ctrl underlines the path with its line: {place:?}"));
            check(this.update(cx, |t, cx| active(t, cx)).ok() == Some(("load.py".into(), 5)), "Ctrl+click opens the line");
            let bare = click(cx, "notes.log");
            pause(500).await;
            check(bare.as_deref() == Some("notes.log"), &format!("a bare path is a link without its brackets: {bare:?}"));
            check(this.update(cx, |t, cx| active(t, cx).0).ok().as_deref() == Some("notes.log"), "Ctrl+click opens the file");
            eprintln!("smoke-cells: {}", if failed { "FAILED" } else { "OK" });
            if failed {
                let _ = this.update(cx, |t, cx| {
                    eprintln!("{}\n{}", console_text(t), t.terminal.as_ref().and_then(|p| p.read(cx).active_text()).unwrap_or_default());
                });
                std::process::exit(1);
            }
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }
}
