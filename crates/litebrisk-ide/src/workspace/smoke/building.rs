//! `LITEBRISK_IDE_SMOKE_BUILD=1` on an empty scratch folder: Build an Executable, What Changes
//! in a newer version of a package, and Release a Version. PyInstaller, build and twine are
//! small stand-ins in the project's own environment (`fake_tools.py`), the package index is
//! a folder and the remote a bare repository beside the project: nothing leaves it. Exits
//! with code 1 on a failed check; `=dialog`, `=failed`, `=changes`, `=release` and `=asking`
//! stop there with the window open.

use crate::workspace::quality_ui::{update::Wanted, Report};
use crate::workspace::release_ui::What;
use crate::workspace::Workspace;
use gpui::{AsyncWindowContext, Context, WeakEntity, Window};
use keymap::Action;
use run::freeze::Cause;
use run::release::Index;
use std::path::Path;
use std::time::Duration;

const FILES: &[(&str, &str)] = &[
    ("pyproject.toml", "[project]\nname = \"my-shop\"\nversion = \"1.4.2\"\ndependencies = [\"demo-lib==1.0\"]\n"),
    ("my_shop/__init__.py", "\"\"\"Крамниця.\"\"\"\n__version__ = \"1.4.2\"\n"),
    ("my_shop/orders.py", "from demo_lib import Client, connect\n\n\ndef send(order):\n    client = Client('https://shop.example', 10)\n    client.send(order, retries=5)\n    client.close()\n\n\ndef ping():\n    connect('https://shop.example').send('é')\n"),
    ("my tools é/start.py", "import importlib\n\nimportlib.import_module('plugins.extra')\n"),
    ("CHANGELOG.md", "# Changelog\n\n## 1.4.2 - 2025-01-01\n\n- Older\n"),
    (".gitignore", ".venv/\ndist/\n.litebrisk-ide/\n"),
];

async fn wait(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext, until: impl Fn(&Workspace, &gpui::App) -> bool) -> bool {
    for _ in 0..600 {
        if this.update(cx, |t, cx| until(t, cx)).unwrap_or(false) {
            return true;
        }
        cx.background_executor().timer(Duration::from_millis(100)).await;
    }
    false
}

fn git(folder: &Path, args: &[&str]) -> String {
    let out = platform::process::command("git").arg("-C").arg(folder).args(args).output();
    out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default()
}

/// The files, the environment with the stand-ins, and the repository with its remote.
fn prepare(root: &Path) -> Result<std::path::PathBuf, String> {
    let e = |e: std::io::Error| e.to_string();
    for (path, text) in FILES {
        let path = root.join(path);
        path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(&path, text)).map_err(e)?;
    }
    let base = run::discover_all(root).into_iter().find(|i| i.kind == run::InterpKind::System).ok_or("no Python on this computer")?.path;
    let python = run::env::venv::create(&base, &root.join(".venv"))?;
    let out = platform::process::command(&python).args(["-c", include_str!("fake_tools.py")]).arg(root).output().map_err(e)?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned());
    }
    let remote = root.with_file_name("remote.git");
    std::fs::create_dir_all(&remote).map_err(e)?;
    git(&remote, &["init", "-q", "--bare"]);
    git(root, &["init", "-q", "-b", "main"]);
    for (k, v) in [("user.name", "Smoke"), ("user.email", "smoke@example.com"), ("commit.gpgsign", "false"), ("tag.gpgsign", "false"), ("core.autocrlf", "false")] {
        git(root, &["config", k, v]);
    }
    git(root, &["remote", "add", "origin", &remote.to_string_lossy()]);
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "Release 1.4.2"]);
    git(root, &["tag", "v1.4.2"]);
    std::fs::write(root.join("my_shop/cart.py"), "ITEMS = []\n").map_err(e)?;
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "Add a cart for замовлення"]);
    Ok(python)
}

impl Workspace {
    pub(in crate::workspace) fn building_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_BUILD").unwrap_or_default();
        let index = root.with_file_name("index").join("simple.json").to_string_lossy().replace('\\', "/").replace(' ', "%20");
        std::env::set_var("LITEBRISK_IDE_PYPI_INDEX", format!("file:///{}", index.trim_start_matches('/')));
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-build: {} {what}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            let folder = root.clone();
            let python = match cx.background_executor().spawn(async move { prepare(&folder) }).await {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("smoke-build: FAIL the project: {e}");
                    std::process::exit(1);
                }
            };
            let _ = this.update(cx, |t, cx| t.env.update(cx, |e, cx| e.select_path(&python, cx)));
            wait(&this, cx, |t, cx| t.interpreter(cx).is_some_and(|i| i.path == python)).await;

            if !matches!(hold.as_str(), "changes" | "badsum" | "release" | "asking") {
                // An executable: a field that is wrong, a build, a program that misses a
                // module, and the repair.
                let _ = this.update_in(cx, |t, window, cx| {
                    t.open_file(&root.join("my tools é/start.py"), window, cx);
                    t.dispatch(Action::BuildExecutable, window, cx);
                });
                let b = this.update(cx, |t, cx| t.executable_state(cx).0).ok().flatten().unwrap_or_default();
                check(b.script == "my tools é/start.py" && b.one_file, &format!("the script in the editor is offered: {}", b.script));
                if hold == "dialog" {
                    return;
                }
                let _ = this.update_in(cx, |t, window, cx| t.smoke_press("enter", window, cx));
                let built = wait(&this, cx, |t, cx| t.executable_state(cx).1.is_some()).await;
                let made = this.update(cx, |t, cx| t.executable_state(cx).1).ok().flatten();
                check(built && made.as_ref().is_some_and(|m| m.0.is_some_and(|n| n > 0)), &format!("the file is made: {made:?}"));
                let _ = this.update_in(cx, |t, window, cx| t.run_executable(window, cx));
                let ran = wait(&this, cx, |t, cx| t.executable_state(cx).1.is_some()).await;
                let causes = this.update(cx, |t, cx| t.executable_state(cx).1).ok().flatten().map(|o| o.1).unwrap_or_default();
                check(ran && causes == [Cause::HiddenImport("plugins.extra".into())], &format!("why the program fails: {causes:?}"));
                if hold == "failed" {
                    return;
                }
                let _ = this.update_in(cx, |t, window, cx| t.smoke_press("enter", window, cx));
                wait(&this, cx, |t, cx| t.executable_state(cx).1.is_some_and(|o| o.1.is_empty())).await;
                let _ = this.update_in(cx, |t, window, cx| t.run_executable(window, cx));
                let runs = wait(&this, cx, |t, cx| t.runs.panel.as_ref().and_then(|p| p.read(cx).active_text()).unwrap_or_default().contains("the program runs")).await;
                let saved = run::freeze::load(&root).unwrap_or_default();
                check(runs && saved.hidden == ["plugins.extra"], "Add and Build Again repairs it, and it is remembered");
                let script = root.join("my tools é/start.py");
                let text = std::fs::read(&script).unwrap_or_default();
                let _ = std::fs::remove_file(&script);
                let _ = this.update_in(cx, |t, window, cx| {
                    t.dispatch(Action::BuildExecutable, window, cx);
                    t.smoke_press("enter", window, cx);
                    check(t.executable_state(cx).0.is_some(), "a script that is gone keeps the window open");
                    t.smoke_press("escape", window, cx);
                });
                let _ = std::fs::write(&script, text);
            }

            if !matches!(hold.as_str(), "release" | "asking") {
                // What 2.0 breaks: read from the wheel, never run.
                let wanted = |v: &str| Wanted { name: "demo-lib".into(), version: v.into() };
                let _ = this.update_in(cx, |t, window, cx| t.what_changes(wanted("2.0"), window, cx));
                wait(&this, cx, |t, _| !t.report_running(Report::Update)).await;
                let rows = this.update(cx, |t, cx| t.report_lines(cx).iter().map(|l| format!("{} | {}", l.text, l.note)).collect::<Vec<_>>()).unwrap_or_default();
                let has = |a: &str, b: &str| rows.iter().any(|r| r.contains(a) && r.contains(b));
                if hold == "badsum" {
                    let said = this.update(cx, |t, _| t.report_error(Report::Update).unwrap_or_default().to_string()).unwrap_or_default();
                    check(said.contains("checksum"), &format!("an archive with another checksum is refused: {said:?} {rows:?}"));
                } else {
                    check(has("Client", "my_shop/orders.py:5") && has("retries", "orders.py:6") && has("Client.close", "orders.py:7"), &format!("the places that break: {rows:?}"));
                    check(has("timeout", "orders.py:11") && has("shut_down", ""), "a default that changed, and the changelog");
                    check(!root.join("RAN").exists(), "nothing of the package ran");
                }
                if hold == "changes" {
                    return;
                }
                let _ = this.update_in(cx, |t, window, cx| t.what_changes(wanted("9.9"), window, cx));
                wait(&this, cx, |t, _| !t.report_running(Report::Update)).await;
                let said = this.update(cx, |t, _| t.report_error(Report::Update).unwrap_or_default().to_string()).unwrap_or_default();
                check(said.contains("no file of demo-lib 9.9"), &format!("a version the index does not have is said: {said:?}"));
            }

            // A release: the choices, the commit and the tag, the build, two questions.
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::ReleaseVersion, window, cx));
            let state = |t: &Workspace, cx: &gpui::App| t.release_state(cx);
            check(wait(&this, cx, |t, cx| state(t, cx).is_some()).await, "the release window opens");
            let s = this.update(cx, |t, cx| state(t, cx)).ok().flatten().unwrap_or_default();
            check(s.0 == "1.4.3" && s.2 == "- Add a cart for замовлення\n", &format!("the next version, and the commits since the tag: {} {:?}", s.0, s.2));
            let on: Vec<What> = s.3.iter().filter(|x| x.1).map(|x| x.0).collect();
            check(on == [What::Version, What::Changelog, What::Commit, What::Tag, What::Build], &format!("what leaves the computer is not chosen: {on:?}"));
            if hold == "release" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| {
                t.release_set(Some("1.4.2"), None, cx);
                t.start_release(window, cx);
                check(state(t, cx).is_some_and(|s| s.1 == "Choose"), "a version that is not newer is not released");
                t.release_set(Some("1.5.0"), Some((What::Publish, true)), cx);
                t.release_set(None, Some((What::Push, true)), cx);
                t.start_release(window, cx);
            });
            let asked = wait(&this, cx, |t, cx| state(t, cx).is_some_and(|s| s.1.starts_with("Asking") || s.1.starts_with("Stopped"))).await;
            let s = this.update(cx, |t, cx| state(t, cx)).ok().flatten().unwrap_or_default();
            let uploads = root.with_file_name("uploads.jsonl");
            check(asked && s.1 == "Asking(5)" && !uploads.exists(), &format!("everything here is done, and publishing asks: {} {:?}", s.1, s.3));
            check(git(&root, &["log", "-1", "--format=%s"]) == "Release 1.5.0" && git(&root, &["tag", "--points-at", "HEAD"]) == "v1.5.0", "the commit and its tag");
            check(git(&root, &["status", "--porcelain"]).is_empty(), "the commit has every file of the release");
            let init = std::fs::read_to_string(root.join("my_shop/__init__.py")).unwrap_or_default();
            let log = std::fs::read_to_string(root.join("CHANGELOG.md")).unwrap_or_default();
            check(init.contains("\"1.5.0\"") && log.find("## 1.5.0") < log.find("## 1.4.2") && log.contains("замовлення"), "the version and the changelog are in the files");
            if hold == "asking" {
                return;
            }
            // Without a token the tool refuses; with one it goes on.
            let _ = this.update_in(cx, |t, window, cx| {
                t.smoke_press("enter", window, cx);
                check(state(t, cx).is_some_and(|s| s.1 == "Asking(5)"), "Enter does not publish");
                t.answer_release(true, cx);
            });
            check(wait(&this, cx, |t, cx| state(t, cx).is_some_and(|s| s.1 == "Stopped(5)")).await, "a refused upload stops there");
            let id = Index::TestPyPi.token_id("my-shop");
            let stored = platform::secrets::store_password(&id, "smoke-value").is_ok();
            let _ = this.update(cx, |t, cx| t.answer_release(true, cx));
            check(wait(&this, cx, |t, cx| state(t, cx).is_some_and(|s| s.1 == "Asking(5)")).await, "Try Again asks again");
            let _ = this.update(cx, |t, cx| t.answer_release(true, cx));
            wait(&this, cx, |t, cx| state(t, cx).is_some_and(|s| s.1 == "Asking(6)" || s.1 == "Stopped(5)")).await;
            let sent = std::fs::read_to_string(&uploads).unwrap_or_default();
            let last = sent.lines().last().unwrap_or_default();
            if stored {
                check(last.contains("\"password\": true") && last.contains("testpypi") && last.contains("1.5.0") && !sent.contains("smoke-value"), &format!("the upload has the token in its environment only: {last}"));
            } else {
                eprintln!("smoke-build: SKIP the token: no password storage here");
            }
            platform::secrets::forget_password(&id);
            let remote = root.with_file_name("remote.git");
            check(git(&remote, &["tag"]).is_empty(), "nothing is pushed before the answer");
            if stored {
                let _ = this.update(cx, |t, cx| t.answer_release(true, cx));
                check(wait(&this, cx, |t, cx| state(t, cx).is_some_and(|s| s.1 == "Done")).await, "the push");
                check(git(&remote, &["tag"]) == "v1.5.0" && git(&remote, &["log", "-1", "--format=%s", "main"]) == "Release 1.5.0", "the branch and the one tag are there");
            }
            let _ = this.update_in(cx, |t, window, cx| t.smoke_press("escape", window, cx));
            // A folder that is no package.
            let _ = std::fs::remove_file(root.join("pyproject.toml"));
            let _ = this.update_in(cx, |t, window, cx| {
                t.toast = None;
                t.dispatch(Action::ReleaseVersion, window, cx);
            });
            check(wait(&this, cx, |t, _| t.toast.is_some()).await && !this.update(cx, |t, cx| state(t, cx).is_some()).unwrap_or(true), "a project that is no package: a message");
            if failed {
                std::process::exit(1);
            }
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }
}
