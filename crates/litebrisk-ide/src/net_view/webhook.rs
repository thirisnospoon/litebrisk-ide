//! A webhook receiver: an address of this computer, everything that is sent to it, the answer
//! it gives, and for one of them: a copy as an `.http` request, or the same request again to
//! a local server.

use super::{action, bar, clock, feed, hex_lines, list_row, listen, preview, text_view, NetEvent, NetTool, State};
use crate::editor::Editor;
use crate::http_view::status_color;
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{div, px, uniform_list, Context, Entity, EventEmitter, Focusable, KeyDownEvent, MouseButton, ScrollStrategy, Subscription, Task, UniformListScrollHandle, Window};
use http_client::history::{masked_headers, masked_url};
use http_client::webhook::{Received, Receiver, Reply};
use http_client::{body, Cancel};
use i18n::{tr, trf};
use std::collections::VecDeque;
use std::rc::Rc;

/// The oldest go when there are more, or when they take more memory.
const MAX_REQUESTS: usize = 500;
const MAX_BYTES: usize = 32 << 20;

pub enum WebhookEvent {
    /// Write it to a `.http` file of the project.
    Keep(Rc<Received>),
    /// Show the address by a link others can open.
    Share(String),
}

pub struct WebhookView {
    receiver: Option<Receiver>,
    error: Option<String>,
    pub url: String,
    /// The port of the last start: the sender knows the address.
    port: u16,
    /// The newest last.
    pub hits: VecDeque<Rc<Received>>,
    bytes: usize,
    /// How many were dropped at the start.
    dropped: usize,
    /// Counted from the first of all.
    selected: Option<usize>,
    detail: Option<Entity<Editor>>,
    /// The answer as text, and what is wrong in it.
    pub reply: Entity<Editor>,
    bad_reply: Option<String>,
    show_reply: bool,
    /// The local server requests are repeated to.
    pub to: Entity<Editor>,
    repeating: Option<(Task<()>, Cancel)>,
    /// What the server answered.
    pub repeated: Option<Result<String, String>>,
    list: UniformListScrollHandle,
    _hits: Task<()>,
    _reply: Subscription,
}

impl EventEmitter<NetEvent> for WebhookView {}
impl EventEmitter<WebhookEvent> for WebhookView {}

impl Drop for WebhookView {
    fn drop(&mut self) {
        if let Some((_, c)) = &self.repeating {
            c.cancel();
        }
    }
}

/// The request as text: the line, the headers, the body.
fn shown(r: &Received, hide: bool) -> String {
    let url = if hide { masked_url(&r.target) } else { r.target.clone() };
    let mut text = if r.method.is_empty() { format!("{}\n", r.note.clone().unwrap_or_default()) } else { format!("{} {url}\n", r.method) };
    let headers = if hide { masked_headers(&r.headers) } else { r.headers.clone() };
    headers.iter().for_each(|(k, v)| text.push_str(&format!("{k}: {v}\n")));
    if r.body.is_empty() {
        return text;
    }
    text.push('\n');
    if std::str::from_utf8(&r.body).is_ok() {
        text.push_str(&body::display(&r.headers, &r.body).1);
        text.push('\n');
    } else {
        text.push_str(&hex_lines(&r.body));
    }
    if r.size > r.body.len() {
        text.push_str(&trf("… the body has {size}; only its start was kept", &[("size", &body::size(r.size))]));
        text.push('\n');
    }
    text
}

impl WebhookView {
    /// `to`: the address of the user's server.
    pub fn new(to: &str, cx: &mut Context<Self>) -> WebhookView {
        let reply = cx.new(|cx| Editor::scratch(Reply::DEFAULT, cx));
        let to = cx.new(|cx| {
            let mut e = Editor::scratch(to, cx);
            e.is_field = true;
            e.buffer.auto_pairs = false;
            e
        });
        let sub = cx.observe(&reply, |v: &mut Self, _, cx| v.reply_changed(cx));
        let mut v = WebhookView {
            receiver: None,
            error: None,
            url: String::new(),
            port: 0,
            hits: VecDeque::new(),
            bytes: 0,
            dropped: 0,
            selected: None,
            detail: None,
            reply,
            bad_reply: None,
            show_reply: false,
            to,
            repeating: None,
            repeated: None,
            list: UniformListScrollHandle::new(),
            _hits: Task::ready(()),
            _reply: sub,
        };
        v.start(cx);
        v
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        let reply = match Reply::parse(&self.reply.read(cx).text_string()) {
            Ok(r) => r,
            Err(e) => {
                (self.bad_reply, self.show_reply) = (Some(e), true);
                return cx.notify();
            }
        };
        let (on, rx) = feed();
        self._hits = listen(rx, cx, |v: &mut Self, hits, _| v.take(hits));
        self.error = None;
        match Receiver::start(self.port, reply, on) {
            Ok(r) => {
                (self.url, self.port) = (r.url(), r.port());
                self.receiver = Some(r);
            }
            Err(e) => {
                self.error = Some(e);
                // Another program has the port now: the next start takes a free one.
                self.port = 0;
            }
        }
        cx.notify();
    }

    fn reply_changed(&mut self, cx: &mut Context<Self>) {
        // An answer with a mistake in it is not used: the last good one stays.
        self.bad_reply = match Reply::parse(&self.reply.read(cx).text_string()) {
            Ok(r) => {
                if let Some(s) = &self.receiver {
                    s.set_reply(r);
                }
                None
            }
            Err(e) => Some(e),
        };
        cx.notify();
    }

    fn take(&mut self, hits: Vec<Received>) {
        for h in hits {
            self.bytes += h.body.len();
            self.hits.push_back(Rc::new(h));
        }
        while self.hits.len() > MAX_REQUESTS || (self.bytes > MAX_BYTES && self.hits.len() > 1) {
            let Some(old) = self.hits.pop_front() else { break };
            self.bytes -= old.body.len();
            self.dropped += 1;
        }
        // The one looked at is kept in the text on the right only while it is in the list.
        if self.selected.is_some_and(|s| s < self.dropped) {
            (self.selected, self.detail) = (None, None);
        }
        if self.selected.is_none() {
            self.list.scroll_to_item(self.hits.len().saturating_sub(1), ScrollStrategy::Bottom);
        }
    }

    pub fn select(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(h) = self.hits.get(i) else { return };
        self.selected = Some(i + self.dropped);
        let title = trf("{title} (request)", &[("title", tr("Webhook"))]);
        self.detail = Some(text_view(&shown(h, settings::hide_secrets()), "txt", title, cx));
        (self.repeated, self.show_reply) = (None, false);
        cx.notify();
    }

    pub fn chosen(&self) -> Option<Rc<Received>> {
        self.hits.get(self.selected?.checked_sub(self.dropped)?).cloned()
    }

    /// Sends the chosen request to the local server.
    pub fn repeat(&mut self, cx: &mut Context<Self>) {
        let Some(h) = self.chosen() else { return };
        let to = self.to.read(cx).text_string();
        let req = match h.again(to.trim()) {
            Ok(r) => r,
            Err(e) => {
                self.repeated = Some(Err(e));
                return cx.notify();
            }
        };
        let cancel = Cancel::default();
        let c = cancel.clone();
        let task = cx.background_executor().spawn(async move { http_client::send(&req, &c) });
        let task = cx.spawn(async move |this, cx| {
            let got = task.await;
            let _ = this.update(cx, |v, cx| {
                v.repeating = None;
                v.repeated = Some(got.map(|r| format!("{} {} · {} · {}", r.status, r.reason, body::took(r.elapsed.as_millis() as u64), preview(&body::display(&r.headers, &r.body).1))));
                cx.notify();
            });
        });
        self.repeated = None;
        if let Some((_, old)) = self.repeating.replace((task, cancel)) {
            old.cancel();
        }
        cx.notify();
    }

    fn rows(&mut self, range: std::ops::Range<usize>, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        // Beside a request or the answer there is only room for what tells rows apart.
        let wide = self.detail.is_none() && !self.show_reply;
        range
            .filter_map(|i| {
                let h = self.hits.get(i)?;
                let what = match &h.note {
                    Some(n) => format!("{}  {n}", h.target),
                    None => h.target.clone(),
                };
                let on = self.selected == Some(i + self.dropped);
                Some(
                    list_row(("hook-row", i + self.dropped), on)
                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| this.select(i, cx)))
                        .when(wide, |d| d.child(div().flex_none().text_color(Theme::text_dim()).child(clock(h.at))))
                        .child(div().flex_none().w(ui_px(30.)).text_color(status_color(Some(h.status))).child(h.status.to_string()))
                        .child(div().flex_none().w(ui_px(56.)).child(h.method.clone()))
                        .child(div().flex_1().min_w_0().overflow_hidden().one_line().child(preview(&masked_url(&what))))
                        .when(wide, |d| d.child(div().flex_none().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(body::size(h.size))))
                        .into_any_element(),
                )
            })
            .collect()
    }

    /// The chosen request with what can be done with it.
    fn render_detail(&self, detail: Entity<Editor>, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let focused = self.to.read(cx).focus_handle(cx).is_focused(window);
        let busy = self.repeating.is_some();
        let answer = match &self.repeated {
            Some(Ok(a)) => Some((a.clone(), Theme::text_muted())),
            Some(Err(e)) => Some((e.clone(), Theme::error())),
            None if busy => Some((tr("Sending…").to_string(), Theme::text_muted())),
            None => None,
        };
        let foot = div()
            .flex_none()
            .p(px(6.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .border_t_1()
            .border_color(Theme::divider())
            .child(ui_kit::editor_field(&self.to, tr("Your server: http://127.0.0.1:8000"), focused, false, ui_kit::CONTROL_H, cx).flex_1().min_w(px(160.)))
            .child(ui_kit::button("hook-repeat", tr("Repeat"), !busy, true).when(!busy, |b| b.on_click(cx.listener(|this, _, _, cx| this.repeat(cx)))))
            .child(ui_kit::button("hook-keep", tr("Copy to .http"), true, false).on_click(cx.listener(|this, _, _, cx| {
                if let Some(h) = this.chosen() {
                    cx.emit(WebhookEvent::Keep(h));
                }
            })))
            .children(answer.map(|(t, c)| div().w_full().min_w_0().overflow_hidden().one_line().text_size(ui_px(12.)).text_color(c).child(t)));
        div().flex_1().min_w_0().h_full().flex().flex_col().border_l_1().border_color(Theme::divider()).child(div().flex_1().min_h_0().child(detail)).child(foot)
    }

    fn render_reply(&self) -> gpui::Div {
        let (hint, color) = match &self.bad_reply {
            Some(e) => (e.clone(), Theme::error()),
            None => (tr("The answer to every request: the status, headers, an empty line, the body").to_string(), Theme::text_dim()),
        };
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(Theme::divider())
            .child(div().flex_1().min_h_0().child(self.reply.clone()))
            .child(div().flex_none().px(px(8.)).py(px(4.)).border_t_1().border_color(Theme::divider()).text_size(ui_px(12.)).text_color(color).child(hint))
    }

    #[cfg(feature = "smoke")]
    pub fn detail_text(&self, cx: &gpui::App) -> Option<String> {
        self.detail.as_ref().map(|d| d.read(cx).text_string())
    }
}

impl NetTool for WebhookView {
    fn title(&self) -> String {
        tr("Webhook").into()
    }

    fn state(&self) -> State {
        match (&self.receiver, &self.error) {
            (Some(s), _) => State { glyph: "▶", color: Theme::file_added(), detail: format!("127.0.0.1:{}", s.port()) },
            (None, Some(_)) => State { glyph: "✗", color: Theme::error(), detail: tr("Failed").into() },
            (None, None) => State { glyph: "■", color: Theme::text_muted(), detail: tr("Stopped").into() },
        }
    }

    fn running(&self) -> bool {
        self.receiver.is_some()
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        self.receiver = None;
        cx.notify();
    }

    fn fields(&self) -> Vec<Entity<Editor>> {
        [self.to.clone(), self.reply.clone()].into_iter().chain(self.detail.clone()).collect()
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let sends = e.keystroke.key == "enter" && !e.keystroke.modifiers.modified() && self.to.read(cx).focus_handle(cx).is_focused(window);
        if sends {
            self.repeat(cx);
        }
        sends
    }
}

impl Render for WebhookView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let on = self.running();
        let header = bar(self.state(), tr("Everything sent to this address").into())
            .when(on, |d| {
                let (copy, share) = (self.url.clone(), self.url.clone());
                d.child(action("hook-copy", "copy", Theme::text_muted(), tr("Copy the address")).on_click(cx.listener(move |_, _, _, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone()));
                    cx.emit(NetEvent::Status(trf("Copied {url}", &[("url", &copy)])));
                })))
                .child(action("hook-share", "cloud", Theme::text_muted(), tr("Share by a link, for services on the internet")).on_click(cx.listener(move |_, _, _, cx| cx.emit(WebhookEvent::Share(share.clone())))))
            })
            .child(action("hook-reply", "pencil", if self.show_reply { Theme::accent() } else { Theme::text_muted() }, tr("Set the answer")).on_click(cx.listener(|this, _, w, cx| {
                this.show_reply = !this.show_reply;
                if this.show_reply {
                    w.focus(&this.reply.read(cx).focus_handle(cx));
                }
                cx.notify();
            })))
            .child(action("hook-clear", "tw-clear", Theme::text_muted(), tr("Clear the list")).on_click(cx.listener(|this, _, _, cx| {
                this.dropped += this.hits.len();
                this.hits.clear();
                this.bytes = 0;
                (this.selected, this.detail) = (None, None);
                cx.notify();
            })))
            .child(if on {
                action("hook-stop", "stop-solid", Theme::error(), tr("Stop")).on_click(cx.listener(|this, _, _, cx| this.stop(cx)))
            } else {
                action("hook-start", "rotate-cw", Theme::file_added(), tr("Start again at the same address")).on_click(cx.listener(|this, _, _, cx| this.start(cx)))
            });
        let error = self.error.clone().map(|e| div().px(px(10.)).py(px(3.)).text_size(ui_px(12.5)).text_color(Theme::error()).child(e));
        let list = if self.hits.is_empty() {
            ui_kit::empty_state("cloud", if on { trf("No requests to {url} yet", &[("url", &self.url)]) } else { tr("Not running").into() }).into_any_element()
        } else {
            uniform_list("hook-hits", self.hits.len(), cx.processor(|this, range, _, cx| this.rows(range, cx))).track_scroll(self.list.clone()).size_full().into_any_element()
        };
        let side = match self.detail.clone() {
            _ if self.show_reply => Some(self.render_reply()),
            Some(d) => Some(self.render_detail(d, window, cx)),
            None => None,
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .font_family(crate::theme::ui_font())
            .child(header)
            .children(error)
            .child(div().flex_1().min_h_0().flex().child(div().flex_1().min_w_0().h_full().child(list)).children(side))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_as_text() {
        let r = |method: &str, body: &[u8], size: usize| Received {
            at: 0,
            method: method.into(),
            target: "/hook?token=abc".into(),
            headers: vec![("Authorization".into(), "Bearer abc".into())],
            body: body.into(),
            size,
            status: 200,
            note: Some("bad".into()),
            took: Default::default(),
        };
        let hidden = shown(&r("POST", "{\"a\": \"так\"}".as_bytes(), 16), true);
        assert!(hidden.starts_with("POST /hook") && !hidden.contains("abc") && hidden.contains("так"), "{hidden}");
        assert!(shown(&r("POST", b"", 0), false).contains("Bearer abc"));
        let cut = shown(&r("", &[0xff, 0], 5000), false);
        assert!(cut.starts_with("bad\n") && cut.contains("00000000  ff 00") && cut.contains("only its start"), "{cut}");
    }
}
