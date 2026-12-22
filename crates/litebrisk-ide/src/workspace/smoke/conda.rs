//! `LITEBRISK_IDE_SMOKE_CONDA=1|hold` (empty folder, Windows): a conda environment from
//! `environment.yml` through Add Interpreter, its packages in Python Packages (conda first,
//! pip for what conda does not have), the check of missing packages, and the environment of
//! runs and the terminal. conda is `fake_conda.py`, a stand-in run by a Python of this
//! machine: nothing here says how the real one behaves. Exits with code 1 on a failed check.

use super::newproj::until;
use crate::workspace::packages_ui::Op;
use crate::workspace::{Target, Workspace};
use gpui::{Context, Window};
use keymap::Action;
use run::env::packages::Package;
use run::InterpKind;
use std::time::Duration;

const FAKE: &str = include_str!("fake_conda.py");
const SHOW: &str = "import os\nfrom pathlib import Path\ne = os.environ\nPath('seen.txt').write_text('|'.join([e.get('CONDA_PREFIX', ''), e['PATH'].split(os.pathsep)[0], e.get('FROM_CONDA', '')]), 'utf-8')\n";

impl Workspace {
    pub(in crate::workspace) fn conda_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_CONDA").as_deref() == Ok("hold");
        let root = self.root.clone();
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-conda: {}{what}", if ok { "ok " } else { "FAIL " });
                failed |= !ok;
            };
            let mut base = None;
            for _ in 0..300 {
                base = this
                    .update(cx, |t, cx| t.env.read(cx).all.iter().flatten().find(|i| i.kind == InterpKind::System).map(|i| i.path.clone()))
                    .ok()
                    .flatten();
                if base.is_some() {
                    break;
                }
                pause(200).await;
            }
            let Some(base) = base else {
                eprintln!("smoke-conda: FAIL no Python on this machine");
                std::process::exit(1);
            };
            let bin = root.join("fake bin");
            let _ = std::fs::create_dir_all(&bin);
            let _ = std::fs::write(bin.join("fake_conda.py"), FAKE);
            let exe = bin.join("conda.bat");
            let _ = std::fs::write(&exe, format!("@\"{}\" -X utf8 \"%~dp0fake_conda.py\" %*\r\n", base.display()));
            std::env::set_var("CONDA_EXE", &exe);
            let _ = std::fs::write(root.join("environment.yml"), "name: demo\nchannels:\n  - conda-forge\ndependencies:\n  - python=3.12\n  - scipy\n  - numpy\n");
            let _ = std::fs::write(root.join("requirements.txt"), "numpy\nscipy>=1\nlitebrisk-not-there\n");
            let _ = this.update(cx, |t, cx| t.env.update(cx, |e, cx| e.start_discovery(cx)));
            let mut steps = Vec::new();
            for _ in 0..150 {
                pause(200).await;
                steps = this
                    .update(cx, |t, cx| {
                        t.env_view = t.env.read(cx).view();
                        let items = t.add_interpreter_items("conda").into_iter();
                        items.filter_map(|i| if let Target::SetupStep(s) = i.target { Some(*s) } else { None }).collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                if !steps.is_empty() {
                    break;
                }
            }
            let titles: Vec<_> = steps.iter().map(|s| s.title.clone()).collect();
            check(titles.len() == 6 && titles[0].contains("environment.yml"), &format!("Add Interpreter: {titles:?}"));
            let Some(step) = steps.into_iter().next() else { std::process::exit(1) };
            let _ = this.update_in(cx, |t, window, cx| t.run_setup_step(step, window, cx));
            let _ = until(&this, cx, 120, |t| !t.project_setup_running()).await;
            let (states, log) = this.update(cx, |t, _| (t.project_setup_states(), t.project_setup_log())).unwrap_or_default();
            check(states == ["Done"], &format!("created: {states:?}\n{log}"));
            check(log.contains("env create"), "with conda env create");
            let interp = this.update(cx, |t, cx| t.interpreter(cx)).ok().flatten();
            check(interp.as_ref().is_some_and(|i| i.kind == InterpKind::Conda && i.path.starts_with(root.join(".conda"))), &format!("the interpreter: {interp:?}"));
            check(root.join(".conda").join(".gitignore").is_file(), "kept out of Git");
            let Some(python) = interp.map(|i| i.path) else { std::process::exit(1) };

            let _ = this.update_in(cx, |t, window, cx| {
                t.smoke_press("escape", window, cx);
                t.dispatch(Action::TogglePythonPackages, window, cx);
            });
            let idle = |t: &Workspace| {
                t.packages.as_ref().is_some_and(|p| !p.loading && p.running.is_none() && p.queue.is_empty() && !p.outdated_loading && !p.list.is_empty())
            };
            let _ = until(&this, cx, 60, idle).await;
            let list = |t: &Workspace| t.packages.iter().flat_map(|p| &p.list).map(|p| format!("{} {} {}", p.name, p.version, p.via)).collect::<Vec<_>>();
            let tool = this.update(cx, |t, _| t.packages.as_ref().and_then(|p| p.tool.as_ref()).map(|t| t.label().to_string())).ok().flatten();
            let got = this.update(cx, |t, _| list(t)).unwrap_or_default();
            check(tool.as_deref() == Some("conda") && got.contains(&"numpy 2.1.0 conda".to_string()), &format!("the packages of {tool:?}: {got:?}"));
            let newer = this.update(cx, |t, _| t.packages.as_ref().and_then(|p| p.latest("numpy").cloned())).ok().flatten();
            check(newer.as_deref() == Some("2.2.0"), &format!("a newer numpy: {newer:?}"));
            if hold {
                return;
            }

            // What a requirement check sees: installed by conda, and one that is not there.
            let have = run::env::installed::installed(&python).unwrap_or_default();
            check(have.contains("numpy") && have.contains("scipy") && !have.contains("litebrisk-not-there"), &format!("installed: {have:?}"));

            let toast = |t: &Workspace| t.toast.as_ref().map(|t| t.0.clone()).unwrap_or_default();
            let _ = this.update(cx, |t, cx| t.package_op(Op::Install("rich".into(), String::new()), cx));
            let _ = until(&this, cx, 60, idle).await;
            let got = this.update(cx, |t, _| list(t)).unwrap_or_default();
            check(got.contains(&"rich 13.7.0 conda".to_string()), &format!("rich installed by conda: {got:?}"));
            let numpy = Package { name: "numpy".into(), version: "2.1.0".into(), via: "conda" };
            let _ = this.update(cx, |t, cx| t.package_op(Op::Uninstall(numpy), cx));
            let _ = until(&this, cx, 60, idle).await;
            let (got, said) = this.update(cx, |t, _| (list(t), toast(t))).unwrap_or_default();
            check(got.contains(&"numpy 2.1.0 conda".to_string()) && said.contains("scipy"), &format!("numpy stays, scipy needs it: {said:?}"));
            let _ = this.update(cx, |t, cx| t.package_op(Op::Install("litebrisk-only-on-pypi".into(), String::new()), cx));
            let _ = until(&this, cx, 60, idle).await;
            let said = this.update(cx, |t, _| toast(t)).unwrap_or_default();
            check(said.contains("No matching distribution"), &format!("pip is asked for what conda does not have (offline here): {said:?}"));

            // A run sees the environment as an activated shell would.
            let _ = std::fs::write(root.join("show.py"), SHOW);
            let _ = this.update_in(cx, |t, window, cx| {
                let file = t.root.join("show.py");
                t.open_file(&file, window, cx);
                t.dispatch(Action::RunContext, window, cx);
            });
            let mut seen = String::new();
            for _ in 0..100 {
                pause(200).await;
                seen = std::fs::read_to_string(root.join("seen.txt")).unwrap_or_default();
                if !seen.is_empty() {
                    break;
                }
            }
            let prefix = root.join(".conda").display().to_string();
            check(seen == format!("{prefix}|{prefix}|yes"), &format!("the environment of a run: {seen}"));
            let shell = run::env::terminal::activation(&python, InterpKind::Conda);
            check(shell.env.get("CONDA_PREFIX") == Some(&prefix) && shell.env.get("FROM_CONDA").is_some_and(|v| v == "yes"), "the terminal gets the same");
            eprintln!("smoke-conda: done");
            std::process::exit(i32::from(failed));
        })
        .detach();
    }
}
