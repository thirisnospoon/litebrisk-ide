//! LITEBRISK_IDE_SMOKE_WSL=1 on an empty folder, with WSL installed (this starts it): Add WSL
//! Interpreter for the default distribution, a run in the project itself with its traceback
//! link, unittest's tree, a profile, a server reached from Windows, and Stop on a program that ignores
//! Ctrl+C. Exits with 1 on a failed check; `hold` leaves the window open at the end.

use crate::workspace::{PopupKind, Workspace};
use gpui::{Context, Window};
use run::{wsl, RunConfig, RunKind};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

const PORT: u16 = 18765;

fn port_open() -> bool {
    TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], PORT)), Duration::from_millis(500)).is_ok()
}

impl Workspace {
    pub(in crate::workspace) fn wsl_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_WSL").is_ok_and(|v| v == "hold");
        let root = self.root.clone();
        let write = |name: &str, text: &str| {
            let _ = std::fs::write(root.join(name), text);
        };
        write("util.py", "def boom():\n    raise ValueError('from Linux')\n");
        write("app.py", "import os, sys\nimport util\n\nprint('on', sys.platform, 'in', os.getcwd())\nutil.boom()\n");
        write("test_u.py", "import unittest\n\n\nclass T(unittest.TestCase):\n    def test_good(self):\n        pass\n\n    def test_bad(self):\n        self.assertEqual(1, 2)\n");
        write(
            "serve.py",
            &format!("import http.server, signal\n\nsignal.signal(signal.SIGINT, signal.SIG_IGN)\nprint('serving', flush=True)\nhttp.server.HTTPServer(('127.0.0.1', {PORT}), http.server.SimpleHTTPRequestHandler).serve_forever()\n"),
        );
        cx.spawn_in(window, async move |this, cx| {
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                failed |= !ok;
                eprintln!("smoke-wsl: {} {what}", if ok { "ok" } else { "FAIL" });
            };
            let text = |this: &gpui::WeakEntity<Workspace>, cx: &mut gpui::AsyncWindowContext| {
                this.update(cx, |t, cx| t.runs.panel.as_ref().and_then(|p| p.read(cx).active_text()).unwrap_or_default()).unwrap_or_default()
            };
            let until = async |this: &gpui::WeakEntity<Workspace>, cx: &mut gpui::AsyncWindowContext, needle: &str| {
                for _ in 0..150 {
                    pause(100).await;
                    let t = text(this, cx);
                    if t.contains(needle) {
                        return t;
                    }
                }
                text(this, cx)
            };

            let Some(distro) = wsl::distros().into_iter().next() else {
                eprintln!("smoke-wsl: FAIL no distribution");
                std::process::exit(1);
            };
            let host = wsl::host(&distro);
            let row = this.update(cx, |t, _| t.ssh_interpreter_items("wsl").iter().any(|i| i.label.contains(&distro))).unwrap_or(false);
            check(row, &format!("the interpreter list offers {distro}"));

            let _ = this.update_in(cx, |t, w, cx| t.ssh_pick_host(host.clone(), w, cx));
            for _ in 0..300 {
                pause(100).await;
                if this.update(cx, |t, _| t.popup.as_ref().is_some_and(|p| p.kind == PopupKind::SshPythons)).unwrap_or(false) {
                    break;
                }
            }
            let pythons = this.update(cx, |t, cx| t.env.read(cx).ssh_found.clone()).ok().flatten().map(|(_, i)| i.pythons).unwrap_or_default();
            check(!pythons.is_empty(), &format!("Pythons {pythons:?}"));
            let Some((py, ver)) = pythons.first().cloned() else { std::process::exit(1) };
            let _ = this.update_in(cx, |t, w, cx| t.ssh_pick_python(host.clone(), py, ver, w, cx));
            pause(500).await;
            let there = wsl::folder(&distro, &root).unwrap_or_default();
            let (label, saved, now) = this
                .update(cx, |t, cx| {
                    let saved = run::load(&t.root).0.ssh.first().map(|s| (s.uri(), s.remote_root.clone()));
                    (t.interpreter_label(cx), saved, t.env.read(cx).ssh().map(|s| s.remote_root))
                })
                .unwrap_or_default();
            check(label.starts_with("WSL Python 3") && label.contains(&distro), &format!("status bar {label:?}"));
            check(saved.as_ref().is_some_and(|(u, r)| u.starts_with(wsl::SCHEME) && r.is_empty()), &format!("saved {saved:?}"));
            check(now.as_deref() == Some(&there), &format!("the project there: {now:?}"));

            let run = |name: &str, kind: RunKind| RunConfig { name: name.into(), kind, target: name.into(), ..Default::default() };
            let _ = this.update_in(cx, |t, w, cx| t.run_config(run("app.py", RunKind::Python), w, cx));
            let out = until(&this, cx, "Process finished").await;
            // The console wraps long lines.
            let flat = out.replace(['\n', '\r'], "");
            check(flat.contains(&format!("on linux in {there}")), "the script runs in the project's own folder");
            check(flat.contains(&format!("wsl -d {distro} ")), "the command line shown is wsl's");
            check(flat.contains("ValueError: from Linux"), "the traceback is there");
            let link = this.update(cx, |t, cx| t.runs.panel.as_ref().and_then(|p| p.read(cx).first_link())).ok().flatten();
            check(format!("{link:?}").contains("app.py"), &format!("the first link {link:?}"));

            let _ = this.update_in(cx, |t, w, cx| t.run_config(run("test_u.py", RunKind::Unittest), w, cx));
            until(&this, cx, "Process finished").await;
            pause(500).await;
            let summary = this.update(cx, |t, cx| t.runs.panel.as_ref().and_then(|p| p.read(cx).tests_summary())).ok().flatten().unwrap_or_default();
            check(summary.contains("failed: 1, passed: 1 of 2"), &format!("tests {summary:?}"));

            let _ = this.update_in(cx, |t, w, cx| t.profile_config(run("app.py", RunKind::Python), w, cx));
            let mut functions = Vec::new();
            for _ in 0..200 {
                pause(100).await;
                functions = this.update(cx, |t, cx| t.profiled_functions(cx)).unwrap_or_default();
                if !functions.is_empty() {
                    break;
                }
            }
            check(functions.iter().any(|f| f.contains("boom")), &format!("the profile has {} functions, boom among them", functions.len()));
            let extra: Vec<String> = std::fs::read_dir(&root)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| !n.ends_with(".py") && n != "__pycache__")
                .collect();
            check(extra.is_empty(), &format!("nothing is left in the project: {extra:?}"));

            let _ = this.update_in(cx, |t, w, cx| t.run_config(run("serve.py", RunKind::Python), w, cx));
            until(&this, cx, "serving").await;
            let mut open = false;
            for _ in 0..30 {
                pause(200).await;
                open = bg.spawn(async { port_open() }).await;
                if open {
                    break;
                }
            }
            check(open, "a server in WSL answers on localhost here");
            let _ = this.update(cx, |t, cx| t.runs.panel.clone().map(|p| p.update(cx, |p, _| p.stop())));
            until(&this, cx, "Process finished").await;
            pause(1000).await;
            let left = bg.spawn(async move { run::ssh::run_script(&host, "pgrep -f '[s]erve.py$'; true", None) }).await;
            check(left.as_deref().is_ok_and(|l| l.trim().is_empty()), &format!("Stop ends a program that ignores Ctrl+C, left {left:?}"));
            check(!bg.spawn(async { port_open() }).await, "its port is closed");

            if failed {
                eprintln!("smoke-wsl: FAILED\n{out}");
                std::process::exit(1);
            }
            eprintln!("smoke-wsl: OK");
            if !hold {
                let _ = this.update(cx, |_, cx| cx.quit());
            }
        })
        .detach();
    }
}
