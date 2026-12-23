//! LITEBRISK_IDE_SMOKE_TOURS=1|hold|edit on an empty project: a project without tours has no
//! button; a tour is made at the caret, gets a second step, plays back and forth, finds its
//! steps after the code moved, says when a line is gone; one made elsewhere keeps what is not
//! known, its commands do not run and its paths stay in the project. Prints `smoke-tours: ok ...`
//! or `FAIL ...`; `hold` stays at a step and `edit` at its fields for a screenshot.

use crate::workspace::{LeftTool, Workspace};
use gpui::{Context, Window};
use keymap::Action;
use std::cell::Cell;
use std::time::Duration;

const CODE: &str = "import json\n\n\ndef handle(request):\n    data = json.loads(request.body)\n    return answer(data)\n\n\ndef answer(data):\n    return {\"ok\": True, \"items\": len(data)}\n";
const FOREIGN: &str = r####"{
  "$schema": "https://aka.ms/codetour-schema",
  "title": "How a request is answered",
  "ref": "main",
  "steps": [
    { "title": "Welcome", "description": "Three places, from the request to the answer." },
    { "title": "The request comes in", "file": "app.py", "line": 4, "pattern": "^def handle", "description": "Every request goes through **handle**. It reads the body as JSON:\n\n```py\ndata = json.loads(request.body)\n```\n\nThe answer is made in [#3]; to try it:\n>> python -m app", "commands": ["workbench.action.terminal.new"] },
    { "file": "app.py", "line": 9, "pattern": "^def answer", "description": "### The answer\nCounts the *items*." },
    { "file": "../../outside.txt", "line": 1, "description": "Not in the project" }
  ]
}
"####;

impl Workspace {
    pub(in crate::workspace) fn tours_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let which = std::env::var("LITEBRISK_IDE_SMOKE_TOURS").unwrap_or_default();
        let root = self.root.clone();
        let app = root.join("app.py");
        let written = std::fs::write(&app, CODE).is_ok();
        self.reindex_files(cx);
        cx.spawn_in(window, async move |this, cx| {
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            let failed = Cell::new(!written);
            let check = |ok: bool, what: String| {
                eprintln!("smoke-tours: {} {what}", if ok { "ok" } else { "FAIL" });
                failed.set(failed.get() || !ok);
            };
            pause(800).await;
            check(matches!(this.update(cx, |t, _| t.tours.shown()), Ok(false)), "no window without tours".into());
            let key = |k: &str| gpui::KeyDownEvent { keystroke: gpui::Keystroke::parse(k).unwrap_or_default(), is_held: false };
            let write = |t: &mut Workspace, line: usize, texts: &[&str], a: Action, window: &mut Window, cx: &mut Context<Workspace>| {
                t.open_file(&t.root.join("app.py"), window, cx);
                if let Some(e) = t.active_editor().cloned() {
                    e.update(cx, |e, cx| e.go_to_line(line, cx));
                }
                t.dispatch(a, window, cx);
                for (f, text) in t.tours.fields(cx).iter().zip(texts) {
                    f.update(cx, |f, _| f.buffer.set_text(text));
                }
                t.tours_key(&key("ctrl-enter"), window, cx)
            };
            let made = this.update_in(cx, |t, w, cx| {
                write(t, 3, &["Огляд: the parts", "", "It **starts** here"], Action::NewTour, w, cx) && write(t, 8, &["Answer", "and ends here"], Action::AddTourStep, w, cx)
            });
            let file = root.join(".tours/огляд-the-parts.tour");
            let playing = |cx: &mut gpui::AsyncWindowContext| this.update(cx, |t, cx| t.tours.playing(cx)).ok().flatten();
            let p = playing(cx);
            check(matches!(made, Ok(true)) && file.is_file() && p.as_ref().is_some_and(|p| (p.1, p.2, p.3) == (1, 2, Some(8))), format!("a tour of two steps was made: {p:?}"));
            pause(500).await;
            check(matches!(this.update(cx, |t, _| t.tours.shown()), Ok(true)), "the window comes with the first tour".into());

            // The code moves down, and one line goes.
            let _ = std::fs::write(&app, format!("# new\n# lines\n{}", CODE.replace("def answer(data):", "def reply(data):")));
            let _ = this.update_in(cx, |t, w, cx| {
                t.reload_editors(cx);
                t.dispatch(Action::TourBack, w, cx);
            });
            check(playing(cx).is_some_and(|p| (p.1, p.3) == (0, Some(5))), format!("back at the first step, two lines lower: {:?}", playing(cx)));
            let _ = this.update_in(cx, |t, w, cx| t.dispatch(Action::TourNext, w, cx));
            let note = this.update(cx, |t, cx| t.tours.note(cx)).ok().flatten();
            check(playing(cx).is_some_and(|p| p.1 == 1) && note.is_some(), format!("a line that is gone is said to be: {note:?}"));

            let _ = std::fs::write(&app, CODE);
            let _ = std::fs::write(root.join(".tours/request.tour"), FOREIGN);
            let _ = std::fs::write(root.join(".tours/broken.tour"), "{ \"steps\": [");
            let _ = this.update_in(cx, |t, w, cx| {
                t.reload_editors(cx);
                t.dispatch(Action::EndTour, w, cx);
                t.left = None;
                t.dispatch(Action::ToggleToursWindow, w, cx);
            });
            pause(500).await;
            let state = this.update(cx, |t, cx| (t.tours.counts(), t.tour_plays(), t.left == Some(LeftTool::Tours), t.active_editor().is_some_and(|e| e.read(cx).line_card_line().is_some())));
            check(matches!(state, Ok(((2, 1), false, true, false))), format!("listed, with the broken one: {state:?}"));
            let _ = this.update_in(cx, |t, w, cx| t.start_tour_file(&root.join(".tours/request.tour"), w, cx));
            pause(500).await;
            check(playing(cx).is_some_and(|p| (p.1, p.2, p.3) == (0, 4, None)), format!("a step without a place: {:?}", playing(cx)));
            for (at, line) in [(1, Some(3)), (2, Some(8)), (3, None)] {
                let _ = this.update_in(cx, |t, w, cx| t.tours_key(&key("right"), w, cx));
                check(playing(cx).is_some_and(|p| (p.1, p.3) == (at, line)), format!("step {}: {:?}", at + 1, playing(cx)));
                pause(150).await;
            }
            let _ = this.update_in(cx, |t, w, cx| t.tours_key(&key("escape"), w, cx));
            check(playing(cx).is_none(), "Esc ends it".into());
            check(std::fs::read_to_string(root.join(".tours/request.tour")).is_ok_and(|t| t == FOREIGN), "playing changes no file".into());
            if which != "1" {
                let _ = this.update_in(cx, |t, w, cx| t.start_tour_file(&root.join(".tours/request.tour"), w, cx));
                pause(500).await;
                let _ = this.update_in(cx, |t, w, cx| {
                    t.dispatch(Action::TourNext, w, cx);
                    if which == "edit" {
                        t.edit_step_for_smoke(w, cx);
                    }
                });
                return;
            }
            std::process::exit(i32::from(failed.get()));
        })
        .detach();
    }
}
