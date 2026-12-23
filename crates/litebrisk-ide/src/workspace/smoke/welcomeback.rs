//! `LITEBRISK_IDE_SMOKE_WELCOMEBACK=1|hold` (empty folder, needs git): the card shown after a
//! break. A repository with a merge left half-way, changed files with an old and a new TODO,
//! a failed test run and yesterday's session; then no card after a short break and when
//! switched off. Exits with code 1 on a failed check.

use super::newproj::until;
use crate::last_session::Session;
use crate::workspace::{BottomTool, Workspace};
use gpui::{Context, Window};
use std::time::Duration;

const DAY: u64 = 24 * 60 * 60;
const EVENTS: &str = "{\"event\":\"start\",\"id\":\"test_a.py::test_x\"}\n{\"event\":\"finish\",\"id\":\"test_a.py::test_x\",\"outcome\":\"failed\",\"duration\":0.1,\"message\":\"boom\",\"output\":\"\"}\n";

impl Workspace {
    pub(in crate::workspace) fn welcome_back_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_WELCOMEBACK").as_deref() == Ok("hold");
        let root = self.root.clone();
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-welcomeback: {}{what}", if ok { "ok " } else { "FAIL " });
                failed |= !ok;
            };
            pause(800).await;
            let write = |name: &str, text: &str| {
                let _ = std::fs::write(root.join(name), text);
            };
            let git = |args: &[&str]| {
                let mut c = std::process::Command::new("git");
                platform::process::no_window(&mut c);
                c.arg("-C").arg(&root).args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"]).args(args);
                c.output().is_ok_and(|o| o.status.success())
            };
            git(&["init", "-q", "-b", "main"]);
            write("a.py", "# TODO: old\nx = 1\n");
            write("notes é.py", "y = 1\n");
            git(&["add", "."]);
            check(git(&["commit", "-qm", "one"]), "a repository");
            git(&["checkout", "-qb", "side"]);
            write("a.py", "# TODO: old\nx = 2\n");
            git(&["commit", "-qam", "two"]);
            git(&["checkout", "-q", "main"]);
            write("a.py", "# TODO: old\nx = 3\n");
            git(&["commit", "-qam", "three"]);
            git(&["merge", "-q", "side"]);
            write("notes é.py", "y = 1\n# TODO: finish 🙂\n");
            let _ = run::pytest::history::save(&root, "Tests", EVENTS);
            let session = |ago: u64| Session { at: update::now() - ago, files: vec![root.join("notes é.py"), root.join("gone.py")], ..Default::default() };
            let _ = session(DAY).save(&root);

            let _ = this.update(cx, |t, cx| t.welcome_back_on_start(cx));
            let shown = until(&this, cx, 20, |t| t.welcome_back_card().is_some()).await;
            let card = this.update(cx, |t, _| t.welcome_back_card()).ok().flatten().unwrap_or_default();
            check(shown, "the card after a day");
            check(card.operation == Some("merge") && card.changes == 2, &format!("the {:?} and {} changes on {:?}", card.operation, card.changes, card.branch));
            check(card.failed.as_ref().is_some_and(|f| f.count == 1 && f.first == "test_a.py::test_x"), &format!("the failed test: {:?}", card.failed));
            check(card.files == [root.join("notes é.py")], &format!("the files, without the one that is gone: {:?}", card.files));
            let todos: Vec<_> = card.todos.iter().map(|t| t.text.as_str()).collect();
            check(todos == ["TODO: finish 🙂"], &format!("the new TODO only: {todos:?}"));
            if hold {
                return;
            }
            let ran = this.update_in(cx, |t, window, cx| {
                t.show_last_failed(window, cx);
                t.bottom == Some(BottomTool::Run)
            });
            check(ran.unwrap_or(false), "a click opens the failed run");

            let _ = session(60).save(&root);
            let _ = this.update(cx, |t, cx| {
                t.close_welcome_back(false, cx);
                t.welcome_back_on_start(cx);
            });
            pause(3000).await;
            check(this.update(cx, |t, _| t.welcome_back_card().is_none()).unwrap_or(false), "no card after a minute");

            let _ = session(DAY).save(&root);
            let kept = this.update(cx, |t, _| {
                t.remember_session();
                Session::load(&t.root)
            });
            let kept = kept.ok().flatten().unwrap_or_default();
            check(!kept.after_break(update::now()) && kept.files.len() == 2, &format!("leaving the window remembers it: {kept:?}"));

            let _ = session(DAY).save(&root);
            let off = this.update(cx, |t, cx| {
                t.close_welcome_back(true, cx);
                t.welcome_back_on_start(cx);
                settings::current().welcome_back
            });
            pause(3000).await;
            let none = this.update(cx, |t, _| t.welcome_back_card().is_none()).unwrap_or(false);
            check(off.is_ok_and(|on| !on) && none, "no card once switched off");
            eprintln!("smoke-welcomeback: done");
            std::process::exit(i32::from(failed));
        })
        .detach();
    }
}
