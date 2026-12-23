//! A running mock server: its address, what is wrong in its file, and the requests it got.

use super::{action, bar, clock, feed, list_row, listen, preview, text_view, NetEvent, NetTool, State};
use crate::editor::Editor;
use crate::http_view::status_color;
use crate::theme::{ui_px, Theme};
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{div, px, uniform_list, Context, Entity, EventEmitter, MouseButton, MouseDownEvent, ScrollStrategy, Task, UniformListScrollHandle, Window};
use http_client::history::{masked_headers, masked_url};
use http_client::mock::{self, Hit, MockFile, Server};
use http_client::body;
use i18n::{tr, trf};
use std::path::PathBuf;

const MAX_HITS: usize = 500;

pub struct MockView {
    pub path: PathBuf,
    root: PathBuf,
    name: String,
    server: Option<Server>,
    error: Option<String>,
    pub url: String,
    routes: Vec<mock::Route>,
    problems: Vec<(usize, String)>,
    /// The newest last.
    pub hits: Vec<Hit>,
    selected: Option<usize>,
    detail: Option<Entity<Editor>>,
    list: UniformListScrollHandle,
    _hits: Task<()>,
}

impl EventEmitter<NetEvent> for MockView {}

impl MockView {
    pub fn new(path: PathBuf, root: PathBuf, cx: &mut Context<Self>) -> MockView {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut v = MockView {
            path,
            root,
            name,
            server: None,
            error: None,
            url: String::new(),
            routes: Vec::new(),
            problems: Vec::new(),
            hits: Vec::new(),
            selected: None,
            detail: None,
            list: UniformListScrollHandle::new(),
            _hits: Task::ready(()),
        };
        v.start(cx);
        v
    }

    pub fn start(&mut self, cx: &mut Context<Self>) {
        if self.server.is_some() {
            return;
        }
        let (on, rx) = feed();
        self._hits = listen(rx, cx, |v, hits, _| v.take(hits));
        self.url.clear();
        self.error = None;
        // Reading a small file and opening a port: done at once.
        match mock::start(&self.path, &self.root, on) {
            Ok(s) => {
                self.url = format!("http://127.0.0.1:{}", s.port);
                self.server = Some(s);
            }
            Err(e) => self.error = Some(e),
        }
        self.reread();
        cx.notify();
    }

    /// The file was saved: what is wrong in it now (the server reads it by itself).
    pub fn reread(&mut self) {
        let f: MockFile = std::fs::read_to_string(&self.path).map(|t| mock::parse_file(&t)).unwrap_or_default();
        (self.routes, self.problems) = (f.routes, f.problems);
        if self.routes.is_empty() && self.problems.is_empty() {
            self.problems.push((0, tr("The file has no routes").into()));
        }
    }

    /// The address of the route at a line of the file, while the server runs.
    pub fn route_url(&self, line: usize) -> Option<String> {
        let route = self.routes.iter().find(|r| r.line == line)?;
        self.server.is_some().then(|| format!("{}{}", self.url, route.path))
    }

    fn take(&mut self, hits: Vec<Hit>) {
        self.hits.extend(hits);
        let over = self.hits.len().saturating_sub(MAX_HITS);
        self.hits.drain(..over);
        self.selected = self.selected.and_then(|s| s.checked_sub(over));
        if self.selected.is_none() {
            self.detail = None;
            self.list.scroll_to_item(self.hits.len().saturating_sub(1), ScrollStrategy::Bottom);
        }
    }

    fn select(&mut self, i: usize, open: bool, cx: &mut Context<Self>) {
        let Some(h) = self.hits.get(i) else { return };
        if let (true, Some(line)) = (open, h.line) {
            cx.emit(NetEvent::Open(self.path.clone(), line));
        }
        let headers = if settings::hide_secrets() { masked_headers(&h.headers) } else { h.headers.clone() };
        let url = if settings::hide_secrets() { masked_url(&h.target) } else { h.target.clone() };
        let (_, shown) = body::display(&h.headers, &h.body);
        let mut text = format!("{} {url}\n", h.method);
        headers.iter().for_each(|(k, v)| text.push_str(&format!("{k}: {v}\n")));
        if !h.body.is_empty() {
            text.push_str(&format!("\n{shown}\n"));
        }
        self.selected = Some(i);
        self.detail = Some(text_view(&text, "txt", trf("{title} (request)", &[("title", &self.name)]), cx));
        cx.notify();
    }

    fn rows(&mut self, range: std::ops::Range<usize>, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        range
            .filter_map(|i| {
                let h = self.hits.get(i)?;
                let what = match &h.note {
                    Some(n) => format!("{}  {n}", h.target),
                    None => h.target.clone(),
                };
                Some(
                    list_row(("mock-row", i), self.selected == Some(i))
                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| this.select(i, e.click_count >= 2, cx)))
                        .child(div().flex_none().text_color(Theme::text_dim()).child(clock(h.at)))
                        .child(div().flex_none().w(ui_px(30.)).text_color(status_color(Some(h.status))).child(h.status.to_string()))
                        .child(div().flex_none().w(ui_px(56.)).child(h.method.clone()))
                        .child(div().flex_1().min_w_0().overflow_hidden().one_line().child(preview(&masked_url(&what))))
                        .child(div().flex_none().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(body::took(h.took.as_millis() as u64)))
                        .into_any_element(),
                )
            })
            .collect()
    }
}

impl NetTool for MockView {
    fn title(&self) -> String {
        self.name.clone()
    }

    fn state(&self) -> State {
        match (&self.server, &self.error) {
            (Some(s), _) => State { glyph: "▶", color: Theme::file_added(), detail: format!("127.0.0.1:{}", s.port) },
            (None, Some(_)) => State { glyph: "✗", color: Theme::error(), detail: tr("Failed").into() },
            (None, None) => State { glyph: "■", color: Theme::text_muted(), detail: tr("Stopped").into() },
        }
    }

    fn running(&self) -> bool {
        self.server.is_some()
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        self.server = None;
        cx.notify();
    }

    fn fields(&self) -> Vec<Entity<Editor>> {
        self.detail.iter().cloned().collect()
    }
}

impl Render for MockView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let on = self.running();
        let path = self.path.clone();
        let header = bar(self.state(), trf("Mock server of {file}", &[("file", &self.name)]))
            .when(on, |d| {
                let url = self.url.clone();
                d.child(action("mock-copy", "copy", Theme::text_muted(), tr("Copy the address")).on_click(cx.listener(move |_, _, _, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(url.clone()));
                    cx.emit(NetEvent::Status(trf("Copied {url}", &[("url", &url)])));
                })))
            })
            .child(action("mock-file", "file-text", Theme::text_muted(), tr("Open the file")).on_click(cx.listener(move |_, _, _, cx| cx.emit(NetEvent::Open(path.clone(), 0)))))
            .child(if on {
                action("mock-stop", "stop-solid", Theme::error(), tr("Stop the server")).on_click(cx.listener(|this, _, _, cx| this.stop(cx)))
            } else {
                action("mock-start", "rotate-cw", Theme::file_added(), tr("Start the server again")).on_click(cx.listener(|this, _, _, cx| this.start(cx)))
            });
        let problem = |line: Option<usize>, text: String, cx: &mut Context<Self>| {
            let path = self.path.clone();
            div()
                .id(("mock-problem", line.unwrap_or(usize::MAX)))
                .px(px(10.))
                .py(px(3.))
                .text_size(ui_px(12.5))
                .text_color(if line.is_some() { Theme::warning() } else { Theme::error() })
                .child(text)
                .when_some(line, |d, line| d.cursor_pointer().on_click(cx.listener(move |_, _, _, cx| cx.emit(NetEvent::Open(path.clone(), line)))))
        };
        let mut notes: Vec<_> = self.error.clone().map(|e| problem(None, e, cx)).into_iter().collect();
        for (line, why) in self.problems.iter().take(5) {
            let text = trf("Line {n}: {problem}", &[("n", &(line + 1).to_string()), ("problem", why)]);
            notes.push(problem(Some(*line), text, cx));
        }
        let content = if self.hits.is_empty() {
            crate::ui_kit::empty_state("cloud", if on { trf("No requests to {url} yet", &[("url", &self.url)]) } else { tr("Not running").into() }).into_any_element()
        } else {
            let list = uniform_list("mock-hits", self.hits.len(), cx.processor(|this, range, _, cx| this.rows(range, cx))).track_scroll(self.list.clone()).size_full();
            div()
                .size_full()
                .flex()
                .child(div().flex_1().min_w_0().h_full().child(list))
                .when_some(self.detail.clone(), |d, e| d.child(div().flex_1().min_w_0().h_full().border_l_1().border_color(Theme::divider()).child(e)))
                .into_any_element()
        };
        div().size_full().flex().flex_col().font_family(crate::theme::ui_font()).child(header).children(notes).child(div().flex_1().min_h_0().child(content))
    }
}
