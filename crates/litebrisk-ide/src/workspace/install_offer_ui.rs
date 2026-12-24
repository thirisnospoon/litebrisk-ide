//! The balloon that offers to install a missing package (coverage.py, debugpy, ty) into the
//! interpreter a launch needs, then starts that launch (or ty) again.

use super::debug::DebugHow;
use super::Workspace;
use crate::theme::{ui_px, Theme};
use gpui::prelude::*;
use gpui::{div, px, Context, Window};
use i18n::{mark, tr, trf};
use run::RunConfig;
use std::path::PathBuf;

/// The project's state file that says so.
pub(super) const TY_DECLINED: &str = "ty-declined";

/// What starts once the package is installed.
#[derive(Clone)]
pub enum Then {
    /// Run with Coverage of this configuration.
    Coverage(Box<RunConfig>),
    /// Debug these configurations (a Compound's members ask together).
    Debug(Vec<(RunConfig, DebugHow)>),
    /// Attach to Process `.0` (shown as `.1`).
    Attach(u32, String),
    /// Start ty: code insight comes on.
    Ty,
    /// Run pre-commit with these arguments, in a Run tab of this name.
    PreCommit { name: String, args: Vec<String> },
    /// Release a version: the window opens again.
    Release,
    /// Build an executable with PyInstaller.
    Executable(Box<run::freeze::Build>),
    /// Connect the data source with this id and name.
    Database(String, String),
}

pub struct InstallOffer {
    /// The pip name, also shown in the balloon.
    pub package: &'static str,
    pub python: PathBuf,
    pub then: Then,
}

impl Workspace {
    pub(super) fn render_install_offer(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let offer = self.install_offer.as_ref()?;
        let label = self.env.read(cx).lookup(&offer.python).label(&self.root);
        let shown = match offer.package {
            "coverage" => "coverage.py",
            p => p,
        };
        let ty = matches!(offer.then, Then::Ty);
        let question = match &offer.then {
            Then::Coverage(cfg) => trf(
                "{package} is not installed in {env}. Install it and run '{config}' with coverage?",
                &[("package", shown), ("env", &label), ("config", &cfg.name)],
            ),
            Then::Debug(runs) => {
                let names = runs.iter().map(|(c, _)| c.name.as_str()).collect::<Vec<_>>().join("', '");
                trf("{package} is not installed in {env}. Install it and debug '{config}'?", &[("package", shown), ("env", &label), ("config", &names)])
            }
            Then::Attach(_, process) => trf(
                "{package} is not installed in {env}. Install it and attach to {process}?",
                &[("package", shown), ("env", &label), ("process", &process.to_string())],
            ),
            Then::Database(_, name) => trf("{package} is not installed in {env}. Install it and connect to {source}?", &[("package", shown), ("env", &label), ("source", name)]),
            Then::Ty => trf(
                "Code insight is off: ty is not installed in {env}. Install it for types, navigation and quick fixes?",
                &[("env", &label)],
            ),
            Then::Executable(b) => trf("{package} is not installed in {env}. Install it and build '{name}'?", &[("package", shown), ("env", &label), ("name", &b.program_name())]),
            Then::Release => trf("{package} is not installed in {env}. Install it to release the package?", &[("package", shown), ("env", &label)]),
            Then::PreCommit { .. } => trf("{package} is not installed in {env}. Install it to run the project's hooks?", &[("package", shown), ("env", &label)]),
        };
        let button = |id: &'static str, text: String, primary: bool| {
            div()
                .id(id)
                .h(ui_px(24.))
                .px(px(10.))
                .flex()
                .items_center()
                .rounded(px(5.))
                .cursor_pointer()
                .when(primary, |d| d.bg(Theme::accent()).text_color(Theme::on_accent()))
                .when(!primary, |d| d.border_1().border_color(Theme::border()))
                .map(|d| crate::ui_kit::button_states(d, primary))
                .child(text)
        };
        Some(
            div()
                .id("install-offer")
                .occlude()
                .absolute()
                .bottom(ui_px(28.) + px(60.))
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
                .child(div().child(question))
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(
                            button("install-offer-ok", trf("Install {package}", &[("package", offer.package)]), true)
                                .on_click(cx.listener(|this, _, w, cx| this.install_offered(w, cx))),
                        )
                        .child(button("install-offer-cancel", tr(if ty { mark("Not Now") } else { mark("Cancel") }).into(), false).on_click(cx.listener(|this, _, _, cx| {
                            this.install_offer = None;
                            cx.notify();
                        })))
                        // The others come after an action, this one by itself.
                        .when(ty, |d| {
                            d.child(button("install-offer-never", tr("Never for this project").into(), false).on_click(cx.listener(|this, _, _, cx| this.decline_ty(cx))))
                        }),
                )
                .into_any_element(),
        )
    }

    /// ty is not offered for this project again.
    fn decline_ty(&mut self, cx: &mut Context<Self>) {
        self.install_offer = None;
        let saved = project::create_state_dir(&self.root).and_then(|_| std::fs::write(project::state_file(&self.root, TY_DECLINED), ""));
        self.status = match saved {
            Ok(()) => tr("Not offered again for this project: Python Packages installs ty any time").into(),
            Err(e) => trf("Cannot remember the answer: {error}", &[("error", &e.to_string())]),
        };
        cx.notify();
    }

    /// A debug session found no debugpy in `python`.
    pub(super) fn offer_debugpy(&mut self, python: PathBuf, then: Then) {
        let then = match (self.install_offer.take(), then) {
            // The other members of a Compound found the same: one offer for all.
            (Some(InstallOffer { package: "debugpy", python: p, then: Then::Debug(mut runs) }), Then::Debug(new)) if p == python => {
                runs.retain(|(c, _)| new.iter().all(|(n, _)| n.name != c.name));
                runs.extend(new);
                Then::Debug(runs)
            }
            (_, then) => then,
        };
        self.install_offer = Some(InstallOffer { package: "debugpy", python, then });
    }

    /// "Install …": pip in the background, then the launch that needed the package.
    pub(super) fn install_offered(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // pip runs with the project's interpreter.
        if !self.require_trust(cx) {
            return;
        }
        let Some(InstallOffer { package, python, then }) = self.install_offer.take() else { return };
        self.status = trf("Installing {package}…", &[("package", package)]);
        let (py, root) = (python.clone(), self.root.clone());
        let task =
            cx.background_executor().spawn(async move { run::env::venv::install(&py, &root, &run::env::venv::Requirements::Pyproject(vec![package.into()])) });
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match res {
                    Ok(()) => {
                        this.status = trf("{package} installed", &[("package", package)]);
                        match then {
                            Then::Coverage(cfg) => this.start_coverage_run(*cfg, python, window, cx),
                            Then::Debug(runs) => {
                                for (cfg, how) in runs {
                                    // Its Before launch steps already ran for the first attempt.
                                    this.before_passed = Some(cfg.name.clone());
                                    this.start_debug_as(cfg, how, window, cx);
                                    this.before_passed = None;
                                }
                            }
                            Then::Attach(pid, process) => this.reattach(pid, process, cx),
                            Then::Ty => this.retry_ty(cx),
                            Then::PreCommit { name, args } => this.pre_commit(name, args, window, cx),
                            Then::Release => this.release_version(window, cx),
                            Then::Executable(b) => this.run_executable_build(*b, window, cx),
                            Then::Database(id, _) => this.db_model(window, cx).update(cx, |m, cx| m.connect_source(&id, cx)),
                        }
                    }
                    Err(e) => {
                        let msg = trf("Installing {package} failed: {err}", &[("package", package), ("err", &e.to_string())]);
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

    // --- Smoke --------------------------------------------------------------------------

    /// LITEBRISK_IDE_SMOKE_DEBUGPY_OFFER=1|offer on an empty folder, with a project interpreter that
    /// has no debugpy and a build without a bundled copy (prints SKIP otherwise): debugging
    /// `hello.py` shows the install offer instead of an error toast; Install runs pip (offline
    /// under a smoke, so it reports pip's error). `=offer` stops on the offer.
    #[cfg(feature = "smoke")]
    pub(super) fn debugpy_offer_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let file = self.root.join("hello.py");
        let _ = std::fs::write(&file, "print('hello')\n");
        cx.spawn_in(window, async move |this, cx| {
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(std::time::Duration::from_millis(ms));
            for _ in 0..100 {
                pause(100).await;
                if this.update(cx, |t, cx| t.interpreter(cx).is_some()).unwrap_or(false) {
                    break;
                }
            }
            let python = this.update(cx, |t, cx| t.interpreter(cx).map(|i| i.path)).ok().flatten();
            let Some(python) = python else {
                eprintln!("smoke-debugpy-offer: SKIP no interpreter");
                let _ = this.update(cx, |_, cx| cx.quit());
                return;
            };
            let check = python.clone();
            let found = bg.spawn(async move { dap::adapter_command(&check).is_ok() }).await;
            if found {
                eprintln!("smoke-debugpy-offer: SKIP debugpy is available ({})", python.display());
                let _ = this.update(cx, |_, cx| cx.quit());
                return;
            }
            let _ = this.update_in(cx, |this, window, cx| {
                let cfg = RunConfig::for_file(&this.root, &file);
                this.start_debug(cfg, window, cx);
            });
            for _ in 0..100 {
                pause(100).await;
                if this.update(cx, |t, _| t.install_offer.is_some()).unwrap_or(false) {
                    break;
                }
            }
            let _ = this.update(cx, |this, _| {
                let offer = this.install_offer.as_ref().map(|o| (o.package, matches!(o.then, Then::Debug(_))));
                eprintln!("smoke-debugpy-offer: offer {offer:?} (package, debug), toast {:?}", this.toast.as_ref().map(|t| t.0.clone()));
            });
            if std::env::var("LITEBRISK_IDE_SMOKE_DEBUGPY_OFFER").as_deref() == Ok("offer") {
                return;
            }
            let _ = this.update_in(cx, |this, window, cx| this.install_offered(window, cx));
            for _ in 0..600 {
                pause(100).await;
                if this.update(cx, |t, _| t.toast.is_some()).unwrap_or(false) {
                    break;
                }
            }
            let _ = this.update(cx, |this, cx| {
                eprintln!(
                    "smoke-debugpy-offer: after install -> offer {}, toast {:?}, status {:?}",
                    this.install_offer.is_some(),
                    this.toast.as_ref().map(|t| t.0.clone()),
                    this.status
                );
                cx.quit();
            });
        })
        .detach();
    }
}
