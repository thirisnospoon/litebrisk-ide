//! Startup Tasks (Settings › Tools › Startup Tasks): run configurations that start when the
//! project opens, one after another, without opening a window; a quiet line says which, with
//! Stop. A list that came with the project's files (a clone, a pull) is asked about first,
//! also in a trusted project, and nothing starts in a restricted one.

use super::settings_ui::SetCtl;
use super::update_ui::button;
use super::{menu_ui::Entry, Workspace};
use crate::theme::{ui_px, Theme};
use gpui::prelude::*;
use gpui::{div, px, Context, Window};
use i18n::{tr, trf};
use run::{startup, OnStart, RunConfig, RunKind};
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::Duration;

/// The line goes by itself.
const SHOWN: Duration = Duration::from_secs(12);

#[derive(Default)]
pub(super) struct Startup {
    /// The list was read: once for a window.
    read: bool,
    /// Names that came with the project and wait for an answer.
    ask: Vec<String>,
    queue: VecDeque<RunConfig>,
    started: Vec<String>,
    /// Not started: no such configuration, or it could not start.
    failed: Vec<String>,
    /// The line is on screen.
    line: bool,
}

impl Startup {
    /// Something of it is on screen.
    pub(super) fn busy(&self) -> bool {
        self.line || !self.ask.is_empty()
    }
}

/// The names in the settings dialog, and as they were when it opened.
#[derive(Clone, Default)]
pub(super) struct Draft {
    pub names: Vec<String>,
    was: Vec<String>,
}

impl Workspace {
    /// The project opened, or was trusted just now.
    pub(super) fn startup_tasks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(feature = "smoke")]
        let asked = std::env::var_os("LITEBRISK_IDE_SMOKE_STARTUP").is_some();
        #[cfg(not(feature = "smoke"))]
        let asked = false;
        if (crate::smoke::active() && !asked) || platform::trust::restricted() || std::mem::replace(&mut self.startup.read, true) {
            return;
        }
        let root = self.root.clone();
        let task = cx.background_executor().spawn(async move { (startup::take_restart(&root, update::now()), startup::load(&root)) });
        cx.spawn_in(window, async move |this, cx| {
            let (restart, tasks) = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if tasks.is_empty() {
                    return;
                }
                let (ask, mut names): (Vec<_>, Vec<_>) = tasks.into_iter().partition(|t| t.ask);
                match restart {
                    Some(running) => names.retain(|t| running.contains(&t.name)),
                    None => this.startup.ask = ask.into_iter().map(|t| t.name).collect(),
                }
                this.startup_start(names.into_iter().map(|t| t.name).collect(), window, cx);
            });
        })
        .detach();
    }

    fn startup_start(&mut self, names: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.reload_runs(cx);
        for name in names {
            match self.startup_members(&name) {
                Some(members) => self.startup.queue.extend(members),
                None => self.startup.failed.push(name),
            }
        }
        self.startup_next(window, cx);
        if self.startup.queue.is_empty() && !self.startup.failed.is_empty() {
            self.startup_said(cx);
        }
        cx.notify();
    }

    /// What starts for `name`: a compound's members one by one. No window opens for them.
    fn startup_members(&self, name: &str) -> Option<Vec<RunConfig>> {
        let cfg = self.runs.file.get(name)?;
        let all = if cfg.kind == RunKind::Compound { self.runs.file.compound_members(cfg).ok()? } else { vec![cfg.clone()] };
        Some(all.into_iter().map(|c| RunConfig { on_start: OnStart::Nothing, ..c }).collect())
    }

    /// Starts what waits, as far as it can: the interpreter must be known, and one Before
    /// launch goes on at a time.
    pub(super) fn startup_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.startup.queue.is_empty() {
            return;
        }
        while self.before.is_none() {
            let env = self.env.read(cx);
            let ready = env.all.is_some() || env.local_known();
            let Some(cfg) = self.startup.queue.pop_front_if(|c| ready || c.kind.is_node() || c.interpreter.is_some()) else { break };
            // A program on another host starts once the project is uploaded.
            let (name, remote) = (cfg.name.clone(), self.ssh_for(&cfg, cx).is_some());
            self.run_config(cfg, window, cx);
            if remote || self.before.is_some() || self.run_is_up(&name, cx) {
                self.startup.started.push(name);
            } else {
                self.startup.failed.push(name);
            }
        }
        if self.startup.queue.is_empty() {
            self.startup_said(cx);
        }
        cx.notify();
    }

    /// Whether configuration `name` has a Run tab whose program runs, or a debug session.
    fn run_is_up(&self, name: &str, cx: &gpui::App) -> bool {
        self.runs.panel.as_ref().is_some_and(|p| p.read(cx).running_named(name)) || self.debug.read(cx).is_live()
    }

    /// One balloon at a time in this corner.
    fn startup_waits(&self, cx: &gpui::App) -> bool {
        self.trust_balloon || self.install_offer.is_some() || self.env.read(cx).offer.is_some() || self.setup_offered() || self.toast.is_some()
    }

    /// Shows the line for a while; behind another balloon it waits until that is gone.
    fn startup_said(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.startup.line, true) {
            return;
        }
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(SHOWN).await;
            let waits = this.update(cx, |this, cx| {
                let waits = this.startup.line && this.startup_waits(cx);
                this.startup.line = waits;
                cx.notify();
                waits
            });
            if !waits.unwrap_or(false) {
                break;
            }
        })
        .detach();
    }

    fn startup_answer(&mut self, start: Option<bool>, window: &mut Window, cx: &mut Context<Self>) {
        let names = std::mem::take(&mut self.startup.ask);
        if let Some(start) = start {
            if let Err(e) = startup::answer(&self.root, &names, start) {
                self.show_toast(trf("The answer was not saved: {error}", &[("error", &e.to_string())]), true, cx);
            }
        }
        if start == Some(true) {
            self.startup_start(names, window, cx);
        }
        cx.notify();
    }

    fn startup_stop(&mut self, cx: &mut Context<Self>) {
        self.startup.queue.clear();
        self.startup.line = false;
        let mut names = std::mem::take(&mut self.startup.started);
        // One that still waits for its Before launch does not start after it.
        names.extend(self.before_cancel(&names));
        if let Some(p) = &self.runs.panel {
            p.update(cx, |p, cx| {
                for n in &names {
                    p.stop_named(n);
                }
                cx.notify();
            });
        }
        cx.notify();
    }

    /// Before the IDE restarts itself: the tasks that run now go on after it, the ones that
    /// ended or were stopped do not start again.
    pub(super) fn startup_before_restart(&self, cx: &gpui::App) {
        let up = |name: &str| {
            let members = self.startup_members(name).unwrap_or_default();
            members.iter().any(|c| self.runs.panel.as_ref().is_some_and(|p| p.read(cx).running_named(&c.name)))
        };
        let tasks = startup::load(&self.root);
        if tasks.is_empty() {
            return;
        }
        let running = tasks.into_iter().map(|t| t.name).filter(|n| up(n)).collect();
        if let Err(e) = startup::note_restart(&self.root, running, update::now()) {
            eprintln!("litebrisk: the startup tasks' state was not saved: {e}");
        }
    }

    #[cfg(feature = "smoke")]
    pub(super) fn startup_state(&self) -> (Vec<String>, Vec<String>, Vec<String>, bool) {
        (self.startup.ask.clone(), self.startup.started.clone(), self.startup.failed.clone(), self.startup.line)
    }

    #[cfg(feature = "smoke")]
    pub(super) fn startup_press(&mut self, what: &str, window: &mut Window, cx: &mut Context<Self>) {
        match what {
            "start" => self.startup_answer(Some(true), window, cx),
            "never" => self.startup_answer(Some(false), window, cx),
            "stop" => self.startup_stop(cx),
            _ => self.startup_answer(None, window, cx),
        }
    }

    pub(super) fn render_startup(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.startup.busy() || self.startup_waits(cx) {
            return None;
        }
        let card = |id: &'static str| {
            div()
                .id(id)
                .occlude()
                .absolute()
                .bottom(ui_px(28.) + px(12.))
                .right(super::toast_right())
                .rounded(px(8.))
                .bg(Theme::panel())
                .border_1()
                .border_color(Theme::divider())
                .map(crate::ui_kit::floating)
                .text_size(ui_px(13.))
                .text_color(Theme::text())
        };
        if !self.startup.ask.is_empty() {
            let row = |name: &String| {
                let (what, missing) = match self.runs.file.get(name) {
                    Some(c) => (format!("{} {}", c.target, c.parameters).trim().to_string(), false),
                    None => (tr("no such configuration").to_string(), true),
                };
                div()
                    .flex()
                    .gap(px(8.))
                    .child(div().flex_none().max_w(ui_px(180.)).truncate().child(name.clone()))
                    .child(div().flex_1().min_w_0().truncate().text_color(if missing { Theme::warning() } else { Theme::text_muted() }).child(what))
            };
            let more = self.startup.ask.len().saturating_sub(6);
            return Some(
                card("startup-ask")
                    .w(ui_px(440.))
                    .p(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(tr("Start these when the project opens?")))
                    .child(div().text_size(ui_px(12.5)).text_color(Theme::text_muted()).child(tr("The list came with the project's files. Start runs them now and every time.")))
                    .child(div().flex().flex_col().gap(px(3.)).children(self.startup.ask.iter().take(6).map(row)))
                    .when(more > 0, |d| d.child(div().text_color(Theme::text_dim()).child(trf("and {n} more", &[("n", &more.to_string())]))))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .justify_end()
                            .gap(px(8.))
                            .child(button("startup-never", tr("Never"), false).on_click(cx.listener(|this, _, w, cx| this.startup_answer(Some(false), w, cx))))
                            .child(button("startup-later", tr("Not Now"), false).on_click(cx.listener(|this, _, w, cx| this.startup_answer(None, w, cx))))
                            .child(button("startup-yes", tr("Start"), true).on_click(cx.listener(|this, _, w, cx| this.startup_answer(Some(true), w, cx)))),
                    )
                    .into_any_element(),
            );
        }
        let (started, failed) = (&self.startup.started, &self.startup.failed);
        let line = |text: String, color: gpui::Hsla| div().max_w(ui_px(300.)).truncate().text_color(color).child(text);
        Some(
            card("startup-line")
                .max_w(ui_px(420.))
                .px(px(12.))
                .py(px(8.))
                .flex()
                .items_center()
                .gap(px(10.))
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .when(!started.is_empty(), |d| d.child(line(trf("Started with the project: {names}", &[("names", &started.join(", "))]), Theme::text())))
                        .when(!failed.is_empty(), |d| d.child(line(trf("Not started: {names}", &[("names", &failed.join(", "))]), Theme::warning()))),
                )
                .when(!started.is_empty(), |d| d.child(button("startup-stop", tr("Stop"), false).on_click(cx.listener(|this, _, _, cx| this.startup_stop(cx)))))
                .child(crate::ui_kit::icon_button("startup-close", "x", true).on_click(cx.listener(|this, _, _, cx| {
                    this.startup.line = false;
                    cx.notify();
                })))
                .into_any_element(),
        )
    }

    // --- Settings › Tools › Startup Tasks ---------------------------------------------------

    pub(super) fn startup_draft(&self) -> Draft {
        let names: Vec<String> = startup::load(&self.root).into_iter().map(|t| t.name).collect();
        Draft { was: names.clone(), names }
    }

    /// OK in the settings.
    pub(super) fn startup_save(&mut self, d: &Draft, cx: &mut Context<Self>) {
        if d.names == d.was {
            return;
        }
        self.startup.ask.retain(|n| !d.names.contains(n) && !d.was.contains(n));
        if let Err(e) = startup::save(&self.root, &d.names, &self.runs.file) {
            self.show_toast(trf("The startup tasks were not saved: {error}", &[("error", &e.to_string())]), true, cx);
        }
    }

    /// The list and its Add button: the labels, each with the control that removes it.
    pub(super) fn startup_rows(&self, names: &[String]) -> Vec<(String, SetCtl)> {
        let label = |n: &String| match self.runs.file.get(n) {
            Some(c) if c.project_file => trf("{name} (shared)", &[("name", n)]),
            Some(_) => n.clone(),
            None => trf("{name} (no such configuration)", &[("name", n)]),
        };
        names.iter().enumerate().map(|(i, n)| (format!("{}  ×", label(n)), SetCtl::StartupRemove(i))).collect()
    }

    /// The configurations that can be added.
    pub(super) fn startup_add_menu(&mut self, at: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        self.reload_runs(cx);
        let Some(d) = self.settings_dialog.as_ref() else { return };
        let mut v: Vec<Entry> = Vec::new();
        for c in self.runs.file.configurations.iter().filter(|c| !c.temporary && !d.startup.names.contains(&c.name)) {
            let name = c.name.clone();
            v.push(Entry::Item {
                label: name.clone(),
                shortcut: String::new(),
                enabled: true,
                run: Rc::new(move |this, _, cx| {
                    if let Some(d) = this.settings_dialog.as_mut() {
                        d.startup.names.push(name.clone());
                    }
                    cx.notify();
                }),
            });
        }
        if v.is_empty() {
            v.push(Entry::Item { label: tr("No other configurations").into(), shortcut: String::new(), enabled: false, run: Rc::new(|_, _, _| {}) });
        }
        self.open_menu(at, v, cx);
    }
}
