//! What the HTTP Client keeps running: WebSocket sessions, mock servers, load checks and links
//! to the local site. Each has a row in Services › HTTP Client above the answers, with Stop,
//! and its view on the right (`net_view`). Also the answers of a request over time: comparing
//! them, and making a mock route of one.
//!
//! Everything here ends with the window: dropping a view stops what it runs.

use super::menu_ui::Entry as MenuEntry;
use super::net_dialog_ui::NetDialog;
use super::services_ui::Item;
use super::lsp_ui::NavPos;
use super::{BottomTool, Workspace};
use crate::diff_view::DiffView;
use crate::editor::run_marks::RunTarget;
use crate::editor::Editor;
use crate::net_view::live::{is_page_part, LiveView};
use crate::net_view::load::LoadView;
use crate::net_view::mock::MockView;
use crate::net_view::requests::RequestsView;
use crate::net_view::tunnel::TunnelView;
use crate::net_view::webhook::{WebhookEvent, WebhookView};
use crate::net_view::ws::WsView;
use crate::net_view::{clock, NetEvent, NetTool, State};
use crate::theme::{ui_px, Theme};
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{div, px, AnyView, AnyWindowHandle, App, Context, Entity, KeyDownEvent, Pixels, Point, Subscription, Task, Window};
use http_client::history::{self, Saved};
use http_client::load::Target;
use http_client::webhook::Received;
use http_client::ws::Outgoing;
use http_client::{body, mock, Envs, HttpFile, Prepared};
use i18n::{tr, trf};
use keymap::Action;
use run::tunnel::{Program, Site, SshTo};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Ended tools stay listed until there are more of them than this.
const KEEP_ENDED: usize = 10;
/// The file new routes go to, in the project root.
const MOCK_FILE: &str = "server.mock.http";
/// The file received webhooks are copied to.
const WEBHOOKS_FILE: &str = "webhooks.http";
/// Longer texts are not compared: lining them up would hold the window.
const MAX_COMPARED: usize = 2 << 20;

#[derive(Clone)]
pub enum Tool {
    Ws(Entity<WsView>),
    Mock(Entity<MockView>),
    Load(Entity<LoadView>),
    Tunnel(Entity<TunnelView>),
    /// Of a server that runs here: its row is under the runs.
    Requests(Entity<RequestsView>),
    Webhook(Entity<WebhookView>),
    Live(Entity<LiveView>),
}

/// What Services asks of every kind of tool.
trait Shown {
    fn title(&self, cx: &App) -> String;
    fn state(&self, cx: &App) -> State;
    fn running(&self, cx: &App) -> bool;
    fn stop(&self, cx: &mut App);
    fn fields(&self, cx: &App) -> Vec<Entity<Editor>>;
    fn key(&self, e: &KeyDownEvent, window: &mut Window, cx: &mut App) -> bool;
    fn view(&self) -> AnyView;
}

impl<V: NetTool> Shown for Entity<V> {
    fn title(&self, cx: &App) -> String {
        self.read(cx).title()
    }

    fn state(&self, cx: &App) -> State {
        self.read(cx).state()
    }

    fn running(&self, cx: &App) -> bool {
        self.read(cx).running()
    }

    fn stop(&self, cx: &mut App) {
        self.update(cx, |v, cx| v.stop(cx));
    }

    fn fields(&self, cx: &App) -> Vec<Entity<Editor>> {
        self.read(cx).fields()
    }

    fn key(&self, e: &KeyDownEvent, window: &mut Window, cx: &mut App) -> bool {
        self.update(cx, |v, cx| v.key(e, window, cx))
    }

    fn view(&self) -> AnyView {
        self.clone().into()
    }
}

impl Tool {
    fn shown(&self) -> &dyn Shown {
        match self {
            Tool::Ws(v) => v,
            Tool::Mock(v) => v,
            Tool::Load(v) => v,
            Tool::Tunnel(v) => v,
            Tool::Requests(v) => v,
            Tool::Webhook(v) => v,
            Tool::Live(v) => v,
        }
    }
}

struct Row {
    id: u64,
    tool: Tool,
    _subs: Vec<Subscription>,
}

#[derive(Default)]
pub struct Net {
    /// Newest first.
    rows: Vec<Row>,
    last_id: u64,
    /// The window to open files in: a row of a server may ask for it when no window is active.
    pub(super) window: Option<AnyWindowHandle>,
    pub(super) dialog: Option<NetDialog>,
    /// The server of the last ssh link, for the next one (this session only).
    pub(super) ssh: SshTo,
}

impl Net {
    /// The rows as they are listed: those of the HTTP Client, or of the servers' requests.
    fn listed<'a, 'c>(&'a self, requests: bool, cx: &'c App) -> impl Iterator<Item = &'a Row> + use<'a, 'c> {
        self.rows.iter().filter(move |r| match &r.tool {
            Tool::Requests(v) => requests && v.read(cx).is_server(),
            _ => !requests,
        })
    }

    pub fn ids<'a>(&'a self, requests: bool, cx: &'a App) -> impl Iterator<Item = u64> + 'a {
        self.listed(requests, cx).map(|r| r.id)
    }

    pub fn requests(&self) -> impl Iterator<Item = (u64, &Entity<RequestsView>)> {
        self.rows.iter().filter_map(|r| match &r.tool {
            Tool::Requests(v) => Some((r.id, v)),
            _ => None,
        })
    }

    pub fn running(&self, cx: &App) -> usize {
        // The runs count the servers themselves.
        self.listed(false, cx).filter(|r| r.tool.shown().running(cx)).count()
    }

    pub fn tool(&self, id: u64) -> Option<&Tool> {
        self.rows.iter().find(|r| r.id == id).map(|r| &r.tool)
    }

    fn mock_of(&self, path: &Path, cx: &App) -> Option<(u64, Entity<MockView>)> {
        self.rows.iter().find_map(|r| match &r.tool {
            Tool::Mock(v) if v.read(cx).path == path => Some((r.id, v.clone())),
            _ => None,
        })
    }
}

fn entry(label: String, enabled: bool, run: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static) -> MenuEntry {
    MenuEntry::Item { label, shortcut: String::new(), enabled, run: Rc::new(run) }
}

/// `12:34:56` today, `2026-12-22 12:34:56` before.
fn moment(ms: u64) -> String {
    let (day, now) = (local_day(ms), local_day(http_client::vars::now_ms()));
    let time = &clock(ms)[..8];
    if day == now {
        time.to_string()
    } else {
        format!("{day} {time}")
    }
}

fn local_day(ms: u64) -> String {
    let local = (ms as i64 + platform::clock::local_offset_secs() * 1000).max(0) as u64;
    http_client::vars::iso_time(local)[..10].to_string()
}

/// `12:34:56 · 200 OK · 85 ms`.
fn answer_label(s: &Saved) -> String {
    let what = match (&s.error, s.status) {
        (Some(e), _) => e.clone(),
        (None, Some(st)) => format!("{st} {} · {}", s.reason, body::took(s.elapsed_ms)),
        (None, None) => String::new(),
    };
    format!("{} · {what}", moment(s.id))
}

impl Workspace {
    // --- Rows in Services ---------------------------------------------------------------

    fn net_add<V: NetTool>(&mut self, view: Entity<V>, tool: Tool, more: Option<Subscription>, cx: &mut Context<Self>) {
        let id = self.net_row(view, tool, more, cx);
        self.net_show(id, cx);
    }

    /// Lists a tool without showing it.
    pub(super) fn net_row<V: NetTool>(&mut self, view: Entity<V>, tool: Tool, more: Option<Subscription>, cx: &mut Context<Self>) -> u64 {
        self.net.last_id += 1;
        let id = self.net.last_id;
        let events = cx.subscribe(&view, |this, _, ev: &NetEvent, cx| match ev {
            NetEvent::Open(path, line) => {
                let pos = NavPos { path: path.clone(), line: *line, col: 0 };
                let (this, window) = (cx.entity(), this.net.window);
                // The click came from the window, which is busy until this is over.
                cx.defer(move |cx| {
                    if let Some(w) = window.or_else(|| cx.active_window()) {
                        let _ = w.update(cx, |_, window, cx| this.update(cx, |t, cx| t.navigate_to(pos, window, cx)));
                    }
                });
            }
            NetEvent::Status(s) => {
                this.status = s.clone();
                cx.notify();
            }
        });
        // The row shows how it goes.
        let changes = cx.observe(&view, |this, _, cx| {
            if this.bottom == Some(BottomTool::Services) {
                cx.notify();
            }
        });
        self.net.rows.insert(0, Row { id, tool, _subs: [events, changes].into_iter().chain(more).collect() });
        let mut ended = 0;
        self.net.rows.retain(|r| {
            ended += usize::from(!r.tool.shown().running(cx));
            r.id == id || ended <= KEEP_ENDED
        });
        id
    }

    pub(super) fn net_show(&mut self, id: u64, cx: &mut Context<Self>) {
        self.bottom = Some(BottomTool::Services);
        self.services.selected = Some(Item::Tool(id));
        cx.notify();
    }

    pub(super) fn net_stop(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(t) = self.net.tool(id).cloned() {
            t.shown().stop(cx);
        }
    }

    fn net_remove(&mut self, id: u64, cx: &mut Context<Self>) {
        self.net.rows.retain(|r| r.id != id);
        if self.services.selected == Some(Item::Tool(id)) {
            self.services.selected = None;
        }
        cx.notify();
    }

    pub(super) fn net_rows(&self, sel: Option<Item>, requests: bool, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let row = |r: &Row, cx: &mut Context<Self>| {
            let (id, tool) = (r.id, r.tool.shown());
            let (state, running) = (tool.state(cx), tool.running(cx));
            let on = sel == Some(Item::Tool(id));
            // A server is stopped by its run's own button.
            let button = !(requests && running);
            let (icon, tip) = if running { ("stop-solid", tr("Stop")) } else { ("x", tr("Remove from the list")) };
            div()
                .id(("svc-net", id))
                .w_full()
                .h(ui_px(24.))
                .pl(px(14.))
                .pr(px(4.))
                .flex()
                .items_center()
                .gap(px(6.))
                .cursor_pointer()
                .when(on, |d| d.bg(Theme::selection_row()))
                .when(!on, |d| d.hover(|s| s.bg(Theme::hover_row())))
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |this, _, w, cx| {
                        this.services_select(Item::Tool(id), cx);
                        w.focus(&this.services.focus.clone());
                    }),
                )
                .child(div().w(px(14.)).flex().items_center().child(crate::icons::glyph(state.glyph, 12., state.color)))
                .child(div().flex_shrink_0().max_w(px(150.)).overflow_hidden().one_line().child(tool.title(cx)))
                .child(div().flex_1().min_w_0().overflow_hidden().one_line().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(state.detail))
                .when(button, |d| d.child(
                    crate::ui_kit::header_action(("svc-net-stop", id))
                        .tooltip(move |_, cx| cx.new(|_| super::Tip(tip.into())).into())
                        .child(crate::icons::ui_icon(icon, 12., if running { Theme::error() } else { Theme::text_dim() }))
                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| if running { this.net_stop(id, cx) } else { this.net_remove(id, cx) })),
                ))
                .into_any_element()
        };
        let rows: Vec<&Row> = self.net.listed(requests, cx).collect();
        rows.into_iter().map(|r| row(r, cx)).collect()
    }

    pub(super) fn render_net_pane(&self, id: u64) -> gpui::AnyElement {
        match self.net.tool(id) {
            Some(t) => div().flex_1().min_w_0().h_full().child(t.shown().view()).into_any_element(),
            None => crate::ui_kit::empty_state("play", tr("Select a response")).into_any_element(),
        }
    }

    /// The selected tool, while Services shows it.
    fn net_selected(&self) -> Option<&Tool> {
        match self.services.selected {
            Some(Item::Tool(id)) if self.bottom == Some(BottomTool::Services) => self.net.tool(id),
            _ => None,
        }
    }

    /// The fields of the open dialog and of the tool in Services.
    pub(super) fn net_fields(&self, cx: &App) -> Vec<Entity<Editor>> {
        let dialog = self.net.dialog.as_ref().map(|d| d.fields()).unwrap_or_default();
        dialog.into_iter().chain(self.net_selected().map(|t| t.shown().fields(cx)).unwrap_or_default()).collect()
    }

    pub(super) fn net_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.net.dialog.is_none() && self.net_selected().cloned().is_some_and(|t| t.shown().key(e, window, cx))
    }

    // --- Actions ------------------------------------------------------------------------

    pub(super) fn net_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match action {
            Action::RequestsFromOpenApi => self.open_openapi(None, window, cx),
            Action::CompareWithPreviousAnswer => match self.answer_meant(cx) {
                Some(id) => self.compare_with_previous(id, window, cx),
                None => self.no_answer(cx),
            },
            Action::RequestAnswers => match self.answer_meant(cx) {
                Some(id) => self.answers_menu(id, cx),
                None => self.no_answer(cx),
            },
            Action::CreateMockFromAnswer => match self.answer_meant(cx) {
                Some(id) => self.mock_from_answer(id, window, cx),
                None => self.no_answer(cx),
            },
            Action::StartMockServer => match self.active_mock(cx) {
                Some(path) => self.mock_start_or_stop(path, cx),
                None => self.show_toast(trf("Open a {ext} file to start its mock server", &[("ext", "*.mock.http")]), false, cx),
            },
            Action::CheckUnderLoad => match self.request_here(cx) {
                Some((path, file, ix)) => self.open_load(path, file, ix, window, cx),
                None => self.show_toast(tr("Put the caret on a request of an .http file").into(), false, cx),
            },
            Action::ApiPage => self.api_page_action(window, cx),
            Action::GenerateTsClient => {
                let from = self.active_api(cx).map(|v| v.read(cx).from.clone());
                self.open_ts_client(from, false, window, cx);
            }
            Action::UpdateTsClient => self.update_ts_client(window, cx),
            Action::ReceiveWebhooks => self.receive_webhooks(window, cx),
            Action::LivePage => match self.site_of_run(cx) {
                Some((url, _)) => self.open_live_page(&url, cx),
                None => self.show_toast(tr("Run your server first: its pages are what the browser loads again").into(), false, cx),
            },
            Action::ShareSiteByLink => match self.site_of_run(cx) {
                Some((url, tab)) => self.open_share(&url, Some(tab), window, cx),
                None => self.show_toast(tr("Run your server first: its address in the Run window is what the link leads to").into(), false, cx),
            },
            Action::ShowServerRequests => {
                let run = self.runs_list(cx).into_iter().find(|r| r.active && r.running).map(|r| r.name);
                let known = run.filter(|n| self.net.requests().any(|(_, v)| v.read(cx).cfg.name == *n && v.read(cx).is_server()));
                self.show_requests(known.as_deref(), cx);
            }
            _ => return false,
        }
        true
    }

    fn no_answer(&mut self, cx: &mut Context<Self>) {
        self.show_toast(tr("Send the request at the caret first, or select an answer in Services").into(), false, cx);
    }

    /// The request at the caret of the active `.http` file.
    fn request_here(&self, cx: &App) -> Option<(PathBuf, HttpFile, usize)> {
        let ed = self.active_editor()?.read(cx);
        self.request_on(ed, ed.caret_line_col().0)
    }

    fn request_on(&self, ed: &Editor, line: usize) -> Option<(PathBuf, HttpFile, usize)> {
        let path = ed.path.clone().filter(|p| http_client::is_http_path(p) && !mock::is_mock_path(p))?;
        let file = http_client::parse(&ed.text_string());
        let ix = file.request_at(line)?;
        Some((path, file, ix))
    }

    /// The gutter menu of a request's line.
    pub(super) fn request_menu(&self, ed: &Entity<Editor>, line: usize, cx: &App) -> Vec<MenuEntry> {
        let e = ed.read(cx);
        let is_request = e.path.as_deref().is_some_and(http_client::is_http_path) && e.run_target(line) == Some(&RunTarget::Http);
        let Some((path, file, ix)) = is_request.then(|| self.request_on(e, line)).flatten() else { return Vec::new() };
        let socket = file.requests[ix].is_websocket();
        let answer = self.last_answer(&path, &file, ix);
        let mut v = vec![entry(if socket { tr("Connect") } else { tr("Send Request") }.into(), true, {
            let ed = ed.clone();
            move |this, _, cx| this.http_run_at(&ed, line, cx)
        })];
        if !socket {
            v.push(entry(tr(Action::CheckUnderLoad.info().title).into(), true, move |this, w, cx| this.open_load(path.clone(), file.clone(), ix, w, cx)));
            v.push(match answer {
                Some(id) => MenuEntry::Submenu { label: tr(Action::RequestAnswers.info().title).into(), entries: self.answer_entries(id) },
                None => entry(tr(Action::RequestAnswers.info().title).into(), false, |_, _, _| {}),
            });
        }
        v.push(MenuEntry::Separator);
        v
    }

    // --- Answers over time --------------------------------------------------------------

    /// The newest answer of request `ix`.
    fn last_answer(&self, path: &Path, file: &HttpFile, ix: usize) -> Option<u64> {
        let r = &file.requests[ix];
        let asked = Saved { file: self.rel(path), method: r.method.clone(), title: r.title(), ..Default::default() };
        self.http.entries.iter().find(|e| e.meta.same_request(&asked)).map(|e| e.id)
    }

    /// The answer an action is about: the one selected in Services, else the last one of the
    /// request at the caret.
    fn answer_meant(&self, cx: &App) -> Option<u64> {
        match self.services.selected {
            Some(Item::Http(id)) if self.bottom == Some(BottomTool::Services) && self.http.meta(id).is_some() => Some(id),
            _ => {
                let (path, file, ix) = self.request_here(cx)?;
                self.last_answer(&path, &file, ix)
            }
        }
    }

    /// The answers of the same request as `id`, newest first, itself among them.
    fn answers_of(&self, id: u64) -> impl Iterator<Item = &Saved> {
        let of = self.http.meta(id);
        self.http.entries.iter().map(|e| &e.meta).filter(move |m| of.is_some_and(|of| m.same_request(of)))
    }

    /// Can its body be compared or served again? (A request in flight has neither.)
    fn is_answer(m: &Saved) -> bool {
        m.status.is_some() && m.error.is_none()
    }

    /// Every answer of the request, to open one, and what can be done with this one.
    fn answer_entries(&self, id: u64) -> Vec<MenuEntry> {
        let mut v: Vec<MenuEntry> = self
            .answers_of(id)
            .map(|m| {
                let at = m.id;
                entry(answer_label(m), true, move |this, _, cx| this.show_answer(at, cx))
            })
            .collect();
        v.push(MenuEntry::Separator);
        v.extend(self.answer_actions(id));
        v
    }

    fn show_answer(&mut self, id: u64, cx: &mut Context<Self>) {
        self.bottom = Some(BottomTool::Services);
        self.services_select(Item::Http(id), cx);
    }

    fn answer_actions(&self, id: u64) -> Vec<MenuEntry> {
        let whole = self.http.meta(id).is_some_and(Self::is_answer);
        let others: Vec<MenuEntry> = self
            .answers_of(id)
            .filter(|m| m.id != id && Self::is_answer(m))
            .map(|m| {
                let other = m.id;
                entry(answer_label(m), true, move |this, w, cx| this.compare_answers(id, other, w, cx))
            })
            .collect();
        let mut v = vec![entry(tr(Action::CompareWithPreviousAnswer.info().title).into(), whole && self.previous_answer(id).is_some(), move |this, w, cx| {
            this.compare_with_previous(id, w, cx)
        })];
        if whole && others.len() > 1 {
            v.push(MenuEntry::Submenu { label: tr("Compare with").into(), entries: others });
        }
        v.push(entry(tr(Action::CreateMockFromAnswer.info().title).into(), whole, move |this, w, cx| this.mock_from_answer(id, w, cx)));
        v
    }

    fn previous_answer(&self, id: u64) -> Option<u64> {
        self.answers_of(id).find(|m| m.id < id && Self::is_answer(m)).map(|m| m.id)
    }

    /// The menu of an answer's row in Services.
    pub(super) fn answer_menu(&mut self, id: u64, pos: Point<Pixels>, cx: &mut Context<Self>) {
        self.services_select(Item::Http(id), cx);
        let mut v = vec![entry(tr("Send Again").into(), true, move |this, _, cx| this.http_send_again(id, cx))];
        v.extend(self.answer_actions(id));
        self.open_menu(pos, v, cx);
    }

    /// The list of a request's answers, at the caret's line.
    fn answers_menu(&mut self, id: u64, cx: &mut Context<Self>) {
        let at_caret = self.active_editor().map(|e| e.read(cx)).and_then(|e| e.gutter_point(e.caret_line_col().0));
        let pos = at_caret.unwrap_or(gpui::point(px(120.), px(80.)));
        let v = self.answer_entries(id);
        self.open_menu(pos, v, cx);
    }

    /// An answer with its body: of its view when that has it, else from the disk.
    fn whole_answer(&self, id: u64, cx: &App) -> Task<Result<Saved, String>> {
        if let Some(s) = self.http.view(id).and_then(|v| v.read(cx).saved.clone()) {
            return Task::ready(Ok(s));
        }
        let dir = super::http_ui::history_dir(&self.root);
        cx.background_executor().spawn(async move { history::load(&dir, id) })
    }

    pub(super) fn compare_with_previous(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        match self.previous_answer(id) {
            Some(old) => self.compare_answers(id, old, window, cx),
            None => self.show_toast(tr("There is no earlier answer to this request").into(), false, cx),
        }
    }

    fn compare_answers(&mut self, a: u64, b: u64, window: &mut Window, cx: &mut Context<Self>) {
        let (old, new) = (self.whole_answer(a.min(b), cx), self.whole_answer(a.max(b), cx));
        let bg = cx.background_executor().clone();
        cx.spawn_in(window, async move |this, cx| {
            let (old, new) = (old.await, new.await);
            let (old, new) = match (old, new) {
                (Ok(o), Ok(n)) => (o, n),
                (Err(e), _) | (_, Err(e)) => return drop(this.update(cx, |this, cx| this.show_toast(e, true, cx))),
            };
            let labels = (answer_label(&old), answer_label(&new));
            let title = new.title.clone();
            let (left, right, ext) = bg
                .spawn(async move {
                    let (_, left) = body::display(&old.headers, &old.body);
                    let (kind, right) = body::display(&new.headers, &new.body);
                    (left, right, kind.ext())
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                if left == right {
                    return this.show_toast(trf("The body is the same as at {time}", &[("time", &labels.0)]), false, cx);
                }
                if left.len().max(right.len()) > MAX_COMPARED {
                    return this.show_toast(tr("The answers are too long to compare").into(), true, cx);
                }
                let title = trf("{request}: answers", &[("request", &title)]);
                let view = cx.new(|cx| DiffView::new(title, Some(PathBuf::from(format!("answer.{ext}"))), labels.0, &left, labels.1, &right, cx));
                this.open_diff(view, window, cx);
            });
        })
        .detach();
    }

    // --- Mock server --------------------------------------------------------------------

    fn mock_from_answer(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let answer = self.whole_answer(id, cx);
        let root = self.root.clone();
        let bg = cx.background_executor().clone();
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let made = bg
                .spawn(async move {
                    let s = answer?;
                    let side = format!("answer-{id}.{}", body::kind(&s.headers, &s.body).ext());
                    let made = mock::from_answer(&s, &side)?;
                    if let Some(bytes) = &made.file {
                        platform::fs::write_atomic(&root.join(&side), bytes).map_err(|e| format!("{side}: {e}"))?;
                    }
                    Ok::<_, String>(made.text)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| match made {
                Ok(text) => {
                    if this.http_append(MOCK_FILE, mock::HEAD, &text, window, cx) {
                        this.status = trf("Added a route to {file}", &[("file", MOCK_FILE)]);
                    }
                }
                Err(e) => this.show_toast(e, true, cx),
            });
        })
        .detach();
    }

    /// The active mock file, else the one new routes go to.
    fn active_mock(&self, cx: &App) -> Option<PathBuf> {
        let active = self.active_editor().and_then(|e| e.read(cx).path.clone()).filter(|p| mock::is_mock_path(p));
        active.or_else(|| Some(self.root.join(MOCK_FILE)).filter(|p| p.is_file()))
    }

    pub(super) fn mock_start_or_stop(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let known = self.net.mock_of(&path, cx);
        if let Some((id, _)) = known.as_ref().filter(|(_, v)| v.read(cx).running()) {
            self.net_stop(*id, cx);
            self.status = tr("Mock server stopped").into();
            return cx.notify();
        }
        // It serves the project's files to whoever asks on this computer.
        if !self.require_trust(cx) {
            return;
        }
        self.save_all(cx);
        match known {
            Some((id, v)) => {
                v.update(cx, |v, cx| v.start(cx));
                self.net_show(id, cx);
            }
            None => {
                let root = self.root.clone();
                let view = cx.new(|cx| MockView::new(path, root, cx));
                self.net_add(view.clone(), Tool::Mock(view), None, cx);
            }
        }
    }

    /// A click on the icon of a route: the server starts; once it runs, a menu.
    pub(super) fn mock_mark(&mut self, path: PathBuf, line: usize, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some((id, view)) = self.net.mock_of(&path, cx).filter(|(_, v)| v.read(cx).running()) else {
            return self.mock_start_or_stop(path, cx);
        };
        let route = view.read(cx).route_url(line);
        let mut v = vec![
            entry(tr("Show in Services").into(), true, move |this, _, cx| this.net_show(id, cx)),
            entry(tr("Stop Mock Server").into(), true, move |this, _, cx| this.mock_start_or_stop(path.clone(), cx)),
        ];
        if let Some(url) = route {
            v.push(entry(trf("Copy {url}", &[("url", &url)]), true, move |this, _, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(url.clone()));
                this.status = trf("Copied {url}", &[("url", &url)]);
                cx.notify();
            }));
        }
        self.open_menu(at, v, cx);
    }

    /// A mock file was saved: show what is wrong in it now.
    pub(super) fn mock_files_saved(&mut self, saved: &[PathBuf], cx: &mut Context<Self>) {
        for path in saved.iter().filter(|p| mock::is_mock_path(p)) {
            if let Some((_, v)) = self.net.mock_of(path, cx) {
                v.update(cx, |v, cx| {
                    v.reread();
                    cx.notify();
                });
            }
        }
    }

    // --- WebSocket and load -------------------------------------------------------------

    /// Request `ix` with its variables filled in, and what a WebSocket one sends.
    fn prepared(&mut self, path: &Path, file: HttpFile, ix: usize, cx: &mut Context<Self>) -> Task<Result<(Prepared, Vec<Outgoing>), String>> {
        let env = self.http_env_of(path);
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_else(|| self.root.clone());
        cx.background_executor().spawn(async move {
            let envs = Envs::load(&dir);
            Ok((http_client::prepare(&file, ix, &envs, env.as_deref(), &dir)?, http_client::prepare_messages(&file, ix, &envs, env.as_deref(), &dir)?))
        })
    }

    pub(super) fn ws_open(&mut self, path: &Path, file: HttpFile, ix: usize, cx: &mut Context<Self>) {
        let title = file.requests[ix].title();
        let task = self.prepared(path, file, ix, cx);
        cx.spawn(async move |this, cx| {
            let ready = task.await;
            let _ = this.update(cx, |this, cx| match ready {
                Ok((req, script)) => {
                    let view = cx.new(|cx| WsView::new(req, script, title, cx));
                    this.net_add(view.clone(), Tool::Ws(view), None, cx);
                }
                Err(e) => this.show_toast(e, true, cx),
            });
        })
        .detach();
    }

    fn open_load(&mut self, path: PathBuf, file: HttpFile, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let r = &file.requests[ix];
        if r.is_websocket() {
            return self.show_toast(tr("A WebSocket cannot be checked under load").into(), false, cx);
        }
        let title = r.title();
        let task = self.prepared(&path, file, ix, cx);
        let task = cx.background_executor().spawn(async move {
            let (req, _) = task.await?;
            let target = Target::find(&req)?;
            Ok::<_, String>((req, target))
        });
        cx.spawn_in(window, async move |this, cx| {
            let ready = task.await;
            let _ = this.update_in(cx, |this, window, cx| match ready {
                Ok((req, target)) => this.show_load_dialog(title, req, target, window, cx),
                Err(e) => this.show_toast(e, true, cx),
            });
        })
        .detach();
    }

    pub(super) fn net_add_load(&mut self, view: Entity<LoadView>, cx: &mut Context<Self>) {
        self.net_add(view.clone(), Tool::Load(view), None, cx);
    }

    // --- The site by a link -------------------------------------------------------------

    /// The address the active run printed last, and its tab.
    pub(super) fn site_of_run(&self, cx: &App) -> Option<(String, u64)> {
        let panel = self.runs.panel.as_ref()?.read(cx);
        let tab = panel.runs_info().into_iter().find(|r| r.active && r.running)?.id;
        let text = panel.active_text()?;
        let url = text.lines().rev().flat_map(run::find_urls).map(|(_, u)| u).find(|u| Site::of(u).is_some())?;
        Some((url, tab))
    }

    /// The menu of an address in the Run window.
    pub(super) fn address_menu(&mut self, url: String, tab: u64, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let (open, copy, share, live) = (url.clone(), url.clone(), url.clone(), url.clone());
        let entries = vec![
            entry(tr("Open in Browser").into(), true, move |this, _, cx| this.open_web_link(&open, cx)),
            entry(tr("Copy Address").into(), true, move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone()))),
            MenuEntry::Separator,
            entry(tr(Action::LivePage.info().title).into(), Site::of(&url).is_some_and(|s| !s.tls), move |this, _, cx| this.open_live_page(&live, cx)),
            entry(tr(Action::ShareSiteByLink.info().title).into(), Site::of(&url).is_some(), move |this, w, cx| this.open_share(&share, Some(tab), w, cx)),
        ];
        self.open_menu(pos, entries, cx);
    }

    fn open_share(&mut self, url: &str, tab: Option<u64>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(site) = Site::of(url) else {
            return self.show_toast(tr("Only a site of this computer can be shown by a link").into(), true, cx);
        };
        if !self.require_trust(cx) {
            return;
        }
        let task = cx.background_executor().spawn(async { run::tunnel::installed() });
        cx.spawn_in(window, async move |this, cx| {
            let programs = task.await;
            let _ = this.update_in(cx, |this, window, cx| this.show_share_dialog(site, tab, programs, window, cx));
        })
        .detach();
    }

    // --- Webhooks and the live page ----------------------------------------------------

    /// The receiver that runs, or a new one.
    fn receive_webhooks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let known = self.net.rows.iter().find_map(|r| match &r.tool {
            Tool::Webhook(v) if v.read(cx).running() => Some(r.id),
            _ => None,
        });
        if let Some(id) = known {
            return self.net_show(id, cx);
        }
        let to = self.site_of_run(cx).and_then(|(url, _)| Site::of(&url)).map_or_else(|| "http://127.0.0.1:8000".into(), |s| s.url());
        let view = cx.new(|cx| WebhookView::new(&to, cx));
        let events = cx.subscribe_in(&view, window, |this, view, ev: &WebhookEvent, window, cx| match ev {
            WebhookEvent::Keep(r) => {
                let to = view.read(cx).to.read(cx).text_string();
                this.keep_webhook(r, to.trim(), window, cx);
            }
            WebhookEvent::Share(url) => this.open_share(url, None, window, cx),
        });
        self.net_add(view.clone(), Tool::Webhook(view), Some(events), cx);
    }

    /// Writes a received request to the project's file of them, to the user's server.
    fn keep_webhook(&mut self, r: &Received, to: &str, window: &mut Window, cx: &mut Context<Self>) {
        let side = format!("webhook-{}.bin", r.at);
        let made = match r.written(if to.is_empty() { "http://127.0.0.1:8000" } else { to }, &side) {
            Ok(w) => w,
            Err(e) => return self.show_toast(e, true, cx),
        };
        let path = self.root.join(&side);
        let task = cx.background_executor().spawn(async move { made.file.map_or(Ok(()), |b| platform::fs::write_atomic(&path, &b)).map(|()| made.text) });
        cx.spawn_in(window, async move |this, cx| {
            let text = task.await;
            let _ = this.update_in(cx, |this, window, cx| match text {
                Ok(text) => {
                    if this.http_append(WEBHOOKS_FILE, "", &text, window, cx) {
                        this.status = trf("Added a request to {file}", &[("file", WEBHOOKS_FILE)]);
                    }
                }
                Err(e) => this.show_toast(format!("{side}: {e}"), true, cx),
            });
        })
        .detach();
    }

    /// Opens the site at `url` in the browser through an address whose pages load again when
    /// their files are saved: the page of the template on screen, when a route without
    /// parameters shows it.
    pub(super) fn open_live_page(&mut self, url: &str, cx: &mut Context<Self>) {
        let Some(site) = Site::of(url).filter(|s| !s.tls) else {
            return self.show_toast(tr("Only an http site of this computer can be loaded again on save").into(), true, cx);
        };
        let view = self.live_page_of(site, cx);
        let base = view.read(cx).url.clone();
        if !view.read(cx).running() {
            return;
        }
        let template = self.active_template().and_then(|v| v.read(cx).editor()).and_then(|e| e.read(cx).path.clone());
        let index = self.web.index.clone();
        let task = cx.background_executor().spawn(async move { index.zip(template).and_then(|(i, t)| i.page_of(&t).map(|r| r.path.clone())).unwrap_or_else(|| "/".into()) });
        cx.spawn(async move |this, cx| {
            let page = task.await;
            let _ = this.update(cx, |this, cx| {
                let url = format!("{base}{page}");
                this.status = match crate::links::open_url(cx, &url) {
                    Ok(()) => trf("Opening {url}", &[("url", &url)]),
                    Err(e) => e,
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// The live page of a site, shown in Services: the one that runs, or a new one.
    pub(super) fn live_page_of(&mut self, site: Site, cx: &mut Context<Self>) -> Entity<LiveView> {
        let known = self.net.rows.iter().find_map(|r| match &r.tool {
            Tool::Live(v) if v.read(cx).running() && (&v.read(cx).host, v.read(cx).port) == (&site.host, site.port) => Some((r.id, v.clone())),
            _ => None,
        });
        if let Some((id, v)) = known {
            self.net_show(id, cx);
            return v;
        }
        let v = cx.new(|cx| LiveView::new(site.host, site.port, cx));
        self.net_add(v.clone(), Tool::Live(v.clone()), None, cx);
        v
    }

    /// Files were saved: the pages made from them load again.
    pub(super) fn live_pages_saved(&mut self, saved: &[PathBuf], cx: &mut Context<Self>) {
        if !saved.iter().any(|p| is_page_part(p)) {
            return;
        }
        for r in &self.net.rows {
            if let Tool::Live(v) = &r.tool {
                v.update(cx, |v, cx| v.saved(cx));
            }
        }
    }

    pub(super) fn share_start(&mut self, program: Program, exe: PathBuf, site: Site, ssh: SshTo, tab: Option<u64>, cx: &mut Context<Self>) {
        let view = cx.new(|cx| TunnelView::new(program, exe, site, ssh, cx));
        // The link ends with the run that serves the site.
        let ends = tab.zip(self.runs.panel.clone()).map(|(tab, panel)| {
            let view = view.downgrade();
            cx.observe(&panel, move |_, panel, cx| {
                let alive = panel.read(cx).is_run_alive(tab);
                if let Some(v) = view.upgrade().filter(|v| !alive && v.read(cx).running()) {
                    v.update(cx, |v, cx| v.stop(cx));
                }
            })
        });
        self.net_add(view.clone(), Tool::Tunnel(view), ends, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_say_when_and_what() {
        let now = http_client::vars::now_ms();
        let s = Saved { id: now, status: Some(200), reason: "OK".into(), elapsed_ms: 85, ..Default::default() };
        let l = answer_label(&s);
        assert!(l.ends_with(" · 200 OK · 85 ms") && l.len() == "12:34:56 · 200 OK · 85 ms".len(), "{l}");
        let old = Saved { id: now - 3 * 86_400_000, error: Some("refused".into()), ..Default::default() };
        let l = answer_label(&old);
        assert!(l.starts_with("20") && l.ends_with(" · refused"), "{l}");
    }
}
