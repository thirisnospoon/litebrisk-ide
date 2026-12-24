//! A live page: the running site through an address of ours, whose pages in the browser load
//! again when a template, a style or a script is saved.

use super::{action, bar, NetEvent, NetTool, State};
use crate::editor::Editor;
use crate::theme::{ui_px, Theme};
use gpui::prelude::*;
use gpui::{div, px, Context, Entity, EventEmitter, Task, Window};
use http_client::live_page::LivePage;
use i18n::{tr, trf};
use std::path::Path;
use std::time::Duration;

/// A framework notices the saved file by itself first; a page asked for at once could be made
/// from the old one.
const SETTLE: Duration = Duration::from_millis(250);

pub struct LiveView {
    pub host: String,
    pub port: u16,
    page: Option<LivePage>,
    error: Option<String>,
    pub url: String,
    /// How often the pages were loaded again.
    pub reloads: usize,
    waiting: Option<Task<()>>,
}

impl EventEmitter<NetEvent> for LiveView {}

/// Files a page is made of besides its Python code (the server restarts for that).
pub fn is_page_part(path: &Path) -> bool {
    const PARTS: &[&str] = &["html", "htm", "jinja", "jinja2", "j2", "css", "scss", "sass", "less", "js", "mjs", "ts", "svg", "txt", "xml"];
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| PARTS.contains(&e.to_ascii_lowercase().as_str()))
}

impl LiveView {
    pub fn new(host: String, port: u16, cx: &mut Context<Self>) -> LiveView {
        let mut v = LiveView { host, port, page: None, error: None, url: String::new(), reloads: 0, waiting: None };
        v.start(cx);
        v
    }

    pub fn start(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        match LivePage::start(&self.host, self.port) {
            Ok(p) => {
                self.url = format!("http://127.0.0.1:{}", p.port);
                self.page = Some(p);
            }
            Err(e) => self.error = Some(e),
        }
        cx.notify();
    }

    /// A part of the page was saved: load the open pages again, once for a series of files.
    pub fn saved(&mut self, cx: &mut Context<Self>) {
        if self.page.is_none() {
            return;
        }
        self.waiting = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            let _ = this.update(cx, |v, cx| {
                if v.page.as_ref().is_some_and(|p| p.reload() > 0) {
                    v.reloads += 1;
                }
                cx.notify();
            });
        }));
    }

    fn site(&self) -> String {
        format!("http://{}:{}", self.host, self.port)
    }
}

impl NetTool for LiveView {
    fn title(&self) -> String {
        tr("Live page").into()
    }

    fn state(&self) -> State {
        match (&self.page, &self.error) {
            (Some(p), _) => State { glyph: "▶", color: Theme::file_added(), detail: format!("127.0.0.1:{}", p.port) },
            (None, Some(_)) => State { glyph: "✗", color: Theme::error(), detail: tr("Failed").into() },
            (None, None) => State { glyph: "■", color: Theme::text_muted(), detail: tr("Stopped").into() },
        }
    }

    fn running(&self) -> bool {
        self.page.is_some()
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        (self.page, self.waiting) = (None, None);
        cx.notify();
    }

    fn fields(&self) -> Vec<Entity<Editor>> {
        Vec::new()
    }
}

impl Render for LiveView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let on = self.running();
        let header = bar(self.state(), trf("Pages of {url}", &[("url", &self.site())]))
            .when(on, |d| {
                let (open, copy) = (self.url.clone(), self.url.clone());
                d.child(action("live-open", "external-link", Theme::text_muted(), tr("Open in Browser")).on_click(cx.listener(move |_, _, _, cx| {
                    if let Err(e) = crate::links::open_url(cx, &open) {
                        cx.emit(NetEvent::Status(e));
                    }
                })))
                .child(action("live-copy", "copy", Theme::text_muted(), tr("Copy the address")).on_click(cx.listener(move |_, _, _, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone()));
                    cx.emit(NetEvent::Status(trf("Copied {url}", &[("url", &copy)])));
                })))
            })
            .child(if on {
                action("live-stop", "stop-solid", Theme::error(), tr("Stop")).on_click(cx.listener(|this, _, _, cx| this.stop(cx)))
            } else {
                action("live-start", "rotate-cw", Theme::file_added(), tr("Start again")).on_click(cx.listener(|this, _, _, cx| this.start(cx)))
            });
        let tabs = self.page.as_ref().map_or(0, LivePage::tabs);
        let line = |t: String, color| div().text_size(ui_px(12.5)).text_color(color).child(t);
        let body = div()
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .children(self.error.clone().map(|e| line(e, Theme::error())))
            .when(on, |d| {
                d.child(line(trf("Open {url} in the browser: its pages load again when a template, a style or a script is saved.", &[("url", &self.url)]), Theme::text()))
                    .child(line(trf("Open pages: {tabs}. Loaded again: {n}.", &[("tabs", &tabs.to_string()), ("n", &self.reloads.to_string())]), Theme::text_muted()))
                    .child(line(tr("The site itself is not changed; its other addresses do not load again.").into(), Theme::text_dim()))
            })
            .when(!on && self.error.is_none(), |d| d.child(line(tr("Not running").into(), Theme::text_dim())));
        div().size_full().flex().flex_col().font_family(crate::theme::ui_font()).child(header).child(body)
    }
}
