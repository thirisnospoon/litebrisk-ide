//! The requests a server started here answered: the list, and for the selected one its way to
//! the handler, its queries, and what was wrong in its input. What the IDE does about one
//! (send it again, sign in) is in workspace/requests_ui.rs.

use super::{action, bar, clock, feed, list_row, listen, preview, NetEvent, NetTool, State};
use crate::editor::Editor;
use crate::http_view::status_color;
use crate::theme::{ui_px, Theme};
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{
    div, px, uniform_list, AnyElement, Context, Entity, EventEmitter, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent, Pixels, Point, ScrollStrategy, Task,
    UniformListScrollHandle, Window,
};
use http_client::body::{size, took};
use i18n::{tr, trf};
use run::requests::{self, place, shown, Event, Listener, Log, Place, Problem, Seen, StepKind, User, Users, Watch};
use run::RunConfig;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

/// A longer file is not searched for a definition.
const MAX_SOURCE: u64 = 4 << 20;
/// Lines of a body that are shown.
const MAX_BODY_LINES: usize = 200;

pub enum RequestsEvent {
    /// A server of the run is there.
    Connected,
    /// Requests came, or the list was cleared.
    Changed,
    /// Send this one again, under the debugger or not.
    Repeat(u64, bool),
    ChooseUser,
    Menu(u64, Point<Pixels>),
}

pub struct RequestsView {
    pub cfg: RunConfig,
    root: PathBuf,
    pub watch: Option<Arc<Watch>>,
    /// When the server's newest process started: files changed later are not what it runs.
    pub loaded: Option<SystemTime>,
    pub log: Log,
    selected: Option<u64>,
    /// The IDE's requests to this server are sent as this user.
    pub user: Option<User>,
    /// Those to choose from, as the server told last.
    pub users: Option<Users>,
    list: UniformListScrollHandle,
    pub focus: FocusHandle,
    _events: Task<()>,
}

impl EventEmitter<NetEvent> for RequestsView {}
impl EventEmitter<RequestsEvent> for RequestsView {}

/// Where a definition is in its file as it is now, from 0.
pub fn line_now(p: &Place) -> usize {
    let text = std::fs::metadata(&p.file).ok().filter(|m| m.is_file() && m.len() <= MAX_SOURCE).and_then(|_| std::fs::read_to_string(&p.file).ok());
    let found = text.and_then(|t| if p.field.is_empty() { place::find(&t, &p.name, p.line).map(|f| f.line) } else { place::field(&t, &p.name, &p.field, p.line) });
    found.unwrap_or(p.line.saturating_sub(1))
}

impl RequestsView {
    pub fn new(cfg: RunConfig, root: PathBuf, cx: &mut Context<Self>) -> Self {
        RequestsView {
            cfg,
            root,
            watch: None,
            loaded: None,
            log: Log::default(),
            selected: None,
            user: None,
            users: None,
            list: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            _events: Task::ready(()),
        }
    }

    /// A new run of the server; the requests of the last one stay, to send them again.
    pub fn watch_run(&mut self, cfg: RunConfig, listener: &Listener, cx: &mut Context<Self>) -> std::io::Result<Arc<Watch>> {
        let (on, rx) = feed();
        let watch = Arc::new(listener.watch(on)?);
        self._events = listen(rx, cx, Self::take);
        (self.cfg, self.watch, self.users) = (cfg, Some(watch.clone()), None);
        Ok(watch)
    }

    /// There was a server in some run of it.
    pub fn is_server(&self) -> bool {
        self.loaded.is_some()
    }

    fn take(&mut self, events: Vec<Event>, cx: &mut Context<Self>) {
        let mut requests = false;
        for e in events {
            match e {
                Event::Connected => {
                    self.loaded = Some(SystemTime::now());
                    cx.emit(RequestsEvent::Connected);
                }
                Event::Request(seen) => {
                    self.log.add(*seen);
                    requests = true;
                }
                Event::Gone => {}
            }
        }
        if requests {
            if self.selected.is_some_and(|id| self.log.get(id).is_none()) {
                self.selected = None;
            }
            if self.selected.is_none() {
                self.list.scroll_to_item(self.log.len().saturating_sub(1), ScrollStrategy::Bottom);
            }
            cx.emit(RequestsEvent::Changed);
        }
    }

    pub fn select(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(i) = self.log.position(id) {
            self.selected = Some(id);
            self.list.scroll_to_item(i, ScrollStrategy::Center);
            cx.notify();
        }
    }

    /// The handler of a request in the editor.
    pub fn open_handler(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(handler) = self.log.get(id).and_then(|s| s.handler.clone()) {
            self.open(handler, cx);
        }
    }

    fn open(&mut self, p: Place, cx: &mut Context<Self>) {
        let file = PathBuf::from(&p.file);
        // Code made while the program runs has no file.
        if !file.is_absolute() {
            return;
        }
        let line = cx.background_executor().spawn(async move { line_now(&p) });
        cx.spawn(async move |this, cx| {
            let line = line.await;
            let _ = this.update(cx, |_, cx| cx.emit(NetEvent::Open(file, line)));
        })
        .detach();
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        self.log.clear();
        self.selected = None;
        cx.emit(RequestsEvent::Changed);
        cx.notify();
    }

    fn rows(&mut self, range: std::ops::Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        range.filter_map(|i| self.row(i, cx)).collect()
    }

    fn row(&self, i: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (id, s) = self.log.at(i)?;
        let queries = s.queries();
        let many = s.sql.iter().any(|q| q.is_n_plus_one());
        // Beside the details there is no room for what they say as well.
        let alone = self.selected.is_none();
        let dim = |text: String| div().flex_none().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(text);
        Some(
            list_row(("request-row", i), self.selected == Some(id))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                        window.focus(&this.focus);
                        this.selected = Some(id);
                        this.open_handler(id, cx);
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                        this.selected = Some(id);
                        cx.emit(RequestsEvent::Menu(id, e.position));
                        cx.notify();
                    }),
                )
                .when(alone, |d| d.child(dim(short_clock(s))))
                .child(div().flex_none().w(ui_px(30.)).text_color(status_color(s.status)).child(s.status.map_or("—".into(), |c| c.to_string())))
                .child(div().flex_none().w(ui_px(if alone { 52. } else { 40. })).child(s.method.clone()))
                .child(div().flex_1().min_w_0().overflow_hidden().one_line().child(preview(&shown::path(s))))
                .when(alone && queries > 0, |d| {
                    let text = trf("{n} SQL", &[("n", &queries.to_string())]);
                    d.child(dim(text).when(many, |d| d.text_color(Theme::warning())))
                })
                .when(alone, |d| d.child(dim(took(s.ms.round() as u64))))
                .into_any_element(),
        )
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let last = self.log.len().saturating_sub(1);
        let at = self.selected.and_then(|id| self.log.position(id));
        let to = at.map_or(last, |i| i.saturating_add_signed(by).min(last));
        if let Some((id, _)) = self.log.at(to) {
            self.select(id, cx);
        }
    }

    // --- The selected request -------------------------------------------------------------

    /// `name  file.py`, a link to where it is now.
    fn link(&self, id: impl Into<gpui::ElementId>, label: String, p: &Place, cx: &mut Context<Self>) -> AnyElement {
        let file = Path::new(&p.file);
        let short = file.strip_prefix(&self.root).ok().map(|f| f.display().to_string());
        let short = short.or_else(|| file.file_name().map(|f| f.to_string_lossy().into_owned())).unwrap_or_default();
        let at = if p.line > 0 && p.field.is_empty() { format!("{short}:{}", p.line) } else { short };
        let to = p.clone();
        div()
            .id(id)
            .flex()
            .gap(px(8.))
            .min_w_0()
            .overflow_hidden()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.open(to.clone(), cx)))
            .child(div().flex_none().max_w_full().one_line().text_color(Theme::accent()).hover(|s| s.underline()).child(label))
            .child(div().min_w_0().overflow_hidden().one_line().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(at))
            .into_any_element()
    }

    fn problem(&self, i: usize, p: &Problem, cx: &mut Context<Self>) -> AnyElement {
        let path = p.path();
        let field = match (p.part.as_str(), path.is_empty()) {
            ("", _) => path,
            (part, true) => part.to_string(),
            (part, false) => format!("{part}: {path}"),
        };
        let why = requests::sentence(p).map(|s| s.text()).unwrap_or_else(|| shown::message(p));
        let came = shown::got(p).map(|got| trf("Received: {value}", &[("value", &preview(&got))]));
        div()
            .py(px(2.))
            .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(field))
            .child(div().child(why))
            .children(came.map(|c| div().text_color(Theme::text_muted()).child(c)))
            .children(p.model.as_ref().map(|m| {
                let name = if m.field.is_empty() { m.name.clone() } else { format!("{}.{}", m.name, m.field) };
                self.link(("request-problem", i), name, m, cx)
            }))
            .into_any_element()
    }

    fn way(&self, s: &Seen, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows: Vec<AnyElement> = Vec::new();
        for (i, step) in s.steps.iter().enumerate() {
            let kind = match step.kind {
                StepKind::Middleware => tr("middleware"),
                StepKind::Dependency => tr("dependency"),
                StepKind::BeforeRequest => tr("before request"),
            };
            rows.push(
                div()
                    .flex()
                    .gap(px(8.))
                    .pl(px(12. * step.depth.min(8) as f32))
                    .child(div().flex_1().min_w_0().child(self.link(("request-step", i), step.place.name.clone(), &step.place, cx)))
                    .when(step.answered, |d| d.child(div().flex_none().text_color(Theme::warning()).child(tr("stopped here"))))
                    .child(div().flex_none().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(kind))
                    .child(div().flex_none().w(ui_px(48.)).text_right().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(millis(step.ms)))
                    .into_any_element(),
            );
        }
        if let Some(h) = &s.handler {
            rows.push(div().flex().child(self.link("request-handler", h.name.clone(), h, cx)).into_any_element());
        }
        rows
    }

    fn queries(&self, s: &Seen, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows: Vec<AnyElement> = Vec::new();
        for (i, q) in s.sql.iter().enumerate() {
            let times = if q.count > 1 { format!("{} × {}", q.count, millis(q.ms / q.count as f64)) } else { millis(q.ms) };
            let line = q.line.saturating_sub(1);
            let file = PathBuf::from(&q.file);
            let place = file.file_name().map(|f| format!("{}:{}", f.to_string_lossy(), q.line));
            rows.push(
                div()
                    .py(px(2.))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .text_size(ui_px(11.5))
                            .text_color(Theme::text_dim())
                            .children(place.map(|p| {
                                div()
                                    .id(("request-sql", i))
                                    .text_color(Theme::accent())
                                    .cursor_pointer()
                                    .hover(|s| s.underline())
                                    .child(p)
                                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(NetEvent::Open(file.clone(), line))))
                            }))
                            .child(times)
                            .when(q.is_n_plus_one(), |d| d.child(div().text_color(Theme::warning()).child(tr("the same query again and again (N+1)")))),
                    )
                    .child(div().font_family(crate::theme::mono_font()).text_size(ui_px(12.)).child(preview(&q.text.split_whitespace().collect::<Vec<_>>().join(" "))))
                    .into_any_element(),
            );
        }
        if s.sql_left > 0 {
            rows.push(div().text_color(Theme::text_dim()).child(trf("and {n} more", &[("n", &s.sql_left.to_string())])).into_any_element());
        }
        rows
    }

    fn details(&self, id: u64, s: &Seen, cx: &mut Context<Self>) -> AnyElement {
        let section = |title: String, rows: Vec<AnyElement>| {
            (!rows.is_empty()).then(|| {
                let head = div().pt(px(10.)).pb(px(2.)).text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(title);
                div().child(head).children(rows)
            })
        };
        let problems = s.problems.iter().enumerate().map(|(i, p)| self.problem(i, p, cx)).collect();
        let sql = trf("SQL: {n}, {time}", &[("n", &s.queries().to_string()), ("time", &millis(s.sql_ms()))]);
        let line = |text: String| div().one_line().overflow_hidden().child(text).into_any_element();
        let headers = shown::headers(s).into_iter().map(|(k, v)| line(format!("{k}: {}", preview(&v)))).collect();
        let body = match shown::body(s) {
            shown::Body::None => Vec::new(),
            shown::Body::Text(t) => t.lines().take(MAX_BODY_LINES).map(|l| line(l.chars().take(500).collect())).collect(),
            shown::Body::Hidden(kind, n) => vec![line(format!("{kind} {}", size(n)))],
        };
        let mono = |e: Option<gpui::Div>| e.map(|e| e.font_family(crate::theme::mono_font()).text_size(ui_px(12.)));
        let who = s.user.as_ref().map(|u| match (s.signed_in, s.refused.as_deref()) {
            (true, _) => trf("Signed in as the user with id {id}", &[("id", u)]),
            (_, Some("debug")) => tr("Not signed in: the server is not in its debug mode").into(),
            (_, Some(_)) => tr("Not signed in: the server does not know this user").into(),
            _ => tr("The program did not ask who the user is").into(),
        });
        let head = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(div().flex_none().text_color(status_color(s.status)).child(s.status.map_or("—".into(), |c| c.to_string())))
            .child(div().flex_1().min_w_0().overflow_hidden().one_line().font_weight(gpui::FontWeight::SEMIBOLD).child(format!("{} {}", s.method, preview(&shown::path(s)))))
            .child(
                action("request-repeat", "rotate-cw", Theme::file_added(), tr("Repeat")).on_click(cx.listener(move |_, _, _, cx| cx.emit(RequestsEvent::Repeat(id, false)))),
            )
            .child(
                action("request-debug", "bug", Theme::file_added(), tr("Repeat Under Debugger"))
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(RequestsEvent::Repeat(id, true)))),
            );
        div()
            .id("request-details")
            .size_full()
            .overflow_y_scroll()
            .px(px(10.))
            .py(px(6.))
            .text_size(ui_px(12.5))
            .child(head)
            .child(div().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(format!("{} · {}", short_clock(s), took(s.ms.round() as u64))))
            .children(s.route.as_ref().map(|r| div().text_color(Theme::text_muted()).child(r.clone())))
            .children(s.error.as_ref().map(|e| div().text_color(Theme::error()).child(e.clone())))
            .children(who.map(|w| div().text_color(if s.refused.is_some() { Theme::warning() } else { Theme::text_muted() }).child(w)))
            .children(section(tr("Refused input").into(), problems))
            .children(section(tr("Path of the request").into(), self.way(s, cx)))
            .children(section(sql, self.queries(s, cx)))
            .children(mono(section(tr("Headers").into(), headers)))
            .children(mono(section(tr("Body").into(), body)))
            .into_any_element()
    }
}

/// `13:44:42`.
fn short_clock(s: &Seen) -> String {
    clock(s.at).chars().take(8).collect()
}

/// `0.4 ms`, `12 ms`, `1.2 s`.
fn millis(ms: f64) -> String {
    if ms < 10. {
        format!("{ms:.1} ms")
    } else {
        took(ms.round() as u64)
    }
}

impl NetTool for RequestsView {
    fn title(&self) -> String {
        tr("Requests").into()
    }

    fn state(&self) -> State {
        let detail = trf("{name}: {n}", &[("name", &self.cfg.name), ("n", &self.log.len().to_string())]);
        State { glyph: "⇆", color: if self.running() { Theme::file_added() } else { Theme::text_muted() }, detail }
    }

    fn running(&self) -> bool {
        self.watch.as_ref().is_some_and(|w| w.is_live())
    }

    /// The server is stopped where it runs, in the Run or the Debug window.
    fn stop(&mut self, _: &mut Context<Self>) {}

    fn fields(&self) -> Vec<Entity<Editor>> {
        Vec::new()
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.focus.is_focused(window) || e.keystroke.modifiers.modified() {
            return false;
        }
        match e.keystroke.key.as_str() {
            "up" => self.step(-1, cx),
            "down" => self.step(1, cx),
            "enter" => {
                if let Some(id) = self.selected {
                    self.open_handler(id, cx);
                }
            }
            _ => return false,
        }
        true
    }
}

impl Render for RequestsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let who = match &self.user {
            Some(u) => trf("Signed in as {name}", &[("name", &u.name)]),
            None => tr("Sign in as…").into(),
        };
        let user = div()
            .id("requests-user")
            .flex_none()
            .px(px(6.))
            .rounded(px(4.))
            .cursor_pointer()
            .text_size(ui_px(12.))
            .text_color(if self.user.is_some() { Theme::accent() } else { Theme::text_muted() })
            .hover(|s| s.bg(Theme::hover_row()))
            .tooltip(|_, cx| cx.new(|_| crate::workspace::Tip(tr("The user the IDE's requests to this server are sent as").into())).into())
            .child(who)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(RequestsEvent::ChooseUser)));
        let state = State { detail: if self.running() { tr("running").into() } else { tr("Not running").into() }, ..self.state() };
        let header = bar(state, trf("Requests to '{name}'", &[("name", &self.cfg.name)]))
            .child(user)
            .child(action("requests-clear", "eraser", Theme::text_muted(), tr("Clear")).on_click(cx.listener(|this, _, _, cx| this.clear(cx))));
        let content = if self.log.is_empty() {
            let text = if self.running() { tr("No requests yet. Open a page of the site, or send a request from an .http file.") } else { tr("Not running") };
            crate::ui_kit::empty_state("arrow-left-right", text).into_any_element()
        } else {
            let list = uniform_list("requests", self.log.len(), cx.processor(|this, range, _, cx| this.rows(range, cx))).track_scroll(self.list.clone()).size_full();
            let details = self.selected.and_then(|id| Some(self.details(id, self.log.get(id)?, cx)));
            div()
                .size_full()
                .flex()
                .child(div().flex_1().min_w_0().h_full().child(list))
                .children(details.map(|d| div().flex_none().w(gpui::relative(0.62)).h_full().border_l_1().border_color(Theme::divider()).child(d)))
                .into_any_element()
        };
        div()
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .font_family(crate::theme::ui_font())
            .child(header)
            .child(div().flex_1().min_h_0().child(content))
    }
}
