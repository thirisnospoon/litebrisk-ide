//! `LITEBRISK_IDE_SMOKE_NEWPROJ=1` (any project): File › New Project. In a scratch folder it
//! creates a Pure Python project with pip + venv and Git, and checks the files, `.venv`, the
//! repository, the selected run configuration and that the project then asks where to open,
//! at `main.py`. A FastAPI project with pip + venv follows: the smoke keeps pip offline, so
//! installing fails, and the dialog must show the failed step with pip's error, keep the
//! files made so far and offer Open Anyway. Exits with code 1 on a failed check.

use crate::workspace::{PopupKind, Workspace};
use gpui::{AsyncWindowContext, ClipboardItem, Context, KeyDownEvent, Keystroke, WeakEntity, Window};
use keymap::Action;
use scaffold::{Packages, Template};
use std::path::Path;
use std::time::{Duration, Instant};

/// Waits up to `secs` for `f` to hold.
pub(super) async fn until(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext, secs: u64, f: impl Fn(&Workspace) -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(secs) {
        if this.update(cx, |t, _| f(t)).unwrap_or(false) {
            return true;
        }
        cx.background_executor().timer(Duration::from_millis(200)).await;
    }
    false
}

async fn create(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext, template: Template, name: &str, base: &Path) -> bool {
    let base = base.to_path_buf();
    let name = name.to_string();
    let _ = this.update_in(cx, |t, window, cx| {
        t.new_project = None;
        t.popup = None;
        t.dispatch(Action::NewProject, window, cx);
    });
    let ready = until(this, cx, 30, |t| t.new_project_smoke_ready()).await;
    let _ = this.update(cx, |t, cx| {
        t.new_project_smoke_set(template, &name, &base, Packages::Venv, cx);
        t.new_project_smoke_create(cx);
    });
    ready
}

impl Workspace {
    pub(in crate::workspace) fn new_project_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let base = std::env::temp_dir().join(format!("litebrisk-newproj-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let _ = std::fs::create_dir_all(&base);
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-newproj: {what}: {}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            cx.background_executor().timer(Duration::from_millis(800)).await;

            // Editing keys and Ctrl+V reach the dialog's field, not the file open behind it.
            let typed = this.update_in(cx, |t, window, cx| {
                let file = t.root.join("behind.py");
                let _ = std::fs::write(&file, "x = 1\n");
                t.open_file(&file, window, cx);
                t.dispatch(Action::NewProject, window, cx);
                let kept = cx.read_from_clipboard();
                cx.write_to_clipboard(ClipboardItem::new_string("pasted".into()));
                let mut names = Vec::new();
                for k in ["ctrl-a", "backspace", "ctrl-v"] {
                    let ev = KeyDownEvent { keystroke: Keystroke::parse(k).expect("keystroke"), is_held: false };
                    t.on_key_down(&ev, window, cx);
                    names.push(t.new_project.as_ref().map(|d| d.fields()[0].read(cx).text_string()).unwrap_or_default());
                }
                if let Some(c) = kept {
                    cx.write_to_clipboard(c);
                }
                (names, t.active_editor().map(|e| e.read(cx).text_string()))
            });
            let (names, behind) = typed.unwrap_or_default();
            check(names.get(1).is_some_and(String::is_empty) && names.get(2).is_some_and(|n| n == "pasted"), &format!("keys edit the name: {names:?}"));
            check(behind.as_deref() == Some("x = 1\n"), &format!("the file behind is untouched: {behind:?}"));

            // Pure Python, pip + venv, Git.
            let ready = create(&this, cx, Template::Python, "hello app", &base).await;
            check(ready, "Python, uv, git and gh looked for");
            let opened = until(&this, cx, 120, |t| t.new_project.is_none() && t.popup.as_ref().is_some_and(|p| p.kind == PopupKind::OpenWhere)).await;
            let dir = base.join("hello app");
            let steps = this.update(cx, |t, _| t.new_project_smoke_state()).ok().flatten();
            check(opened, &format!("created, then asks where to open it (dialog: {steps:?})"));
            let pending = this.update(cx, |t, _| t.project_pending.clone()).ok().flatten();
            check(pending.as_deref() == Some(dir.join("main.py").as_path()), &format!("opens at main.py: {pending:?}"));
            let shown: Vec<String> = this.update(cx, |t, _| t.open_where_items("").into_iter().map(|i| i.detail).collect()).unwrap_or_default();
            check(shown.len() == 2 && shown.iter().all(|d| Path::new(d) == dir), &format!("asks about the project folder: {shown:?}"));
            let main = std::fs::read_to_string(dir.join("main.py")).unwrap_or_default();
            check(main.contains("print(\"Hello from hello app!\")"), "main.py");
            let py = std::fs::read_to_string(dir.join("pyproject.toml")).unwrap_or_default();
            check(py.contains("name = \"hello-app\""), "pyproject.toml");
            check(run::venv_python(&dir.join(".venv")).is_some(), ".venv has a Python");
            check(dir.join(".git").is_dir() && dir.join(".gitignore").is_file(), "Git repository and .gitignore");
            let (runs, _) = run::load(&dir);
            check(runs.selected.as_deref() == Some("main") && runs.configurations.len() == 1, &format!("run configuration: {:?}", runs.selected));

            // FastAPI with pip offline: the install fails, what was made stays.
            let _ = create(&this, cx, Template::FastApi, "api", &base).await;
            let ended = until(&this, cx, 120, |t| t.new_project_smoke_state().is_some_and(|(_, finished, _)| finished)).await;
            let state = this.update(cx, |t, _| t.new_project_smoke_state()).ok().flatten();
            check(ended, &format!("FastAPI steps end: {state:?}"));
            let (states, _, error) = state.unwrap_or_default();
            check(
                states == ["Done", "Done", "Done", "Failed", "Waiting"],
                &format!("folder, files, .venv done, install failed, Git not run: {states:?}"),
            );
            check(error.as_deref().is_some_and(|e| !e.is_empty()), &format!("pip's error shown: {error:?}"));
            let api = base.join("api");
            check(api.join("app/main.py").is_file() && api.join("tests/test_main.py").is_file(), "FastAPI files kept");
            let (runs, _) = run::load(&api);
            check(runs.selected.as_deref() == Some("FastAPI"), "FastAPI run configuration");
            let _ = this.update(cx, |t, cx| t.new_project_open_anyway(cx));
            let pending = this.update(cx, |t, _| t.project_pending.clone()).ok().flatten();
            check(pending.as_deref() == Some(api.join("app/main.py").as_path()), &format!("Open Anyway: {pending:?}"));

            let _ = std::fs::remove_dir_all(&base);
            eprintln!("smoke-newproj: done");
            std::process::exit(i32::from(failed));
        })
        .detach();
    }
}
