//! A link to the local site while a tunnel program runs: the address with Copy and a QR code,
//! and a reminder that the site can be reached from the internet.

use super::{action, bar, feed, listen, NetEvent, NetTool, State};
use crate::editor::Editor;
use crate::theme::{mono_font, ui_px, Theme};
use crate::ui_kit;
use gpui::prelude::*;
use gpui::{canvas, div, fill, point, px, size, Bounds, Context, Entity, EventEmitter, Pixels, Task, Window};
use i18n::{tr, trf};
use run::tunnel::{self, Event, Program, Site, SshTo, Tunnel};
use std::path::PathBuf;

pub struct TunnelView {
    program: Program,
    exe: PathBuf,
    site: Site,
    ssh: SshTo,
    tunnel: Option<Tunnel>,
    pub address: Option<String>,
    qr: Option<Vec<Vec<bool>>>,
    /// Why it ended, when nobody stopped it.
    pub error: Option<String>,
    _events: Task<()>,
}

impl EventEmitter<NetEvent> for TunnelView {}

impl TunnelView {
    pub fn new(program: Program, exe: PathBuf, site: Site, ssh: SshTo, cx: &mut Context<Self>) -> TunnelView {
        let mut v = TunnelView { program, exe, site, ssh, tunnel: None, address: None, qr: None, error: None, _events: Task::ready(()) };
        v.start(cx);
        v
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        let (on, rx) = feed();
        self._events = listen(rx, cx, |v, events, _| events.into_iter().for_each(|e| v.event(e)));
        (self.address, self.qr, self.error) = (None, None, None);
        match tunnel::start(self.program, &self.exe, &self.site, &self.ssh, on) {
            Ok(t) => self.tunnel = Some(t),
            Err(e) => self.error = Some(e),
        }
        cx.notify();
    }

    fn event(&mut self, e: Event) {
        match e {
            Event::Open(a) => {
                self.qr = run::qr::encode(&a);
                self.address = Some(a);
            }
            // After Stop this is no news.
            Event::Ended(why) => {
                if self.tunnel.take().is_some() {
                    let why = if why.is_empty() { trf("{program} ended", &[("program", self.program.name())]) } else { why };
                    self.error = Some(crate::editor::secrets::masked_message(&why));
                }
                self.address = None;
            }
        }
    }
}

impl NetTool for TunnelView {
    fn title(&self) -> String {
        trf("Link to {site}", &[("site", &self.site.place())])
    }

    fn state(&self) -> State {
        let (glyph, color, detail) = match (&self.tunnel, &self.address, &self.error) {
            (Some(_), Some(_), _) => ("▶", Theme::warning(), tr("Open to the internet")),
            (Some(_), None, _) => ("▶", Theme::text_muted(), tr("Starting…")),
            (None, _, Some(_)) => ("✗", Theme::error(), tr("Failed")),
            (None, _, None) => ("■", Theme::text_muted(), tr("Stopped")),
        };
        State { glyph, color, detail: detail.into() }
    }

    fn running(&self) -> bool {
        self.tunnel.is_some()
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        self.tunnel = None;
        self.address = None;
        cx.notify();
    }

    fn fields(&self) -> Vec<Entity<Editor>> {
        Vec::new()
    }
}

/// The code with its quiet zone. Black on white in every theme: phones do not read it the
/// other way round.
fn qr_code(modules: Vec<Vec<bool>>) -> impl IntoElement {
    let side = modules.len() + 8;
    canvas(
        |_, _, _| {},
        move |b: Bounds<Pixels>, _, window: &mut Window, _| {
            window.paint_quad(fill(b, gpui::white()).corner_radii(px(4.)));
            let one = (f32::from(b.size.width) / side as f32).floor().max(1.0);
            let start = (b.size.width - px(one * modules.len() as f32)) / 2.;
            for (y, row) in modules.iter().enumerate() {
                for (x, _) in row.iter().enumerate().filter(|(_, d)| **d) {
                    let at = point(b.left() + start + px(x as f32 * one), b.top() + start + px(y as f32 * one));
                    window.paint_quad(fill(Bounds::new(at, size(px(one), px(one))), gpui::black()));
                }
            }
        },
    )
    .flex_none()
    .size(px(side as f32 * 4.))
}

impl Render for TunnelView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let about = format!("{} · {}", self.program.name(), self.site.url());
        let header = bar(self.state(), about).child(if self.running() {
            action("link-stop", "stop-solid", Theme::error(), tr("Close the link")).on_click(cx.listener(|this, _, _, cx| this.stop(cx)))
        } else {
            action("link-again", "rotate-cw", Theme::file_added(), tr("Open a link again")).on_click(cx.listener(|this, _, _, cx| this.start(cx)))
        });
        let text = |t: String, color| div().text_color(color).child(t);
        let mut body = div().id("link-body").flex_1().min_h_0().overflow_y_scroll().p(px(14.)).flex().flex_col().gap(px(10.)).text_size(ui_px(13.));
        if let Some(a) = &self.address {
            let (copy, open) = (a.clone(), a.clone());
            body = body
                .child(div().font_family(mono_font()).text_size(ui_px(15.)).child(a.clone()))
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(ui_kit::button("link-copy", tr("Copy"), true, true).on_click(cx.listener(move |_, _, _, cx| {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone()));
                            cx.emit(NetEvent::Status(trf("Copied {url}", &[("url", &copy)])));
                        })))
                        .child(ui_kit::button("link-open", tr("Open in Browser"), true, false).on_click(cx.listener(move |_, _, _, cx| {
                            // A smoke must not open a browser.
                            if !crate::smoke::active() {
                                let _ = crate::links::open_url(cx, &open);
                            }
                        }))),
                )
                .child(text(tr("Anyone with the address can use the site until you stop the link or the run").into(), Theme::warning()));
            if self.program == Program::Ssh {
                body = body.child(text(tr("The server shows the port to others only when its sshd allows it (GatewayPorts)").into(), Theme::text_muted()));
            }
            if let Some(q) = &self.qr {
                body = body.child(qr_code(q.clone()));
            }
        } else if let Some(e) = &self.error {
            body = body.child(text(e.clone(), Theme::error()));
        } else if self.running() {
            body = body.child(text(trf("{program} is opening the link", &[("program", self.program.name())]), Theme::text_muted()));
        } else {
            body = body.child(text(tr("The link is closed").into(), Theme::text_muted()));
        }
        div().size_full().flex().flex_col().font_family(crate::theme::ui_font()).child(header).child(body)
    }
}
