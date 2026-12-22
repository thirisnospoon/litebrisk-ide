//! `LITEBRISK_IDE_SMOKE_REQCHECK=1|hold` (empty folder): Python Packages › Check Requirements
//! on a project with a requirements file and a `pyproject.toml`: what is unused, what may be,
//! what is missing; Remove and Add change only their own lines, in an open editor and on disk.
//! Exits with code 1 on a failed check.

use super::newproj::until;
use crate::workspace::Workspace;
use gpui::{Context, Window};
use keymap::Action;
use std::time::Duration;

const REQUIREMENTS: &str = "# web — сервер\r\nPillow==10.0  # images\r\nidle-lib==1.0  # not used\r\n\r\ngunicorn==21.0\r\n";
const PYPROJECT: &str = "[project]\nname = \"demo\"\ndependencies = [\n    \"Pillow>=10\",  # images\n    \"idle-lib\",\n]\n";

impl Workspace {
    pub(in crate::workspace) fn requirements_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_REQCHECK").as_deref() == Ok("hold");
        let root = self.root.clone();
        let write = |name: &str, text: &str| {
            let p = root.join(name);
            let _ = std::fs::create_dir_all(p.parent().unwrap_or(&root));
            let _ = std::fs::write(p, text);
        };
        write("requirements.txt", REQUIREMENTS);
        write("pyproject.toml", PYPROJECT);
        write("app.py", "import os\nfrom PIL import Image\nimport yaml\nimport rich.console\n");
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-reqcheck: {}{what}", if ok { "ok " } else { "FAIL " });
                failed |= !ok;
            };
            pause(800).await;
            let mut base = None;
            for _ in 0..300 {
                base = this
                    .update(cx, |t, cx| t.env.read(cx).all.iter().flatten().find(|i| i.kind == run::InterpKind::System).map(|i| i.path.clone()))
                    .ok()
                    .flatten();
                if base.is_some() {
                    break;
                }
                pause(200).await;
            }
            // A real venv with the metadata of a few packages that are not there.
            let dir = root.join(".venv");
            let made = bg.spawn(async move { run::env::venv::create(&base.ok_or("no Python on this machine")?, &dir) }).await;
            let Ok(python) = made else {
                eprintln!("smoke-reqcheck: FAIL a venv: {made:?}");
                std::process::exit(1);
            };
            let site = run::env::installed::site_packages(&python).into_iter().next().unwrap_or_default();
            for (dist, version, module) in [("Pillow", "10.0", "PIL"), ("idle-lib", "1.0", "idle_lib"), ("PyYAML", "6.0.2", "yaml")] {
                let info = site.join(format!("{}-{version}.dist-info", dist.replace('-', "_")));
                let _ = std::fs::create_dir_all(&info);
                let _ = std::fs::write(info.join("METADATA"), format!("Metadata-Version: 2.1\nName: {dist}\nVersion: {version}\n"));
                let _ = std::fs::write(info.join("RECORD"), format!("{module}/__init__.py,,\n"));
            }
            let _ = this.update_in(cx, |t, window, cx| {
                t.env.update(cx, |e, cx| e.select_path(&python, cx));
                // The requirements file is open: its editor takes the change.
                let file = t.root.join("requirements.txt");
                t.open_file(&file, window, cx);
                t.dispatch(Action::CheckRequirements, window, cx);
            });
            let done = until(&this, cx, 30, |t| t.requirement_state("Pillow").is_some()).await;
            check(done, "the project was read");
            let state = |t: &Workspace, n: &str| t.requirement_state(n).unwrap_or("-");
            let got = this.update(cx, |t, _| ["Pillow", "idle-lib", "gunicorn", "PyYAML", "rich"].map(|n| state(t, n))).unwrap_or_default();
            check(got == ["fine", "unused", "maybe unused", "missing", "missing"], &format!("the report: {got:?}"));
            if hold {
                return;
            }
            let _ = this.update(cx, |t, cx| {
                t.requirement_fix("idle-lib", cx);
                t.requirement_fix("PyYAML", cx);
            });
            pause(500).await;
            let req = std::fs::read_to_string(root.join("requirements.txt")).unwrap_or_default();
            let project = std::fs::read_to_string(root.join("pyproject.toml")).unwrap_or_default();
            check(!req.contains("idle-lib") && !project.contains("idle-lib"), "idle-lib is gone from both files");
            let kept = req.starts_with("# web — сервер\r\nPillow==10.0  # images\r\n") && !req.replace("\r\n", "").contains('\n');
            check(kept, &format!("the rest and its line endings stay: {req:?}"));
            check(req.contains("PyYAML==6.0.2"), "PyYAML is added with its version, in the file's style");
            check(project.contains("\"Pillow>=10\",  # images"), &format!("comments stay in pyproject.toml: {project:?}"));
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::CheckRequirements, window, cx));
            let _ = until(&this, cx, 30, |t| t.requirement_state("Pillow").is_some()).await;
            let got = this.update(cx, |t, _| ["idle-lib", "PyYAML"].map(|n| state(t, n))).unwrap_or_default();
            check(got == ["fine", "fine"], &format!("checked again: {got:?}"));
            // The file changed on disk since the check: its text decides, not the report's.
            let ok = this
                .update(cx, |t, cx| {
                    t.tabs.clear();
                    t.active = None;
                    let file = t.root.join("requirements.txt");
                    let _ = std::fs::write(&file, "# gone\n");
                    t.requirement_fix("gunicorn", cx);
                    std::fs::read_to_string(&file).unwrap_or_default() == "# gone\n"
                })
                .unwrap_or(false);
            check(ok, "a line that is gone changes nothing");
            eprintln!("smoke-reqcheck: done");
            std::process::exit(i32::from(failed));
        })
        .detach();
    }
}
