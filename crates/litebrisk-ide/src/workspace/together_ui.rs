//! Starting everything together: a Compound starts its programs in order, waits for a port, a
//! healthy container, an exit code or a printed line where it is told to, and shows them all in
//! one log (`terminal_view::together_tab`). A project without a Compound is offered one made
//! from what it has (`run::together::suggest`).

use super::before_launch_ui::Then;
use super::Workspace;
use crate::terminal_view::together_tab::ProgramState;
use gpui::{Context, Window};
use i18n::{tr, trf};
use run::env::logged::{self, Log};
use run::together::{self, Health, Wait};
use run::{RunConfig, RunKind};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

/// Between two looks at what is waited for.
const LOOK: Duration = Duration::from_millis(300);
/// How long a program may take to appear at all: Before launch steps are not counted.
const APPEAR: Duration = Duration::from_secs(60);
/// One question to Docker.
const DOCKER: Duration = Duration::from_secs(20);

fn wait_text(w: &Wait) -> String {
    match w {
        Wait::Port(p) => trf("port {port}", &[("port", &p.to_string())]),
        Wait::Exit => tr("exit code 0").into(),
        Wait::Healthy => tr("a healthy container").into(),
        Wait::Prints(t) => trf("the line \"{text}\"", &[("text", t)]),
    }
}

impl Workspace {
    /// Starts the programs of the Compound `cfg` with a common log; false when its waits
    /// cannot be read.
    pub(super) fn start_together(&mut self, cfg: &RunConfig, members: Vec<RunConfig>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let waits = match together::waits(&cfg.wait_for) {
            Ok(w) => w,
            Err(part) => {
                self.show_toast(trf("'{name}': cannot read what to wait for: {part}", &[("name", &cfg.name), ("part", &part)]), true, cx);
                return false;
            }
        };
        let panel = self.ensure_run_panel(window, cx);
        // A page in a browser is debugged, not run: it has no output here.
        let names: Vec<String> = members.iter().filter(|m| m.kind != RunKind::JsDebug).map(|m| m.name.clone()).collect();
        let running: Vec<String> = names.iter().filter(|n| panel.read(cx).running_named(n)).cloned().collect();
        let log = panel.update(cx, |p, cx| {
            cx.notify();
            p.stop_named(&cfg.name);
            // Those left from before start again.
            running.iter().for_each(|n| p.stop_named(n));
            p.open_common(cfg.clone(), names)
        });
        let mut stages = together::stages(members, &waits).into_iter();
        let Some(first) = stages.next() else { return true };
        let launch = |this: &mut Self, m: Vec<RunConfig>, window: &mut Window, cx: &mut Context<Self>| {
            this.launch_members(m.into_iter().map(|c| (c, Then::Run)).collect(), window, cx);
        };
        let Some((mut name, mut wait)) = first.wait.clone() else {
            launch(self, first.members, window, cx);
            panel.update(cx, |p, _| p.common_started(log));
            return true;
        };
        let mut compose = first.members.last().filter(|m| m.kind == RunKind::Compose).cloned();
        launch(self, first.members, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            loop {
                let ready = Self::wait_for(&this, log, &name, &wait, compose.take(), cx).await;
                if !ready {
                    break;
                }
                let Some(stage) = stages.next() else { break };
                let next = stage.wait.clone();
                compose = stage.members.last().filter(|m| m.kind == RunKind::Compose).cloned();
                let started = this.update_in(cx, |this, window, cx| {
                    let on = this.runs.panel.as_ref().is_some_and(|p| p.read(cx).common_goes_on(log));
                    if on {
                        launch(this, stage.members, window, cx);
                    }
                    on
                });
                match next.filter(|_| started.unwrap_or(false)) {
                    Some(n) => (name, wait) = n,
                    None => break,
                }
            }
            let _ = this.update(cx, |this, cx| {
                if let Some(p) = &this.runs.panel {
                    p.update(cx, |p, cx| {
                        p.common_started(log);
                        cx.notify();
                    });
                }
            });
        })
        .detach();
        true
    }

    /// Until program `name` is ready; false when it ended before that, or the Compound was
    /// stopped.
    async fn wait_for(this: &gpui::WeakEntity<Self>, log: u64, name: &str, wait: &Wait, compose: Option<RunConfig>, cx: &mut gpui::AsyncWindowContext) -> bool {
        let say = |state: Option<String>, line: String, cx: &mut gpui::AsyncWindowContext| {
            let _ = this.update(cx, |this, cx| {
                if let Some(p) = &this.runs.panel {
                    p.update(cx, |p, cx| {
                        p.common_waits(log, name, state, &line);
                        cx.notify();
                    });
                }
            });
        };
        let what = wait_text(wait);
        say(Some(what.clone()), trf("the next programs wait for {what}", &[("what", &what)]), cx);
        let began = Instant::now();
        let mut absent = began;
        let failed = loop {
            let now = this.update(cx, |this, cx| {
                let p = this.runs.panel.as_ref()?.read(cx);
                // Its Before launch steps may still run.
                let coming = this.before.is_some() || !this.before_members.is_empty();
                let printed = matches!(wait, Wait::Prints(t) if p.program_printed(log, name, t));
                p.common_goes_on(log).then(|| (p.program_state(log, name), coming, printed))
            });
            let Ok(Some((Some(state), coming, printed))) = now else { return false };
            if coming {
                absent = Instant::now();
            }
            let ready = match (&state, wait) {
                (ProgramState::Ended(Some(0)), Wait::Exit) => true,
                _ if printed => true,
                (ProgramState::Ended(_), _) => break trf("ended before it was ready ({what}): the programs after it do not start", &[("what", &what)]),
                (ProgramState::NotStarted, _) if absent.elapsed() > APPEAR => break tr("did not start: the programs after it do not start either").into(),
                (ProgramState::NotStarted, _) => false,
                (ProgramState::Running, Wait::Port(port)) => {
                    let port = *port;
                    cx.background_executor().spawn(async move { together::port_open(port) }).await
                }
                (ProgramState::Running, Wait::Healthy) => match &compose {
                    Some(c) => {
                        let Ok(root) = this.read_with(cx, |this, _| this.root.clone()) else { return false };
                        let mut cmd = together::compose_state(&root, c).to_std();
                        platform::process::no_window(&mut cmd);
                        let out = cx.background_executor().spawn(async move { quality::exec::run(cmd, None, DOCKER, &AtomicBool::new(false)) }).await;
                        match out.map(|o| together::health(&o.stdout)) {
                            Ok(Health::Unhealthy) => break tr("its container is unhealthy: the programs after it do not start").into(),
                            Ok(Health::NoCheck) => {
                                say(None, tr("the container runs; it has no health check to wait for").into(), cx);
                                return true;
                            }
                            Ok(h) => h == Health::Healthy,
                            // Docker is busy, or the container is not made yet.
                            Err(_) => false,
                        }
                    }
                    None => break tr("only a Docker Compose configuration can be waited for as healthy").into(),
                },
                (ProgramState::Running, _) => false,
            };
            if ready {
                say(None, trf("ready after {seconds} s", &[("seconds", &format!("{:.1}", began.elapsed().as_secs_f32()))]), cx);
                return true;
            }
            cx.background_executor().timer(LOOK).await;
        };
        say(None, failed, cx);
        false
    }

    /// The containers of a Docker Compose configuration stop with its run: the end of
    /// `docker compose up` does not stop them when it is killed.
    pub(super) fn stop_containers(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(cfg) = self.runs.file.get(name).filter(|c| c.kind == RunKind::Compose) else { return };
        // Started again already: `up` takes the containers over.
        if self.runs.panel.as_ref().is_some_and(|p| p.read(cx).running_named(name)) {
            return;
        }
        let mut cmd = together::compose_stop(&self.root, cfg).to_std();
        platform::process::no_window(&mut cmd);
        let task = cx.background_executor().spawn(async move { logged::run(cmd, &Log::default(), &AtomicBool::new(false)) });
        let name = name.to_string();
        cx.spawn(async move |this, cx| {
            if let Err(logged::Failure::Failed(e)) = task.await {
                let _ = this.update(cx, |this, cx| this.show_toast(trf("The containers of '{name}' may still run: {error}", &[("name", &name), ("error", &e)]), true, cx));
            }
        })
        .detach();
    }

    /// Start Everything Together…: configurations for what the project has, shown in the
    /// configurations dialog to look at and save.
    pub(super) fn suggest_together(&mut self, cx: &mut Context<Self>) {
        if !self.require_trust(cx) {
            return;
        }
        self.reload_runs(cx);
        let (root, files, existing) = (self.root.clone(), self.files.clone(), self.runs.file.configurations.clone());
        let task = cx.background_executor().spawn(async move {
            let scanned = files.is_none().then(|| project::FileList::scan(&root).files);
            let files = files.as_ref().map(|f| &f.files).or(scanned.as_ref());
            let paths: Vec<_> = files.into_iter().flatten().map(|f| root.join(f)).collect();
            together::suggest(&root, &paths, &existing).ok_or(existing.len())
        });
        cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |this, cx| match found {
                Ok(add) => this.open_run_dialog_with(add, cx),
                // Two configurations are enough for a Compound made by hand.
                Err(n) if n > 1 => this.show_toast(tr("Fewer than two programs are found by themselves. Add a Compound in Edit Configurations and name what it starts").into(), true, cx),
                Err(_) => this.show_toast(tr("Fewer than two programs are found: a server, a Compose file, Celery or a package.json with a dev script").into(), true, cx),
            });
        })
        .detach();
    }
}
