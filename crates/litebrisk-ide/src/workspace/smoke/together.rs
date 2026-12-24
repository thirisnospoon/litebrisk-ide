//! `LITEBRISK_IDE_SMOKE_TOGETHER=1` on an empty scratch folder: a Compound with a database in
//! a container (a stand-in for `docker` that this smoke makes), a server waited for by its
//! port, a worker by a line it prints and a check by its exit code; the common log, its
//! filter, the restart of one program and Stop; then what is offered for a project. Exits
//! with code 1 on a failed check; `=show` stops with everything running, `=suggest` at the
//! offer.

use crate::terminal_view::together_tab::ProgramState;
use crate::workspace::Workspace;
use gpui::{AsyncWindowContext, Context, WeakEntity, Window};
use keymap::Action;
use run::{RunConfig, RunKind};
use std::path::Path;
use std::time::Duration;

const SERVER: &str = "import http.server, os, sys\nport = int(sys.argv[1])\nprint('Starting the server é', flush=True)\ns = http.server.HTTPServer(('127.0.0.1', port), http.server.SimpleHTTPRequestHandler)\nprint('Listening', os.getpid(), flush=True)\ns.serve_forever()\n";
const WORKER: &str = "import time\nprint('worker: connecting', flush=True)\ntime.sleep(0.3)\nprint('worker: ready for tasks', flush=True)\nwhile True:\n    time.sleep(0.1)\n";
const CHECK: &str = "print('migrations: nothing to do')\n";
const FRONT: &str = "import sys, time\nprint('frontend compiled', flush=True)\nprint('a warning', file=sys.stderr, flush=True)\nwhile True:\n    time.sleep(0.1)\n";
const COMPOSE: &str = "services:\n  db:\n    image: postgres:16\n    healthcheck:\n      test: [\"CMD\", \"pg_isready\"]\n";

/// Stands in for `docker compose`: healthy at the second question.
const DOCKER: &str = r#"
import json, os, sys, time
here = os.path.dirname(os.path.abspath(sys.argv[0]))
mark = os.path.join(here, "asked")
stop = os.path.join(here, "stopped")
if "up" in sys.argv:
    if os.path.exists(mark):
        os.remove(mark)
    if os.path.exists(stop):
        os.remove(stop)
    print("db-1  | database system is ready", flush=True)
    while not os.path.exists(stop):
        time.sleep(0.05)
elif "ps" in sys.argv:
    second = os.path.exists(mark)
    open(mark, "w").close()
    print(json.dumps({"Service": "db", "State": "running", "Health": "healthy" if second else "starting"}))
elif "stop" in sys.argv:
    open(stop, "w").close()
"#;

/// A `docker` program made of the script above: on Windows with the launcher pip puts before
/// its scripts.
const MAKE: &str = r##"
import os, sys, zipfile, io
code, out = sys.argv[1], sys.argv[2]
os.makedirs(out, exist_ok=True)
if os.name == "nt":
    import pip._vendor.distlib as d
    launcher = open(os.path.join(os.path.dirname(d.__file__), "t64.exe"), "rb").read()
    z = io.BytesIO()
    with zipfile.ZipFile(z, "w") as f:
        f.writestr("__main__.py", code)
    open(os.path.join(out, "docker.exe"), "wb").write(launcher + b'#!"' + sys.executable.encode() + b'"\r\n' + z.getvalue())
else:
    p = os.path.join(out, "docker")
    open(p, "w").write("#!" + sys.executable + "\n" + code)
    os.chmod(p, 0o755)
"##;

async fn wait(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext, until: impl Fn(&Workspace, &gpui::App) -> bool) -> bool {
    for _ in 0..300 {
        if this.update(cx, |t, cx| until(t, cx)).unwrap_or(false) {
            return true;
        }
        cx.background_executor().timer(Duration::from_millis(100)).await;
    }
    false
}

/// Puts the stand-in before everything on PATH.
fn fake_docker(python: &Path, folder: &Path) -> bool {
    let made = platform::process::command(python).args(["-c", MAKE, DOCKER]).arg(folder).output();
    let path = std::env::var_os("PATH").unwrap_or_default();
    if let Ok(p) = std::env::join_paths(std::iter::once(folder.to_path_buf()).chain(std::env::split_paths(&path))) {
        std::env::set_var("PATH", p);
    }
    made.is_ok_and(|o| o.status.success()) && platform::process::docker_program().starts_with(folder)
}

impl Workspace {
    pub(in crate::workspace) fn together_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let _ = std::fs::create_dir_all(root.join("my scripts é"));
        for (name, text) in [("server.py", SERVER), ("worker.py", WORKER), ("check.py", CHECK), ("front.py", FRONT)] {
            let _ = std::fs::write(root.join("my scripts é").join(name), text);
        }
        let _ = std::fs::write(root.join("compose.yaml"), COMPOSE);
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_TOGETHER").unwrap_or_default();
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-together: {} {what}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            wait(&this, cx, |t, cx| t.interpreter(cx).is_some()).await;
            let python = this.update(cx, |t, cx| t.interpreter(cx).map(|i| i.path)).ok().flatten().unwrap_or_default();
            let bin = root.with_file_name("fake docker");
            check(fake_docker(&python, &bin), "the stand-in for docker is found");
            let port = std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map_or(0, |a| a.port());

            let script = |name: &str, file: &str, parameters: String| RunConfig { name: name.into(), target: format!("my scripts é/{file}"), parameters, ..Default::default() };
            let everything = RunConfig {
                name: "Everything".into(),
                kind: RunKind::Compound,
                target: "db;migrations;server;worker;frontend".into(),
                wait_for: format!("db: healthy; migrations: exit; server: {port}; worker: prints ready for tasks"),
                ..Default::default()
            };
            let _ = this.update_in(cx, |t, window, cx| {
                t.reload_runs(cx);
                t.runs.file.configurations = vec![
                    RunConfig { name: "db".into(), kind: RunKind::Compose, target: "compose.yaml".into(), script: "db".into(), ..Default::default() },
                    script("migrations", "check.py", String::new()),
                    script("server", "server.py", port.to_string()),
                    script("worker", "worker.py", String::new()),
                    script("frontend", "front.py", String::new()),
                    everything.clone(),
                ];
                t.save_runs(cx);
                t.run_config(everything.clone(), window, cx);
            });
            let log = |t: &Workspace, cx: &gpui::App| t.runs.panel.as_ref().and_then(|p| p.read(cx).active_text()).unwrap_or_default();
            let up = wait(&this, cx, |t, cx| log(t, cx).contains("frontend compiled")).await;
            let text = this.update(cx, |t, cx| log(t, cx)).unwrap_or_default();
            let at = |s: &str| text.find(s);
            let order = ["database system is ready", "migrations: nothing to do", "Starting the server é", "worker: ready for tasks", "frontend compiled"].map(at);
            check(up && order.iter().all(Option::is_some) && order.windows(2).all(|w| w[0] < w[1]), "one log, each program after the one it waits for");
            if !up {
                eprintln!("smoke-together: {text}");
            }
            check(this.update(cx, |t, cx| t.runs.panel.as_ref().and_then(|p| { let p = p.read(cx); p.program_state(p.common_for_smoke()?, "migrations") })).ok().flatten() == Some(ProgramState::Ended(Some(0))), "a program that is done is shown as done, though its tab was taken by the next");
            if hold == "show" {
                return;
            }

            // The filter, and all of it back.
            let shows = |t: &Workspace, cx: &gpui::App| {
                let s = log(t, cx);
                (s.contains("Listening"), s.contains("worker: ready"))
            };
            let filter = |t: &mut Workspace, i: usize, only: bool, cx: &mut Context<Workspace>| {
                if let Some(p) = t.runs.panel.clone() {
                    p.update(cx, |p, cx| p.filter_common_for_smoke(i, only, cx));
                }
            };
            let _ = this.update(cx, |t, cx| filter(t, 3, true, cx));
            check(wait(&this, cx, |t, cx| shows(t, cx) == (false, true)).await, "only the worker's lines");
            let _ = this.update(cx, |t, cx| filter(t, 3, true, cx));
            check(wait(&this, cx, |t, cx| shows(t, cx) == (true, true)).await, "all of them again");

            // One of them starts again: another process, the rest goes on.
            let common = this.update(cx, |t, cx| t.runs.panel.as_ref().and_then(|p| p.read(cx).common_for_smoke())).ok().flatten().unwrap_or_default();
            let running = |t: &Workspace, cx: &gpui::App, name: &str| t.runs.panel.as_ref().and_then(|p| p.read(cx).program_state(common, name));
            let before = text.matches("Listening").count();
            let _ = this.update_in(cx, |t, _, cx| {
                if let Some(p) = t.runs.panel.clone() {
                    p.update(cx, |_, cx| cx.emit(crate::terminal_view::RunEvent::RestartProgram("server".into())));
                }
            });
            let again = wait(&this, cx, |t, cx| log(t, cx).matches("Listening").count() > before).await;
            let states = this.update(cx, |t, cx| ["db", "server", "worker", "frontend"].map(|n| running(t, cx, n) == Some(ProgramState::Running))).unwrap_or_default();
            check(again && states == [true; 4], &format!("the server started again in the same log, the others run: {states:?}"));

            // Stop ends all of them, the containers too.
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::Stop, window, cx));
            let stopped = wait(&this, cx, |t, cx| ["db", "server", "worker", "frontend"].iter().all(|n| matches!(running(t, cx, n), Some(ProgramState::Ended(_))))).await;
            check(stopped && !run::together::port_open(port), "Stop ends all of them");
            for _ in 0..100 {
                if bin.join("stopped").is_file() {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(100)).await;
            }
            check(bin.join("stopped").is_file(), "and the containers are stopped");

            // A program that ends while its port is waited for: the rest is not started.
            let broken = RunConfig { name: "Broken".into(), target: "migrations;frontend".into(), wait_for: "migrations: 1".into(), ..everything.clone() };
            let _ = this.update_in(cx, |t, window, cx| t.run_config(broken, window, cx));
            wait(&this, cx, |t, cx| log(t, cx).contains("nothing to do")).await;
            cx.background_executor().timer(Duration::from_secs(2)).await;
            check(!this.update(cx, |t, cx| log(t, cx).contains("frontend compiled")).unwrap_or(true), "after a program that failed to come up the next one is not started");
            let unreadable = RunConfig { name: "Unreadable".into(), wait_for: "db: when it likes".into(), ..everything };
            let _ = this.update_in(cx, |t, window, cx| {
                t.toast = None;
                t.run_config(unreadable, window, cx);
                check(t.toast.is_some(), "a wait that cannot be read is said, and nothing starts");
            });

            // What a project has makes a configuration.
            let _ = std::fs::write(root.join("app.py"), "from fastapi import FastAPI\n\napp = FastAPI()\n");
            let _ = std::fs::write(root.join("jobs.py"), "from celery import Celery\n\ncelery = Celery('jobs')\n");
            let _ = this.update_in(cx, |t, window, cx| {
                t.runs.file.configurations.clear();
                t.save_runs(cx);
                t.files = None;
                t.dispatch(Action::StartTogether, window, cx);
            });
            check(wait(&this, cx, |t, _| t.runs.dialog.is_some()).await, "the offer opens the configurations dialog");
            if hold == "suggest" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| {
                t.smoke_press("enter", window, cx);
                let file = run::load(&root).0;
                let made: Vec<String> = file.configurations.iter().map(|c| format!("{} {:?} {}", c.name, c.kind, c.wait_for)).collect();
                check(file.get("Everything").is_some_and(|c| c.wait_for == "db: healthy" && c.target.contains("Celery")), &format!("saved: {made:?}"));
            });
            if failed {
                std::process::exit(1);
            }
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }
}
