//! The dialogs of the HTTP Client's tools: requests from an OpenAPI schema, a check under
//! load, and showing the local site by a link. One is open at a time.

use super::git_merge_ui::dialog_frame;
use super::Workspace;
use crate::editor::Editor;
use crate::net_view::load::LoadView;
use crate::theme::{mono_font, ui_px, Theme};
use crate::ui_kit;
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{div, px, uniform_list, AnyElement, App, Context, Entity, Focusable, KeyDownEvent, Task, UniformListScrollHandle, Window};
use http_client::history::masked_url;
use http_client::load::{Plan, Target};
use http_client::openapi::{self, Operation, Schema, Source};
use http_client::{Cancel, Prepared};
use i18n::{tr, trf};
use run::tunnel::{Program, Site, SshTo};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// The file new requests go to, in the project root.
const REQUESTS_FILE: &str = "requests.http";
/// Where most development servers of Python frameworks answer.
const LOCAL_SERVER: &str = "http://127.0.0.1:8000";

pub enum NetDialog {
    OpenApi(OpenApiDialog),
    Load(LoadDialog),
    Share(ShareDialog),
}

pub struct OpenApiDialog {
    /// A file of the project or an address.
    source: Entity<Editor>,
    filter: Entity<Editor>,
    /// The file the requests go to.
    file: Entity<Editor>,
    schema: Option<Rc<Schema>>,
    chosen: Vec<bool>,
    list: UniformListScrollHandle,
    error: Option<String>,
    /// Reading the schema; dropping it cancels.
    loading: Option<(Task<()>, Cancel)>,
}

pub struct LoadDialog {
    title: String,
    about: String,
    req: Prepared,
    target: Target,
    total: Entity<Editor>,
    parallel: Entity<Editor>,
    confirmed: bool,
}

pub struct ShareDialog {
    site: Site,
    tab: Option<u64>,
    programs: Vec<(Program, PathBuf)>,
    picked: usize,
    host: Entity<Editor>,
    port: Entity<Editor>,
}

impl NetDialog {
    pub fn fields(&self) -> Vec<Entity<Editor>> {
        match self {
            NetDialog::OpenApi(d) => vec![d.source.clone(), d.filter.clone(), d.file.clone()],
            NetDialog::Load(d) => vec![d.total.clone(), d.parallel.clone()],
            NetDialog::Share(d) if d.is_ssh() => vec![d.host.clone(), d.port.clone()],
            NetDialog::Share(_) => Vec::new(),
        }
    }
}

impl Drop for OpenApiDialog {
    fn drop(&mut self) {
        if let Some((_, c)) = &self.loading {
            c.cancel();
        }
    }
}

impl ShareDialog {
    fn is_ssh(&self) -> bool {
        self.programs.get(self.picked).is_some_and(|(p, _)| *p == Program::Ssh)
    }

    fn ssh(&self, cx: &App) -> SshTo {
        SshTo { host: text(&self.host, cx), port: text(&self.port, cx).parse().unwrap_or(0) }
    }
}

fn field(value: &str, cx: &mut Context<Workspace>) -> Entity<Editor> {
    let e = cx.new(|cx| {
        let mut e = Editor::scratch(value, cx);
        e.buffer.auto_pairs = false;
        e.is_field = true;
        e.buffer.select_all();
        e
    });
    // What the dialog allows depends on what is typed.
    cx.observe(&e, |_, _, cx| cx.notify()).detach();
    e
}

fn text(e: &Entity<Editor>, cx: &App) -> String {
    e.read(cx).text_string().trim().to_string()
}

/// A number from 1 to `max`.
fn number(e: &Entity<Editor>, max: usize, cx: &App) -> Option<usize> {
    text(e, cx).parse().ok().filter(|n| (1..=max).contains(n))
}

/// Is it a `.http` file inside the project, as typed (`api/users.http`)?
fn is_target(name: &str) -> bool {
    let p = Path::new(name);
    super::http_ui::is_request_file(p) && p.components().all(|c| matches!(c, std::path::Component::Normal(_)))
}

/// Do all the words of `filter` occur in the operation?
fn matches(o: &Operation, filter: &str) -> bool {
    let all = format!("{} {} {} {}", o.method, o.path, o.summary, o.tag).to_lowercase();
    filter.to_lowercase().split_whitespace().all(|w| all.contains(w))
}

impl OpenApiDialog {
    fn visible(&self, cx: &App) -> Vec<usize> {
        let filter = text(&self.filter, cx);
        let all = self.schema.iter().flat_map(|s| s.operations()).enumerate();
        all.filter(|(_, o)| matches(o, &filter)).map(|(i, _)| i).collect()
    }

    fn count(&self) -> usize {
        self.chosen.iter().filter(|c| **c).count()
    }
}

impl Workspace {
    fn show_net_dialog(&mut self, d: NetDialog, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(f) = d.fields().first() {
            window.focus(&f.read(cx).focus_handle(cx));
        } else {
            window.focus(&self.services.focus.clone());
        }
        self.net.dialog = Some(d);
        cx.notify();
    }

    fn close_net_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.net.dialog = None;
        self.focus_editor(window, cx);
        cx.notify();
    }

    /// `source`: a file or an address; None takes the active file when that is a schema.
    pub(super) fn open_openapi(&mut self, source: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let active = || {
            let e = self.active_editor()?.read(cx);
            let path = e.path.as_ref().filter(|p| crate::editor::run_marks::may_be_schema(p))?;
            openapi::schema_line(&e.text_string()).map(|_| self.rel(path))
        };
        let known = source.or_else(active);
        let d = OpenApiDialog {
            source: field(known.as_deref().unwrap_or(LOCAL_SERVER), cx),
            filter: field("", cx),
            file: field(REQUESTS_FILE, cx),
            schema: None,
            chosen: Vec::new(),
            list: UniformListScrollHandle::new(),
            error: None,
            loading: None,
        };
        self.show_net_dialog(NetDialog::OpenApi(d), window, cx);
        // A file is read at once; a server is asked on a click.
        if known.is_some_and(|s| !s.contains("://")) {
            self.openapi_load(cx);
        }
    }

    fn openapi_load(&mut self, cx: &mut Context<Self>) {
        self.save_all(cx);
        let Some(NetDialog::OpenApi(d)) = &self.net.dialog else { return };
        let from = text(&d.source, cx);
        if from.is_empty() {
            return;
        }
        let source = self.schema_source(&from);
        let Some(NetDialog::OpenApi(d)) = self.net.dialog.as_mut() else { return };
        let cancel = Cancel::default();
        let c = cancel.clone();
        let task = cx.background_executor().spawn(async move { openapi::load(&source, &c) });
        let task = cx.spawn(async move |this, cx| {
            let read = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(NetDialog::OpenApi(d)) = this.net.dialog.as_mut() else { return };
                d.loading = None;
                match read {
                    Ok(s) => {
                        d.chosen = vec![true; s.operations().len()];
                        d.error = s.operations().is_empty().then(|| tr("The schema has no operations").into());
                        d.schema = Some(Rc::new(s));
                    }
                    Err(e) => d.error = Some(e),
                }
                cx.notify();
            });
        });
        if let Some((_, old)) = d.loading.replace((task, cancel)) {
            old.cancel();
        }
        (d.schema, d.error, d.chosen) = (None, None, Vec::new());
        cx.notify();
    }

    /// The page of the schema instead of requests from it.
    fn openapi_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(NetDialog::OpenApi(d)) = self.net.dialog.as_ref() else { return };
        let from = text(&d.source, cx);
        if !from.is_empty() {
            self.net.dialog = None;
            self.open_api(&from, window, cx);
        }
    }

    fn openapi_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(NetDialog::OpenApi(d)) = self.net.dialog.as_ref() else { return };
        let name = text(&d.file, cx).replace('\\', "/");
        let (Some(schema), true, true) = (d.schema.clone(), is_target(&name), d.count() > 0) else { return };
        let chosen: Vec<usize> = d.chosen.iter().enumerate().filter(|(_, on)| **on).map(|(i, _)| i).collect();
        let requests = schema.requests(&chosen, &schema.base_url());
        if let Some(Err(e)) = self.root.join(&name).parent().map(std::fs::create_dir_all) {
            return self.show_toast(trf("Cannot write {file}: {error}", &[("file", &name), ("error", &e.to_string())]), true, cx);
        }
        self.net.dialog = None;
        if self.http_append(&name, "", &requests, window, cx) {
            self.status = trf("Added {n} requests to {file}", &[("n", &chosen.len().to_string()), ("file", &name)]);
        }
        cx.notify();
    }

    pub(super) fn show_load_dialog(&mut self, title: String, req: Prepared, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        let about = crate::editor::secrets::masked_message(&format!("{} {}", req.method, masked_url(&req.url)));
        let (plan, max) = (Plan::default(), target.limits());
        let d = LoadDialog {
            title,
            about,
            total: field(&plan.total.to_string(), cx),
            parallel: field(&plan.parallel.min(max.parallel).to_string(), cx),
            req,
            target,
            confirmed: false,
        };
        self.show_net_dialog(NetDialog::Load(d), window, cx);
    }

    /// The plan of the load dialog, when it can start.
    fn load_plan(d: &LoadDialog, cx: &App) -> Option<Plan> {
        let max = d.target.limits();
        let plan = Plan { total: number(&d.total, max.total, cx)?, parallel: number(&d.parallel, max.parallel, cx)? };
        (d.target.own || d.confirmed).then_some(plan)
    }

    pub(super) fn load_start(&mut self, cx: &mut Context<Self>) {
        let Some(NetDialog::Load(d)) = self.net.dialog.as_ref() else { return };
        let Some(plan) = Self::load_plan(d, cx) else { return };
        let (title, about, req, target, confirmed) = (d.title.clone(), d.about.clone(), d.req.clone(), d.target.clone(), d.confirmed);
        self.net.dialog = None;
        let view = cx.new(|cx| LoadView::new(title, about, req, target, plan, confirmed, cx));
        self.net_add_load(view, cx);
    }

    pub(super) fn show_share_dialog(&mut self, site: Site, tab: Option<u64>, programs: Vec<(Program, PathBuf)>, window: &mut Window, cx: &mut Context<Self>) {
        let port = if self.net.ssh.port == 0 { site.port } else { self.net.ssh.port };
        let d = ShareDialog { host: field(&self.net.ssh.host.clone(), cx), port: field(&port.to_string(), cx), site, tab, programs, picked: 0 };
        self.show_net_dialog(NetDialog::Share(d), window, cx);
    }

    fn share_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(NetDialog::Share(d)) = self.net.dialog.as_ref() else { return };
        let Some((program, exe)) = d.programs.get(d.picked).cloned() else { return };
        let (site, tab, ssh) = (d.site.clone(), d.tab, d.ssh(cx));
        if program == Program::Ssh {
            if ssh.host.is_empty() || ssh.port == 0 {
                return;
            }
            self.net.ssh = ssh.clone();
        }
        self.close_net_dialog(window, cx);
        self.share_start(program, exe, site, ssh, tab, cx);
    }

    /// Enter: what the dialog is for.
    fn net_dialog_go(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.net.dialog {
            Some(NetDialog::OpenApi(d)) => {
                let in_source = d.source.read(cx).focus_handle(cx).is_focused(window);
                if d.schema.is_none() || in_source {
                    self.openapi_load(cx);
                } else {
                    self.openapi_create(window, cx);
                }
            }
            Some(NetDialog::Load(_)) => self.load_start(cx),
            Some(NetDialog::Share(_)) => self.share_open(window, cx),
            None => {}
        }
    }

    pub(super) fn net_dialog_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(d) = &mut self.net.dialog else { return false };
        let fields = d.fields();
        let at = fields.iter().position(|f| f.read(cx).focus_handle(cx).is_focused(window));
        let k = &e.keystroke;
        match (k.key.as_str(), d) {
            ("enter", _) if !k.modifiers.modified() => self.net_dialog_go(window, cx),
            ("escape", _) => self.close_net_dialog(window, cx),
            ("tab", _) => {
                let step = if k.modifiers.shift { fields.len().saturating_sub(1) } else { 1 };
                let next = at.map_or(0, |i| (i + step) % fields.len());
                if let Some(f) = fields.get(next) {
                    window.focus(&f.read(cx).focus_handle(cx));
                    f.update(cx, |e, cx| {
                        e.buffer.select_all();
                        cx.notify();
                    });
                }
            }
            ("up" | "down", NetDialog::Share(d)) if !d.programs.is_empty() => {
                let step = if k.key == "down" { 1 } else { d.programs.len() - 1 };
                d.picked = (d.picked + step) % d.programs.len();
                self.share_picked(window, cx);
            }
            _ => return at.is_none(),
        }
        cx.notify();
        true
    }

    /// The fields of ssh came or went.
    fn share_picked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.net.dialog.as_ref().and_then(|d| d.fields().first().cloned()) {
            Some(f) => window.focus(&f.read(cx).focus_handle(cx)),
            None => window.focus(&self.services.focus.clone()),
        }
        cx.notify();
    }

    pub(super) fn render_net_dialog(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let body = match self.net.dialog.as_ref()? {
            NetDialog::OpenApi(d) => Self::render_openapi(d, window, cx),
            NetDialog::Load(d) => Self::render_load(d, window, cx),
            NetDialog::Share(d) => Self::render_share(d, window, cx),
        };
        Some(div().absolute().top_0().left_0().size_full().flex().justify_center().items_start().pt(px(40.)).occlude().child(body).into_any_element())
    }

    fn render_openapi(d: &OpenApiDialog, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let visible = d.visible(cx);
        let name = text(&d.file, cx).replace('\\', "/");
        let good_name = is_target(&name);
        let n = d.count();
        let ready = d.schema.is_some() && good_name && n > 0;
        let field = |e: &Entity<Editor>, hint, bad, cx: &App| {
            ui_kit::editor_field(e, hint, e.read(cx).focus_handle(cx).is_focused(window), bad, ui_kit::CONTROL_H, cx).flex_1().min_w_0()
        };
        let set_all = |id, label, on: bool, cx: &mut Context<Self>| {
            let visible = visible.clone();
            ui_kit::button(id, label, !visible.is_empty(), false).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(NetDialog::OpenApi(d)) = this.net.dialog.as_mut() {
                    visible.iter().for_each(|&i| d.chosen[i] = on);
                    cx.notify();
                }
            }))
        };
        let hint = match (&d.error, &d.schema) {
            (Some(e), _) => (e.clone(), Theme::error()),
            _ if d.loading.is_some() => (tr("Reading the schema…").into(), Theme::text_muted()),
            (_, None) => (tr("OpenAPI 2.0, 3.0 or 3.1, JSON or YAML: a file of the project, or your running server").into(), Theme::text_dim()),
            (_, Some(_)) if !good_name => (tr("The file must be an .http file inside the project").into(), Theme::error()),
            (_, Some(s)) => {
                let title = trf("{title}: {n} of {all} chosen", &[("title", &s.title), ("n", &n.to_string()), ("all", &d.chosen.len().to_string())]);
                (title, Theme::text_muted())
            }
        };
        let notes = d.schema.as_ref().map(|s| s.notes.clone()).unwrap_or_default();
        let mut body = dialog_frame("openapi-dialog", 720., tr("Requests from OpenAPI Schema")).child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(field(&d.source, tr("openapi.yaml or http://127.0.0.1:8000"), false, cx))
                .child(ui_kit::button("openapi-load", tr("Read"), true, d.schema.is_none()).on_click(cx.listener(|this, _, _, cx| this.openapi_load(cx))))
                .child(ui_kit::button("openapi-page", tr(keymap::Action::ApiPage.info().title), true, false).on_click(cx.listener(|this, _, w, cx| this.openapi_page(w, cx)))),
        );
        if let Some(schema) = d.schema.clone().filter(|s| !s.operations().is_empty()) {
            let shown = visible.clone();
            let rows = uniform_list(
                "openapi-operations",
                visible.len(),
                cx.processor(move |this: &mut Self, range: std::ops::Range<usize>, _, cx| {
                    let Some(NetDialog::OpenApi(d)) = &this.net.dialog else { return Vec::new() };
                    range.filter_map(|r| shown.get(r)).filter_map(|&i| Some(operation_row(i, schema.operations().get(i)?, *d.chosen.get(i)?, cx))).collect()
                }),
            )
            .track_scroll(d.list.clone())
            .size_full();
            body = body
                .child(
                    div()
                        .mt(px(10.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(field(&d.filter, tr("Filter by path, method or tag"), false, cx))
                        .child(set_all("openapi-all", tr("Choose All"), true, cx))
                        .child(set_all("openapi-none", tr("Choose None"), false, cx)),
                )
                .child(div().mt(px(8.)).h(ui_px(240.)).min_h(ui_px(80.)).border_1().border_color(Theme::divider()).rounded(px(ui_kit::RADIUS)).overflow_hidden().child(rows))
                .child(
                    div()
                        .mt(px(10.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(div().text_color(Theme::text_muted()).child(tr("Add to")))
                        .child(field(&d.file, "", !good_name, cx)),
                );
        }
        for n in notes.into_iter().take(3) {
            body = body.child(div().mt(px(6.)).text_size(ui_px(12.)).text_color(Theme::warning()).child(n));
        }
        let create = ui_kit::button("openapi-create", tr("Add Requests"), ready, true);
        body.child(dialog_foot(hint, "openapi-cancel", create.when(ready, |b| b.on_click(cx.listener(|this, _, w, cx| this.openapi_create(w, cx)))), cx)).into_any_element()
    }

    fn render_load(d: &LoadDialog, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let max = d.target.limits();
        let row = |label: &'static str, e: &Entity<Editor>, max: usize, cx: &App| {
            let focused = e.read(cx).focus_handle(cx).is_focused(window);
            div()
                .mt(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().flex_none().w(ui_px(150.)).text_color(Theme::text_muted()).child(label))
                .child(ui_kit::editor_field(e, "", focused, number(e, max, cx).is_none(), ui_kit::CONTROL_H, cx).w(px(110.)))
                .child(div().text_color(Theme::text_dim()).child(trf("1 to {max}", &[("max", &max.to_string())])))
        };
        let mut body = dialog_frame("load-dialog", 520., tr("Check under Load"))
            .child(div().one_line().overflow_hidden().font_family(mono_font()).text_size(ui_px(12.5)).child(d.about.clone()))
            .child(row(tr("Requests in all"), &d.total, max.total, cx))
            .child(row(tr("At the same time"), &d.parallel, max.parallel, cx));
        if !d.target.own {
            let warning = trf("{host} is not on this computer or its private network", &[("host", d.target.host())]);
            body = body.child(div().mt(px(12.)).text_color(Theme::warning()).child(warning)).child(
                div().mt(px(6.)).child(
                    ui_kit::checkbox("load-confirm", d.confirmed, false, tr("This server is mine, or its owner agreed to the check"), "").on_click(cx.listener(
                        |this, _, _, cx| {
                            if let Some(NetDialog::Load(d)) = this.net.dialog.as_mut() {
                                d.confirmed = !d.confirmed;
                                cx.notify();
                            }
                        },
                    )),
                ),
            );
        }
        let ready = Self::load_plan(d, cx).is_some();
        let hint = (tr("Every request is really sent: a POST adds its data each time").to_string(), Theme::text_dim());
        let start = ui_kit::button("load-go", tr("Start"), ready, true).when(ready, |b| b.on_click(cx.listener(|this, _, _, cx| this.load_start(cx))));
        body.child(dialog_foot(hint, "load-cancel", start, cx)).into_any_element()
    }

    fn render_share(d: &ShareDialog, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let mut body = dialog_frame("share-dialog", 560., &trf("Show {site} by a Link", &[("site", &d.site.place())]));
        if d.programs.is_empty() {
            let why = tr("A link needs a tunnel program, and none was found on this computer: cloudflared, ngrok or ssh. Install one of them and try again.");
            return body.child(why).child(dialog_foot((String::new(), Theme::text_dim()), "share-cancel", div(), cx)).into_any_element();
        }
        body = body.child(
            div()
                .p(px(8.))
                .rounded(px(ui_kit::RADIUS))
                .border_1()
                .border_color(Theme::warning())
                .child(tr("The site becomes reachable from the internet: everyone with the address can use it, with your data and without a password if it has none.")),
        );
        let picks = d.programs.iter().enumerate().map(|(i, (p, _))| {
            ui_kit::chip(("share-program", i), p.name().into(), i == d.picked, false).on_click(cx.listener(move |this, _, w, cx| {
                if let Some(NetDialog::Share(d)) = this.net.dialog.as_mut() {
                    d.picked = i;
                }
                this.share_picked(w, cx);
            }))
        });
        body = body.child(div().mt(px(12.)).flex().items_center().gap(px(8.)).child(div().text_color(Theme::text_muted()).child(tr("Through"))).children(picks));
        let ssh = d.ssh(cx);
        let ready = !d.is_ssh() || (!ssh.host.is_empty() && ssh.port != 0);
        if d.is_ssh() {
            let field = |e: &Entity<Editor>, hint, bad, w: f32, cx: &App| {
                ui_kit::editor_field(e, hint, e.read(cx).focus_handle(cx).is_focused(window), bad, ui_kit::CONTROL_H, cx).w(px(w))
            };
            body = body.child(
                div()
                    .mt(px(10.))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(div().text_color(Theme::text_muted()).child(tr("Server")))
                    .child(field(&d.host, tr("user@host"), false, 230., cx))
                    .child(div().text_color(Theme::text_muted()).child(tr("Port on it")))
                    .child(field(&d.port, "", ssh.port == 0, 80., cx)),
            );
        }
        let about = match d.programs[d.picked].0 {
            Program::Cloudflared => tr("The traffic goes through Cloudflare. The link ends when you stop it or the run."),
            Program::Ngrok => tr("The traffic goes through ngrok, with your ngrok account. The link ends when you stop it or the run."),
            Program::Ssh => tr("The traffic goes through your server. The link ends when you stop it or the run."),
        };
        let open = ui_kit::button("share-go", tr("Open the Link"), ready, true).when(ready, |b| b.on_click(cx.listener(|this, _, w, cx| this.share_open(w, cx))));
        body.child(dialog_foot((about.into(), Theme::text_dim()), "share-cancel", open, cx)).into_any_element()
    }

    #[cfg(feature = "smoke")]
    pub(super) fn net_dialog_for_smoke(&self) -> String {
        match &self.net.dialog {
            None => "none".into(),
            Some(NetDialog::OpenApi(d)) => match (&d.schema, &d.error) {
                (_, Some(e)) => format!("openapi error {e}"),
                (Some(s), _) => format!("openapi {} {}/{}", s.title, d.count(), d.chosen.len()),
                _ => "openapi".into(),
            },
            Some(NetDialog::Load(d)) => format!("load own={}", d.target.own),
            Some(NetDialog::Share(d)) => format!("share {:?}", d.programs.iter().map(|(p, _)| p.name()).collect::<Vec<_>>()),
        }
    }
}

fn operation_row(i: usize, o: &Operation, on: bool, cx: &mut Context<Workspace>) -> AnyElement {
    div()
        .id(("openapi-op", i))
        .h(ui_px(24.))
        .w_full()
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(8.))
        .whitespace_nowrap()
        .overflow_hidden()
        .cursor_pointer()
        .hover(|s| s.bg(Theme::hover_row()))
        .on_click(cx.listener(move |this, _, _, cx| {
            if let Some(NetDialog::OpenApi(d)) = this.net.dialog.as_mut() {
                if let Some(c) = d.chosen.get_mut(i) {
                    *c = !*c;
                }
                cx.notify();
            }
        }))
        .child(ui_kit::checkbox(("openapi-check", i), on, false, "", "").flex_none())
        .child(div().flex_none().w(ui_px(62.)).text_color(Theme::text_muted()).child(o.method.clone()))
        .child(div().flex_none().when(o.deprecated, |d| d.line_through().text_color(Theme::text_dim())).child(o.path.clone()))
        .child(div().flex_1().min_w_0().one_line().overflow_hidden().text_size(ui_px(12.)).text_color(Theme::text_dim()).child(o.summary.clone()))
        .into_any_element()
}

/// The hint, Cancel and the button that does it.
fn dialog_foot(hint: (String, gpui::Hsla), cancel: &'static str, go: impl IntoElement, cx: &mut Context<Workspace>) -> gpui::Div {
    div()
        .pt(px(12.))
        .flex()
        .items_center()
        .gap(px(8.))
        .child(div().flex_1().min_w_0().text_size(ui_px(11.5)).text_color(hint.1).child(hint.0))
        .child(ui_kit::button(cancel, tr("Cancel"), true, false).flex_none().on_click(cx.listener(|this, _, w, cx| this.close_net_dialog(w, cx))))
        .child(go)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_go_to_http_files_of_the_project() {
        assert!(["requests.http", "api/users.rest", "запити/мої дані.http"].iter().all(|n| is_target(n)));
        assert!(["", "a.txt", "../a.http", "/a.http", "server.mock.http", "./../a.http"].iter().all(|n| !is_target(n)));
        // A drive on Windows, an ordinary folder name elsewhere.
        assert_eq!(is_target("C:/a.http"), !cfg!(windows));
    }

    #[test]
    fn the_filter_takes_words() {
        let o = Operation { method: "GET".into(), path: "/pets/{id}".into(), summary: "One pet".into(), tag: "Тварини".into(), deprecated: false };
        assert!(["", "get", "PETS get", "тварини one"].iter().all(|f| matches(&o, f)));
        assert!(!matches(&o, "get users"));
    }
}
