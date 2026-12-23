//! `LITEBRISK_IDE_SMOKE_RUNERRORS=1` on an empty folder, with a settings folder of its own: a
//! failed test in the code, the cause of an error under the console, Share Error, the address
//! of a server, the sound's rule and the commands of a README. Exits with code 1 on a failed
//! check. `=test`, `=error`, `=share`, `=server` and `=docs` stop there and leave the window open.

use crate::editor::run_marks::RunTarget;
use crate::terminal_view::NotesForSmoke;
use crate::workspace::{BottomTool, Workspace};
use gpui::{point, px, AsyncWindowContext, ClipboardItem, Context, WeakEntity, Window};
use keymap::Action;
use platform::sound::Sound;
use run::RunConfig;
use std::time::Duration;

const TEST: &str = "import unittest\n\n\ndef add(a, b):\n    return a + b\n\n\nclass TestAdd(unittest.TestCase):\n    def test_sum(self):\n        self.assertEqual(add(2, 2), 5)\n\n    def test_fine(self):\n        self.assertTrue(True)\n";
const NONE: &str = "password = \"hunter2-Zx81qLw9\"\n\n\ndef load(name):\n    print(name)\n\n\ndata = load(\"x\")\nprint(data.strip())\n";
const SERVER: &str = "import http.server\n\ns = http.server.HTTPServer(('127.0.0.1', 0), http.server.SimpleHTTPRequestHandler)\nprint(f'Running on http://0.0.0.0:{s.server_port}/', flush=True)\ns.serve_forever()\n";
const README: &str = "# Проєкт\n\n```bash\n# first\necho one-$((1))\ncd docs && echo two\n```\n\n```sh\n$ echo typed\ntyped\n```\n\n```python\necho = 1\n```\n";

async fn wait(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext, until: impl Fn(&Workspace, &gpui::App) -> bool) -> bool {
    for _ in 0..300 {
        if this.update(cx, |t, cx| until(t, cx)).unwrap_or(false) {
            return true;
        }
        cx.background_executor().timer(Duration::from_millis(100)).await;
    }
    false
}

fn failures(t: &Workspace, cx: &gpui::App) -> Vec<(usize, String)> {
    t.active_editor().map(|e| e.read(cx).failures_for_smoke()).unwrap_or_default()
}

fn running(t: &Workspace, cx: &gpui::App) -> bool {
    t.runs.panel.as_ref().is_some_and(|p| p.read(cx).any_running())
}

fn notes(t: &Workspace, cx: &gpui::App) -> NotesForSmoke {
    t.runs.panel.as_ref().map(|p| p.read(cx).notes_for_smoke()).unwrap_or_default()
}

fn terminal(t: &Workspace, cx: &gpui::App) -> String {
    t.terminal.as_ref().and_then(|t| t.read(cx).active_text()).unwrap_or_default()
}

impl Workspace {
    pub(in crate::workspace) fn run_errors_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_RUNERRORS").unwrap_or_default();
        let _ = std::fs::create_dir_all(self.root.join("docs"));
        for (name, text) in [("test_add.py", TEST), ("none.py", NONE), ("server.py", SERVER), ("README.md", README)] {
            let _ = std::fs::write(self.root.join(name), text);
        }
        self.reindex_files(cx);
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-runerrors: {} {what}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            check(wait(&this, cx, |t, cx| t.interpreter(cx).is_some() && t.files.is_some()).await, "a Python was found");
            let start = |cx: &mut AsyncWindowContext, file: &'static str| {
                let _ = this.update_in(cx, |t, window, cx| {
                    let cfg = RunConfig::for_file(&t.root, &t.root.join(file));
                    t.run_config(cfg, window, cx);
                });
            };

            // A failed test in the code.
            let _ = this.update_in(cx, |t, window, cx| {
                let file = t.root.join("test_add.py");
                t.open_file(&file, window, cx);
                t.run_config(RunConfig::for_tests_with(&t.root, &file, &[], run::RunKind::Unittest), window, cx);
            });
            check(wait(&this, cx, |t, cx| !failures(t, cx).is_empty()).await, "the failed test is told in the code");
            let said = this.update(cx, |t, cx| failures(t, cx)).unwrap_or_default();
            check(said.len() == 1 && said[0].0 == 9 && said[0].1.contains('4') && said[0].1.contains('5'), &format!("at its assert: {said:?}"));
            pause(500).await;
            let full = this.update(cx, |t, cx| t.active_editor().cloned().and_then(|e| e.update(cx, |e, cx| e.hover_failure_for_smoke(9, cx)))).ok().flatten();
            check(full.as_ref().is_some_and(|m| m.contains("4 != 5")), &format!("the pointer on it opens the message: {full:?}"));
            if hold == "test" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| {
                if let Some(ed) = t.active_editor().cloned() {
                    ed.update(cx, |e, cx| e.replace_all_text(&TEST.replace(", 5)", ", 4)"), cx));
                }
                window.refresh();
                cx.notify();
            });
            check(wait(&this, cx, |t, cx| failures(t, cx).is_empty()).await, "an edit of the line takes it away");

            // The cause of an error.
            start(cx, "none.py");
            let explained = |t: &Workspace, cx: &gpui::App| notes(t, cx).1.is_some_and(|(_, why)| !why.is_empty());
            check(wait(&this, cx, explained).await, "the error is explained");
            let (_, error) = this.update(cx, |t, cx| notes(t, cx)).unwrap_or_default();
            let error = error.unwrap_or_default();
            check(error.0 == "AttributeError" && error.1.len() == 2 && error.1[0].contains("line 8") && error.1[1].contains("line 4"), &format!("with the real names and lines: {error:?}"));
            if hold == "error" {
                return;
            }

            // Share Error, with what was on the clipboard put back.
            let kept = cx.update(|_, cx| cx.read_from_clipboard()).ok().flatten();
            let _ = cx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("untouched".into())));
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::ShareError, window, cx));
            check(wait(&this, cx, |t, _| t.share_dialog.is_some()).await, "Share Error opens the message");
            let message = this.update(cx, |t, cx| t.share_dialog.as_ref().map(|d| d.message.read(cx).text_string())).ok().flatten().unwrap_or_default();
            let clipboard = |cx: &mut AsyncWindowContext| cx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text())).ok().flatten().unwrap_or_default();
            let user = platform::dirs::home().and_then(|h| Some(h.file_name()?.to_string_lossy().to_lowercase())).unwrap_or_default();
            let hidden = !message.contains("hunter2") && !message.to_lowercase().contains(&format!("\\{user}\\")) && !message.to_lowercase().contains(&format!("/{user}/"));
            check(message.contains("AttributeError") && message.contains("`none.py` line 9") && message.contains(">  9 | print(data.strip())") && message.contains("- Python 3."), "it has the error, the code and the versions");
            check(hidden, "and neither the secret nor the user's name");
            check(clipboard(cx) == "untouched", "nothing is copied before Copy");
            if hold == "share" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| {
                t.smoke_press("ctrl-enter", window, cx);
            });
            check(clipboard(cx) == message, "Copy puts it on the clipboard");
            let _ = cx.update(|_, cx| cx.write_to_clipboard(kept.unwrap_or_else(|| ClipboardItem::new_string(String::new()))));

            // × closes the explanation for good; the error can still be shared.
            let closed = this.update(cx, |t, cx| {
                let Some(p) = t.runs.panel.clone() else { return false };
                p.update(cx, |p, cx| p.dismiss_error_for_smoke(cx));
                notes(t, cx).1.is_none() && p.read(cx).error_source(None).is_some()
            });
            check(closed.unwrap_or(false), "the explanation can be closed");

            // A server's address.
            start(cx, "server.py");
            check(wait(&this, cx, |t, cx| notes(t, cx).0.is_some()).await, "the server's address is offered");
            let url = this.update(cx, |t, cx| notes(t, cx).0).ok().flatten().unwrap_or_default();
            check(url.0.starts_with("http://localhost:") && !url.1, &format!("as this machine opens it: {url:?}"));
            check(this.update(cx, |t, _| t.last_url.is_none()).unwrap_or(false), "it does not open by itself");
            if hold == "server" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::OpenRunServer, window, cx));
            check(this.update(cx, |t, _| t.last_url.as_ref() == Some(&url.0)).unwrap_or(false), "Open in Browser opens it");
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::Stop, window, cx));
            check(wait(&this, cx, |t, cx| !running(t, cx) && notes(t, cx).0.is_none()).await, "it goes with the server");

            // The sound: only when asked for, after a long run, with the window in the background.
            let _ = this.update(cx, |t, cx| {
                let was = settings::current();
                let active = std::mem::replace(&mut t.window_active, false);
                let long = Duration::from_secs(60);
                t.sound_when_done(long, false, cx);
                check(t.taskbar.sounds.is_empty(), "no sound unless it is turned on");
                settings::apply(&settings::Settings { sound_when_done: true, ..was.clone() });
                t.sound_when_done(Duration::from_secs(1), false, cx);
                t.sound_when_done(long, false, cx);
                t.sound_when_done(long, true, cx);
                t.window_active = true;
                t.sound_when_done(long, false, cx);
                check(t.taskbar.sounds == [Sound::Done, Sound::Failed], &format!("one for each end of a long run: {:?}", t.taskbar.sounds));
                t.window_active = active;
                settings::apply(&was);
            });

            // The commands of a README.
            let _ = this.update_in(cx, |t, window, cx| {
                let file = t.root.join("README.md");
                t.open_file(&file, window, cx);
                let marks = t.active_editor().cloned().map(|e| e.update(cx, |e, _| e.run_marks())).unwrap_or_default();
                let lines: Vec<usize> = marks.iter().filter(|m| matches!(m.target, RunTarget::Shell(_))).map(|m| m.line).collect();
                check(lines == [2, 4, 5, 9], &format!("a mark on the block and on each command: {lines:?}"));
                let marks = |t: &mut Workspace, cx: &mut Context<Workspace>| t.active_editor().cloned().map_or(0, |e| e.update(cx, |e, _| e.run_marks().len()));
                t.dispatch(Action::ToggleDocCommands, window, cx);
                let off = marks(t, cx);
                t.dispatch(Action::ToggleDocCommands, window, cx);
                check(off == 0 && marks(t, cx) == 4, "the action turns the marks off and on");
                platform::trust::set_restricted(true);
                if let Some(ed) = t.active_editor().cloned() {
                    t.run_mark_menu(ed.clone(), 9, point(px(400.), px(300.)), window, cx);
                    check(t.doc_card.is_none() && t.trust_balloon, "not in a project that is not trusted");
                    platform::trust::set_restricted(false);
                    t.trust_balloon = false;
                    t.run_mark_menu(ed, 9, point(px(400.), px(300.)), window, cx);
                }
                let card = t.doc_card_for_smoke();
                check(card.as_ref().is_some_and(|c| c.0 == ["echo typed"]), &format!("the card shows the text without its prompt: {card:?}"));
                check(t.terminal.is_none(), "nothing runs before the click");
            });
            let _ = this.update_in(cx, |t, window, cx| t.run_doc_command_for_smoke(Some(0), false, window, cx));
            let ran = |t: &Workspace, cx: &gpui::App| terminal(t, cx).lines().any(|l| l.trim() == "typed");
            check(wait(&this, cx, ran).await, "Run sends it to the Terminal");
            pause(500).await;
            let _ = this.update_in(cx, |t, window, cx| {
                if let Some(ed) = t.active_editor().cloned() {
                    t.run_mark_menu(ed, 2, point(px(400.), px(300.)), window, cx);
                }
            });
            if hold == "docs" {
                return;
            }
            let shell = this.update(cx, |t, _| t.doc_card_for_smoke()).ok().flatten().and_then(|c| c.1);
            eprintln!("smoke-runerrors: bash commands run in {shell:?}");
            if shell.is_some() {
                let _ = this.update_in(cx, |t, window, cx| t.run_doc_command_for_smoke(None, false, window, cx));
                let ran = |t: &Workspace, cx: &gpui::App| {
                    let text = terminal(t, cx);
                    text.lines().any(|l| l.trim() == "one-1") && text.lines().any(|l| l.trim() == "two")
                };
                check(wait(&this, cx, ran).await, "Run All runs the block in its shell");
            }
            check(this.update(cx, |t, _| t.bottom == Some(BottomTool::Terminal)).unwrap_or(false), "the Terminal is shown");

            eprintln!("smoke-runerrors: {}", if failed { "FAILED" } else { "OK" });
            if failed {
                let _ = this.update(cx, |t, cx| eprintln!("status {:?}\n{}\n{message}", t.status, terminal(t, cx)));
                std::process::exit(1);
            }
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }
}
