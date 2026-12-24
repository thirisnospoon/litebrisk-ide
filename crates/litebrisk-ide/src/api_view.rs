//! The page of an API read from its OpenAPI schema: the operations by tag, what each takes and
//! answers, and a form that sends a request and shows the answer in place. A schema file's tab
//! shows it instead of the text; the schema of a running server has a tab of its own.
//!
//! Secrets typed here stay in this view: they are not in the copied requests, not in files.

use crate::editor::Editor;
use crate::http_view::{HttpResponseView, ResponseEvent};
use crate::markdown_view::{OnLink, Prepared};
use crate::theme::{mono_font, ui_font, ui_px, Theme};
use crate::ui_kit;
use crate::workspace::{method_color, Tip};
use gpui::prelude::*;
use gpui::{div, px, uniform_list, AnyElement, App, Context, Div, Entity, FocusHandle, Focusable, KeyDownEvent, Pixels, Point, ScrollHandle, ScrollStrategy, SharedString, Subscription, Task, UniformListScrollHandle, WeakEntity, Window};
use http_client::history::Saved;
use http_client::openapi::describe::{Content, Details, Param, Row};
use http_client::openapi::{self, Fill, Schema, Source};
use http_client::{Cancel, Envs};
use i18n::{tr, trf};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

/// Fields of a schema drawn at once; more are reached by folding.
const MAX_ROWS: usize = 300;
/// Choices of a parameter shown as buttons.
const MAX_CHOICES: usize = 8;

pub enum ApiEvent {
    Status(String),
    OpenLink(String),
    /// Show the environments at this point.
    EnvMenu(Point<Pixels>),
    /// Requests as text, to be added to the project's file.
    Add(String),
    /// Show this answer (its title, its text) as a tree.
    Tree(String, String),
    /// The schema was read: is a client made from it out of date?
    Loaded,
    /// Make a TypeScript client, or make the known one again.
    Client,
    /// The text of the file or the page was chosen.
    PageChosen(bool),
}

impl gpui::EventEmitter<ApiEvent> for ApiView {}

/// The form of one operation.
struct Form {
    ix: usize,
    details: Rc<Details>,
    description: Option<Rc<Prepared>>,
    /// Beside each parameter.
    params: Vec<Entity<Editor>>,
    /// The chosen body and its text.
    media: usize,
    body: Option<Entity<Editor>>,
    /// Rows folded or unfolded by hand: the tree's number and the row.
    turned: HashSet<(usize, usize)>,
    /// Trees that show their example.
    examples: HashSet<usize>,
    _subs: Vec<Subscription>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Line {
    Tag(String, usize),
    Operation(usize),
}

pub struct ApiView {
    /// The editor of the schema file whose tab this is.
    editor: Option<WeakEntity<Editor>>,
    /// The page is shown, not the text.
    page: bool,
    source: Source,
    /// The source in words: a path in the project or an address.
    pub from: String,
    /// The file whose neighbours hold the environments and the bodies' files.
    pub home: PathBuf,
    schema: Option<Arc<Schema>>,
    error: Option<String>,
    loading: Option<(Task<()>, Cancel)>,
    /// The version of the editor's text that was read.
    read: Option<u64>,
    pub env: Option<String>,
    pub env_names: Vec<String>,
    /// A client file made from another version of the schema.
    pub old_client: Option<String>,
    filter: Entity<Editor>,
    server: Entity<Editor>,
    /// Values of secrets by their variable.
    secrets: BTreeMap<String, Entity<Editor>>,
    folded: HashSet<String>,
    lines: Vec<Line>,
    list: UniformListScrollHandle,
    form: Option<Form>,
    scroll: ScrollHandle,
    answer: Option<Entity<HttpResponseView>>,
    sending: Option<(Task<()>, Cancel)>,
    /// Secrets the last request went without.
    without: Vec<String>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl Drop for ApiView {
    fn drop(&mut self) {
        for (_, c) in self.loading.iter().chain(&self.sending) {
            c.cancel();
        }
    }
}

fn field(text: &str, cx: &mut App) -> Entity<Editor> {
    cx.new(|cx| {
        let mut e = Editor::scratch(text, cx);
        e.is_field = true;
        e.buffer.auto_pairs = false;
        e
    })
}

fn typed(e: &Entity<Editor>, cx: &App) -> String {
    e.read(cx).text_string().trim().to_string()
}

fn set_text(e: &Entity<Editor>, text: &str, cx: &mut App) {
    e.update(cx, |e, cx| {
        let all = 0..e.buffer.len_chars();
        e.buffer.own_undo_step(|b| b.replace_ranges(vec![(all, text.to_string())]));
        cx.notify();
    });
}

/// The operations that pass the filter, by tag in the order of the schema.
fn lines_of(s: &Schema, filter: &str, folded: &HashSet<String>) -> Vec<Line> {
    let words: Vec<String> = filter.split_whitespace().map(str::to_lowercase).collect();
    let mut tags: Vec<(&str, Vec<usize>)> = Vec::new();
    let mut of: HashMap<&str, usize> = HashMap::new();
    for (i, o) in s.operations().iter().enumerate() {
        let all = format!("{} {} {} {}", o.method, o.path, o.summary, o.tag).to_lowercase();
        if !words.iter().all(|w| all.contains(w.as_str())) {
            continue;
        }
        let at = *of.entry(&o.tag).or_insert_with(|| {
            tags.push((&o.tag, Vec::new()));
            tags.len() - 1
        });
        tags[at].1.push(i);
    }
    let mut out = Vec::new();
    for (tag, all) in tags {
        out.push(Line::Tag(tag.to_string(), all.len()));
        if !folded.contains(tag) {
            out.extend(all.into_iter().map(Line::Operation));
        }
    }
    out
}

/// The rows of a tree to draw: a folded one hides those inside it. `turned` differ from the
/// way they start: two levels open.
fn shown_rows(rows: &[Row], turned: impl Fn(usize) -> bool) -> Vec<(usize, bool)> {
    let mut out = Vec::new();
    let mut hidden: Option<usize> = None;
    for (i, r) in rows.iter().enumerate() {
        if hidden.is_some_and(|d| r.depth > d) {
            continue;
        }
        let open = r.open && ((r.depth < 2) != turned(i));
        hidden = (r.open && !open).then_some(r.depth);
        out.push((i, open));
    }
    out
}

impl ApiView {
    /// `from`: the source in words; `home`: the file its environments are beside.
    pub fn new(source: Source, from: String, home: PathBuf, cx: &mut Context<Self>) -> Self {
        let (filter, server) = (field("", cx), field("", cx));
        let subs = vec![cx.observe(&filter, |this: &mut Self, _, cx| this.make_lines(cx))];
        ApiView {
            editor: None,
            page: true,
            source,
            from,
            home,
            schema: None,
            error: None,
            loading: None,
            read: None,
            env: None,
            env_names: Vec::new(),
            old_client: None,
            filter,
            server,
            secrets: BTreeMap::new(),
            folded: HashSet::new(),
            lines: Vec::new(),
            list: UniformListScrollHandle::new(),
            form: None,
            scroll: ScrollHandle::new(),
            answer: None,
            sending: None,
            without: Vec::new(),
            focus: cx.focus_handle(),
            _subs: subs,
        }
    }

    /// The page of a schema file in its own tab.
    pub fn of_editor(ed: &Entity<Editor>, root: PathBuf, rel: String, page: bool, cx: &mut Context<Self>) -> Self {
        let path = ed.read(cx).path.clone().unwrap_or_default();
        let mut v = Self::new(Source::File { path: path.clone(), root }, rel, path, cx);
        v.editor = Some(ed.downgrade());
        v.page = page;
        if page {
            v.load(cx);
        }
        v
    }

    pub fn editor(&self) -> Option<Entity<Editor>> {
        self.editor.as_ref()?.upgrade()
    }

    /// The page is on screen, not the text of the file.
    pub fn is_page(&self) -> bool {
        self.page
    }

    pub fn source(&self) -> &Source {
        &self.source
    }

    pub fn schema(&self) -> Option<Arc<Schema>> {
        self.schema.clone()
    }

    pub fn title(&self) -> String {
        match &self.schema {
            Some(s) if !s.title.is_empty() => s.title.clone(),
            _ => tr("API").into(),
        }
    }

    pub fn fields(&self, cx: &App) -> Vec<Entity<Editor>> {
        if !self.page {
            return Vec::new();
        }
        let mut all = vec![self.filter.clone(), self.server.clone()];
        if let Some(f) = &self.form {
            all.extend(self.secrets_of(f).into_iter().map(|(_, e)| e));
            all.extend(f.params.iter().cloned());
            all.extend(f.body.clone());
        }
        all.extend(self.answer.as_ref().and_then(|a| a.read(cx).body_field()));
        all
    }

    fn secrets_of(&self, f: &Form) -> Vec<(String, Entity<Editor>)> {
        f.details.access.iter().filter_map(|a| Some((a.variable.clone(), self.secrets.get(&a.variable)?.clone()))).collect()
    }

    pub fn show_page(&mut self, page: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.page == page {
            return;
        }
        self.page = page;
        if page {
            window.focus(&self.focus);
            // The text may have been changed since.
            let now = self.editor().map(|e| e.read(cx).buffer.version());
            if self.schema.is_none() || now != self.read {
                self.load(cx);
            }
        } else if let Some(ed) = self.editor() {
            window.focus(&ed.read(cx).focus_handle(cx));
        }
        cx.emit(ApiEvent::PageChosen(page));
        cx.notify();
    }

    /// Reads the schema (again); what is filled in stays where the operation stays.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        let (source, cancel) = (self.source.clone(), Cancel::default());
        self.read = self.editor().map(|e| e.read(cx).buffer.version());
        let c = cancel.clone();
        let task = cx.background_executor().spawn(async move { openapi::load(&source, &c) });
        let task = cx.spawn(async move |this, cx| {
            let read = task.await;
            let _ = this.update(cx, |v, cx| v.loaded(read, cx));
        });
        if let Some((_, old)) = self.loading.replace((task, cancel)) {
            old.cancel();
        }
        cx.notify();
    }

    fn loaded(&mut self, read: Result<Schema, String>, cx: &mut Context<Self>) {
        self.loading = None;
        cx.notify();
        let schema = match read {
            Ok(s) => Arc::new(s),
            // The last good one stays under the error.
            Err(e) => {
                self.error = Some(e);
                return;
            }
        };
        self.error = None;
        let base = schema.base_url();
        let was = self.schema.replace(schema.clone());
        // An address changed by hand stays.
        if was.as_ref().is_none_or(|w| w.base_url() == typed(&self.server, cx)) {
            set_text(&self.server, &base, cx);
        }
        self.make_lines(cx);
        let operation = |s: &Schema, ix: usize| s.operations().get(ix).map(|o| (o.method.clone(), o.path.clone()));
        if let (Some(f), Some(was)) = (&self.form, was) {
            let same = operation(&was, f.ix).and_then(|o| schema.operations().iter().position(|x| (&x.method, &x.path) == (&o.0, &o.1)));
            let old: Vec<(String, String, String)> = f.details.params.iter().zip(&f.params).map(|(p, e)| (p.place.clone(), p.name.clone(), e.read(cx).text_string())).collect();
            let example = f.details.bodies.get(f.media).map(|b| b.example.clone()).unwrap_or_default();
            let body = f.body.as_ref().map(|b| b.read(cx).text_string()).filter(|t| *t != example);
            self.form = None;
            if let Some(ix) = same {
                self.open(ix, cx);
                if let Some(f) = &self.form {
                    for (place, name, text) in old {
                        if let Some(i) = f.details.params.iter().position(|p| p.place == place && p.name == name) {
                            set_text(&f.params[i], &text, cx);
                        }
                    }
                    if let (Some(e), Some(t)) = (&f.body, body) {
                        set_text(e, &t, cx);
                    }
                }
            }
        }
        cx.emit(ApiEvent::Loaded);
    }

    fn make_lines(&mut self, cx: &mut Context<Self>) {
        let words = self.filter.read(cx).text_string();
        let lines = self.schema.as_ref().map(|s| lines_of(s, &words, &self.folded)).unwrap_or_default();
        if lines != self.lines {
            self.lines = lines;
            cx.notify();
        }
    }

    /// Shows an operation with its form.
    pub fn open(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(details) = self.schema.as_ref().and_then(|s| s.details(ix)).map(Rc::new) else { return };
        if self.form.as_ref().is_some_and(|f| f.ix == ix) {
            return;
        }
        for a in &details.access {
            if !self.secrets.contains_key(&a.variable) {
                let e = field("", cx);
                e.update(cx, |e, _| e.is_secret = true);
                self.secrets.insert(a.variable.clone(), e);
            }
        }
        // What has to be given starts with its example; the rest is left out until it is typed.
        let params: Vec<_> = details.params.iter().map(|p| field(if p.required { &p.sample } else { "" }, cx)).collect();
        let subs = params.iter().map(|e| cx.observe(e, |_: &mut Self, _, cx| cx.notify())).collect();
        let description = (!details.description.trim().is_empty()).then(|| Rc::new(Prepared::new(&details.description, Path::new(""))));
        self.form = Some(Form { ix, details, description, params, media: 0, body: None, turned: HashSet::new(), examples: HashSet::new(), _subs: subs });
        self.set_media(0, cx);
        self.stop();
        self.sending = None;
        self.answer = None;
        self.without.clear();
        self.scroll.set_offset(gpui::point(px(0.), px(0.)));
        cx.notify();
    }

    fn set_media(&mut self, media: usize, cx: &mut Context<Self>) {
        let Some(f) = &mut self.form else { return };
        f.media = media;
        f.body = f.details.bodies.get(media).map(|b| {
            let ext = if b.media.contains("json") { "json" } else if b.media.contains("xml") { "xml" } else { "txt" };
            cx.new(|cx| {
                let mut e = Editor::scratch(&b.example, cx);
                e.set_language(syntax::Lang::from_path(Path::new(&format!("body.{ext}"))));
                e
            })
        });
        cx.notify();
    }

    fn fill(&self, cx: &App) -> Option<(usize, Fill)> {
        let f = self.form.as_ref()?;
        let params = f.details.params.iter().zip(&f.params).map(|(p, e)| (p.place.clone(), p.name.clone(), typed(e, cx)));
        let body = f.body.as_ref().zip(f.details.bodies.get(f.media)).map(|(e, b)| (b.media.clone(), e.read(cx).text_string()));
        // An optional body emptied by hand is not sent.
        let body = body.filter(|(_, t)| f.details.body_required || !t.trim().is_empty());
        Some((f.ix, Fill { params: params.collect(), body, authorize: true }))
    }

    /// The filled request as the text of a `.http` file; the secrets are names only.
    pub fn text(&self, cx: &App) -> Option<String> {
        let (ix, fill) = self.fill(cx)?;
        Some(self.schema.as_ref()?.request_with(ix, &typed(&self.server, cx), &fill)?.0)
    }

    /// Path parameters that have no value, which a request cannot go without.
    fn missing(&self, cx: &App) -> Vec<&str> {
        let Some(f) = &self.form else { return Vec::new() };
        f.details.params.iter().zip(&f.params).filter(|(p, e)| p.required && typed(e, cx).is_empty()).map(|(p, _)| p.name.as_str()).collect()
    }

    pub fn send(&mut self, cx: &mut Context<Self>) {
        let (Some((ix, fill)), Some(schema), Some(f)) = (self.fill(cx), self.schema.clone(), &self.form) else { return };
        let base = typed(&self.server, cx);
        if self.sending.is_some() || base.is_empty() || !self.missing(cx).is_empty() {
            return;
        }
        let o = &schema.operations()[ix];
        let line = format!("{} {}", o.method, o.path);
        let typed: Vec<(String, String)> = self.secrets_of(f).iter().map(|(n, e)| (n.clone(), typed(e, cx))).filter(|(_, v)| !v.is_empty()).collect();
        let (env, dir) = (self.env.clone(), self.home.parent().map(Path::to_path_buf).unwrap_or_default());
        let id = http_client::vars::now_ms();
        let home = self.home.clone();
        let view = cx.new(|_| {
            let mut v = HttpResponseView::running(id, home, line.clone(), line);
            v.listed = false;
            v
        });
        cx.subscribe(&view, |this: &mut Self, _, ev: &ResponseEvent, cx| match ev {
            ResponseEvent::Cancel(_) => this.stop(),
            ResponseEvent::Rerun(..) => this.send(cx),
            ResponseEvent::Status(s) => cx.emit(ApiEvent::Status(s.clone())),
            ResponseEvent::Tree(title, text) => cx.emit(ApiEvent::Tree(title.clone(), text.clone())),
            ResponseEvent::Menu(..) => {}
        })
        .detach();
        self.answer = Some(view.clone());
        let cancel = Cancel::default();
        let c = cancel.clone();
        let task = cx.background_executor().spawn(async move { exchange(&schema, ix, &base, fill, typed, env, &dir, id, &c) });
        let task = cx.spawn(async move |this, cx| {
            let (saved, without) = task.await;
            let _ = this.update(cx, |v, cx| {
                (v.sending, v.without) = (None, without);
                view.update(cx, |a, cx| a.finish(saved, cx));
                cx.notify();
            });
        });
        self.sending = Some((task, cancel));
        self.without.clear();
        cx.notify();
    }

    /// The answer's view learns of it from the request itself.
    fn stop(&self) {
        if let Some((_, c)) = &self.sending {
            c.cancel();
        }
    }

    /// A key while the page or one of its fields has the focus; true when it is done.
    pub fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.page {
            return false;
        }
        let k = &e.keystroke;
        let held = |e: &Entity<Editor>, cx: &App| e.read(cx).focus_handle(cx).is_focused(window);
        if self.focus.is_focused(window) || held(&self.filter, cx) {
            let step = match k.key.as_str() {
                "up" => -1,
                "down" => 1,
                _ => 0,
            };
            if step != 0 && !k.modifiers.modified() {
                self.step(step, cx);
                return true;
            }
        }
        let fields = self.fields(cx);
        let Some(at) = fields.iter().position(|f| held(f, cx)) else { return false };
        let body = self.form.as_ref().and_then(|f| f.body.as_ref()) == Some(&fields[at]);
        let answer = self.answer.as_ref().and_then(|a| a.read(cx).body_field()).as_ref() == Some(&fields[at]);
        match k.key.as_str() {
            "enter" if k.modifiers.secondary() || !k.modifiers.modified() && !body && !answer && at > 0 => {
                self.send(cx);
                true
            }
            "tab" if !body && !answer && !k.modifiers.control => {
                let n = fields.len();
                let next = &fields[if k.modifiers.shift { (at + n - 1) % n } else { (at + 1) % n }];
                window.focus(&next.read(cx).focus_handle(cx));
                true
            }
            _ => false,
        }
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let all: Vec<(usize, usize)> = self.lines.iter().enumerate().filter_map(|(at, l)| if let Line::Operation(i) = l { Some((at, *i)) } else { None }).collect();
        let now = self.form.as_ref().and_then(|f| all.iter().position(|(_, i)| *i == f.ix));
        let next = now.map_or(0, |n| n.saturating_add_signed(by).min(all.len().saturating_sub(1)));
        if let Some(&(at, ix)) = all.get(next) {
            self.open(ix, cx);
            self.list.scroll_to_item(at, ScrollStrategy::Top);
        }
    }

    // --- Drawing --------------------------------------------------------------------------

    fn line(&self, i: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let row = |id: SharedString| div().id(id).w_full().h(ui_px(24.)).flex().items_center().gap(px(8.)).overflow_hidden().whitespace_nowrap().cursor_pointer();
        Some(match self.lines.get(i)? {
            Line::Tag(tag, n) => {
                let open = !self.folded.contains(tag);
                let (name, key) = (if tag.is_empty() { tr("Without a tag").to_string() } else { tag.clone() }, tag.clone());
                row(format!("api-tag-{i}").into())
                    .px(px(8.))
                    .gap(px(5.))
                    .hover(|s| s.bg(Theme::hover_row()))
                    .child(crate::icons::ui_icon(if open { "chevron-down" } else { "chevron-right" }, 12., Theme::text_muted()))
                    .child(div().min_w_0().truncate().font_weight(gpui::FontWeight::SEMIBOLD).child(name))
                    .child(div().flex_shrink_0().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(n.to_string()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.folded.remove(&key) {
                            this.folded.insert(key.clone());
                        }
                        this.make_lines(cx);
                    }))
                    .into_any_element()
            }
            Line::Operation(ix) => {
                let (ix, o) = (*ix, self.schema.as_ref()?.operations().get(*ix)?.clone());
                let on = self.form.as_ref().is_some_and(|f| f.ix == ix);
                let tip = if o.summary.is_empty() { o.path.clone() } else { format!("{}\n{}", o.path, o.summary) };
                row(format!("api-op-{i}").into())
                    .pl(px(12.))
                    .pr(px(6.))
                    .when(on, |d| d.bg(Theme::selection_row()))
                    .when(!on, |d| d.hover(|s| s.bg(Theme::hover_row())))
                    .child(method_badge(&o.method))
                    .child(div().min_w_0().truncate().font_family(mono_font()).text_size(ui_px(12.)).when(o.deprecated, |d| d.line_through().text_color(Theme::text_dim())).child(o.path))
                    .tooltip(move |_, cx| cx.new(|_| Tip(tip.clone().into())).into())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        window.focus(&this.focus);
                        this.open(ix, cx);
                    }))
                    .into_any_element()
            }
        })
    }

    fn render_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let env = match &self.env {
            Some(e) => e.clone(),
            None => tr("No environment").into(),
        };
        let focused = self.server.read(cx).focus_handle(cx).is_focused(window);
        let ready = self.schema.is_some();
        div()
            .flex_none()
            .h(ui_px(36.))
            .pl(px(10.))
            .pr(px(18.))
            .flex()
            .items_center()
            .gap(px(8.))
            .border_b_1()
            .border_color(Theme::divider())
            .child(div().flex_shrink_0().max_w(ui_px(220.)).truncate().font_weight(gpui::FontWeight::SEMIBOLD).child(self.title()))
            .child(div().flex_1().min_w_0().truncate().text_size(ui_px(12.)).text_color(Theme::text_dim()).child(self.from.clone()))
            .when(ready, |d| {
                d.child(ui_kit::editor_field(&self.server, tr("Server address"), focused, typed(&self.server, cx).is_empty(), ui_kit::COMPACT_H, cx).w(ui_px(210.))).child(
                    ui_kit::chip("api-env", env, false, false).h(ui_px(ui_kit::COMPACT_H)).flex_shrink_0().gap(px(5.)).child(crate::icons::ui_icon("chevron-down", 11., Theme::text_muted())).on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|_, e: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            cx.emit(ApiEvent::EnvMenu(e.position));
                        }),
                    ),
                )
                .child(header_icon("api-client", "file-text", tr("Generate a TypeScript client…")).on_click(cx.listener(|_, _, _, cx| cx.emit(ApiEvent::Client))))
            })
            .child(header_icon("api-reload", "rotate-cw", tr("Read the schema again")).on_click(cx.listener(|this, _, _, cx| this.load(cx))))
            .children(self.editor.is_some().then(|| self.page_buttons(cx)))
    }

    fn page_buttons(&self, cx: &mut Context<Self>) -> Div {
        ui_kit::view_buttons()
            .child(ui_kit::view_button("api-text", "align-justify", tr("Text"), !self.page).on_click(cx.listener(|this, _, window, cx| this.show_page(false, window, cx))))
            .child(ui_kit::view_button("api-page", "tw-api-docs", tr("API Page"), self.page).on_click(cx.listener(|this, _, window, cx| this.show_page(true, window, cx))))
    }

    fn render_notes(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let strip = |text: String, bg| div().flex_none().flex().items_center().gap(px(10.)).px(px(10.)).py(px(5.)).bg(bg).child(div().flex_1().min_w_0().child(text));
        let mut out = Vec::new();
        if let Some(e) = self.error.as_ref().filter(|_| self.schema.is_some()) {
            out.push(strip(e.clone(), Theme::warning_bg()).into_any_element());
        }
        if let Some(c) = &self.old_client {
            let button = ui_kit::button("api-update-client", tr("Update…"), true, false).on_click(cx.listener(|_, _, _, cx| cx.emit(ApiEvent::Client)));
            out.push(strip(trf("The API has changed since {file} was made", &[("file", c)]), Theme::warning_bg()).child(button).into_any_element());
        }
        out
    }

    fn render_list(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.filter.read(cx).focus_handle(cx).is_focused(window);
        let list = uniform_list("api-operations", self.lines.len(), cx.processor(|this, range: std::ops::Range<usize>, _, cx| range.filter_map(|i| this.line(i, cx)).collect()));
        div()
            .w(gpui::relative(0.32))
            .max_w(ui_px(340.))
            .flex_shrink_0()
            .h_full()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(Theme::divider())
            .child(div().flex_none().p(px(6.)).child(ui_kit::editor_field(&self.filter, tr("Filter by path, method or tag"), focused, false, ui_kit::COMPACT_H, cx)))
            .when(self.lines.is_empty(), |d| d.child(div().px(px(10.)).text_color(Theme::text_dim()).child(tr("Nothing found"))))
            .child(list.track_scroll(self.list.clone()).flex_1())
    }

    fn render_operation(&self, f: &Form, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(o) = self.schema.as_ref().and_then(|s| s.operations().get(f.ix)) else { return div().into_any_element() };
        let d = &f.details;
        let weak = cx.entity().downgrade();
        let on_link: OnLink = Rc::new(move |url, cx| {
            let url = url.to_string();
            let _ = weak.update(cx, |_, cx| cx.emit(ApiEvent::OpenLink(url)));
        });
        let head = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(method_badge(&o.method))
            .child(div().flex_1().min_w_0().font_family(mono_font()).text_size(ui_px(14.)).child(o.path.clone()))
            .when(o.deprecated, |x| x.child(div().flex_none().text_color(Theme::warning()).child(tr("Deprecated"))));
        let missing = self.missing(cx);
        let ready = self.sending.is_none() && missing.is_empty() && !typed(&self.server, cx).is_empty();
        let hint = match missing.as_slice() {
            [] => String::new(),
            names => trf("Fill in {names}", &[("names", &names.join(", "))]),
        };
        let actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(ui_kit::button("api-send", tr("Send Request"), ready, true).when(ready, |b| b.on_click(cx.listener(|this, _, _, cx| this.send(cx)))))
            .child(ui_kit::button("api-copy", tr("Copy as .http"), true, false).on_click(cx.listener(|this, _, _, cx| {
                if let Some(t) = this.text(cx) {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(t));
                    cx.emit(ApiEvent::Status(tr("Copied the request").into()));
                }
            })))
            .child(ui_kit::button("api-add", tr("Add to requests.http"), true, false).on_click(cx.listener(|this, _, _, cx| {
                if let Some(t) = this.text(cx) {
                    cx.emit(ApiEvent::Add(t));
                }
            })))
            .child(div().text_color(Theme::text_muted()).child(hint));
        let mut page = div().flex().flex_col().gap(px(10.)).px(px(16.)).py(px(12.)).child(head);
        if !o.summary.is_empty() {
            page = page.child(div().text_size(ui_px(15.)).font_weight(gpui::FontWeight::SEMIBOLD).child(o.summary.clone()));
        }
        page = page.children(f.description.as_ref().map(|p| p.render(on_link)));
        if !d.access.is_empty() {
            page = page.child(section(tr("Authorization")));
            for (a, (name, e)) in d.access.iter().zip(self.secrets_of(f)) {
                let focused = e.read(cx).focus_handle(cx).is_focused(window);
                page = page.child(
                    form_row(a.what.clone(), String::new(), false)
                        .child(ui_kit::editor_field(&e, tr("From the environment"), focused, false, ui_kit::COMPACT_H, cx).flex_1().min_w(ui_px(120.)))
                        .child(div().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(format!("{{{{{name}}}}}"))),
                );
            }
        }
        if !d.params.is_empty() {
            page = page.child(section(tr("Parameters")));
            page = page.children(d.params.iter().zip(&f.params).enumerate().map(|(i, (p, e))| self.render_param(i, p, e, window, cx)));
        }
        if let (Some(b), Some(e)) = (d.bodies.get(f.media), &f.body) {
            let medias = d.bodies.iter().enumerate().map(|(i, b)| {
                ui_kit::chip(("api-media", i), b.media.clone(), i == f.media, false).h(ui_px(22.)).text_size(ui_px(11.5)).on_click(cx.listener(move |this, _, _, cx| {
                    if this.form.as_ref().is_some_and(|f| f.media != i) {
                        this.set_media(i, cx);
                    }
                }))
            });
            let medias: Vec<_> = medias.collect();
            let focused = e.read(cx).focus_handle(cx).is_focused(window);
            let lines = e.read(cx).buffer.len_lines().clamp(3, 14) as f32;
            let title = if d.body_required { tr("Request body") } else { tr("Request body (optional)") };
            page = page
                .child(section(title))
                .child(div().flex().flex_wrap().gap(px(6.)).children(medias))
                .child(ui_kit::text_area(e, "", focused, cx).h(px(lines * crate::editor::line_height() + 10.)).font_family(mono_font()))
                .child(self.render_tree(0, b, f, cx));
        }
        page = page.child(actions);
        if !self.without.is_empty() {
            let t = trf("Sent without authorization: {names} is not set in the environment or above", &[("names", &self.without.join(", "))]);
            page = page.child(div().text_color(Theme::warning()).child(t));
        }
        if !d.answers.is_empty() {
            page = page.child(section(tr("Answers")));
        }
        let mut tree = 1;
        for a in &d.answers {
            let color = crate::http_view::status_color(a.status.chars().next().and_then(|c| c.to_digit(10)).map(|n| n as u16 * 100));
            page = page.child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(div().flex_shrink_0().w(ui_px(52.)).font_family(mono_font()).font_weight(gpui::FontWeight::SEMIBOLD).text_color(if a.status == "default" { Theme::text_muted() } else { color }).child(a.status.clone()))
                    .child(div().flex_1().min_w_0().child(a.description.clone())),
            );
            for c in &a.contents {
                page = page.child(div().pl(ui_px(62.)).flex().flex_col().gap(px(4.)).child(div().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(c.media.clone())).child(self.render_tree(tree, c, f, cx)));
                tree += 1;
            }
        }
        page.into_any_element()
    }

    fn render_param(&self, i: usize, p: &Param, e: &Entity<Editor>, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let focused = e.read(cx).focus_handle(cx).is_focused(window);
        let value = typed(e, cx);
        let few = (1..=MAX_CHOICES).contains(&p.choices.len());
        let input = if few {
            let chips = p.choices.iter().enumerate().map(|(n, c)| {
                let (on, c, e, required) = (value == *c, c.clone(), e.clone(), p.required);
                ui_kit::chip(SharedString::from(format!("api-choice-{i}-{n}")), c.clone(), on, false)
                    .h(ui_px(22.))
                    .px(px(8.))
                    .text_size(ui_px(12.))
                    // The chosen one again: leave the parameter out.
                    .on_click(cx.listener(move |_, _, _, cx| set_text(&e, if on && !required { "" } else { &c }, cx)))
            });
            div().flex().flex_wrap().gap(px(5.)).children(chips)
        } else {
            let bad = p.required && value.is_empty();
            ui_kit::editor_field(e, "", focused, bad, ui_kit::COMPACT_H, cx).flex_1().min_w(ui_px(120.)).when(value.is_empty() && !focused && !p.sample.is_empty(), |d| {
                d.child(div().absolute().left(px(8.)).max_w(gpui::relative(0.95)).truncate().text_color(Theme::text_dim()).child(p.sample.clone()))
            })
        };
        let place = match p.place.as_str() {
            "path" => tr("path"),
            "query" => tr("query"),
            "header" => tr("header"),
            _ => tr("cookie"),
        };
        let mut facts = vec![place.to_string(), p.ty.clone()];
        facts.extend(p.facts.iter().cloned());
        if p.choices.len() > MAX_CHOICES {
            facts.push(trf("one of {values}", &[("values", &p.choices.join(", "))]));
        }
        let note = facts.join(" · ");
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(form_row(p.name.clone(), String::new(), p.required).child(input))
            .child(div().pl(ui_px(170.)).text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(note))
            .when(!p.description.trim().is_empty(), |d| d.child(div().pl(ui_px(170.)).text_size(ui_px(12.)).text_color(Theme::text_muted()).child(p.description.trim().to_string())))
            .into_any_element()
    }

    /// A schema as a tree, or its example.
    fn render_tree(&self, key: usize, c: &Content, f: &Form, cx: &mut Context<Self>) -> AnyElement {
        let example = f.examples.contains(&key);
        let switch = |id: &'static str, label: &'static str, on: bool, cx: &mut Context<Self>| {
            div()
                .id((id, key))
                .cursor_pointer()
                .text_size(ui_px(12.))
                .text_color(if on { Theme::text() } else { Theme::text_muted() })
                .when(on, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                .hover(|s| s.text_color(Theme::text()))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(f) = &mut this.form {
                        if !f.examples.remove(&key) {
                            f.examples.insert(key);
                        }
                    }
                    cx.notify();
                }))
        };
        // The body's example is what its field starts with.
        let both = key > 0 && !c.rows.is_empty() && !c.example.is_empty();
        let bar = both.then(|| div().flex().gap(px(12.)).child(switch("api-schema", tr("Schema"), !example, cx)).child(switch("api-example", tr("Example"), example, cx)));
        let content = if example && both || c.rows.is_empty() && key > 0 && !c.example.is_empty() {
            div().id(("api-example-text", key)).max_h(ui_px(260.)).overflow_y_scroll().font_family(mono_font()).text_size(ui_px(12.)).child(c.example.clone()).into_any_element()
        } else {
            let rows = shown_rows(&c.rows, |i| f.turned.contains(&(key, i)));
            let more = rows.len().saturating_sub(MAX_ROWS);
            div()
                .flex()
                .flex_col()
                .children(rows.into_iter().take(MAX_ROWS).map(|(i, open)| tree_row(key, i, &c.rows[i], open, cx)))
                .when(more > 0, |d| d.child(div().text_color(Theme::text_dim()).child(trf("{n} more: fold a field to see what is below it", &[("n", &more.to_string())]))))
                .into_any_element()
        };
        div().flex().flex_col().gap(px(5.)).p(px(8.)).rounded(px(ui_kit::RADIUS)).border_1().border_color(Theme::divider()).children(bar).child(content).into_any_element()
    }

    fn render_page(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let body = match (&self.schema, &self.error) {
            (None, Some(e)) => div()
                .p(px(20.))
                .flex()
                .flex_col()
                .items_start()
                .gap(px(10.))
                .child(div().text_color(Theme::error()).child(e.clone()))
                .child(ui_kit::button("api-retry", tr("Try Again"), true, true).on_click(cx.listener(|this, _, _, cx| this.load(cx))))
                .into_any_element(),
            (None, None) => ui_kit::empty_state("loader-circle", tr("Reading the schema…")).into_any_element(),
            (Some(s), _) if s.operations().is_empty() => ui_kit::empty_state("tw-api-docs", tr("The schema has no operations")).into_any_element(),
            (Some(s), _) => {
                let right = match &self.form {
                    Some(f) => div().id("api-operation").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.scroll).child(self.render_operation(f, window, cx)).into_any_element(),
                    None => div()
                        .p(px(20.))
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .text_color(Theme::text_muted())
                        .child(tr("Select an operation to read about it and to try it"))
                        .children(s.notes.iter().take(20).map(|n| div().text_color(Theme::warning()).child(n.clone())))
                        .into_any_element(),
                };
                let answer = self.answer.clone().map(|a| div().flex_shrink_0().h(gpui::relative(0.42)).border_t_1().border_color(Theme::divider()).child(a));
                div()
                    .size_full()
                    .flex()
                    .child(self.render_list(window, cx))
                    .child(div().flex_1().min_w_0().h_full().flex().flex_col().child(right).children(answer))
                    .into_any_element()
            }
        };
        div()
            .id("api-page-view")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(Theme::editor_bg())
            .font_family(ui_font())
            .text_size(ui_px(13.))
            .text_color(Theme::text())
            .child(self.render_bar(window, cx))
            .children(self.render_notes(cx))
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }

    #[cfg(feature = "smoke")]
    pub fn smoke_state(&self, cx: &App) -> String {
        let answer = self.answer.as_ref().map(|a| a.read(cx)).map(|a| if a.is_running() { "running".to_string() } else { format!("{} {}", a.summary(), a.body_text(cx).unwrap_or_default()) });
        let tags: Vec<String> = self.lines.iter().filter_map(|l| if let Line::Tag(t, n) = l { Some(format!("{t} {n}")) } else { None }).collect();
        format!("{} | {} | without {} | answer {} | error {}", self.title(), tags.join(", "), self.without.join(","), answer.unwrap_or_default(), self.error.clone().unwrap_or_default())
    }

    #[cfg(feature = "smoke")]
    pub fn smoke_fill(&mut self, name: &str, value: &str, cx: &mut Context<Self>) {
        let Some(f) = &self.form else { return };
        let at = f.details.params.iter().position(|p| p.name == name).map(|i| f.params[i].clone());
        let e = at.or_else(|| self.secrets.get(name).cloned()).or_else(|| f.body.clone().filter(|_| name == "body"));
        if let Some(e) = e {
            set_text(&e, value, cx);
        }
    }

    #[cfg(feature = "smoke")]
    pub fn smoke_operation(&self, method: &str, path: &str) -> Option<usize> {
        self.schema.as_ref()?.operations().iter().position(|o| o.method == method && o.path == path)
    }
}

/// Makes the request and sends it. Without a value for each of its secrets it goes without
/// authorization; their names come back with the answer.
#[allow(clippy::too_many_arguments)]
fn exchange(schema: &Schema, ix: usize, base: &str, mut fill: Fill, typed: Vec<(String, String)>, env: Option<String>, dir: &Path, id: u64, cancel: &Cancel) -> (Saved, Vec<String>) {
    let envs = Envs::load(dir);
    let failed = |error: String| Saved { id, error: Some(error), ..Default::default() };
    let known = |n: &str| typed.iter().any(|(k, _)| k == n) || envs.get(env.as_deref(), n).is_some();
    let Some((mut text, secrets)) = schema.request_with(ix, base, &fill) else { return (failed(tr("The operation is not in the schema any more").into()), Vec::new()) };
    let without: Vec<String> = secrets.into_iter().filter(|s| !known(s)).collect();
    if !without.is_empty() {
        fill.authorize = false;
        text = schema.request_with(ix, base, &fill).map(|(t, _)| t).unwrap_or(text);
    }
    let mut file = http_client::parse(&text);
    if file.requests.is_empty() {
        return (failed(tr("The request could not be made").into()), without);
    }
    file.vars.extend(typed.into_iter().map(|(name, value)| http_client::FileVar { name, value, line: 0 }));
    let ready = http_client::prepare(&file, 0, &envs, env.as_deref(), dir);
    (Saved::exchange(id, &file.requests[0], ready, |_| Ok(()), cancel), without)
}

fn method_badge(method: &str) -> Div {
    div().flex_shrink_0().w(ui_px(54.)).font_family(mono_font()).text_size(ui_px(11.5)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(method_color(method)).child(method.to_string())
}

fn header_icon(id: &'static str, icon: &'static str, tip: &'static str) -> gpui::Stateful<Div> {
    ui_kit::header_action(id).tooltip(move |_, cx| cx.new(|_| Tip(tip.into())).into()).child(crate::icons::ui_icon(icon, 14., Theme::text_muted()))
}

fn section(title: &'static str) -> Div {
    div().pt(px(6.)).text_size(ui_px(12.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(Theme::text_muted()).child(title)
}

/// A labelled row of the form; the caller adds the input.
fn form_row(label: String, note: String, required: bool) -> Div {
    div().flex().items_center().gap(px(10.)).child(
        div()
            .flex_shrink_0()
            .w(ui_px(160.))
            .flex()
            .gap(px(4.))
            .child(div().min_w_0().truncate().font_family(mono_font()).text_size(ui_px(12.5)).child(label))
            .when(required, |d| d.child(div().text_color(Theme::error()).child("*")))
            .when(!note.is_empty(), |d| d.child(div().text_color(Theme::text_dim()).child(note))),
    )
}

fn tree_row(key: usize, i: usize, r: &Row, open: bool, cx: &mut Context<ApiView>) -> AnyElement {
    let mark = match (r.open, open) {
        (false, _) => None,
        (true, true) => Some("chevron-down"),
        (true, false) => Some("chevron-right"),
    };
    let facts = r.facts.join(" · ");
    div()
        .id(SharedString::from(format!("api-row-{key}-{i}")))
        .pl(ui_px(16. * r.depth.min(20) as f32))
        .py(px(1.))
        .flex()
        .items_start()
        .gap(px(6.))
        .child(div().flex_shrink_0().w(ui_px(12.)).h(ui_px(18.)).flex().items_center().children(mark.map(|m| crate::icons::ui_icon(m, 11., Theme::text_muted()))))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_wrap()
                .gap_x(px(8.))
                .when(!r.name.is_empty(), |d| {
                    d.child(div().font_family(mono_font()).text_size(ui_px(12.5)).flex().child(r.name.clone()).when(r.required, |d| d.child(div().text_color(Theme::error()).child("*"))))
                })
                .child(div().text_color(Theme::syntax(syntax::Highlight::Type)).child(r.ty.clone()))
                .when(!facts.is_empty(), |d| d.child(div().text_size(ui_px(12.)).text_color(Theme::text_dim()).child(facts)))
                .when(!r.note.is_empty(), |d| d.child(div().text_size(ui_px(12.)).text_color(Theme::text_muted()).child(r.note.clone()))),
        )
        .when(r.open, |d| {
            d.cursor_pointer().hover(|s| s.bg(Theme::hover_row())).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(f) = &mut this.form {
                    if !f.turned.remove(&(key, i)) {
                        f.turned.insert((key, i));
                    }
                }
                cx.notify();
            }))
        })
        .into_any_element()
}

impl Focusable for ApiView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for ApiView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.page {
            return self.render_page(window, cx);
        }
        div().relative().size_full().children(self.editor()).child(self.page_buttons(cx).absolute().top(px(6.)).right(px(18.))).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(depth: usize, open: bool) -> Row {
        Row { depth, open, ..Default::default() }
    }

    #[test]
    fn two_levels_of_a_tree_are_open() {
        let rows = [row(0, true), row(1, true), row(2, true), row(3, false), row(2, false), row(1, false)];
        let at = |turned: &[usize]| shown_rows(&rows, |i| turned.contains(&i)).into_iter().map(|(i, _)| i).collect::<Vec<_>>();
        assert_eq!(at(&[]), [0, 1, 2, 4, 5]);
        assert_eq!(at(&[2]), [0, 1, 2, 3, 4, 5]);
        assert_eq!(at(&[1]), [0, 1, 5]);
        assert_eq!(at(&[0]), [0]);
    }
}
