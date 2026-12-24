//! `LITEBRISK_IDE_SMOKE_FORM=1` on an empty scratch folder: Run with a Form for an argparse
//! script with a non-ASCII name and a space, for one with commands, from the Parameters field
//! of the configurations dialog, and for files without a command line. Exits with code 1 on a
//! failed check. `=show` and `=commands` stop there with the window open.

use crate::workspace::Workspace;
use gpui::{AsyncWindowContext, Context, WeakEntity, Window};
use keymap::Action;
use std::time::Duration;

const RESIZE: &str = r#""""Resizes pictures."""
import argparse
import json


def main():
    parser = argparse.ArgumentParser(description="Makes smaller copies of pictures and keeps the originals.")
    parser.add_argument("source", help="folder with the pictures")
    parser.add_argument("-o", "--output-dir", default="small", help="where the copies go")
    parser.add_argument("--width", type=int, required=True, help="width in pixels; the height follows")
    parser.add_argument("--quality", type=float, default=0.85, help="from 0 to 1, for JPEG")
    parser.add_argument("--format", choices=["jpeg", "png", "webp"], default="jpeg", help="format of the copies")
    parser.add_argument("--watermark", metavar="FILE", dest="watermark_file", help="a picture to put in the corner")
    parser.add_argument("--dry-run", action="store_true", help="only list what would be done")
    parser.add_argument("--progress", action=argparse.BooleanOptionalAction, default=True, help="show how far it is")
    parser.add_argument("-v", "--verbose", action="count", default=0, help="say more; twice for everything")
    parser.add_argument("--tag", action="append", help="words written into the copies")
    print("ARGS", json.dumps(vars(parser.parse_args()), ensure_ascii=True, sort_keys=True))


if __name__ == "__main__":
    main()
"#;

const SHOP: &str = r#"import argparse

top = argparse.ArgumentParser(description="Works with the shop's data.")
top.add_argument("--config", help="settings file")
sub = top.add_subparsers(dest="cmd", required=True)
load = sub.add_parser("load", help="Loads products from a file.")
load.add_argument("file")
load.add_argument("--limit", type=int)
clean = sub.add_parser("clean", help="Removes old orders.")
clean.add_argument("--days", type=int, default=30)
clean.add_argument("--limit", type=int)

if __name__ == "__main__":
    print("SHOP", vars(top.parse_args()))
"#;

async fn wait(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext, until: impl Fn(&Workspace, &gpui::App) -> bool) -> bool {
    for _ in 0..300 {
        if this.update(cx, |t, cx| until(t, cx)).unwrap_or(false) {
            return true;
        }
        cx.background_executor().timer(Duration::from_millis(100)).await;
    }
    false
}

impl Workspace {
    pub(in crate::workspace) fn script_form_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let script = root.join("мої tools").join("resize ü.py");
        let shop = root.join("shop.py");
        let plain = root.join("plain.py");
        let _ = std::fs::create_dir_all(root.join("мої tools"));
        for (path, text) in [(&script, RESIZE), (&shop, SHOP), (&plain, "print('argparse')\n")] {
            if let Err(e) = std::fs::write(path, text) {
                eprintln!("smoke-form: cannot write {}: {e}", path.display());
            }
        }
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_FORM").unwrap_or_default();
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-form: {} {what}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            wait(&this, cx, |t, cx| t.interpreter(cx).is_some()).await;
            let state = |t: &Workspace, cx: &gpui::App| t.form_state(cx);
            let output = |t: &Workspace, cx: &gpui::App| t.runs.panel.as_ref().and_then(|p| p.read(cx).active_text()).unwrap_or_default();

            // A script without arguments says so and opens nothing.
            let _ = this.update_in(cx, |t, window, cx| {
                t.open_file(&plain, window, cx);
                t.toast = None;
                t.dispatch(Action::RunWithForm, window, cx);
            });
            check(wait(&this, cx, |t, _| t.toast.is_some()).await && !this.update(cx, |t, cx| state(t, cx).is_some()).unwrap_or(true), "a file without arguments: a message, no form");

            if hold == "commands" {
                let _ = this.update_in(cx, |t, window, cx| {
                    t.open_file(&shop, window, cx);
                    t.dispatch(Action::RunWithForm, window, cx);
                });
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| {
                t.open_file(&script, window, cx);
                t.dispatch(Action::RunWithForm, window, cx);
            });
            let open = wait(&this, cx, |t, cx| state(t, cx).is_some()).await;
            let labels = this.update(cx, |t, cx| state(t, cx)).ok().flatten().map(|s| s.0).unwrap_or_default();
            check(open && labels.len() == 10 && labels[0] == "source" && labels[2] == "--width", &format!("the arguments are fields: {labels:?}"));
            let _ = this.update_in(cx, |t, window, cx| {
                t.finish_form(true, window, cx);
                check(state(t, cx).is_some(), "an empty required field keeps the form open");
                t.script_form_set("source", "my photos", cx);
                t.script_form_set("--width", "wide", cx);
                t.finish_form(true, window, cx);
                check(state(t, cx).is_some(), "a word where a number goes keeps it open too");
            });
            let _ = this.update_in(cx, |t, window, cx| {
                t.script_form_set("--width", "640", cx);
                t.script_form_set("--format", "webp", cx);
                t.script_form_set("--verbose", "2", cx);
                t.script_form_set("--tag", "sea \"summer 2026\"", cx);
                let line = state(t, cx).map(|s| s.1).unwrap_or_default();
                check(line == "--width 640 --format webp -vv --tag sea --tag \"summer 2026\" \"my photos\"", &format!("the command line: {line}"));
                if hold != "show" {
                    t.finish_form(true, window, cx);
                }
            });
            if hold == "show" {
                return;
            }
            let ran = wait(&this, cx, |t, cx| output(t, cx).contains("ARGS {")).await;
            let out = this.update(cx, |t, cx| output(t, cx)).unwrap_or_default().replace(['\r', '\n'], "");
            check(ran && out.contains("\"tag\": [\"sea\", \"summer 2026\"]") && out.contains("\"source\": \"my photos\"") && out.contains("\"verbose\": 2"), "Run gives the script what the form says");
            if !ran {
                eprintln!("smoke-form: {out}");
            }

            // The saved values come back, with the text of the editor and not of the disk.
            let _ = this.update_in(cx, |t, window, cx| {
                if let Some(e) = t.active_editor().cloned() {
                    e.update(cx, |e, cx| e.replace_all_text(&RESIZE.replace("\"--dry-run\"", "\"--pretend\""), cx));
                }
                t.dispatch(Action::RunWithForm, window, cx);
            });
            wait(&this, cx, |t, cx| state(t, cx).is_some()).await;
            let (labels, line) = this.update(cx, |t, cx| state(t, cx)).ok().flatten().unwrap_or_default();
            check(line.contains("--width 640") && labels.iter().any(|l| l == "--pretend"), "the form opens with the last values and the unsaved text");
            let _ = this.update_in(cx, |t, window, cx| {
                t.smoke_press("escape", window, cx);
                check(state(t, cx).is_none(), "Esc closes it");
            });

            // Commands, and the Parameters field of the dialog.
            let _ = this.update_in(cx, |t, window, cx| {
                t.open_file(&shop, window, cx);
                t.dispatch(Action::RunWithForm, window, cx);
            });
            wait(&this, cx, |t, cx| state(t, cx).is_some()).await;
            let _ = this.update_in(cx, |t, window, cx| {
                t.script_form_set("--config", "a b.toml", cx);
                t.script_form_set("--limit", "5", cx);
                t.smoke_press("pagedown", window, cx);
                let (labels, line) = state(t, cx).unwrap_or_default();
                check(labels == ["--config", "--days", "--limit"] && line == "--config \"a b.toml\" clean --limit 5", &format!("another command keeps the fields it has too: {line}"));
                t.finish_form(false, window, cx);
                let saved = run::load(&root).0.get("shop").cloned();
                check(saved.as_ref().is_some_and(|c| c.parameters == "--config \"a b.toml\" clean --limit 5" && !c.temporary), "Save keeps the configuration");
                t.dispatch(Action::EditRunConfigurations, window, cx);
                let cfg = saved.unwrap_or_default();
                t.form_for_dialog(&cfg, window, cx);
            });
            wait(&this, cx, |t, cx| state(t, cx).is_some()).await;
            let _ = this.update_in(cx, |t, window, cx| {
                t.script_form_set("--days", "7", cx);
                t.smoke_press("enter", window, cx);
                check(state(t, cx).is_none() && t.runs.dialog.is_some(), "OK goes back to the configurations dialog");
                t.smoke_press("enter", window, cx);
                let saved = run::load(&root).0.get("shop").map(|c| c.parameters.clone()).unwrap_or_default();
                check(saved == "--config \"a b.toml\" clean --days 7 --limit 5", &format!("which saves it: {saved}"));
            });
            // Broken while typed: read as far as possible or refused, never a hang.
            let _ = this.update_in(cx, |t, window, cx| {
                if let Some(e) = t.active_editor().cloned() {
                    e.update(cx, |e, cx| e.replace_all_text(&SHOP[..SHOP.len() / 2], cx));
                }
                t.toast = None;
                t.dispatch(Action::RunWithForm, window, cx);
            });
            check(wait(&this, cx, |t, cx| state(t, cx).is_some() || t.toast.is_some()).await, "a script cut in half answers");
            if failed {
                std::process::exit(1);
            }
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }
}
