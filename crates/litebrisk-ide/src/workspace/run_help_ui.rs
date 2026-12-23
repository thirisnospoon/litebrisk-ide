//! Help with a run that failed for a reason the IDE can do something about: a balloon that
//! offers to install the module it misses, or to stop the process that holds its port, and
//! then to run it again. Nothing happens without a click.

use super::update_ui::button;
use super::{Popup, PopupItem, PopupKind, Target, Workspace};
use crate::terminal_view::FailedRun;
use crate::theme::{ui_px, Theme};
use gpui::prelude::*;
use gpui::{div, px, Context, Task, Window};
use i18n::{tr, trf};
use platform::port::{Holder, PortProcess};
use run::env::{installed, manager, packages};
use run::failure::Failure;
use run::ssh::SshInterpreter;
use run::RunConfig;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Default)]
pub(super) struct RunHelp {
    pub offer: Option<Offer>,
    /// Looks into the last failure; a newer one replaces it.
    _looking: Option<Task<()>>,
}

pub(super) struct Offer {
    cfg: RunConfig,
    /// The Run tab to run again.
    tab: u64,
    pub step: Step,
}

/// The interpreter of a run: its path, or the URI of a remote one, as the Python Packages
/// window names them.
#[derive(Clone)]
pub(super) struct RunPython {
    pub(super) path: PathBuf,
    pub(super) remote: Option<SshInterpreter>,
}

pub(super) enum Step {
    Install { module: String, package: String, python: RunPython },
    Installing { package: String },
    Installed { package: String },
    /// The port, and who holds it now.
    Port(u16, Option<Holder>),
}

impl Workspace {
    /// A run failed: finds out in the background whether there is something to offer.
    pub(super) fn help_failed_run(&mut self, failed: &FailedRun, cx: &mut Context<Self>) {
        if !settings::current().run_help {
            return;
        }
        let FailedRun { tab, cfg, cmd, output } = failed;
        let Some(failure) = run::failure::find(output, cfg, cmd) else { return };
        let look = match failure {
            // Coverage, the debugger and ty have an offer of their own.
            Failure::MissingModule(module) if self.install_offer.as_ref().is_some_and(|o| o.package == module) => return,
            Failure::MissingModule(module) => {
                let Some(python) = self.run_python(cfg, cmd, cx) else { return };
                let (files, root) = (self.files.clone(), self.root.clone());
                cx.background_executor().spawn(async move {
                    let top = module.split('.').next().unwrap_or(&module);
                    // A private module is a part of a package that is broken, not missing.
                    if top.starts_with('_') || index::imports::is_stdlib(top) {
                        return None;
                    }
                    let ours = match files {
                        Some(f) => run::failure::in_project(&f.files, &module),
                        None => run::failure::in_project(&project::FileList::scan(&root).files, &module),
                    };
                    let package = installed::dist_for_module(&module);
                    (!ours).then_some(Step::Install { module, package, python })
                })
            }
            // The port of another machine is not this one's.
            Failure::PortInUse(_) if run::ssh::is_remote(cmd) => return,
            Failure::PortInUse(port) => cx.background_executor().spawn(async move { Some(Step::Port(port, platform::port::holder(port))) }),
        };
        let (cfg, tab) = (cfg.clone(), *tab);
        self.run_help._looking = Some(cx.spawn(async move |this, cx| {
            let Some(step) = look.await else { return };
            let _ = this.update(cx, |this, cx| {
                this.run_help.offer = Some(Offer { cfg, tab, step });
                cx.notify();
            });
        }));
    }

    /// `name` starts again: what was offered for its last run is out of date.
    pub(super) fn run_help_started(&mut self, name: &str) {
        if self.run_help.offer.as_ref().is_some_and(|o| o.cfg.name == name) {
            self.run_help = RunHelp::default();
        }
    }

    /// The Python that ran `cmd`; `None` for Node, a shell and tools that choose their own.
    pub(super) fn run_python(&self, cfg: &RunConfig, cmd: &run::Command, cx: &gpui::App) -> Option<RunPython> {
        if run::ssh::is_remote(cmd) {
            let remote = self.ssh_for(cfg, cx)?;
            return Some(RunPython { path: remote.uri().into(), remote: Some(remote) });
        }
        crate::terminal_view::is_python(&cmd.program).then(|| RunPython { path: cmd.program.clone(), remote: None })
    }

    fn python_label(&self, python: &RunPython, cx: &gpui::App) -> String {
        match &python.remote {
            Some(r) => r.label(),
            None => self.env.read(cx).lookup(&python.path).label(&self.root),
        }
    }

    /// "Install …": into the interpreter of the run, through the queue of Python Packages when
    /// that is the project's.
    pub(super) fn install_missing(&mut self, cx: &mut Context<Self>) {
        if !self.require_trust(cx) {
            return;
        }
        let Some(offer) = self.run_help.offer.as_mut() else { return };
        let Step::Install { package, python, .. } = &offer.step else { return };
        let (package, python) = (package.clone(), python.clone());
        offer.step = Step::Installing { package: package.clone() };
        cx.notify();
        if self.packages_python(cx).0.as_ref() == Some(&python.path) {
            self.queue_install(package, cx);
            return;
        }
        self.status = trf("Installing {package}…", &[("package", &package)]);
        let root = self.root.clone();
        let task = cx.background_executor().spawn({
            let package = package.clone();
            async move {
                let (tool, project) = match python.remote {
                    Some(r) => (packages::Tool::Ssh(r), None),
                    None => (packages::tool_for(&python.path), manager::project_tool(&root, &python.path)),
                };
                super::packages_ui::install(&python.path, &tool, project.as_ref(), &package, "")
            }
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                let ok = res.is_ok();
                let msg = res.unwrap_or_else(|e| trf("Failed: {error}", &[("error", &e)]));
                this.status = msg.clone();
                this.show_toast(msg, !ok, cx);
                this.run_help_installed(&package, ok);
            });
        })
        .detach();
    }

    /// An installation ended: when it is the one a failed run waits for, offer to run again.
    pub(super) fn run_help_installed(&mut self, package: &str, ok: bool) {
        let Some(offer) = self.run_help.offer.as_mut() else { return };
        if !matches!(&offer.step, Step::Installing { package: p } if p == package) {
            return;
        }
        if ok {
            offer.step = Step::Installed { package: package.to_string() };
        } else {
            // The toast says why.
            self.run_help.offer = None;
        }
    }

    /// "Stop Process…": asks, naming the process.
    pub(super) fn ask_stop_port_holder(&mut self, cx: &mut Context<Self>) {
        let Some(Step::Port(port, Some(Holder::Process(p)))) = self.run_help.offer.as_ref().map(|o| &o.step) else { return };
        let items = vec![
            PopupItem {
                label: trf("Stop {process} (PID {pid})", &[("process", &p.name), ("pid", &p.pid.to_string())]),
                detail: trf("it holds port {port}; what it has not saved is lost", &[("port", &port.to_string())]),
                hint: String::new(),
                target: Target::StopPortHolder(p.clone(), *port),
            },
            PopupItem { label: tr("Cancel").into(), detail: String::new(), hint: "Esc".into(), target: Target::Cancel },
        ];
        self.popup = Some(Popup { kind: PopupKind::Confirm, query: String::new(), selected: 1, items });
        cx.notify();
    }

    /// Confirmed: stop the process, wait until the port is free, and run again.
    pub(super) fn stop_port_holder(&mut self, process: PortProcess, port: u16, window: &mut Window, cx: &mut Context<Self>) {
        let shown = format!("{} (PID {})", process.name, process.pid);
        self.status = trf("Stopping {process}…", &[("process", &shown)]);
        let task = cx.background_executor().spawn(async move {
            if !platform::port::stop(&process) {
                return false;
            }
            // The system frees the port a moment after the process has ended.
            for _ in 0..20 {
                if platform::port::holder(port).is_none() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            true
        });
        cx.spawn_in(window, async move |this, cx| {
            let stopped = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if stopped {
                    this.status = trf("Stopped {process}", &[("process", &shown)]);
                    this.rerun_helped(window, cx);
                } else {
                    this.run_help.offer = None;
                    this.show_toast(trf("Cannot stop {process}", &[("process", &shown)]), true, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Run again what failed: in its tab, or as its configuration when the tab is closed.
    pub(super) fn rerun_helped(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Offer { cfg, tab, .. }) = self.run_help.offer.take() else { return };
        if self.runs.panel.as_ref().is_some_and(|p| p.update(cx, |p, _| p.select_run(tab))) {
            self.rerun_active(window, cx);
        } else {
            self.run_config(cfg, window, cx);
        }
    }

    /// The help has something to ask; an installation shows its progress in the status bar.
    pub(super) fn run_help_offered(&self) -> bool {
        self.run_help.offer.as_ref().is_some_and(|o| !matches!(o.step, Step::Installing { .. }))
    }

    /// `lift`: how far above its usual place the balloon stands.
    pub(super) fn render_run_help(&self, lift: f32, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let Offer { cfg, step, .. } = self.run_help.offer.as_ref()?;
        let name = cfg.name.as_str();
        let rerun = || button("run-help-rerun", trf("Rerun '{name}'", &[("name", name)]), true).on_click(cx.listener(|this, _, w, cx| this.rerun_helped(w, cx)));
        let (text, action) = match step {
            // The Python Packages queue shows its progress in the status bar.
            Step::Installing { .. } => return None,
            Step::Install { module, package, python } => (
                trf(
                    "'{name}' needs the module {module}. Install the package {package} into {env}?",
                    &[("name", name), ("module", module), ("package", package), ("env", &self.python_label(python, cx))],
                ),
                Some(
                    button("run-help-install", trf("Install {package}", &[("package", package)]), true)
                        .on_click(cx.listener(|this, _, _, cx| this.install_missing(cx))),
                ),
            ),
            Step::Installed { package } => (trf("{package} is installed. Run '{name}' again?", &[("package", package), ("name", name)]), Some(rerun())),
            Step::Port(port, holder) => {
                let port = port.to_string();
                match holder {
                    Some(Holder::Process(p)) => {
                        let text = trf(
                            "'{name}' could not start: port {port} is in use by {process} (PID {pid}).",
                            &[("name", name), ("port", &port), ("process", &p.name), ("pid", &p.pid.to_string())],
                        );
                        let stop = || button("run-help-stop", tr("Stop Process…"), true).on_click(cx.listener(|this, _, _, cx| this.ask_stop_port_holder(cx)));
                        (text, p.stoppable.then(stop))
                    }
                    Some(Holder::Unknown) => (
                        trf(
                            "'{name}' could not start: port {port} is in use by a process of the system or of another user.",
                            &[("name", name), ("port", &port)],
                        ),
                        None,
                    ),
                    None => (trf("'{name}' could not start: port {port} was in use. It is free now.", &[("name", name), ("port", &port)]), Some(rerun())),
                }
            }
        };
        Some(
            div()
                .id("run-help")
                .occlude()
                .absolute()
                .bottom(ui_px(28.) + px(if lift > 0. { lift + 12. } else { 60. }))
                .right(super::toast_right())
                .w(ui_px(420.))
                .p(px(12.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .rounded(px(8.))
                .bg(Theme::panel())
                .border_1()
                .border_color(Theme::divider())
                .map(crate::ui_kit::floating)
                .text_size(ui_px(13.))
                .text_color(Theme::text())
                .child(div().child(text))
                .child(div().flex().gap(px(8.)).children(action).child(button("run-help-dismiss", tr("Dismiss"), false).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.run_help.offer = None;
                        cx.notify();
                    },
                ))))
                .into_any_element(),
        )
    }
}
