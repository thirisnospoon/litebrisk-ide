//! `LITEBRISK_IDE_SMOKE_PROJSETUP=1|hold|dialog` (empty folder): a cloned project without an
//! environment. The offer comes once, not in restricted mode, not after "Never for this
//! project"; Set Up makes `.venv`, fails to install (pip is offline under smokes) and still
//! adds the run configurations; Try Again does only what is left; Cancel stops a step and
//! removes the half-made environment. Exits with code 1 on a failed check.

use super::newproj::until;
use crate::workspace::Workspace;
use gpui::{Context, Window};
use keymap::Action;
use std::time::Duration;

impl Workspace {
    pub(in crate::workspace) fn project_setup_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = std::env::var("LITEBRISK_IDE_SMOKE_PROJSETUP").unwrap_or_default();
        let root = self.root.clone();
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-projsetup: {}{what}", if ok { "ok " } else { "FAIL " });
                failed |= !ok;
            };
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            // The empty folder was looked at with the first interpreters.
            let found = until(&this, cx, 60, |t| t.project_setup_looked()).await;
            check(found, "the machine's interpreters are known");
            check(this.update(cx, |t, _| t.project_setup_offer().is_none()).unwrap_or(false), "no offer for an empty folder");

            let write = |name: &str, text: &str| {
                let p = root.join(name);
                let _ = std::fs::create_dir_all(p.parent().unwrap_or(&root));
                let _ = std::fs::write(p, text);
            };
            write("requirements.txt", "# залежності\r\nlitebrisk-no-such-package==1.0\r\n");
            write("main.py", "def main():\n    print('hi')\n\n\nif __name__ == \"__main__\":\n    main()\n");
            write("tests/test_a.py", "def test_a():\n    assert True\n");

            platform::trust::set_restricted(true);
            let _ = this.update(cx, |t, cx| t.project_setup_look_again(cx));
            pause(1500).await;
            check(this.update(cx, |t, _| t.project_setup_offer().is_none()).unwrap_or(false), "no offer in restricted mode");
            platform::trust::set_restricted(false);

            let _ = this.update(cx, |t, cx| t.project_setup_look_again(cx));
            let offered = until(&this, cx, 20, |t| t.project_setup_offer().is_some()).await;
            let steps = this.update(cx, |t, _| t.project_setup_offer()).ok().flatten().unwrap_or_default();
            check(offered && steps.len() == 3, &format!("offered: {steps:?}"));
            if mode == "hold" {
                return;
            }
            let _ = this.update(cx, |t, cx| {
                t.project_setup_never(cx);
                t.project_setup_look_again(cx);
            });
            pause(1500).await;
            check(this.update(cx, |t, _| t.project_setup_offer().is_none()).unwrap_or(false), "not offered again after Never for this project");

            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::SetUpProject, window, cx));
            let ready = until(&this, cx, 20, |t| t.project_setup_states().len() == 3).await;
            check(ready, "Set Up Project… shows the steps all the same");
            check(!root.join(".venv").exists(), "nothing is done before the button");
            let _ = this.update_in(cx, |t, window, cx| t.smoke_press("enter", window, cx));
            let ended = until(&this, cx, 180, |t| !t.project_setup_running()).await;
            let states = this.update(cx, |t, _| t.project_setup_states()).unwrap_or_default();
            check(ended && states.len() == 3 && states[0] == "Done" && states[1].starts_with("Failed") && states[2] == "Done", &format!("a failed install leaves the rest: {states:?}"));
            let log = this.update(cx, |t, _| t.project_setup_log()).unwrap_or_default();
            check(log.contains("-m venv") && log.contains("litebrisk-no-such-package"), "the output has the commands and pip's words");
            let (python, runs) = this
                .update(cx, |t, cx| (t.interpreter(cx).map(|i| i.path.display().to_string()).unwrap_or_default(), t.runs.file.configurations.iter().map(|c| c.name.clone()).collect::<Vec<_>>()))
                .unwrap_or_default();
            check(python.contains(".venv"), &format!("the interpreter: {python}"));
            check(runs.len() == 2 && run::load(&root).0.selected.is_some(), &format!("run configurations: {runs:?}"));
            if mode == "dialog" {
                return;
            }

            write("requirements.txt", "# nothing left\n");
            let _ = this.update_in(cx, |t, window, cx| t.smoke_press("enter", window, cx));
            let _ = until(&this, cx, 60, |t| !t.project_setup_running()).await;
            let states = this.update(cx, |t, _| t.project_setup_states()).unwrap_or_default();
            check(states.iter().all(|s| s == "Done"), &format!("Try Again finishes it: {states:?}"));
            let again = this.update(cx, |t, _| t.runs.file.configurations.len()).unwrap_or(0);
            check(again == 2, "the run configurations are not added twice");
            let venvs = this.update(cx, |t, _| t.project_setup_log().matches("-m venv").count()).unwrap_or(0);
            check(venvs == 1, "the environment is not made twice");
            let _ = this.update_in(cx, |t, window, cx| t.smoke_press("escape", window, cx));

            // Cancelled while it runs.
            let dir = root.join("venv");
            let _ = this.update_in(cx, |t, window, cx| {
                let Some(base) = t.env.read(cx).all.iter().flatten().find(|i| i.kind == run::InterpKind::System).map(|i| i.path.clone()) else { return };
                let step = scaffold::setup::Step { title: "Create venv".into(), action: scaffold::setup::Action::Venv { base, dir: dir.clone() } };
                t.run_setup_step(step, window, cx);
            });
            let begun = until(&this, cx, 20, |t| t.root.join("venv").exists()).await;
            let _ = this.update(cx, |t, _| t.project_setup_cancel());
            let _ = until(&this, cx, 30, |t| !t.project_setup_running()).await;
            let states = this.update(cx, |t, _| t.project_setup_states()).unwrap_or_default();
            check(begun && states.first().is_some_and(|s| s.starts_with("Failed")), &format!("cancelled: {states:?}"));
            check(!root.join("venv").exists(), "the half-made environment is gone");
            let busy = this.update(cx, |t, cx| t.env.read(cx).busy).unwrap_or(true);
            check(!busy, "another environment can be made");
            eprintln!("smoke-projsetup: done");
            std::process::exit(i32::from(failed));
        })
        .detach();
    }
}
