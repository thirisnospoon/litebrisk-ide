//! Signing in to GitLab: the window asks for an access token when it has none for the
//! project's server. The token comes from the clipboard and is never shown; it is kept as
//! database passwords are and goes only to its server.

use super::{PrEvent, PrModel};
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use forge::{gitlab, Forge, GitLab};
use git::github::{self, Service};
use gpui::prelude::*;
use gpui::{div, px, AnyElement, Context};
use i18n::{tr, trf};

#[derive(Default)]
pub(super) struct Login {
    busy: bool,
    error: Option<String>,
}

impl PrModel {
    /// Gets the service ready for calls: with the saved token, else the window asks for one.
    pub(super) fn connect(&mut self, cx: &mut Context<Self>) {
        let Some(found) = self.found.clone().filter(|_| self.service == Service::GitLab) else {
            self.error = Some(github::NO_GH.into());
            return cx.notify();
        };
        if self.login.is_some() || self.loading {
            return;
        }
        self.loading = true;
        let host = found.host.clone();
        let task = cx.background_executor().spawn(async move { gitlab::saved_token(&host) });
        cx.spawn(async move |this, cx| {
            let token = task.await;
            let _ = this.update(cx, |t, cx| {
                t.loading = false;
                match token {
                    Some(token) => {
                        t.forge = Some(Forge::GitLab(GitLab::new(&t.root, &found, token)));
                        t.refresh(cx);
                    }
                    None => t.login = Some(Login::default()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn sign_in_from_clipboard(&mut self, cx: &mut Context<Self>) {
        let (Some(found), Some(login)) = (self.found.clone(), self.login.as_mut()) else { return };
        if login.busy {
            return;
        }
        // The server's address comes from the project's files.
        if platform::trust::restricted() {
            cx.emit(PrEvent::NeedTrust);
            return;
        }
        let token = match gitlab::Token::parse(&cx.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default()) {
            Ok(t) => t,
            Err(e) => {
                login.error = Some(e);
                return cx.notify();
            }
        };
        *login = Login { busy: true, error: None };
        let (host, t) = (found.host.clone(), token.clone());
        let task = cx.background_executor().spawn(async move { gitlab::sign_in(&host, t) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |t, cx| {
                match res {
                    Ok(name) => {
                        t.login = None;
                        t.forge = Some(Forge::GitLab(GitLab::new(&t.root, &found, token)));
                        cx.emit(PrEvent::OnService(Service::GitLab));
                        cx.emit(PrEvent::Toast(trf("Signed in to {host} as {name}", &[("host", &found.host), ("name", &name)]), false));
                        t.refresh(cx);
                    }
                    Err(e) => t.login = Some(Login { busy: false, error: Some(e) }),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn sign_out(&mut self, cx: &mut Context<Self>) {
        let Some(found) = &self.found else { return };
        gitlab::sign_out(&found.host);
        // Answers that are still on their way are for nobody.
        self.generation += 1;
        self.detail_generation += 1;
        (self.forge, self.shown, self.create, self.error) = (None, None, None, None);
        self.loading = false;
        self.list.clear();
        self.w = Default::default();
        self.login = Some(Login::default());
        cx.notify();
    }

    pub(super) fn sign_out_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let found = self.found.as_ref().filter(|_| matches!(self.forge, Some(Forge::GitLab(_))))?;
        let tip = trf("Sign out of {host}: forget its access token", &[("host", &found.host)]);
        let button = ui_kit::header_action("pr-sign-out").child(crate::icons::ui_icon("power", 13., Theme::text_muted()));
        Some(
            button
                .tooltip(move |_, cx| cx.new(|_| super::super::Tip(tip.clone().into())).into())
                .on_click(cx.listener(|t, _, _, cx| t.sign_out(cx)))
                .into_any_element(),
        )
    }

    /// Under gh's error, for a remote on a host that it is not signed in to: it may be GitLab.
    pub(super) fn connect_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let found = self.found.as_ref().filter(|f| f.service.is_none() && self.service == Service::GitHub)?;
        let text = trf("Is {host} a GitLab server?", &[("host", &found.host)]);
        let button = ui_kit::button("pr-connect-gitlab", tr("Connect to GitLab…"), true, false).on_click(cx.listener(|t, _, _, cx| t.use_gitlab(cx)));
        Some(div().pt(px(10.)).flex().flex_wrap().items_center().gap(px(8.)).child(text).child(button).into_any_element())
    }

    pub(super) fn use_gitlab(&mut self, cx: &mut Context<Self>) {
        self.service = Service::GitLab;
        (self.forge, self.error) = (None, None);
        self.connect(cx);
    }

    pub(super) fn render_sign_in(&self, cx: &mut Context<Self>) -> AnyElement {
        let (Some(found), Some(login)) = (&self.found, &self.login) else { return div().into_any_element() };
        let page = gitlab::token_page(&found.host);
        let line = |t: String| div().max_w(ui_px(620.)).whitespace_normal().child(t);
        div()
            .id("pr-sign-in")
            .track_focus(&self.focus)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .text_size(ui_px(13.))
            .text_color(Theme::text())
            .child(line(trf("Sign in to {host} to see the merge requests of {project}", &[("host", &found.host), ("project", &found.path)])).font_weight(gpui::FontWeight::SEMIBOLD))
            .child(line(tr("Create an access token with the \"api\" scope on GitLab, copy it, then press Ctrl+V here or the button.").into()))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(ui_kit::button("pr-token-page", tr("Create a Token on GitLab"), true, false).on_click(cx.listener(move |_, _, _, cx| {
                        if let Err(e) = crate::links::open_url(cx, &page) {
                            cx.emit(PrEvent::Toast(e, true));
                        }
                    })))
                    .child(
                        ui_kit::button("pr-token-use", if login.busy { tr("Signing in…") } else { tr("Use Token from Clipboard") }, !login.busy, true)
                            .on_click(cx.listener(|t, _, _, cx| t.sign_in_from_clipboard(cx))),
                    ),
            )
            .children(login.error.clone().map(|e| line(e).text_color(Theme::error())))
            .child(
                line(trf("The token is kept with your database passwords, outside the project, and is sent only to {host} over HTTPS.", &[("host", &found.host)]))
                    .text_size(ui_px(12.))
                    .text_color(Theme::text_dim()),
            )
            .into_any_element()
    }
}

/// What `smoke/remote.rs` sees and does here.
#[cfg(feature = "smoke")]
pub(in crate::workspace) mod smoke {
    use super::super::write::Compose;
    use super::super::{PrModel, PrTab};
    use crate::workspace::Workspace;
    use gpui::{App, Context, Window};

    fn read<T: Default>(t: &Workspace, cx: &App, f: impl FnOnce(&PrModel) -> T) -> T {
        t.pulls.model.as_ref().map(|m| f(m.read(cx))).unwrap_or_default()
    }

    /// Connect to GitLab, without asking gh about the host.
    pub fn open(t: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) {
        t.pr_model(window, cx).update(cx, |m, cx| m.use_gitlab(cx));
    }

    pub fn state(t: &Workspace, cx: &App) -> String {
        read(t, cx, |m| match (&m.login, &m.shown) {
            (Some(l), _) => format!("login {}", l.error.clone().unwrap_or_default()),
            (None, Some(s)) if s.diff.is_some() => {
                let d = s.detail.as_ref();
                let n = |f: fn(&git::github::PrDetail) -> usize| d.map_or(0, f);
                let (files, add, del, checks) = (n(|d| d.files.len()), n(|d| d.additions as usize), n(|d| d.deletions as usize), n(|d| d.checks.len()));
                format!("list {}, {}{}, files {files}, +{add} -{del}, checks {checks}, threads {}", m.list.len(), m.service.sign(), s.number, s.threads.len())
            }
            _ => format!("loading {:?}", m.error),
        })
    }

    pub fn show(t: &mut Workspace, files: bool, cx: &mut Context<Workspace>) {
        if let Some(m) = &t.pulls.model {
            m.update(cx, |m, cx| {
                m.tab = if files { PrTab::Files } else { PrTab::Overview };
                cx.notify();
            });
        }
    }

    pub fn approve(t: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) {
        if let Some(m) = &t.pulls.model {
            m.update(cx, |m, cx| {
                m.open_compose(Compose::Review, window, cx);
                m.approve_step(cx);
            });
        }
    }

    pub fn question(t: &Workspace, cx: &App) -> String {
        read(t, cx, |m| m.asked())
    }

    pub fn send(t: &mut Workspace, cx: &mut Context<Workspace>) {
        if let Some(m) = &t.pulls.model {
            m.update(cx, |m, cx| m.primary(cx));
        }
    }
}
