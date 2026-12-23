//! Settings › Build, Execution, Deployment › Deployment, over the Settings dialog or by
//! itself from Tools › Deployment › Configuration…: the server's host, the project's folder there, what is never
//! transferred, and whether saved files are uploaded.

use super::super::git_merge_ui::{button, dialog_frame};
use super::Workspace;
use crate::editor::Editor;
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use compare::Progress;
use deploy::{Config, Server};
use gpui::prelude::*;
use gpui::{div, px, Context, Entity, FocusHandle, Focusable, KeyDownEvent, Window};
use i18n::{tr, trf};
use std::cell::OnceCell;
use std::sync::Arc;

/// Hosts of `~/.ssh/config` offered under the field.
const MAX_HOSTS: usize = 8;

pub struct ConfigDialog {
    host: Entity<Editor>,
    folder: Entity<Editor>,
    excluded: Entity<Editor>,
    upload_on_save: bool,
    /// There is a saved configuration that can be removed.
    saved: bool,
    hosts: Vec<String>,
    checking: Option<Arc<Progress>>,
    /// The outcome of Check Connection, or what is wrong with a field.
    message: Option<Result<String, String>>,
    focus: FocusHandle,
}

impl ConfigDialog {
    pub fn fields(&self) -> [&Entity<Editor>; 3] {
        [&self.host, &self.folder, &self.excluded]
    }

    #[cfg(feature = "smoke")]
    pub fn set_upload_on_save(&mut self, on: bool) {
        self.upload_on_save = on;
    }

    fn config(&self, cx: &gpui::App) -> Config {
        let text = |e: &Entity<Editor>| e.read(cx).text_string().trim().to_string();
        let excluded = text(&self.excluded).split(',').map(str::trim).filter(|p| !p.is_empty()).map(str::to_string).collect();
        let folder = text(&self.folder);
        let folder = if folder == "/" { folder } else { folder.trim_end_matches('/').to_string() };
        Config { host: text(&self.host), folder, excluded, upload_on_save: self.upload_on_save }
    }
}

impl Drop for ConfigDialog {
    fn drop(&mut self) {
        if let Some(p) = &self.checking {
            p.cancel();
        }
    }
}

fn field(text: &str, cx: &mut Context<Workspace>) -> Entity<Editor> {
    let e = cx.new(|cx| {
        let mut e = Editor::scratch(text, cx);
        e.buffer.auto_pairs = false;
        e.is_field = true;
        e
    });
    cx.observe(&e, |_, _, cx| cx.notify()).detach();
    e
}

impl Workspace {
    pub(in super::super) fn open_deploy_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.deploy.dialog.is_some() || !self.require_trust(cx) {
            return;
        }
        let saved = self.deploy_config().cloned();
        let cfg = saved.clone().unwrap_or_default();
        let host = field(&cfg.host, cx);
        window.focus(&host.read(cx).focus_handle(cx));
        self.deploy.dialog = Some(ConfigDialog {
            host,
            folder: field(&cfg.folder, cx),
            excluded: field(&cfg.excluded.join(", "), cx),
            upload_on_save: cfg.upload_on_save,
            saved: saved.is_some(),
            hosts: run::ssh::config_hosts(),
            checking: None,
            message: None,
            focus: cx.focus_handle(),
        });
        cx.notify();
    }

    fn close_deploy_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.deploy.dialog = None;
        self.focus_editor(window, cx);
        cx.notify();
    }

    pub(in super::super) fn save_deploy_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.deploy.dialog.as_mut() else { return };
        let cfg = d.config(cx);
        let saved = cfg.check().and_then(|()| cfg.save(&self.root).map_err(|e| trf("Cannot save the configuration: {error}", &[("error", &e.to_string())])));
        if let Err(e) = saved {
            d.message = Some(Err(e));
            return cx.notify();
        }
        self.status = trf("The project is deployed to {place}", &[("place", &cfg.place())]);
        self.deploy.config = OnceCell::from(Some(cfg));
        self.close_deploy_config(window, cx);
    }

    fn remove_deploy_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match Config::remove(&self.root) {
            Ok(()) => {
                self.deploy.config = OnceCell::from(None);
                self.status = tr("The deployment configuration was removed; the files on the server stay").into();
                self.close_deploy_config(window, cx);
            }
            Err(e) => self.show_toast(trf("Cannot remove the configuration: {error}", &[("error", &e.to_string())]), true, cx),
        }
    }

    fn check_deploy_config(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.deploy.dialog.as_mut().filter(|d| d.checking.is_none()) else { return };
        let cfg = d.config(cx);
        let progress = Arc::new(Progress::default());
        d.checking = Some(progress.clone());
        d.message = None;
        let p = progress.clone();
        let task = cx.background_executor().spawn(async move {
            let s = Server::connect(&cfg, &p)?;
            let folder = [("folder", s.folder())];
            Ok(if s.is_missing() {
                trf("Connected. {folder} does not exist yet: the first upload creates it.", &folder)
            } else {
                trf("Connected. The project's folder is {folder}.", &folder)
            })
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                let ours = |d: &&mut ConfigDialog| d.checking.as_ref().is_some_and(|c| Arc::ptr_eq(c, &progress));
                if let Some(d) = this.deploy.dialog.as_mut().filter(ours) {
                    d.checking = None;
                    d.message = Some(res);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(in super::super) fn deploy_config_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(d) = &self.deploy.dialog else { return false };
        let m = e.keystroke.modifiers;
        let fields = d.fields().map(|f| f.read(cx).focus_handle(cx));
        let focused = fields.iter().position(|f| f.is_focused(window));
        match e.keystroke.key.as_str() {
            "escape" => self.close_deploy_config(window, cx),
            "enter" => self.save_deploy_config(window, cx),
            "tab" if !m.control && !m.alt => {
                let n = fields.len();
                let next = focused.map_or(0, |i| if m.shift { (i + n - 1) % n } else { (i + 1) % n });
                window.focus(&fields[next]);
            }
            _ if focused.is_some() => return false,
            _ => {}
        }
        cx.notify();
        true
    }

    pub(in super::super) fn render_deploy_config(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let d = self.deploy.dialog.as_ref()?;
        let row = |label: &'static str, e: &Entity<Editor>, placeholder: &'static str, cx: &gpui::App| {
            let focused = e.read(cx).focus_handle(cx).is_focused(window);
            let input = ui_kit::editor_field(e, placeholder, focused, false, ui_kit::CONTROL_H, cx).flex_1().min_w_0();
            let label = div().w(ui_px(120.)).flex_shrink_0().text_color(Theme::text_muted()).child(label);
            div().pt(px(8.)).flex().items_center().gap(px(8.)).child(label).child(input)
        };
        let hint = |t: &'static str| div().pl(ui_px(120.) + px(8.)).pt(px(3.)).text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(t);
        let typed = d.host.read(cx).text_string().trim().to_lowercase();
        let hosts: Vec<&String> = d.hosts.iter().filter(|h| h.to_lowercase().contains(&typed) && h.to_lowercase() != typed).take(MAX_HOSTS).collect();
        let hosts = (!hosts.is_empty()).then(|| {
            div().pl(ui_px(120.) + px(8.)).pt(px(5.)).flex().flex_wrap().gap(px(5.)).text_size(ui_px(12.)).children(hosts.into_iter().enumerate().map(|(i, h)| {
                let (name, e) = (h.clone(), d.host.clone());
                ui_kit::chip(("deploy-host", i), h.clone(), false, false).on_click(move |_, _, cx| e.update(cx, |e, cx| e.replace_all_text(&name, cx)))
            }))
        });
        let message = match (&d.message, &d.checking) {
            (_, Some(_)) => Some((tr("Connecting…").to_string(), Theme::text_muted())),
            (Some(Ok(t)), _) => Some((t.clone(), Theme::text())),
            (Some(Err(e)), _) => Some((e.clone(), Theme::error())),
            _ => None,
        };
        let body = dialog_frame("deploy-config", 640., tr("Build, Execution, Deployment › Deployment"))
            .track_focus(&d.focus)
            .child(row(tr("Host:"), &d.host, "user@server.example.com:22", cx))
            .children(hosts)
            .child(hint(tr("A name from ~/.ssh/config or user@host:port. ssh signs in with your keys or its agent; passwords are not asked for.")))
            .child(row(tr("Folder there:"), &d.folder, "/var/www/project", cx))
            .child(row(tr("Never transfer:"), &d.excluded, "*.log, media", cx))
            .child(hint(tr("Files and folders separated by commas; * stands for anything. .git, caches and excluded folders are always left out.")))
            .child(
                ui_kit::checkbox("deploy-on-save", d.upload_on_save, false, tr("Automatic upload of saved files"), tr("a file that changed on the server is not overwritten"))
                    .pt(px(12.))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(d) = this.deploy.dialog.as_mut() {
                            d.upload_on_save = !d.upload_on_save;
                        }
                        cx.notify();
                    })),
            )
            .children(message.map(|(t, color)| div().id("deploy-message").pt(px(10.)).max_h(ui_px(110.)).overflow_y_scroll().text_size(ui_px(12.)).text_color(color).child(t)))
            .child(
                div()
                    .pt(px(14.))
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(button("deploy-check", tr("Check Connection"), false).on_click(cx.listener(|this, _, _, cx| this.check_deploy_config(cx))))
                    .when(d.saved, |x| {
                        x.child(button("deploy-remove", tr("Remove"), false).on_click(cx.listener(|this, _, window, cx| this.remove_deploy_config(window, cx))))
                    })
                    .child(div().flex_1())
                    .child(button("deploy-cancel", tr("Cancel"), false).on_click(cx.listener(|this, _, window, cx| this.close_deploy_config(window, cx))))
                    .child(button("deploy-save", tr("Save"), true).on_click(cx.listener(|this, _, window, cx| this.save_deploy_config(window, cx)))),
            );
        Some(div().absolute().top_0().left_0().size_full().flex().justify_center().items_start().pt(px(40.)).occlude().child(body).into_any_element())
    }
}
