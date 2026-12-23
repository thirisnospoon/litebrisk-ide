//! A WebSocket session: the messages of both directions with their times, the selected one in
//! full, and a field to send more by hand.

use super::{action, bar, clock, feed, hex_lines, list_row, listen, preview, text_view, NetEvent, NetTool, State};
use crate::editor::Editor;
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{div, px, uniform_list, Context, Entity, EventEmitter, Focusable, KeyDownEvent, MouseButton, ScrollStrategy, Task, UniformListScrollHandle, Window};
use http_client::body;
use http_client::ws::{self, Data, Event, Outgoing, Session};
use http_client::Prepared;
use i18n::{tr, trf};
use std::collections::VecDeque;

/// The oldest messages go when there are more, or when they take more memory.
const MAX_MESSAGES: usize = 2000;
const MAX_BYTES: usize = 64 << 20;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Sent,
    Received,
    /// Opened, closed, pinged.
    Note,
    Error,
}

pub struct Message {
    pub at: u64,
    pub kind: Kind,
    data: Option<Data>,
    pub text: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    Connecting,
    Open,
    Closing,
    Ended,
}

pub struct WsView {
    req: Prepared,
    script: Vec<Outgoing>,
    title: String,
    url: String,
    session: Option<Session>,
    pub phase: Phase,
    pub messages: VecDeque<Message>,
    bytes: usize,
    /// Messages dropped at the start.
    dropped: usize,
    /// Counted from the first message of all.
    selected: Option<usize>,
    detail: Option<Entity<Editor>>,
    input: Entity<Editor>,
    list: UniformListScrollHandle,
    /// Whether the rows were made with the secrets hidden.
    hidden: bool,
    _events: Task<()>,
}

impl EventEmitter<NetEvent> for WsView {}

impl WsView {
    pub fn new(req: Prepared, script: Vec<Outgoing>, title: String, cx: &mut Context<Self>) -> WsView {
        let input = cx.new(|cx| {
            let mut e = Editor::scratch("", cx);
            e.is_field = true;
            e.buffer.auto_pairs = false;
            e
        });
        let mut v = WsView {
            url: crate::editor::secrets::masked_message(&http_client::history::masked_url(&req.url)),
            req,
            script,
            title,
            session: None,
            phase: Phase::Ended,
            messages: VecDeque::new(),
            bytes: 0,
            dropped: 0,
            selected: None,
            detail: None,
            input,
            list: UniformListScrollHandle::new(),
            hidden: settings::hide_secrets(),
            _events: Task::ready(()),
        };
        v.connect(cx);
        v
    }

    /// Open the session (again) and send the messages of the file.
    fn connect(&mut self, cx: &mut Context<Self>) {
        let (on, rx) = feed();
        self._events = listen(rx, cx, |v, events, cx| events.into_iter().for_each(|e| v.event(e, cx)));
        self.session = Some(ws::open(self.req.clone(), self.script.clone(), on));
        self.phase = Phase::Connecting;
        cx.notify();
    }

    fn event(&mut self, e: Event, cx: &mut Context<Self>) {
        let (kind, data, text) = match e {
            Event::Open(_) => {
                self.phase = Phase::Open;
                (Kind::Note, None, tr("Connected").to_string())
            }
            Event::Sent(d) => (Kind::Sent, Some(d), String::new()),
            Event::Received(d) => (Kind::Received, Some(d), String::new()),
            Event::Ping => (Kind::Note, None, tr("The server pinged").into()),
            Event::Pong(t) => (Kind::Note, None, trf("The server answered the ping in {time}", &[("time", &body::took(t.as_millis() as u64))])),
            Event::Closed(code, reason) => {
                self.ended();
                let code = code.map(|c| c.to_string()).unwrap_or_default();
                (Kind::Note, None, trf("Closed {code} {reason}", &[("code", &code), ("reason", &reason)]).trim_end().to_string())
            }
            Event::Failed(e) => {
                self.ended();
                (Kind::Error, None, e)
            }
        };
        self.push(kind, data, text);
        // Follow the newest while no message is looked at.
        if self.selected.is_none() {
            self.list.scroll_to_item(self.messages.len() - 1, ScrollStrategy::Bottom);
        }
        cx.notify();
    }

    fn ended(&mut self) {
        self.phase = Phase::Ended;
        self.session = None;
    }

    fn push(&mut self, kind: Kind, data: Option<Data>, text: String) {
        let text = data.as_ref().map_or(text, row_text);
        self.bytes += data.as_ref().map_or(0, |d| d.bytes().len());
        self.messages.push_back(Message { at: http_client::vars::now_ms(), kind, data, text });
        while self.messages.len() > MAX_MESSAGES || (self.bytes > MAX_BYTES && self.messages.len() > 1) {
            let Some(old) = self.messages.pop_front() else { break };
            self.bytes -= old.data.map_or(0, |d| d.bytes().len());
            self.dropped += 1;
        }
    }

    fn select(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(m) = self.messages.get(i) else { return };
        let n = i + self.dropped;
        // A second click lets go: the list follows the newest again.
        if self.selected == Some(n) {
            (self.selected, self.detail) = (None, None);
            return cx.notify();
        }
        self.selected = Some(n);
        let title = trf("{title} (message)", &[("title", &self.title)]);
        self.detail = Some(match &m.data {
            Some(Data::Text(t)) => {
                let (kind, text) = body::display(&[], t.as_bytes());
                text_view(&text, kind.ext(), title, cx)
            }
            Some(Data::Binary(b)) => text_view(&hex_lines(b), "txt", title, cx),
            None => text_view(&m.text, "txt", title, cx),
        });
        cx.notify();
    }

    pub fn send_input(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text_string();
        let (Some(s), Phase::Open) = (&self.session, self.phase) else { return };
        if text.is_empty() {
            return;
        }
        s.send(Data::Text(text));
        self.input.update(cx, |e, cx| e.replace_all_text("", cx));
        // What it answers is of interest now.
        (self.selected, self.detail) = (None, None);
        cx.notify();
    }

    fn rows(&mut self, range: std::ops::Range<usize>, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        range
            .filter_map(|i| {
                let m = self.messages.get(i)?;
                let on = self.selected == Some(i + self.dropped);
                let (glyph, color) = match m.kind {
                    Kind::Sent => ("↑", Theme::accent()),
                    Kind::Received => ("↓", Theme::file_added()),
                    Kind::Note => ("·", Theme::text_dim()),
                    Kind::Error => ("✗", Theme::error()),
                };
                let size = m.data.as_ref().map(|d| body::size(d.bytes().len())).unwrap_or_default();
                Some(
                    list_row(("ws-row", i + self.dropped), on)
                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| this.select(i, cx)))
                        .child(div().flex_none().text_color(Theme::text_dim()).child(clock(m.at)))
                        .child(div().flex_none().w(ui_px(14.)).text_color(color).child(glyph))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .one_line()
                                .text_color(match m.kind {
                                    Kind::Note => Theme::text_muted(),
                                    Kind::Error => Theme::error(),
                                    _ => Theme::text(),
                                })
                                .child(m.text.clone()),
                        )
                        .child(div().flex_none().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(size))
                        .into_any_element(),
                )
            })
            .collect()
    }

    #[cfg(feature = "smoke")]
    pub fn detail_text(&self, cx: &gpui::App) -> Option<String> {
        self.detail.as_ref().map(|d| d.read(cx).text_string())
    }

    #[cfg(feature = "smoke")]
    pub fn select_for_smoke(&mut self, i: usize, cx: &mut Context<Self>) {
        self.select(i, cx);
    }

    #[cfg(feature = "smoke")]
    pub fn reconnect_for_smoke(&mut self, cx: &mut Context<Self>) {
        self.connect(cx);
    }
}

fn row_text(d: &Data) -> String {
    match d {
        Data::Text(t) => preview(t),
        Data::Binary(b) => ws::hex(b, 24),
    }
}

impl NetTool for WsView {
    fn title(&self) -> String {
        self.title.clone()
    }

    fn state(&self) -> State {
        let failed = self.messages.back().is_some_and(|m| m.kind == Kind::Error);
        let (glyph, color, detail) = match self.phase {
            Phase::Connecting => ("▶", Theme::text_muted(), tr("Connecting…")),
            Phase::Open => ("▶", Theme::file_added(), tr("Connected")),
            Phase::Closing => ("▶", Theme::text_muted(), tr("Closing…")),
            Phase::Ended if failed => ("✗", Theme::error(), tr("Broken off")),
            Phase::Ended => ("■", Theme::text_muted(), tr("Closed")),
        };
        State { glyph, color, detail: detail.into() }
    }

    fn running(&self) -> bool {
        self.phase != Phase::Ended
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        match (&self.session, self.phase) {
            (Some(s), Phase::Open) => {
                s.close();
                self.phase = Phase::Closing;
            }
            // Not open yet, or the server does not say goodbye: break it off.
            (Some(_), _) => {
                self.ended();
                self._events = Task::ready(());
                self.push(Kind::Note, None, tr("Cancelled").into());
            }
            (None, _) => {}
        }
        cx.notify();
    }

    fn fields(&self) -> Vec<Entity<Editor>> {
        std::iter::once(self.input.clone()).chain(self.detail.clone()).collect()
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let sends = e.keystroke.key == "enter" && !e.keystroke.modifiers.modified() && self.input.read(cx).focus_handle(cx).is_focused(window);
        if sends {
            self.send_input(cx);
        }
        sends
    }
}

impl Render for WsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.hidden != settings::hide_secrets() {
            self.hidden = settings::hide_secrets();
            for m in &mut self.messages {
                if let Some(d) = &m.data {
                    m.text = row_text(d);
                }
            }
        }
        let open = self.phase == Phase::Open;
        let header = bar(self.state(), self.url.clone())
            .when(open, |d| {
                d.child(action("ws-ping", "zap", Theme::text_muted(), tr("Ping the server")).on_click(cx.listener(|this, _, _, _| {
                    if let Some(s) = &this.session {
                        s.ping();
                    }
                })))
            })
            .child(action("ws-clear", "tw-clear", Theme::text_muted(), tr("Clear the messages")).on_click(cx.listener(|this, _, _, cx| {
                this.dropped += this.messages.len();
                this.messages.clear();
                this.bytes = 0;
                (this.selected, this.detail) = (None, None);
                cx.notify();
            })))
            .child(if self.running() {
                action("ws-close", "stop-solid", Theme::error(), tr("Close the connection")).on_click(cx.listener(|this, _, _, cx| this.stop(cx)))
            } else {
                action("ws-again", "rotate-cw", Theme::file_added(), tr("Connect again")).on_click(cx.listener(|this, _, _, cx| this.connect(cx)))
            });
        let list = uniform_list("ws-messages", self.messages.len(), cx.processor(|this, range, _, cx| this.rows(range, cx))).track_scroll(self.list.clone()).size_full();
        let focused = self.input.read(cx).focus_handle(cx).is_focused(window);
        let placeholder = if open { tr("Message to send") } else { tr("Not connected") };
        let foot = div()
            .flex_none()
            .p(px(6.))
            .flex()
            .items_center()
            .gap(px(6.))
            .border_t_1()
            .border_color(Theme::divider())
            .child(ui_kit::editor_field(&self.input, placeholder, focused, false, ui_kit::CONTROL_H, cx).flex_1().min_w_0())
            .child(ui_kit::button("ws-send", tr("Send"), open, true).when(open, |b| b.on_click(cx.listener(|this, _, _, cx| this.send_input(cx)))));
        div()
            .size_full()
            .flex()
            .flex_col()
            .font_family(crate::theme::ui_font())
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(div().flex_1().min_w_0().h_full().child(list))
                    .when_some(self.detail.clone(), |d, e| d.child(div().flex_1().min_w_0().h_full().border_l_1().border_color(Theme::divider()).child(e))),
            )
            .child(foot)
    }
}
