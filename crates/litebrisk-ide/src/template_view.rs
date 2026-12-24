//! A Django or Jinja template next to what it gives with sample data. The project's own
//! Python, with its Jinja2 or Django, renders it in a process of its own with a time limit
//! (`template_render.py`); the workspace says whether that may run (`workspace/template_ui.rs`).
//! The result is drawn as text with its structure, like the Markdown preview: no styles, no
//! scripts, no pictures. The browser shows the exact look.

use crate::editor::Editor;
use crate::helper_python::{self, Failure, Python};
use crate::markdown_view::{OnLink, Places, Prepared};
use crate::theme::{ui_font, ui_px, Theme};
use crate::ui_kit::{self, OneLine as _};
use crate::workspace::Tip;
use gpui::prelude::*;
use gpui::{div, list, px, AnyElement, App, Context, Entity, FocusHandle, ListAlignment, ListState, Task, WeakEntity, Window};
use i18n::{tr, trf};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(15);
const DEBOUNCE: Duration = Duration::from_millis(500);
const SCRIPT: &str = include_str!("template_render.py");
/// A page is drawn up to this size; the browser shows all of it.
const MAX_DRAWN: usize = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Text,
    Split,
    Preview,
}

impl Mode {
    pub fn key(self) -> &'static str {
        match self {
            Mode::Text => "text",
            Mode::Split => "split",
            Mode::Preview => "preview",
        }
    }

    pub fn from_key(k: &str) -> Option<Mode> {
        [Mode::Text, Mode::Split, Mode::Preview].into_iter().find(|m| m.key() == k)
    }
}

pub enum TemplateEvent {
    ModeChanged(Mode),
    /// Python is needed ([`TemplateView::render_with`]); asked for by the user if `true`.
    NeedPython(bool),
    /// The user changed the sample data; None: it is made from the template again.
    Data(Option<String>),
    /// Show this line (from 1) of a template.
    Open(PathBuf, usize),
    OpenLink(String),
    Browser(Arc<str>),
    /// Open the page of the running site, and load it again on every save.
    Live,
}

impl gpui::EventEmitter<TemplateEvent> for TemplateView {}

fn extension(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

fn is_jinja_name(p: &Path) -> bool {
    matches!(extension(p).as_str(), "j2" | "jinja" | "jinja2")
}

/// The folder of templates a file is in.
fn templates_folder(path: &Path) -> Option<&Path> {
    path.ancestors().skip(1).find(|a| a.file_name().is_some_and(|n| n == "templates" || n == "jinja2"))
}

/// Whether the file is a template, by its name and place or by what is in it.
pub fn is_template(path: &Path, text: &str) -> bool {
    if is_jinja_name(path) {
        return true;
    }
    let mut end = text.len().min(64 * 1024);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    match extension(path).as_str() {
        "html" | "htm" => templates_folder(path).is_some() || text[..end].contains("{%"),
        "txt" | "xml" => templates_folder(path).is_some() && (text[..end].contains("{%") || text[..end].contains("{{")),
        _ => false,
    }
}

/// Where the render went wrong.
struct Fault {
    text: String,
    place: Option<(PathBuf, usize)>,
}

#[derive(Default)]
struct Rendered {
    html: Arc<str>,
    cut: bool,
    missing: Vec<String>,
    notes: Vec<String>,
    /// The template and the line (from 1) of each place of the page; the first is none.
    places: Vec<(PathBuf, usize)>,
    /// The places of the template itself by their line, with the block each is in.
    own: BTreeMap<usize, Vec<(usize, usize)>>,
}

/// All that a render needs, taken on the UI thread.
struct Job {
    python: Python,
    root: PathBuf,
    path: PathBuf,
    text: String,
    data: String,
}

pub struct TemplateView {
    editor: WeakEntity<Editor>,
    path: PathBuf,
    mode: Mode,
    data: Entity<Editor>,
    data_open: bool,
    /// The sample was made from the template, not by the user, with this text.
    made: Option<String>,
    shown: Option<(Rendered, Rc<Prepared>)>,
    fault: Option<Fault>,
    /// The versions of the template and of the data that were rendered last.
    done: Option<(u64, u64)>,
    waiting: Option<Task<()>>,
    work: Option<Task<()>>,
    cancel: Arc<AtomicBool>,
    /// The places shown as chosen: those of the caret's line.
    lit: Rc<Vec<usize>>,
    list: ListState,
    bar: crate::scrollbar::BarState,
    focus: FocusHandle,
    _subs: [gpui::Subscription; 2],
}

impl Drop for TemplateView {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// The project's folders of templates, the file's own first.
fn folders(root: &Path, path: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = templates_folder(path).or(path.parent()).map(Path::to_path_buf).into_iter().collect();
    let mut level = vec![root.to_path_buf()];
    for _ in 0..5 {
        let mut next = Vec::new();
        for dir in level {
            for e in std::fs::read_dir(&dir).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())) {
                let (name, p) = (e.file_name().to_string_lossy().into_owned(), e.path());
                if name == "templates" || name == "jinja2" {
                    if !out.contains(&p) && out.len() < 200 {
                        out.push(p);
                    }
                } else if !name.starts_with('.') && !["node_modules", "__pycache__", "site-packages", "target", "dist", "build"].contains(&name.as_str()) && !p.join("pyvenv.cfg").exists() {
                    next.push(p);
                }
            }
        }
        next.truncate(2000);
        level = next;
    }
    out
}

/// Renders in the background. Err: what to tell, and where.
fn render(mut job: Job, cancel: &AtomicBool) -> Result<(Rendered, markdown::Document), Fault> {
    let plain = |text: String| Fault { text, place: None };
    let data: Value = serde_json::from_str(if job.data.trim().is_empty() { "{}" } else { &job.data }).map_err(|e| plain(trf("Sample data: {error}", &[("error", &e.to_string())])))?;
    if !data.is_object() {
        return Err(plain(tr("Sample data: an object is needed, { \"name\": value }").into()));
    }
    let manage = if is_jinja_name(&job.path) || templates_folder(&job.path).is_some_and(|f| f.ends_with("jinja2")) { None } else { run::django::find_manage(&job.root) };
    let engine = if manage.is_some() { "django" } else { "jinja" };
    let settings = manage.and_then(|(m, settings)| {
        job.python.cwd = m.parent().map(Path::to_path_buf).unwrap_or(job.python.cwd.clone());
        settings
    });
    let name = match templates_folder(&job.path).and_then(|f| job.path.strip_prefix(f).ok()) {
        Some(rel) => rel.to_string_lossy().replace('\\', "/"),
        None => job.path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
    };
    let input = json!({
        "engine": engine, "path": job.path, "text": job.text, "name": name, "folders": folders(&job.root, &job.path), "settings": settings, "data": data,
    });
    let out = helper_python::run(&job.python, SCRIPT, &input, false, LIMIT, cancel).map_err(|e| {
        plain(match e {
            Failure::TimedOut => trf("The template was not rendered in {n} seconds", &[("n", &LIMIT.as_secs().to_string())]),
            Failure::Cancelled => String::new(),
            Failure::Failed(e) => e,
        })
    })?;
    let v: Value = serde_json::from_slice(&out).map_err(|e| plain(e.to_string()))?;
    if v.get("no_engine").is_some() {
        let package = if engine == "django" { "Django" } else { "Jinja2" };
        return Err(plain(trf("The project's Python has no {package}: install it to see the preview", &[("package", package)])));
    }
    if let Some(e) = v.get("error").and_then(Value::as_str) {
        let place = v.get("line").and_then(Value::as_u64).map(|l| (v.get("file").and_then(Value::as_str).map_or(job.path.clone(), PathBuf::from), l as usize));
        return Err(Fault { text: e.to_string(), place });
    }
    let strings = |key: &str| -> Vec<String> { v.get(key).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect() };
    let marked = v.get("html").and_then(Value::as_str).unwrap_or_default();
    let (doc, at, cut) = document(&job.path, marked);
    let files: Vec<PathBuf> = strings("files").into_iter().map(PathBuf::from).collect();
    let places: Vec<(PathBuf, usize)> = at.into_iter().map(|(f, line)| (files.get(f).cloned().unwrap_or_default(), line)).collect();
    let mut own: BTreeMap<usize, Vec<(usize, usize)>> = BTreeMap::new();
    for (place, block) in places_drawn(&doc) {
        if let Some((_, line)) = places.get(place).filter(|(p, _)| *p == job.path) {
            own.entry(*line).or_default().push((place, block));
        }
    }
    let html = markdown::html::without_marks(marked).into();
    Ok((Rendered { html, cut, missing: strings("missing"), notes: strings("notes"), places, own }, doc))
}

/// The place each text of the page has, with its block.
fn places_drawn(doc: &markdown::Document) -> Vec<(usize, usize)> {
    use markdown::{BlockKind, Piece, Rich, Style};
    let mut out = Vec::new();
    for (ix, b) in doc.blocks.iter().enumerate() {
        let mut stack = vec![b];
        while let Some(b) = stack.pop() {
            let mut rich = |r: &Rich| out.extend(r.spans.iter().filter_map(|(_, s)| if let Style::Place(p) = s { Some((*p, ix)) } else { None }));
            match &b.kind {
                BlockKind::Heading { text, .. } => rich(text),
                BlockKind::Paragraph(p) => p.iter().for_each(|p| if let Piece::Text(r) = p { rich(r) }),
                BlockKind::Table { head, rows, .. } => head.iter().chain(rows.iter().flatten()).for_each(rich),
                BlockKind::Quote(bs) => stack.extend(bs),
                BlockKind::List { items, .. } => stack.extend(items.iter().flat_map(|i| &i.blocks)),
                BlockKind::Code { .. } if b.line > 0 => out.push((b.line, ix)),
                BlockKind::Code { .. } | BlockKind::Rule => {}
            }
        }
    }
    out
}

/// The page to draw, and the file and line of each place in it: HTML by its structure, any
/// other text as it is.
fn document(path: &Path, html: &str) -> (markdown::Document, Vec<(usize, usize)>, bool) {
    let mut end = html.len().min(MAX_DRAWN);
    while !html.is_char_boundary(end) {
        end -= 1;
    }
    let named = if is_jinja_name(path) { path.with_extension("") } else { path.to_path_buf() };
    let kind = extension(&named);
    let shown = &html[..end];
    let (doc, places) = match kind.as_str() {
        "" | "html" | "htm" => markdown::html::parse_marked(shown),
        _ => {
            let code = markdown::BlockKind::Code { lang: kind, text: shown.to_string() };
            (markdown::Document::new(vec![markdown::Block { line: 0, kind: code }]), Vec::new())
        }
    };
    (doc, places, end < html.len())
}

/// A note of the script in words.
fn note_text(n: &str) -> String {
    let (kind, rest) = n.split_once(':').unwrap_or((n, ""));
    match kind {
        "filter" => trf("The filter {name} is the application's: its values are shown unchanged", &[("name", rest)]),
        "test" => trf("The test {name} is the application's: it is taken as false", &[("name", rest)]),
        "url" => tr("Some addresses are not known here: # is in their place").into(),
        "setup" => trf("Django could not load the project, so its own tags are not known: {error}", &[("error", rest.trim())]),
        _ => n.to_string(),
    }
}

impl TemplateView {
    pub fn new(editor: &Entity<Editor>, path: PathBuf, mode: Mode, data: Option<String>, cx: &mut Context<Self>) -> Self {
        let made = data.is_none().then(|| crate::template_sample::sample(&editor.read(cx).text_string()));
        let text = data.or(made.clone()).unwrap_or_default();
        let data = cx.new(|cx| Editor::scratch(&text, cx));
        let subs = [cx.observe(editor, |this: &mut Self, _, cx| {
            this.changed(cx);
            this.follow_caret(cx);
        }), cx.observe(&data, |this: &mut Self, _, cx| this.changed(cx))];
        let mut v = TemplateView {
            editor: editor.downgrade(),
            path,
            mode,
            data,
            data_open: true,
            made,
            shown: None,
            fault: None,
            done: None,
            waiting: None,
            work: None,
            cancel: Arc::default(),
            lit: Rc::default(),
            list: ListState::new(0, ListAlignment::Top, px(600.)),
            bar: Default::default(),
            focus: cx.focus_handle(),
            _subs: subs,
        };
        v.schedule(false, cx);
        v
    }

    pub fn editor(&self) -> Option<Entity<Editor>> {
        self.editor.upgrade()
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// The editor of the sample data, when it is on screen.
    pub fn data_field(&self) -> Option<Entity<Editor>> {
        (self.mode != Mode::Text && self.data_open).then(|| self.data.clone())
    }

    pub fn set_mode(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        if mode == Mode::Preview {
            window.focus(&self.focus);
        } else if let Some(ed) = self.editor() {
            window.focus(&gpui::Focusable::focus_handle(ed.read(cx), cx));
        }
        cx.emit(TemplateEvent::ModeChanged(mode));
        self.schedule(false, cx);
        cx.notify();
    }

    fn versions(&self, cx: &App) -> Option<(u64, u64)> {
        Some((self.editor()?.read(cx).buffer.version(), self.data.read(cx).buffer.version()))
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        // The editors tell of every move of the caret, too.
        if self.mode != Mode::Text && self.versions(cx) != self.done {
            self.schedule(true, cx);
        }
    }

    fn schedule(&mut self, pause: bool, cx: &mut Context<Self>) {
        let now = self.versions(cx);
        if self.mode == Mode::Text || now == self.done {
            return;
        }
        self.done = now;
        self.waiting = Some(cx.spawn(async move |this, cx| {
            if pause {
                cx.background_executor().timer(DEBOUNCE).await;
            }
            let _ = this.update(cx, |v, cx| {
                v.waiting = None;
                let data = v.data.read(cx).text_string();
                if v.made.as_ref() != Some(&data) {
                    v.made = None;
                    cx.emit(TemplateEvent::Data(Some(data)));
                }
                cx.emit(TemplateEvent::NeedPython(false));
            });
        }));
    }

    /// Renders with this Python, or says why there is none.
    pub fn render_with(&mut self, python: Result<Python, String>, root: PathBuf, cx: &mut Context<Self>) {
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::default();
        let Some(ed) = self.editor() else { return };
        let python = match python {
            Ok(p) => p,
            Err(text) => {
                (self.shown, self.fault, self.work) = (None, Some(Fault { text, place: None }), None);
                return cx.notify();
            }
        };
        let cancel = self.cancel.clone();
        let job = Job { python, root, path: self.path.clone(), text: ed.read(cx).text_string(), data: self.data.read(cx).text_string() };
        let job = cx.background_executor().spawn(async move { render(job, &cancel) });
        self.work = Some(cx.spawn(async move |this, cx| {
            let made = job.await;
            let _ = this.update(cx, |v, cx| {
                v.work = None;
                match made {
                    Ok((r, doc)) => {
                        let page = Prepared::from_document(doc, Default::default());
                        let (top, old) = (v.list.logical_scroll_top(), v.list.item_count());
                        v.list.splice(0..old, page.blocks().len());
                        if top.item_ix < page.blocks().len() {
                            v.list.scroll_to(top);
                        }
                        v.shown = Some((r, Rc::new(page)));
                        v.fault = None;
                        v.lit = v.at_caret(cx).map(|(places, _)| places).unwrap_or_default().into();
                    }
                    // What was rendered before stays in view under the error.
                    Err(f) => v.fault = Some(f),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The places written on the caret's line, or on the last line above it that has some, and
    /// the block of the first.
    fn at_caret(&self, cx: &App) -> Option<(Vec<usize>, usize)> {
        let line = self.editor()?.read(cx).caret_line_col().0 + 1;
        let (_, all) = self.shown.as_ref()?.0.own.range(..=line).next_back()?;
        Some((all.iter().map(|(p, _)| *p).collect(), all.iter().map(|(_, b)| *b).min()?))
    }

    /// Shows in the page what is written at the caret.
    fn follow_caret(&mut self, cx: &mut Context<Self>) {
        if self.mode != Mode::Split {
            return;
        }
        let Some((places, block)) = self.at_caret(cx).filter(|(p, _)| *p != *self.lit) else { return };
        self.lit = places.into();
        self.list.scroll_to_reveal_item(block);
        cx.notify();
    }

    /// A click on the page: the line its text is written on; with Ctrl the link there.
    fn clicked(&mut self, place: usize, link: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(url) = link.filter(|_| window.modifiers().secondary()) {
            return cx.emit(TemplateEvent::OpenLink(url));
        }
        let Some((path, line)) = self.shown.as_ref().and_then(|(r, _)| r.places.get(place)).filter(|(_, l)| *l > 0).cloned() else { return };
        if path == self.path && self.mode == Mode::Preview {
            self.set_mode(Mode::Split, window, cx);
        }
        cx.emit(TemplateEvent::Open(path, line));
    }

    fn make_data(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = self.editor() else { return };
        let text = crate::template_sample::sample(&ed.read(cx).text_string());
        self.made = Some(text.clone());
        self.data.update(cx, |d, cx| {
            let all = 0..d.buffer.len_chars();
            d.buffer.own_undo_step(|b| b.replace_ranges(vec![(all, text)]));
            cx.notify();
        });
        cx.emit(TemplateEvent::Data(None));
    }

    fn mode_buttons(&self, cx: &mut Context<Self>) -> gpui::Div {
        let button = |mode: Mode, icon, tip, cx: &mut Context<Self>| {
            ui_kit::view_button(("template-mode", mode as usize), icon, tip, self.mode == mode).on_click(cx.listener(move |this, _, window, cx| this.set_mode(mode, window, cx)))
        };
        ui_kit::view_buttons()
            .child(button(Mode::Text, "align-justify", tr("Text"), cx))
            .child(button(Mode::Split, "columns-2", tr("Editor and Preview"), cx))
            .child(button(Mode::Preview, "eye", tr("Preview Only"), cx))
    }

    fn render_fault(&self, f: &Fault, cx: &mut Context<Self>) -> AnyElement {
        let place = f.place.clone().map(|(path, line)| {
            let own = path == self.path;
            let label = match own {
                true => trf("Line {line}", &[("line", &line.to_string())]),
                false => format!("{}:{line}", path.file_name().unwrap_or_default().to_string_lossy()),
            };
            div()
                .id("template-fault")
                .flex_shrink_0()
                .text_color(Theme::accent())
                .cursor_pointer()
                .child(label)
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(TemplateEvent::Open(path.clone(), line))))
        });
        div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(10.))
            .py(px(6.))
            .bg(Theme::warning_bg())
            .children(place)
            .child(div().flex_1().min_w_0().child(f.text.clone()))
            .when(f.place.is_none(), |d| d.child(ui_kit::button("template-retry", tr("Try Again"), true, false).on_click(cx.listener(|_, _, _, cx| cx.emit(TemplateEvent::NeedPython(true))))))
            .into_any_element()
    }

    fn render_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let note = |t: &'static str| div().flex_1().p(px(20.)).text_color(Theme::text_muted()).child(t).into_any_element();
        let Some(p) = self.shown.as_ref().map(|(_, page)| page.clone()) else {
            return note(if self.fault.is_some() { "" } else { tr("Rendering…") });
        };
        if p.blocks().is_empty() {
            return note(tr("The template gives no text with this data"));
        }
        let weak = cx.entity().downgrade();
        let on_link: OnLink = Rc::new(move |url, cx| {
            let url = url.to_string();
            let _ = weak.update(cx, |_, cx| cx.emit(TemplateEvent::OpenLink(url)));
        });
        let weak = cx.entity().downgrade();
        let on_click = move |place: usize, link: Option<&str>, window: &mut Window, cx: &mut App| {
            let link = link.map(str::to_string);
            let _ = weak.update(cx, |v, cx| v.clicked(place, link, window, cx));
        };
        let places = Places { lit: self.lit.clone(), on_click: Rc::new(on_click) };
        let body = list(self.list.clone(), move |ix, _, _| {
            div().w_full().px(px(20.)).pb(px(10.)).when(ix == 0, |d| d.pt(px(14.))).children(p.render_placed(ix, on_link.clone(), Some(places.clone()))).into_any_element()
        });
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .text_size(ui_px(14.))
            .line_height(gpui::relative(1.5))
            .child(body.size_full())
            .child(crate::scrollbar::scrollbar(crate::scrollbar::Source::list_state(&self.list), self.bar.clone()))
            .into_any_element()
    }

    /// What the preview lacks: names without data, what is only in the application, and what
    /// is never drawn here.
    fn render_notes(&self) -> impl IntoElement {
        let mut lines: Vec<String> = Vec::new();
        if let Some((s, _)) = &self.shown {
            if !s.missing.is_empty() {
                let more = s.missing.len().saturating_sub(12);
                let mut names = s.missing.iter().take(12).cloned().collect::<Vec<_>>().join(", ");
                if more > 0 {
                    names.push_str(&format!(" +{more}"));
                }
                lines.push(trf("Not in the sample data: {names}", &[("names", &names)]));
            }
            lines.extend(s.notes.iter().take(4).map(|n| note_text(n)));
            if s.cut {
                lines.push(tr("Only the start of the page is drawn").into());
            }
        }
        lines.push(trf("Click a text to open its line in the template; {keys}+Click follows a link.", &[("keys", if cfg!(target_os = "macos") { "Cmd" } else { "Ctrl" })]));
        lines.push(tr("Styles, scripts, pictures and layout are not drawn here; the browser shows them, except the site's own static files.").into());
        div()
            .flex_shrink_0()
            .px(px(10.))
            .py(px(5.))
            .border_t_1()
            .border_color(Theme::divider())
            .text_size(ui_px(11.5))
            .text_color(Theme::text_muted())
            .children(lines.into_iter().map(|l| div().child(l)))
    }

    fn render_side(&self, cx: &mut Context<Self>) -> AnyElement {
        let html = self.shown.as_ref().map(|(s, _)| s.html.clone());
        let ready = html.is_some();
        let busy = self.work.is_some() || self.waiting.is_some();
        let bar = div()
            .h(ui_px(36.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(8.))
            .pl(px(8.))
            .pr(px(18.))
            .border_b_1()
            .border_color(Theme::divider())
            .child(ui_kit::chip("template-data", tr("Sample Data").into(), self.data_open, false).flex_shrink_0().on_click(cx.listener(|this, _, _, cx| {
                this.data_open = !this.data_open;
                cx.notify();
            })))
            .child(ui_kit::button("template-browser", tr("Open in Browser"), ready, false).on_click(cx.listener(move |_, _, _, cx| {
                if let Some(h) = &html {
                    cx.emit(TemplateEvent::Browser(h.clone()));
                }
            })))
            .child(
                ui_kit::header_action("template-live")
                    .tooltip(|_, cx| cx.new(|_| Tip(tr("Reload Browser on Save").into())).into())
                    .child(crate::icons::ui_icon("tw-browser", 14., Theme::text_muted()))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(TemplateEvent::Live))),
            )
            .child(div().flex_1().min_w_0().one_line().text_color(Theme::text_muted()).child(if busy { tr("Rendering…") } else { "" }))
            .child(self.mode_buttons(cx));
        let data = self.data_open.then(|| {
            div()
                .flex_shrink_0()
                .h(gpui::relative(0.34))
                .flex()
                .flex_col()
                .border_t_1()
                .border_color(Theme::divider())
                .child(
                    div()
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .justify_between()
                        .gap(px(12.))
                        .px(px(10.))
                        .py(px(3.))
                        .text_color(Theme::text_muted())
                        .child(div().min_w_0().truncate().child(tr("Sample data (JSON)")))
                        .child(div().id("template-make").flex_shrink_0().cursor_pointer().text_color(Theme::accent()).child(tr("Make from Template")).on_click(cx.listener(|this, _, _, cx| this.make_data(cx)))),
                )
                .child(div().flex_1().min_h_0().font_family(crate::theme::mono_font()).child(self.data.clone()))
        });
        div()
            .id("template-preview")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(Theme::editor_bg())
            .font_family(ui_font())
            .text_size(ui_px(12.5))
            .text_color(Theme::text())
            .child(bar)
            .children(self.fault.as_ref().filter(|f| !f.text.is_empty()).map(|f| self.render_fault(f, cx)))
            .child(self.render_page(cx))
            .child(self.render_notes())
            .children(data)
            .into_any_element()
    }

    /// The rendered page, or the fault with its line, once nothing is under way (smokes).
    #[cfg(feature = "smoke")]
    pub fn outcome(&self) -> Option<Result<String, String>> {
        if self.work.is_some() || self.waiting.is_some() {
            return None;
        }
        match (&self.fault, &self.shown) {
            (Some(f), _) => Some(Err(format!("{:?} {}", f.place.as_ref().map(|p| p.1), f.text))),
            (None, Some((s, _))) => Some(Ok(format!("{} | missing: {} | notes: {}", s.html, s.missing.join(","), s.notes.join(",")))),
            _ => None,
        }
    }

    /// The lines of the template whose texts are shown as chosen.
    #[cfg(feature = "smoke")]
    pub fn smoke_lit(&self) -> Vec<usize> {
        let mut lines: Vec<usize> = self.shown.iter().flat_map(|(r, _)| self.lit.iter().filter_map(|p| Some(r.places.get(*p)?.1))).collect();
        lines.dedup();
        lines
    }

    /// A click on the first text written on `line`.
    #[cfg(feature = "smoke")]
    pub fn smoke_click(&mut self, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((place, _)) = self.shown.as_ref().and_then(|(r, _)| r.own.get(&line)?.first().copied()) {
            self.clicked(place, None, window, cx);
        }
    }

    #[cfg(feature = "smoke")]
    pub fn smoke_data(&mut self, text: &str, cx: &mut Context<Self>) {
        self.data.update(cx, |d, cx| {
            let all = 0..d.buffer.len_chars();
            d.buffer.replace_ranges(vec![(all, text.into())]);
            cx.notify();
        });
    }
}

impl Render for TemplateView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match self.mode {
            Mode::Text => div().relative().size_full().children(self.editor()).child(self.mode_buttons(cx).absolute().top(px(6.)).right(px(18.))).into_any_element(),
            Mode::Split => div()
                .size_full()
                .flex()
                .child(div().flex_1().min_w_0().h_full().children(self.editor()))
                .child(div().flex_1().min_w_0().h_full().border_l_1().border_color(Theme::divider()).child(self.render_side(cx)))
                .into_any_element(),
            Mode::Preview => self.render_side(cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn which_files_are_templates() {
        for (path, text, yes) in [
            ("p/templates/a.html", "", true),
            ("p/a.html", "<p>{% if x %}", true),
            ("p/a.html", "<p>{{ x }}", false),
            ("p/deploy.yaml.j2", "", true),
            ("p/templates/mail.txt", "Hi {{ name }}", true),
            ("p/templates/readme.txt", "Hi", false),
            ("p/a.txt", "{% x %}", false),
            ("p/templates/a.py", "{% x %}", false),
        ] {
            assert_eq!(is_template(Path::new(path), text), yes, "{path}");
        }
        assert!(!is_template(Path::new("a.html"), &"я".repeat(70_000)));
    }

    #[test]
    fn other_formats_are_shown_as_text() {
        let (doc, _, cut) = document(Path::new("a.yaml.j2"), "a: <b>1</b>\n");
        assert!(matches!(&doc.blocks[0].kind, markdown::BlockKind::Code { lang, text } if lang == "yaml" && text == "a: <b>1</b>\n") && !cut);
        assert!(!matches!(document(Path::new("a.html.j2"), "<p>x</p>").0.blocks[0].kind, markdown::BlockKind::Code { .. }));
        assert!(document(Path::new("a.html"), &"я".repeat(MAX_DRAWN)).2);
    }

    #[test]
    fn places_are_known_with_their_blocks() {
        let (doc, places, _) = document(Path::new("a.html"), "<h1 data-litebrisk-at=0:1>A</h1><ul data-litebrisk-at=0:2><li data-litebrisk-at=0:3>b<li data-litebrisk-at=1:9>c</ul><pre data-litebrisk-at=0:5>d</pre>");
        let mut drawn: Vec<_> = places_drawn(&doc).into_iter().map(|(p, b)| (places[p], b)).collect();
        drawn.sort();
        assert_eq!(drawn, [((0, 1), 0), ((0, 3), 1), ((0, 5), 2), ((1, 9), 1)]);
    }
}
