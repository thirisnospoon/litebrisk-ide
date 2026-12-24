//! SSH interpreters in the UI: Add SSH Interpreter (a host from `~/.ssh/config` or typed,
//! then one of the Pythons found there), choosing one in the interpreter popup, and runs
//! that upload the project and execute on the host (see `run::ssh`). Interpreters in
//! containers and in WSL (`run::wsl`) are picked and used in the same way.

use super::{PopupItem, PopupKind, Target, Workspace};
use gpui::{Context, Window};
use i18n::{tr, trf};
use run::ssh::{self, HostInfo, SshInterpreter};
use run::{wsl, Command, RunConfig};
use std::path::Path;

/// What is said while the project gets ready to run at `host`: uploaded, or used as it is.
pub(super) fn preparing(host: &str, root: &Path, remote_root: &str) -> String {
    let place = ssh::place(host);
    if wsl::in_place(host, root, remote_root) {
        trf("Starting in {place}…", &[("place", &place)])
    } else {
        trf("Uploading the project to {host}…", &[("host", &place)])
    }
}

impl Workspace {
    /// The SSH interpreter a configuration runs with: its own, else the project's.
    pub(super) fn ssh_for(&self, cfg: &RunConfig, cx: &gpui::App) -> Option<SshInterpreter> {
        match cfg.interpreter.as_deref() {
            Some(p) if ssh::is_uri(p) => self.env.read(cx).ssh_by_uri(p),
            Some(_) => None,
            None => self.env.read(cx).ssh(),
        }
    }

    /// Debug, coverage and profiling are Python's: for an npm or Node.js configuration they
    /// say so instead of quietly using a local Python. True when blocked.
    pub(super) fn remote_blocks(&mut self, cfg: &RunConfig, what: &str, cx: &mut Context<Self>) -> bool {
        if cfg.kind.is_node() {
            self.show_toast(trf("{what} is not available for npm and Node.js configurations yet: run '{name}' instead", &[("what", what), ("name", &cfg.name)]), true, cx);
            return true;
        }
        if cfg.kind == run::RunKind::Compose {
            self.show_toast(trf("{what} is for programs, not for containers: run '{name}' instead", &[("what", what), ("name", &cfg.name)]), true, cx);
            return true;
        }
        false
    }

    /// Run with an SSH interpreter: the same command as locally, wrapped in `ssh`. The upload
    /// happens in [`Self::run_remote_command`], so a Rerun uploads too.
    pub(super) fn run_remote(&mut self, cfg: RunConfig, remote: SshInterpreter, window: &mut Window, cx: &mut Context<Self>) {
        if !self.env_files_ok(&cfg, cx) {
            return;
        }
        let local = run::build(&self.root, &cfg, Path::new(&remote.python));
        let cmd = ssh::wrap(&self.root, &remote, &cfg, &local);
        self.run_command(cfg, cmd, window, cx);
    }

    /// A remote command: upload what changed, then start it. False for a local command.
    pub(super) fn run_remote_command(&mut self, cfg: RunConfig, cmd: Command, tab: Option<u64>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((host, local, rr)) = ssh::sync_target(&cmd) else { return false };
        self.status = preparing(&host, &local, &rr);
        cx.notify();
        let tests = ssh::test_events(&cmd).is_some();
        let mut cmd = cmd;
        let task = cx.background_executor().spawn(async move {
            let s = ssh::sync(&host, &local, &rr)?;
            if tests {
                ssh::ensure_test_runner(&host).map_err(|e| trf("cannot upload the test runner: {error}", &[("error", &e.to_string())]))?;
            }
            ssh::resolve_forward(&mut cmd).map_err(|e| trf("cannot find the container's address: {error}", &[("error", &e.to_string())]))?;
            Ok::<_, String>((ssh::place(&host), s, cmd))
        });
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match res {
                    Ok((host, s, cmd)) => {
                        this.run_command_now(cfg, cmd, tab, window, cx);
                        if s.uploaded + s.deleted > 0 {
                            this.status = trf(
                                "Uploaded {n} file(s) ({kb} KB) to {host}, removed {removed}; running",
                                &[("n", &s.uploaded.to_string()), ("kb", &s.bytes.div_ceil(1024).to_string()), ("host", &host), ("removed", &s.deleted.to_string())],
                            );
                        }
                    }
                    Err(e) => {
                        this.status = trf("Upload failed: {error}", &[("error", &e)]);
                        this.show_toast(trf("Cannot upload the project: {error}", &[("error", &e)]), true, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        true
    }

    /// The interpreter popup's rows for SSH interpreters, and "Add SSH Interpreter…".
    pub(super) fn ssh_interpreter_items(&self, ql: &str) -> Vec<PopupItem> {
        let current = self.env_view.selected.clone();
        let mut v: Vec<PopupItem> = self
            .env_view
            .ssh
            .iter()
            .filter(|s| s.label().to_lowercase().contains(ql) || s.uri().to_lowercase().contains(ql))
            .map(|s| PopupItem {
                label: s.label(),
                detail: trf("{uri} · project in {dir}", &[("uri", &s.uri()), ("dir", &s.clone().at(&self.root).remote_root)]),
                hint: if current.as_deref() == Some(s.uri().as_str()) { "✓".into() } else { String::new() },
                target: Target::SshUse(s.uri()),
            })
            .collect();
        if "add ssh interpreter".contains(ql) || tr("Add SSH Interpreter…").to_lowercase().contains(ql) {
            v.push(PopupItem {
                label: tr("Add SSH Interpreter…").into(),
                detail: tr("a Python on another machine, through ssh").into(),
                hint: String::new(),
                target: Target::AddSsh,
            });
        }
        for distro in wsl::distros() {
            let label = trf("Add WSL Interpreter ({distro})…", &[("distro", &distro)]);
            if format!("add wsl interpreter ({distro})").to_lowercase().contains(ql) || label.to_lowercase().contains(ql) {
                v.push(PopupItem {
                    label,
                    detail: tr("a Python in Linux on this machine; starts WSL if it is not running").into(),
                    hint: String::new(),
                    target: Target::SshHost(wsl::host(&distro)),
                });
            }
        }
        if "add docker interpreter".contains(ql) || tr("Add Docker Interpreter…").to_lowercase().contains(ql) {
            v.push(PopupItem {
                label: tr("Add Docker Interpreter…").into(),
                detail: tr("a Python in a container or one of the project's dev containers").into(),
                hint: String::new(),
                target: Target::AddDocker,
            });
        }
        v
    }

    /// Hosts: `~/.ssh/config` aliases, and what is typed (`user@host` or `user@host:port`).
    pub(super) fn ssh_host_items(&self, q: &str) -> Vec<PopupItem> {
        let ql = q.trim().to_lowercase();
        let hosts = ssh::config_hosts();
        let mut v: Vec<PopupItem> = hosts
            .iter()
            .filter(|h| h.to_lowercase().contains(&ql))
            .map(|h| PopupItem { label: h.clone(), detail: "~/.ssh/config".into(), hint: String::new(), target: Target::SshHost(h.clone()) })
            .collect();
        let typed = q.trim();
        if !typed.is_empty() && !hosts.iter().any(|h| h == typed) && !typed.contains(char::is_whitespace) {
            v.insert(
                0,
                PopupItem {
                    label: trf("Connect to {host}", &[("host", typed)]),
                    detail: "user@host or user@host:port".into(),
                    hint: "Enter".into(),
                    target: Target::SshHost(typed.to_string()),
                },
            );
        }
        if v.is_empty() {
            v.push(PopupItem {
                label: tr("Type user@host").into(),
                detail: tr("keys and the ssh agent are used; passwords are not supported").into(),
                hint: String::new(),
                target: Target::Cancel,
            });
        }
        v
    }

    pub(super) fn ssh_python_items(&self, q: &str) -> Vec<PopupItem> {
        let ql = q.to_lowercase();
        let Some((host, info)) = &self.env_view.ssh_found else { return Vec::new() };
        let mut v: Vec<PopupItem> = info
            .pythons
            .iter()
            .filter(|(p, _)| p.to_lowercase().contains(&ql))
            .map(|(p, ver)| PopupItem {
                label: format!("Python {ver}"),
                detail: p.clone(),
                hint: String::new(),
                target: Target::SshPython(host.clone(), p.clone(), ver.clone()),
            })
            .collect();
        if v.is_empty() {
            v.push(PopupItem {
                label: trf("No Python found on {host}", &[("host", &ssh::place(host))]),
                detail: if ssh::container_of(host).is_some() {
                    tr("use an image with Python (python:3.12-slim or the project's own)")
                } else {
                    tr("install python3 there")
                }
                .into(),
                hint: String::new(),
                target: Target::Cancel,
            });
        }
        v
    }

    /// A picked host: connect and list its Pythons.
    pub(super) fn ssh_pick_host(&mut self, host: String, window: &mut Window, cx: &mut Context<Self>) {
        self.popup = None;
        self.status = trf("Connecting to {host}…", &[("host", &ssh::place(&host))]);
        let h = host.clone();
        let root = self.root.clone();
        let task = cx.background_executor().spawn(async move { ssh::probe(&h, &root) });
        cx.spawn_in(window, async move |this, cx| {
            let res: Result<HostInfo, String> = task.await;
            let _ = this.update_in(cx, |this, _, cx| {
                match res {
                    Ok(info) => {
                        this.status = trf("{host}: {n} Python interpreter(s)", &[("host", &ssh::place(&host)), ("n", &info.pythons.len().to_string())]);
                        this.env.update(cx, |e, _| e.ssh_found = Some((host, info)));
                        this.open_env_popup(PopupKind::SshPythons, cx);
                    }
                    Err(e) => {
                        let place = ssh::place(&host);
                        let msg = trf("Cannot connect to {host}: {error}", &[("host", &place), ("error", &e)]);
                        this.status = msg.clone();
                        this.show_toast(msg, true, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// A picked Python: becomes the project interpreter, with the project folder on the host
    /// at `~/litebrisk-projects/<name>`, or where WSL sees the project itself.
    pub(super) fn ssh_pick_python(&mut self, host: String, python: String, version: String, window: &mut Window, cx: &mut Context<Self>) {
        self.popup = None;
        let found = self.env.update(cx, |e, _| e.ssh_found.take()).map(|(_, i)| i).unwrap_or_default();
        self.reload_runs(cx);
        let existing = self.env.read(cx).ssh_interpreters().iter().find(|s| s.host == host).map(|s| s.remote_root.clone());
        // A dev container has the project mounted: its folder there, not an upload of its own.
        let mounted = self.docker_take_mount(&host);
        let remote_root = match (wsl::distro_of(&host), found.project) {
            // Its usual place is not written down: it stays right when the project moves.
            (Some(d), Some(p)) if wsl::folder(d, &self.root).as_deref() == Some(&p) => String::new(),
            (Some(_), Some(p)) => p,
            (Some(_), None) => ssh::default_remote_root(&found.home, &self.root),
            (None, _) => mounted.or(existing).unwrap_or_else(|| ssh::default_remote_root(&found.home, &self.root)),
        };
        let s = SshInterpreter { host, python, version, remote_root };
        self.env.update(cx, |e, cx| e.add_ssh(s.clone(), cx));
        self.status = trf("Interpreter: {name}", &[("name", &s.label())]);
        let s = s.at(&self.root);
        let msg = if wsl::in_place(&s.host, &self.root, &s.remote_root) {
            trf("Runs use {python} in the project's own folder, {dir} there.", &[("python", &s.label()), ("dir", &s.remote_root)])
        } else {
            trf(
                "Runs use {python} on {host}. The project is uploaded to {dir} before each run.",
                &[("python", &s.label()), ("host", &ssh::place(&s.host)), ("dir", &s.remote_root)],
            )
        };
        self.show_toast(msg, false, cx);
        self.focus_editor(window, cx);
        cx.notify();
    }

    pub(super) fn ssh_use(&mut self, uri: String, window: &mut Window, cx: &mut Context<Self>) {
        self.popup = None;
        self.env.update(cx, |e, cx| e.select(Some(uri), cx));
        self.status = trf("Interpreter: {name}", &[("name", &self.interpreter_label(cx))]);
        self.focus_editor(window, cx);
        cx.notify();
    }
}
